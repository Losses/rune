//! Pure-CPU scene evaluation: manifest metadata, audio analysis, beat/phrase signals, camera
//! director, look progression, lens choreography, and `[[bind]]` expression evaluation.
//!
//! GPU rendering of the 7 built-in scenes runs on the Flutter side via `FragmentProgram` shaders
//! driven by [`SceneStep`] snapshots.

use std::fmt;
use std::io::{Error, ErrorKind};
use std::mem;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use anyhow::{Context, Result};

mod audio;
pub(crate) mod builtin_states;
mod decider;
mod director;
#[cfg(test)]
pub(crate) mod fixtures;
pub(crate) mod inputs;
mod lens;
mod live;
mod looks;
mod manifest;
pub mod rv;
pub(crate) mod signals;
mod stepper;

use crate::bind::{Bindings, Frame};
use crate::chart::ChartState;
use crate::lyrics::SongLyrics;
use crate::rhythm::Rhythm;
use audio::{Analyzer, SPECTRUM_WIDTH, WAVEFORM_WIDTH};
pub use decider::STEP;
pub use decider::Settings as DeciderSettings;
pub(crate) use decider::{Decider, LabRow};
pub use director::{DirectorView, Tier};
pub(crate) use inputs::Levels;
pub use inputs::MusicValues;
use inputs::{EventCounter, WallClock};
pub use lens::LensView;
pub use live::{LiveFrame, LiveReplay};
pub use looks::LooksView;
pub use manifest::SceneInputs;
pub use manifest::ShotSize;
pub use manifest::{Bind, Effects, FallbackDecl, InputDecl, Pace, Param, ParamKind};
pub use manifest::{MANIFEST, argb_to_linear};
use manifest::{Manifest, ShotMove, Value};
pub use rv::DeviceTier;
pub use signals::{CUE_GAP, DYNAMICS_UNKNOWN, LRA_HALF};
pub use stepper::{SongChart, song_seed};
use stepper::{Stepped, Stepper};

/// Byte size of `struct Shot` verified in [`director`] tests.
#[cfg(test)]
pub const SHOT_SIZE: u64 = 48;

/// Number of FFT spectrum bins exported per frame to Flutter shaders.
pub const EXPORT_SPECTRUM_BINS: usize = 64;
/// Number of mono waveform samples exported per frame to Flutter shaders.
pub const EXPORT_WAVEFORM_SAMPLES: usize = 64;

/// A camera cut the director made in a frame, for the transition layer to dress later.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CutInfo {
    /// The size and the move of the shot cut to.
    pub size: ShotSize,
    pub motion: ShotMove,
    /// The strength of the music's cue in that frame (0 to 1): a cut on a section start is 0.5
    /// or 1, one on the beat or the cadence is whatever the cue's envelope has left.
    pub cue: f32,
    /// 0 for a normal cut, else the position in a burst (1 to 4, see `ShotState::fill`).
    pub fill: u32,
    /// The transition the moment of the cut dresses it with, if the cut is hard and at a moment
    /// that plays an effect and the scene lists one that suits it (see [`crate::moments`]); the
    /// cut a burst leads to always has one. A glide (`motion`) has none.
    pub dress: Option<crate::transition::Transition>,
    /// The cut lands on a strong transition of the scene's list (see `director::Cut::strong`).
    pub strong: bool,
}

/// The number the next scene built gets (see `Scene::id`).
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Manifest and parsed metadata of a built-in scene.
#[derive(Clone, PartialEq)]
struct Files {
    manifest: Manifest,
}

const _: fn() = || {
    fn assert_send<T: Send>() {}
    assert_send::<Scene>();
};

/// Where a built-in scene's files are embedded at compile time.
#[derive(Debug, Clone)]
pub enum Source {
    Embedded(&'static [(&'static str, &'static [u8])]),
}

impl Source {
    fn read(&self, name: &str) -> Result<Vec<u8>> {
        match self {
            Self::Embedded(files) => files
                .iter()
                .find(|(path, _)| *path == name)
                .map(|(_, bytes)| bytes.to_vec())
                .ok_or_else(|| Error::from(ErrorKind::NotFound)),
        }
        .with_context(|| format!("Failed to read {name}"))
    }

    /// The `name` in the scene's manifest.
    pub fn scene_name(&self) -> Result<String> {
        let (_, text) = self.read_text(MANIFEST)?;
        Ok(Manifest::parse(&text).context(MANIFEST)?.name)
    }

    /// A fresh decider of the scene, and what a lab shows of it, for a tool that plans songs in
    /// it (see `crate::plan::plan_builtin`).
    pub(crate) fn plan_parts(&self) -> Result<(Decider, crate::lab::LabScene)> {
        let (_, text) = self.read_text(MANIFEST)?;
        let manifest = Manifest::parse(&text).context(MANIFEST)?;
        let decider = Decider::new(&manifest);
        let scene = crate::lab::LabScene {
            shots: decider
                .shots()
                .into_iter()
                .map(|(name, size, _)| (name, size.name()))
                .collect(),
            looks: decider.look_names(),
            inputs: manifest.inputs.clone(),
            params: manifest.params.clone(),
            binds: manifest.binds.clone(),
            param_values: manifest
                .params
                .iter()
                .map(|p| match p.value() {
                    Ok(Value::Float(v)) => v,
                    Ok(Value::Int(v)) => v as f32,
                    _ => 0.0,
                })
                .collect(),
        };
        Ok((decider, scene))
    }

    /// The declared inputs of this scene, read from its manifest.
    pub fn required_inputs(&self) -> Result<SceneInputs> {
        let (_, text) = self.read_text(MANIFEST)?;
        Ok(Manifest::parse(&text).context(MANIFEST)?.inputs_required)
    }

    /// The `source` of each of the scene's `[[asset]]`s that says where it comes from.
    pub fn asset_sources(&self) -> Result<Vec<String>> {
        let (_, text) = self.read_text(MANIFEST)?;
        let manifest = Manifest::parse(&text).context(MANIFEST)?;
        Ok(manifest
            .assets
            .into_iter()
            .filter_map(|asset| asset.source)
            .collect())
    }

    fn read_text(&self, name: &str) -> Result<(String, String)> {
        let text = String::from_utf8(self.read(name)?)
            .with_context(|| format!("{name} is not UTF-8 text"))?;
        Ok((name.to_string(), text))
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("(built in)")
    }
}

impl Files {
    fn read(source: &Source) -> Result<Self> {
        let (_, text) = source.read_text(MANIFEST)?;
        let manifest = Manifest::parse(&text).context(MANIFEST)?;
        Ok(Self { manifest })
    }

    fn param_values(&self) -> Vec<Value> {
        self.manifest
            .params
            .iter()
            .map(|p| p.value().unwrap_or(Value::Float(0.0)))
            .collect()
    }

    /// The values of the parameters a bind can read (`{ param = "id" }`): the numeric ones as
    /// they are now, 0 for the rest, in the manifest's order.
    fn param_numbers(&self) -> Vec<f32> {
        self.param_values()
            .iter()
            .map(|value| match *value {
                Value::Float(v) => v,
                Value::Int(v) => v as f32,
                _ => 0.0,
            })
            .collect()
    }

    /// Expanded parameter floats for CPU state & GPU shaders (`Color` expands to 3 linear RGB
    /// floats, `Uint` becomes `u as f32`).
    fn exported_params(&self) -> Vec<f32> {
        let values = self.param_values();
        let mut out = Vec::with_capacity(values.len() + 12);
        for value in values {
            match value {
                Value::Float(v) => out.push(v),
                Value::Int(v) => out.push(v as f32),
                Value::Uint(v) => out.push(v as f32),
                Value::Color([r, g, b]) => out.extend_from_slice(&[r, g, b]),
            }
        }
        out
    }
}

/// What the scene hears this frame.
pub struct FrameInput<'a> {
    /// The visualizer's clock (it stops while paused), in seconds.
    pub time: f64,
    pub rhythm: &'a Rhythm,
    pub chart: Option<&'a ChartState>,
    /// The song time and whether it plays.
    pub song: (f64, bool),
    /// The song's whole chart and seed, with which the music's decisions are stepped by song time
    /// (see `stepper`); none without a chart, or while a lab holds the music without one.
    pub song_chart: Option<&'a SongChart>,
    /// The seed of the song that plays, the same each time it plays (see [`song_seed`]);
    /// none without a song.
    pub song_seed: Option<u32>,
    /// The app's accent colour (linear), once the app has told it.
    pub accent: Option<[f32; 3]>,
    /// Output surface resolution in physical pixels.
    pub resolution: [f32; 2],
    /// The device performance tier the app runs the visualizer in.
    pub tier: DeviceTier,
    /// Number of populated cells currently in the cover atlas (`0..=16`).
    pub covers_count: u32,
    /// When the frame is drawn on the machine's clock.
    pub wall: Instant,
    /// The hours since local midnight on the device's clock: the bind source `local_time`. The
    /// frame has them once the app has said how to read them.
    pub local_time: Option<f32>,
    /// Optional encoded album cover bytes for CPU scenes that decode covers directly.
    pub cover_bytes: Option<&'a rv::CoverBytes>,
    /// The lyrics of the song that plays, for scenes that draw them.
    pub lyrics: Option<&'a Arc<SongLyrics>>,
}

/// Pure-CPU per-frame state exported for the Flutter shader graph renderer.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneStep {
    pub scene_name: String,
    pub time: f32,
    pub dt: f32,
    pub song_time: f32,
    pub seed: u32,
    pub song_seed: u32,
    pub frame_index: u32,
    pub first_frame: bool,
    pub covers_count: u32,
    pub quality: f32,
    pub accent: [f32; 3],
    pub has_accent: bool,
    pub music: inputs::MusicValues,
    pub music_floats: Vec<f32>,
    pub inputs: Vec<f32>,
    pub params: Vec<f32>,
    pub shot: Vec<f32>,
    pub look: Vec<f32>,
    pub post: Vec<f32>,
    pub spectrum64: Vec<f32>,
    pub waveform64: Vec<f32>,
    pub state: Vec<f32>,
    pub surface: Option<rv::CpuSurface>,
    pub wants_covers: bool,
    pub cut_just_happened: bool,
}

/// Pure-CPU evaluation engine for a loaded visualizer scene.
pub struct Scene {
    pub name: String,
    source: Source,
    files: Files,
    bindings: Bindings,
    analyzer: Analyzer,
    wall: WallClock,
    heard: EventCounter,
    music_values: inputs::MusicValues,
    decider: Decider,
    stepper: Stepper,
    runtime_version: u64,
    cuts: u32,
    seen_cuts: u32,
    hard: bool,
    restep: bool,
    warm: bool,
    run_seed: u32,
    cut: Option<CutInfo>,
    forced_cut: Option<CutInfo>,
    overlay: Option<crate::transition::Overlay>,
    events: Vec<crate::inspect::LabEvent>,
    record_events: bool,
    id: u64,
    edits: u64,
    started: Option<f64>,
    last: Option<f64>,
    last_song: f64,
    index: u32,
    first: bool,
    /// What the bindings heard besides the music in the last frame (see [`Frame`]).
    bound: Frame,
    builtin_state: Option<builtin_states::BuiltinSceneState>,
}

impl Scene {
    /// Load the pure-CPU evaluation state for the built-in scene in `source`.
    pub fn load_from(source: Source, sample_rate: u32) -> Result<Self> {
        let files = Files::read(&source)?;
        Self::build(source, files, sample_rate)
    }

    fn build(source: Source, files: Files, sample_rate: u32) -> Result<Self> {
        let manifest = &files.manifest;
        let bindings = Bindings::with_scope(&manifest.inputs, &manifest.params, &manifest.binds)?;
        let builtin_state = builtin_states::BuiltinSceneState::from_name(&manifest.name);
        Ok(Self {
            name: manifest.name.clone(),
            source,
            bindings,
            analyzer: Analyzer::new(sample_rate),
            wall: WallClock::default(),
            heard: EventCounter::default(),
            music_values: inputs::MusicValues::default(),
            decider: Decider::new(manifest),
            stepper: Stepper::default(),
            runtime_version: 0,
            cuts: 0,
            seen_cuts: 0,
            hard: false,
            restep: false,
            warm: false,
            run_seed: rand::random(),
            cut: None,
            forced_cut: None,
            overlay: None,
            events: Vec::new(),
            record_events: false,
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            edits: 0,
            started: None,
            last: None,
            last_song: 0.0,
            index: 0,
            first: true,
            bound: Frame::default(),
            builtin_state,
            files,
        })
    }

    /// Take over what this scene has heard of the music from `previous`, the scene it replaces:
    /// the analyzer's state and the counters and signals of the events.
    pub fn take_music_from(&mut self, previous: &mut Scene) {
        if self.analyzer.sample_rate() != previous.analyzer.sample_rate() {
            return;
        }
        mem::swap(&mut self.analyzer, &mut previous.analyzer);
        mem::swap(&mut self.wall, &mut previous.wall);
        mem::swap(&mut self.heard, &mut previous.heard);
        mem::swap(&mut self.warm, &mut previous.warm);
        self.music_values = previous.music_values;
        self.last_song = previous.last_song;
    }

    /// The inputs the scene declares.
    pub fn inputs(&self) -> Vec<crate::inspect::InspectInput> {
        self.files
            .manifest
            .inputs
            .iter()
            .map(|input| crate::inspect::InspectInput {
                id: input.id.clone(),
                label: input
                    .label
                    .as_ref()
                    .map(|label| label.get("en").to_string())
                    .filter(|label| !label.is_empty())
                    .unwrap_or_else(|| input.id.clone()),
                range: input.range,
                rest: input.rest(),
                declared: input.declared(),
            })
            .collect()
    }

    /// Replace the scene's inputs and binds with those of `text`.
    pub fn set_bindings(&mut self, text: &str) -> Result<bool> {
        let manifest = self.files.manifest.with_bindings(text)?;
        if manifest.inputs != self.files.manifest.inputs {
            let mut files = self.files.clone();
            files.manifest = manifest;
            let mut next = Self::build(self.source.clone(), files, self.analyzer.sample_rate())?;
            next.take_music_from(self);
            next.decider.inherit(&self.decider);
            if let Some(index) = self.decider.settings().shot {
                next.hold_shot(Some(index));
            }
            next.started = self.started;
            next.last = self.last;
            next.index = self.index;
            next.cuts = self.cuts;
            next.restep = true;
            *self = next;
            return Ok(true);
        }
        if manifest.binds != self.files.manifest.binds {
            self.bindings =
                self.bindings
                    .renewed_in(&manifest.inputs, &manifest.params, &manifest.binds)?;
            self.files.manifest = manifest;
            self.edits += 1;
        }
        Ok(false)
    }

    /// What each of the scene's bindings said in the last frame drawn.
    pub fn bindings(&self) -> Vec<crate::bind::Report> {
        self.bindings.report()
    }

    /// The values `struct Music` got for the last frame drawn.
    pub fn music(&self) -> &inputs::MusicValues {
        &self.music_values
    }

    /// What decided the last frames of the scene on screen, as the event log tells it.
    pub fn take_events(&mut self) -> Vec<crate::inspect::LabEvent> {
        mem::take(&mut self.events)
    }

    /// A number the scene has of its own.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// How often the bindings or parameters of this scene were replaced.
    pub fn edits(&self) -> u64 {
        self.edits
    }

    /// What a lab shows of this scene besides its decisions.
    pub fn lab_scene(&self) -> crate::lab::LabScene {
        let manifest = &self.files.manifest;
        crate::lab::LabScene {
            shots: self
                .decider
                .shots()
                .into_iter()
                .map(|(name, size, _)| (name, size.name()))
                .collect(),
            looks: self.decider.look_names(),
            inputs: manifest.inputs.clone(),
            params: manifest.params.clone(),
            binds: manifest.binds.clone(),
            param_values: self.files.param_numbers(),
        }
    }

    pub fn decider_settings(&self) -> DeciderSettings {
        self.decider.settings()
    }

    pub fn plan_decider(&self) -> Decider {
        self.decider.fresh(&self.files.manifest)
    }

    pub fn cut_this_frame(&self) -> Option<CutInfo> {
        self.cut
    }

    /// What the bindings heard besides the music in the last frame: whether the scene cut,
    /// and the time of day.
    pub fn bound_frame(&self) -> Frame {
        self.bound
    }

    pub fn overlay_this_frame(&self) -> Option<crate::transition::Overlay> {
        self.overlay
    }

    pub fn phrase(&self) -> crate::course::Phrase {
        self.decider.lens().phrase()
    }

    pub fn cut_transitions(&self) -> &[String] {
        self.decider.cut_transitions()
    }

    pub fn director_view(&self) -> Option<DirectorView> {
        self.decider
            .director()
            .map(|director| director.view(&self.music_values))
    }

    pub fn lens_view(&self) -> LensView {
        self.decider.lens().view()
    }

    /// While `held`, the moments of the scene start no lens effect (see [`lens::Lens::set_held`]).
    pub fn set_moments_held(&mut self, held: bool) {
        self.decider.lens_mut().set_held(held);
    }

    pub fn start_flare(&mut self) {
        self.stepper.taint();
        self.decider.lens_mut().start_flare(1.0);
    }

    pub fn start_leak(&mut self) {
        self.stepper.taint();
        self.decider.lens_mut().start_leak(1.0);
    }

    pub fn start_overlay(&mut self, kind: crate::transition::Overlay) {
        self.stepper.taint();
        self.decider.lens_mut().start_overlay(kind);
    }

    pub fn set_runtime(&mut self, runtime: &crate::bind::RuntimeBindings) {
        self.stepper.taint();
        self.runtime_version += 1;
        self.decider.set_runtime(runtime);
    }

    pub fn course_binds(&self) -> crate::bind::CourseBinds {
        self.decider.lens().course_binds()
    }

    pub fn set_effect_chances(&mut self, chances: crate::moments::Chances) {
        if self.decider.settings().chances != chances {
            self.stepper.taint();
            self.decider.set_chances(chances);
        }
    }

    pub fn cut_now(&mut self) {
        self.stepper.taint();
        if let Some(director) = self.decider.director_mut() {
            let cut = director.force_cut(&self.music_values);
            self.forced_cut = Some(CutInfo {
                size: cut.size,
                motion: cut.motion,
                cue: self.music_values.cue,
                fill: 0,
                dress: None,
                strong: cut.strong,
            });
        }
    }

    pub fn start_burst(&mut self) {
        self.stepper.taint();
        if let Some(director) = self.decider.director_mut() {
            director.start_burst();
        }
    }

    pub fn hold_shot(&mut self, index: Option<u32>) -> bool {
        self.stepper.taint();
        if self.decider.director().is_none() {
            return false;
        }
        match index {
            Some(index) => self.decider.hold_shot(index, &self.music_values),
            None => {
                self.decider.release_shot();
                true
            }
        }
    }

    pub fn looks_view(&self) -> Option<LooksView> {
        self.decider.looks().map(looks::Looks::view)
    }

    pub fn hold_look(&mut self, index: Option<u32>) -> bool {
        self.stepper.taint();
        if self.decider.looks().is_none() {
            return false;
        }
        match index {
            Some(index) => self.decider.hold_look(index, &self.music_values),
            None => {
                self.decider.release_look();
                true
            }
        }
    }

    pub fn cycle_pace(&mut self) {
        self.stepper.taint();
        if let Some(director) = self.decider.director_mut() {
            director.cycle_pace();
        }
    }

    pub fn set_pace(&mut self, pace: Option<Pace>) {
        self.stepper.taint();
        if let Some(director) = self.decider.director_mut() {
            director.set_pace_override(pace);
        }
    }

    pub fn record_events(&mut self, on: bool) {
        self.record_events = on;
        self.stepper.record(on);
        if !on {
            self.events.clear();
        }
    }

    pub fn set_bursts(&mut self, bursts: Option<bool>) {
        self.stepper.taint();
        if let Some(director) = self.decider.director_mut() {
            director.set_burst_override(bursts);
        }
    }

    pub fn set_lens_forced(&mut self, forced: crate::inspect::LabLens) {
        self.stepper.taint();
        self.decider.lens_mut().set_forced(forced);
    }

    pub fn effects(&self) -> &manifest::Effects {
        &self.files.manifest.effects
    }

    pub fn wants_covers(&self) -> bool {
        self.files.manifest.covers
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        self.analyzer.set_sample_rate(sample_rate);
    }

    pub fn push_pcm(&mut self, interleaved: &[f32], channels: usize) {
        self.analyzer.push(interleaved, channels);
    }

    pub fn set_feed_spectrum(&mut self, values: &[f32]) {
        self.analyzer.set_feed_spectrum(values);
    }

    pub fn clear_feed_spectrum(&mut self) {
        self.analyzer.clear_feed_spectrum();
    }

    /// Only hear the music of a frame: the same values as [`Scene::step`] has, and no picture.
    pub fn listen(&mut self, input: &FrameInput) -> MusicValues {
        self.hear(input).1
    }

    /// The seconds since the last frame, and the music of this one.
    fn hear(&mut self, input: &FrameInput) -> (f32, MusicValues) {
        let dt = match self.last {
            Some(last) => (input.time - last).clamp(0.0, 0.1) as f32,
            None => 1.0 / 60.0,
        };
        self.last = Some(input.time);
        if input.song.0 < self.last_song - 1.0 {
            self.analyzer.new_song();
        }
        self.last_song = input.song.0;
        let levels = self.analyzer.update(dt);
        if !self.warm
            && let Some(song) = input.song_chart
        {
            warm_up(&mut self.heard, &song.chart, input.song.0);
        }
        self.warm = true;

        let music = inputs::music(
            input.rhythm,
            input.chart,
            levels,
            input.song,
            &mut self.heard,
            self.wall.tick(input.wall),
        );
        self.music_values = music;
        (dt, music)
    }

    /// Advance the CPU simulation by one frame and produce a [`SceneStep`] for Flutter.
    pub fn step(&mut self, input: &FrameInput, quality: f32) -> SceneStep {
        let quality = quality.clamp(0.0, 1.0);
        let started = *self.started.get_or_insert(input.time);
        let time = (input.time - started) as f32;
        let (dt, music) = self.hear(input);
        let seed = match input.song_seed {
            Some(song) => mix_seed(song, (input.song.0.max(0.0) / STEP).floor() as u32),
            None => rand::random::<u32>(),
        };

        let rebuilt = mem::take(&mut self.restep);
        let stepped = match input.song_chart {
            Some(song) => self.stepper.frame(
                &mut self.decider,
                &self.files.manifest,
                song,
                input.song,
                &mut self.forced_cut,
                quality,
                self.first || rebuilt,
                self.runtime_version,
            ),
            None => {
                self.stepper.off();
                None
            }
        };
        let (decision, jumped, replaced, since_step) = match stepped {
            Some(Stepped {
                decision,
                events,
                jumped,
                replaced,
                since_step,
            }) => {
                self.events = events;
                (decision, jumped, replaced, since_step)
            }
            None => {
                let forced_cut = self.forced_cut.take();
                let decision =
                    self.decider
                        .step(dt, &music, input.chart, seed, forced_cut, quality);
                self.events = if self.record_events {
                    self.decider.events(input.song.0, &decision, self.first)
                } else {
                    Vec::new()
                };
                (decision, false, false, 0.0)
            }
        };
        self.cut = decision.cut;

        let entered = self.decider.director().map_or(0, |d| d.state().cuts);
        if replaced {
            if self.cut.is_some() || (jumped && !self.first) {
                self.cuts = self.cuts.wrapping_add(1);
            }
            self.hard = jumped;
        } else if rebuilt && !self.first {
            self.cuts = self.cuts.wrapping_add(1);
            self.hard = false;
        } else if entered != self.seen_cuts {
            self.cuts = self.cuts.wrapping_add(entered.wrapping_sub(self.seen_cuts));
            self.hard = false;
        }
        self.seen_cuts = entered;

        let bind_params = self.files.param_numbers();
        let params = self.files.exported_params();
        let cut =
            self.cut.is_some() || ((self.first || jumped) && self.decider.director().is_some());
        self.bound = Frame {
            cut,
            local_time: input.local_time,
        };
        let inputs = self
            .bindings
            .tick_frame(dt, &music, &bind_params, seed, self.bound)
            .to_vec();

        let shot = self.shot_floats(since_step);
        let look = self.look_floats();
        let lens = decision.lens;
        self.overlay = decision.overlay;

        let p = &self.files.manifest.post;
        let mut post = vec![
            p.exposure,
            p.bloom.intensity,
            p.bloom.threshold,
            p.bloom.radius,
            p.chromatic,
            p.vignette,
            p.grain,
            p.contrast,
            p.saturation,
            lens.flare,
            lens.flare_stretch,
            lens.flare_history,
            lens.leak,
            lens.leak_at[0],
            lens.leak_at[1],
            lens.leak_size,
            lens.leak_phase,
            lens.flare_angle,
        ];

        let spectrum64 = downsample_spectrum(&self.analyzer.spectrum);
        let waveform64 = downsample_waveform(&self.analyzer.waveform);

        let frame_index = self.index;
        let first_frame = self.first;
        let song_seed = input.song_seed.unwrap_or(self.run_seed);
        let accent = input.accent.unwrap_or_default();
        let has_accent = input.accent.is_some();
        let rw = input.resolution[0].max(1.0);
        let rh = input.resolution[1].max(1.0);
        let mut ctx = rv::UpdateContext {
            frame: rv::FrameInfo {
                time,
                dt,
                index: frame_index,
                first: first_frame,
                resolution: rv::v2(rw, rh),
                aspect: rw / rh,
                seed,
                accent: rv::v4(
                    accent[0],
                    accent[1],
                    accent[2],
                    if has_accent { 1.0 } else { 0.0 },
                ),
                covers: input.covers_count,
                quality,
                tier: input.tier,
                song: input.song.0 as f32,
                song_seed,
            },
            music: &music,
            inputs: &inputs,
            params: &params,
            shot: rv::ShotInfo::from_floats(&shot),
            look: rv::LookInfo::from_floats(&look),
            spectrum: &self.analyzer.spectrum,
            waveform: &self.analyzer.waveform,
            post: &mut post,
            chart: input.song_chart.map(|sc| sc.chart.as_ref()),
            surface: None,
            cover_bytes: input.cover_bytes,
            lyrics: input.lyrics,
        };
        let state = self
            .builtin_state
            .as_mut()
            .map_or_else(Vec::new, |st| st.update(&mut ctx));
        let surface = ctx.surface;
        let music_floats = music.to_floats();

        self.index = self.index.wrapping_add(1);
        self.first = false;

        SceneStep {
            scene_name: self.name.clone(),
            time,
            dt,
            song_time: input.song.0 as f32,
            seed,
            song_seed,
            frame_index,
            first_frame,
            covers_count: input.covers_count,
            quality,
            accent,
            has_accent,
            music,
            music_floats,
            inputs,
            params,
            shot,
            look,
            post,
            spectrum64,
            waveform64,
            state,
            surface,
            wants_covers: self.files.manifest.covers,
            cut_just_happened: cut,
        }
    }

    fn shot_floats(&self, since_step: f64) -> Vec<f32> {
        let Some(director) = self.decider.director() else {
            return vec![0.0; 12];
        };
        let mut state = *director.state();
        state.cuts = self.cuts;
        if self.hard {
            state.hard = 1;
        }
        state.age += since_step as f32;
        vec![
            state.index as f32,
            state.cuts as f32,
            state.size.index() as f32,
            state.roll,
            state.seed,
            state.age,
            state.length,
            state.fill as f32,
            state.hard as f32,
            0.0,
            0.0,
            0.0,
        ]
    }

    fn look_floats(&self) -> Vec<f32> {
        let Some(looks) = self.decider.looks() else {
            return vec![0.0; 4];
        };
        let state = looks.state();
        vec![
            state.prev as f32,
            state.to as f32,
            state.mix,
            state.changes as f32,
        ]
    }
}

fn downsample_spectrum(spectrum: &[f32]) -> Vec<f32> {
    if spectrum.is_empty() {
        return vec![0.0; EXPORT_SPECTRUM_BINS];
    }
    let chunk = (SPECTRUM_WIDTH / EXPORT_SPECTRUM_BINS).max(1);
    (0..EXPORT_SPECTRUM_BINS)
        .map(|i| {
            let start = i * chunk;
            let end = (start + chunk).min(spectrum.len());
            if start >= spectrum.len() {
                0.0
            } else {
                let sum: f32 = spectrum[start..end].iter().sum();
                sum / (end - start) as f32
            }
        })
        .collect()
}

fn downsample_waveform(waveform: &[[f32; 2]]) -> Vec<f32> {
    if waveform.is_empty() {
        return vec![0.0; EXPORT_WAVEFORM_SAMPLES];
    }
    let chunk = (WAVEFORM_WIDTH / EXPORT_WAVEFORM_SAMPLES).max(1);
    (0..EXPORT_WAVEFORM_SAMPLES)
        .map(|i| {
            let start = i * chunk;
            let end = (start + chunk).min(waveform.len());
            if start >= waveform.len() {
                0.0
            } else {
                let sum: f32 = waveform[start..end]
                    .iter()
                    .map(|lr| 0.5 * (lr[0] + lr[1]))
                    .sum();
                sum / (end - start) as f32
            }
        })
        .collect()
}

/// A seed of `seed` and `n` together, spread over all the bits (the finaliser of MurmurHash3).
pub(crate) fn mix_seed(seed: u32, n: u32) -> u32 {
    let mut h = seed ^ n.wrapping_mul(0x9e37_79b9);
    h ^= h >> 16;
    h = h.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 13;
    h = h.wrapping_mul(0xc2b2_ae35);
    h ^ (h >> 16)
}

/// How many seconds of song the signals are warmed up on (see [`warm_up`]).
const WARM_UP: f64 = 8.0;

/// Lets `heard` hear the [`WARM_UP`] seconds of `chart` before song time `time`.
fn warm_up(heard: &mut EventCounter, chart: &crate::chart::Chart, time: f64) {
    let mut t = (time - WARM_UP).max(0.0);
    while t < time {
        let state = chart.at(t);
        let rhythm = crate::chart::trusted_rhythm(Rhythm::default(), Some(&state));
        inputs::music(
            &rhythm,
            Some(&state),
            Levels::default(),
            (t, true),
            heard,
            STEP,
        );
        t += STEP;
    }
}
