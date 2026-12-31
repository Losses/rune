//! Pure-CPU visualizer engine replacing the WGPU render pipeline: owns the active [`Scene`],
//! scene switching transitions, camera cut dressing, and per-frame snapshot generation for
//! Flutter's `FragmentProgram` shader graph renderer.

use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result};

use crate::bind::{self, Frame, RuntimeBindings};
use crate::builtin;
use crate::chart::ChartState;
use crate::inspect::{InspectInput, LabEvent, LabLens, LabOverrides, LabPace, LabTransition};
use crate::lab::LabScene;
use crate::lyrics::SongLyrics;
use crate::moments::Chances;
use crate::rhythm::Rhythm;
use crate::scene::rv::{CoverBytes, CpuSurface};
use crate::scene::{
    Decider, DeciderSettings, DeviceTier, DirectorView, Effects, FrameInput, LensView, LooksView,
    MusicValues, Scene, SongChart, Source, argb_to_linear,
};
use crate::switching;
use crate::transition::{
    CutInStyle, Durations, FadePhase, Forced, Overlay, OverlayRun, Plan, Punch, Running,
    Transition, TransitionUniforms, Transitions, cutin_frame, dissolve_progress, flood_color,
    seed_of,
};

/// The scene shown on startup when no previous built-in scene was remembered.
pub const DEFAULT_PRESET_NAME: &str = "Armillary";

/// How visualizer frames reach the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Transport {
    #[default]
    FlutterShader,
}

/// Probe display/GPU name for diagnostics.
pub fn probe_gpu() -> Result<String> {
    Ok("Flutter Shader".to_string())
}

/// A deferred built-in scene build executed before switching.
pub struct SceneBuild {
    source: Source,
    sample_rate: u32,
}

impl SceneBuild {
    pub fn run(self) -> Result<Scene> {
        Scene::load_from(self.source, self.sample_rate)
    }
}

/// Per-frame snapshot sent to Flutter to drive the unified shader graph.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameSnapshot {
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
    pub tier: DeviceTier,
    pub accent: [f32; 3],
    pub has_accent: bool,
    pub music: MusicValues,
    pub music_floats: Vec<f32>,
    pub inputs: Vec<f32>,
    pub params: Vec<f32>,
    pub shot: Vec<f32>,
    pub look: Vec<f32>,
    pub post: Vec<f32>,
    pub spectrum: Vec<f32>,
    pub waveform: Vec<f32>,
    pub state: Vec<f32>,
    pub surface: Option<CpuSurface>,
    pub transition: Option<TransitionUniforms>,
    pub is_cover_wall: bool,
    pub wants_covers: bool,
}

impl FrameSnapshot {
    /// Synthetic snapshot emitted when hiding into the native Cover Wall.
    pub fn cover_wall() -> Self {
        Self {
            scene_name: "Cover Wall".to_string(),
            time: 0.0,
            dt: 0.0,
            song_time: 0.0,
            seed: 0,
            song_seed: 0,
            frame_index: 0,
            first_frame: false,
            covers_count: 0,
            quality: 1.0,
            tier: DeviceTier::default(),
            accent: [0.0; 3],
            has_accent: false,
            music: MusicValues::default(),
            music_floats: Vec::new(),
            inputs: Vec::new(),
            params: Vec::new(),
            shot: Vec::new(),
            look: Vec::new(),
            post: Vec::new(),
            spectrum: Vec::new(),
            waveform: Vec::new(),
            state: Vec::new(),
            surface: None,
            transition: None,
            is_cover_wall: true,
            wants_covers: false,
        }
    }
}

/// Pure-CPU visualizer coordinator.
pub struct Engine {
    scene: Scene,
    rhythm: Rhythm,
    chart: Option<ChartState>,
    song_chart: Option<SongChart>,
    song_seed: Option<u32>,
    song: (f64, bool),
    accent: Option<[f32; 3]>,
    /// The lyrics scenes may draw.
    lyrics: Option<Arc<SongLyrics>>,
    /// The hours since local midnight on the device's clock (see [`Engine::set_local_time`]).
    local_time: Option<f32>,
    chances: Chances,
    runtime: Arc<RuntimeBindings>,
    runtime_version: u64,
    sample_rate: u32,
    target_fps: u32,
    resolution: [f32; 2],
    quality: f32,
    tier: DeviceTier,
    covers_count: u32,
    cover_bytes: Option<CoverBytes>,
    lab: LabOverrides,
    transitions: Transitions,
    cover_wall: bool,
}

impl Engine {
    /// Construct the engine with the default built-in scene.
    pub fn new(sample_rate: u32) -> Result<Self> {
        let builtin = builtin::find(DEFAULT_PRESET_NAME)
            .with_context(|| format!("Missing built-in scene {DEFAULT_PRESET_NAME}"))?;
        let scene = Scene::load_from(builtin.source, sample_rate)?;
        Ok(Self {
            scene,
            rhythm: Rhythm::default(),
            chart: None,
            song_chart: None,
            song_seed: None,
            song: (0.0, false),
            accent: None,
            lyrics: None,
            local_time: None,
            chances: Chances::default(),
            runtime: Arc::new(RuntimeBindings::default()),
            runtime_version: 0,
            sample_rate,
            target_fps: 60,
            resolution: [1280.0, 720.0],
            quality: 1.0,
            tier: DeviceTier::default(),
            covers_count: 0,
            cover_bytes: None,
            lab: LabOverrides::default(),
            transitions: Transitions::new(),
            cover_wall: false,
        })
    }

    pub fn transport(&self) -> Transport {
        Transport::FlutterShader
    }

    pub fn adapter_name(&self) -> &str {
        "Flutter Shader"
    }

    pub fn set_target_fps(&mut self, fps: u32) {
        self.target_fps = fps.max(1);
    }

    pub fn preset_name(&self) -> &str {
        &self.scene.name
    }

    pub fn wants_covers(&self) -> bool {
        self.scene.wants_covers()
            || self
                .transitions
                .running
                .as_ref()
                .and_then(|running| running.pending.as_ref())
                .is_some_and(Scene::wants_covers)
    }

    pub fn set_covers(&mut self, has_cover: bool) {
        self.transitions.set_cover(has_cover);
    }

    pub fn set_playing_cover(&mut self, has_cover: bool) {
        self.transitions.set_cover(has_cover);
    }

    pub fn switching(&self) -> bool {
        self.transitions.running.is_some()
    }

    pub fn set_cover_wall(&mut self, cover_wall: bool) {
        self.cover_wall = cover_wall;
    }

    pub fn set_viewport(&mut self, width: u32, height: u32, quality: f32, tier: DeviceTier) {
        self.resolution = [width.max(1) as f32, height.max(1) as f32];
        self.quality = quality.clamp(0.0, 1.0);
        self.tier = tier;
    }

    pub fn set_cover_count(&mut self, count: u32) {
        self.covers_count = count;
    }

    pub fn set_cover_bytes(&mut self, bytes: CoverBytes) {
        self.cover_bytes = Some(bytes);
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        self.sample_rate = sample_rate;
        self.scene.set_sample_rate(sample_rate);
    }

    pub fn push_pcm(&mut self, interleaved: &[f32], channels: usize) {
        self.scene.push_pcm(interleaved, channels);
    }

    pub fn set_feed_spectrum(&mut self, values: &[f32]) {
        self.scene.set_feed_spectrum(values);
    }

    pub fn clear_feed_spectrum(&mut self) {
        self.scene.clear_feed_spectrum();
    }

    pub fn set_rhythm(&mut self, rhythm: &Rhythm) {
        self.rhythm = *rhythm;
    }

    pub fn set_chart(&mut self, chart: Option<&ChartState>) {
        self.chart = chart.cloned();
    }

    pub fn set_song_chart(&mut self, song_chart: Option<SongChart>) {
        self.song_chart = song_chart;
    }

    pub fn set_song_seed(&mut self, seed: Option<u32>) {
        self.song_seed = seed;
    }

    pub fn set_song(&mut self, time: f64, playing: bool) {
        self.song = (time, playing);
    }

    pub fn set_accent(&mut self, argb: u32) {
        self.accent = (argb != 0).then(|| argb_to_linear(argb));
    }

    /// The lyrics of the song that plays, for scenes that draw them.
    pub fn set_lyrics(&mut self, lyrics: Option<Arc<SongLyrics>>) {
        self.lyrics = lyrics;
    }

    /// Sets the hours since local midnight on the device's clock (0 to 24) for the next frames:
    /// the bind source `local_time`. They stay `None` until the app says how to read them.
    pub fn set_local_time(&mut self, hours: Option<f32>) {
        self.local_time = hours.map(|h| h.rem_euclid(24.0));
    }

    pub fn set_effect_chances(&mut self, chances: Chances) {
        self.chances = chances;
        self.scene.set_effect_chances(chances);
    }

    pub fn record_events(&mut self, on: bool) {
        self.scene.record_events(on);
    }

    pub fn scene_build_builtin(&self, name: &str) -> Result<SceneBuild> {
        let builtin =
            builtin::find(name).with_context(|| format!("Built-in scene {name:?} not found"))?;
        Ok(SceneBuild {
            source: builtin.source,
            sample_rate: self.sample_rate,
        })
    }

    /// Load and immediately activate a built-in scene with no transition delay.
    pub fn load_builtin(&mut self, name: &str) -> Result<()> {
        let next = self.scene_build_builtin(name)?.run()?;
        self.switch_to(
            next,
            Transition::Cut,
            Durations {
                out: 0.0,
                into: 0.0,
            },
        )
    }

    /// Switch to `next` using `transition` and `durations`.
    pub fn switch_to(
        &mut self,
        next: Scene,
        transition: Transition,
        durations: Durations,
    ) -> Result<()> {
        self.cover_wall = false;
        if durations.is_instant(transition) {
            self.transitions.end();
            self.install_scene(next);
            return Ok(());
        }
        self.transitions.begin_switch();
        self.transitions.running = Some(Running {
            kind: transition,
            durations,
            start: None,
            pending: Some(next),
        });
        Ok(())
    }

    fn install_scene(&mut self, mut next: Scene) {
        next.set_sample_rate(self.sample_rate);
        next.take_music_from(&mut self.scene);
        next.set_runtime(&self.runtime);
        next.set_effect_chances(self.chances);
        next.set_bursts(self.lab.bursts);
        next.set_lens_forced(self.lab.lens);
        self.scene = next;
    }

    fn install_pending(&mut self) {
        if let Some(running) = &mut self.transitions.running
            && let Some(next) = running.pending.take()
        {
            self.install_scene(next);
        }
    }

    /// Only hear the music of the frame at `time`, for whoever follows it while nobody sees the
    /// picture.
    pub fn listen(&mut self, time: f64) -> Vec<f32> {
        self.with_frame(time, Instant::now(), Scene::listen)
            .to_floats()
    }

    /// Give the scene what is known of the frame at `time`.
    fn with_frame<T>(
        &mut self,
        time: f64,
        wall: Instant,
        run: impl FnOnce(&mut Scene, &FrameInput) -> T,
    ) -> T {
        run(
            &mut self.scene,
            &FrameInput {
                time,
                rhythm: &self.rhythm,
                chart: self.chart.as_ref(),
                song: self.song,
                song_chart: self.song_chart.as_ref(),
                song_seed: self.song_seed,
                accent: self.accent,
                resolution: self.resolution,
                tier: self.tier,
                covers_count: self.covers_count,
                wall,
                local_time: self.local_time,
                cover_bytes: self.cover_bytes.as_ref(),
                lyrics: self.lyrics.as_ref(),
            },
        )
    }

    /// Advance simulation and transitions for the frame at `time`.
    pub fn step(&mut self, time: f64) -> Result<FrameSnapshot> {
        self.step_at(time, Instant::now())
    }

    /// Advance simulation and transitions for the frame at `time` using an
    /// explicit monotonic `wall` timestamp for deterministic offline stepping.
    pub fn step_at(&mut self, time: f64, wall: Instant) -> Result<FrameSnapshot> {
        let plan = self.advance_transition(time);
        // While a switch is under way the moments start no lens effect: a flare begun over a
        // dissolve is a second light step on top of it.
        self.scene
            .set_moments_held(self.transitions.running.is_some());
        let quality = self.quality;
        let step_data = self.with_frame(time, wall, |scene, frame| scene.step(frame, quality));

        self.handle_scene_events(time);
        self.transitions.prepare(plan);
        let transition = self
            .transitions
            .uniforms((plan, flood_color(self.accent)), self.accent);
        self.transitions.keep(plan);

        Ok(FrameSnapshot {
            scene_name: step_data.scene_name,
            time: step_data.time,
            dt: step_data.dt,
            song_time: step_data.song_time,
            seed: step_data.seed,
            song_seed: step_data.song_seed,
            frame_index: step_data.frame_index,
            first_frame: step_data.first_frame,
            covers_count: step_data.covers_count,
            quality: step_data.quality,
            tier: self.tier,
            accent: step_data.accent,
            has_accent: step_data.has_accent,
            music: step_data.music,
            music_floats: step_data.music_floats,
            inputs: step_data.inputs,
            params: step_data.params,
            shot: step_data.shot,
            look: step_data.look,
            post: step_data.post,
            spectrum: step_data.spectrum64,
            waveform: step_data.waveform64,
            state: step_data.state,
            surface: step_data.surface,
            transition,
            is_cover_wall: self.cover_wall,
            wants_covers: step_data.wants_covers,
        })
    }

    fn advance_transition(&mut self, time: f64) -> Plan {
        if let Some(running) = &mut self.transitions.running {
            let start = *running.start.get_or_insert(time);
            let seconds = time - start;
            let kind = running.kind;
            let durations = running.durations;
            match kind {
                Transition::Cut => {
                    self.install_pending();
                    self.transitions.end();
                    return Plan::None;
                }
                Transition::Fade | Transition::Flash => {
                    let (plan, phase) =
                        Plan::out_and_in(kind, seconds, durations.out, durations.into, false);
                    match phase {
                        FadePhase::In(_) => self.install_pending(),
                        FadePhase::Done => {
                            self.install_pending();
                            self.transitions.end();
                            return Plan::None;
                        }
                        FadePhase::Out(_) => {}
                    }
                    return plan;
                }
                Transition::CutIn(style) => {
                    match cutin_frame(seconds, durations.out, durations.into, style) {
                        Some(frame) => {
                            if frame.tearing() {
                                self.install_pending();
                            }
                            return Plan::CutIn(frame);
                        }
                        None => {
                            self.install_pending();
                            self.transitions.end();
                            return Plan::None;
                        }
                    }
                }
                Transition::Dissolve | Transition::Glitch | Transition::Mosaic => {
                    if !self.transitions.captured() {
                        return Plan::Capture;
                    }
                    self.install_pending();
                    let progress = dissolve_progress(seconds, durations.into);
                    if progress >= 1.0 {
                        self.transitions.end();
                        return Plan::None;
                    }
                    return Plan::over_held(kind, progress, seed_of(start));
                }
            }
        }

        let mut plan = if let Some(dressed) = self.transitions.dressed {
            let dressed_plan = dressed.plan(time - dressed.start);
            if dressed_plan == Plan::None {
                self.transitions.dressed = None;
                self.transitions.forget_kept();
                Plan::None
            } else {
                dressed_plan
            }
        } else if let Some(punch) = self.transitions.punch {
            let punch_plan = punch.plan(time - punch.start);
            if punch_plan == Plan::None {
                self.transitions.punch = None;
                Plan::None
            } else {
                punch_plan
            }
        } else if let Some(overlay) = &mut self.transitions.overlay {
            overlay.tick(time, self.scene.music());
            let overlay_plan = overlay.plan();
            if overlay_plan == Plan::None {
                self.transitions.overlay = None;
                Plan::None
            } else {
                overlay_plan
            }
        } else {
            Plan::None
        };

        let should_keep = self.transitions.forced != Forced::None
            || !self.scene.cut_transitions().is_empty()
            || self
                .transitions
                .lab_cuts
                .is_some_and(|t| t != Transition::Cut);
        if should_keep {
            if plan == Plan::None {
                plan = Plan::Keep;
            } else if plan.is_live() {
                plan = plan.keeping();
            }
        }
        plan
    }

    fn handle_scene_events(&mut self, time: f64) {
        // While a switch is under way the events of the scene are taken and dropped: a dressed
        // cut, a punch or an overlay over a dissolve means nothing, and `Transitions::end` clears
        // them anyway.
        let held = self.transitions.running.is_some();
        if let Some(overlay) = self.scene.overlay_this_frame()
            && !held
        {
            let run = OverlayRun::with(
                self.scene.course_binds(),
                overlay,
                time,
                &self.scene.phrase(),
                self.scene.music(),
            );
            self.transitions.start_overlay(run);
        }

        let Some(cut) = self.scene.cut_this_frame() else {
            return;
        };
        if held {
            return;
        }

        if let Forced::Armed(kind) = self.transitions.forced {
            self.transitions.forced = Forced::None;
            if kind != Transition::Cut
                && !matches!(kind, Transition::CutIn(_))
                && self.transitions.has_kept()
            {
                let durations = switching::dressed_durations(kind, self.scene.music());
                self.transitions.dressed = Some(crate::transition::Dressed {
                    kind,
                    durations,
                    start: time,
                });
                return;
            }
        }

        let music = self.scene.music();
        let chosen = cut
            .dress
            .filter(|kind| !matches!(kind, Transition::Cut | Transition::CutIn(_)))
            .map(|kind| (kind, switching::dressed_durations(kind, music)));
        if let Some((kind, durations)) =
            switching::cut_dressing(self.transitions.lab_cuts, chosen, music)
            && !matches!(kind, Transition::Cut | Transition::CutIn(_))
            && self.transitions.has_kept()
        {
            self.transitions.dressed = Some(crate::transition::Dressed {
                kind,
                durations,
                start: time,
            });
            return;
        }

        if cut.fill > 0 {
            self.transitions.punch = Some(Punch {
                start: time,
                fill: cut.fill,
            });
        }
    }

    pub fn take_events(&mut self) -> Vec<LabEvent> {
        self.scene.take_events()
    }

    pub fn lab_key(&self) -> (u64, u64, u64) {
        (self.scene.id(), self.runtime_version, self.scene.edits())
    }

    pub fn lab_scene(&self) -> LabScene {
        self.scene.lab_scene()
    }

    pub fn song_time(&self) -> f64 {
        self.song.0
    }

    pub fn music(&self) -> &MusicValues {
        self.scene.music()
    }

    pub fn bound_frame(&self) -> Frame {
        self.scene.bound_frame()
    }

    pub fn plan_parts(&self) -> (u64, u64, DeciderSettings) {
        (
            self.scene.id(),
            self.runtime_version,
            self.scene.decider_settings(),
        )
    }

    pub fn plan_decider(&self) -> Decider {
        self.scene.plan_decider()
    }

    pub fn cut_now(&mut self) {
        self.scene.cut_now();
    }

    /// Ask the director to cut now and dress that cut with `transition`.
    pub fn cut_dressed(&mut self, transition: Transition) {
        let kind = match transition {
            Transition::CutIn(_) => Transition::CutIn(CutInStyle::default()),
            other => other,
        };
        if kind != Transition::Cut {
            self.transitions.forced = Forced::Armed(kind);
        }
        self.scene.cut_now();
    }

    pub fn start_flare(&mut self) {
        self.scene.start_flare();
    }

    pub fn start_leak(&mut self) {
        self.scene.start_leak();
    }

    pub fn start_overlay(&mut self, overlay: Overlay) {
        self.scene.start_overlay(overlay);
    }

    pub fn start_burst(&mut self) {
        self.scene.start_burst();
    }

    pub fn hold_shot(&mut self, index: Option<u32>) -> bool {
        self.scene.hold_shot(index)
    }

    pub fn hold_look(&mut self, index: Option<u32>) -> bool {
        self.scene.hold_look(index)
    }

    pub fn cycle_pace(&mut self) {
        self.scene.cycle_pace();
    }

    pub fn set_pace(&mut self, pace: Option<LabPace>) {
        self.scene.set_pace(pace.map(Into::into));
    }

    pub fn set_lab_switch(&mut self, transition: Option<LabTransition>) {
        self.lab.switch = transition;
    }

    pub fn set_lab_cuts(&mut self, transition: Option<LabTransition>) {
        self.lab.cuts = transition;
        self.transitions.lab_cuts = transition.map(Into::into);
    }

    pub fn set_lab_bursts(&mut self, bursts: Option<bool>) {
        self.lab.bursts = bursts;
        self.scene.set_bursts(bursts);
    }

    pub fn set_lab_lens(&mut self, lens: LabLens) {
        self.lab.lens = lens;
        self.scene.set_lens_forced(lens);
    }

    pub fn set_lab_level(&mut self, level: Option<bind::Level>) {
        self.lab.level = level;
    }

    pub fn set_runtime(&mut self, runtime: Arc<RuntimeBindings>) {
        self.runtime_version += 1;
        self.scene.set_runtime(&runtime);
        self.runtime = runtime;
    }

    pub fn set_scene_bindings(&mut self, text: &str) -> Result<()> {
        self.scene.set_bindings(text).map(|_| ())
    }

    pub fn lab(&self) -> LabOverrides {
        self.lab
    }

    pub fn director_view(&self) -> Option<DirectorView> {
        self.scene.director_view()
    }

    pub fn looks_view(&self) -> Option<LooksView> {
        self.scene.looks_view()
    }

    pub fn effects(&self) -> &Effects {
        self.scene.effects()
    }

    pub fn lens_view(&self) -> LensView {
        self.scene.lens_view()
    }

    pub fn overlay_running(&self) -> Option<Overlay> {
        self.transitions.overlay.map(|run| run.kind)
    }

    pub fn bindings(&self) -> Vec<bind::Report> {
        self.scene.bindings()
    }

    pub fn inputs(&self) -> Vec<InspectInput> {
        self.scene.inputs()
    }

    pub fn runtime(&self) -> &RuntimeBindings {
        &self.runtime
    }

    pub fn transition_progress(&self, time: f64) -> Option<(Transition, f32)> {
        let running = self.transitions.running.as_ref()?;
        let start = running.start?;
        let seconds = (time - start).max(0.0);
        let Durations { out, into } = running.durations;
        let whole =
            if running.kind.goes_out_and_in() || matches!(running.kind, Transition::CutIn(_)) {
                out + into
            } else {
                into
            };
        let progress = (seconds / whole.max(f64::EPSILON)).clamp(0.0, 1.0) as f32;
        Some((running.kind, progress))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    fn push_tone(engine: &mut Engine, sample_rate: u32, start_sample: &mut u64, seconds: f64) {
        let frames = (seconds * f64::from(sample_rate)) as usize;
        let mut pcm = Vec::with_capacity(frames * 2);
        for _ in 0..frames {
            let t = *start_sample as f32 / sample_rate as f32;
            let s = 0.6 * (t * 110.0 * TAU).sin() + 0.3 * (t * 440.0 * TAU).sin();
            pcm.push(s);
            pcm.push(s);
            *start_sample += 1;
        }
        engine.push_pcm(&pcm, 2);
    }

    fn warm_up(engine: &mut Engine, sample_rate: u32, start_sample: &mut u64, time: &mut f64) {
        for _ in 0..200 {
            push_tone(engine, sample_rate, start_sample, 0.05);
            engine.set_song(*time, true);
            let _ = engine.step(*time).unwrap();
            *time += 0.05;
        }
    }

    const DISSOLVE: Durations = Durations {
        out: 0.0,
        into: 1.2,
    };

    /// A13: while a switch is under way the scene's cuts and overlays start no dressed cut, punch
    /// or overlay; a new switch starts with `Plan::Capture` even right after another one, and
    /// clears what the one before left.
    #[test]
    fn a_switch_holds_back_dressing_and_always_starts_with_a_capture() {
        let sr = 48_000;
        let mut engine = Engine::new(sr).unwrap();
        let mut sample = 0u64;
        let mut time = 0.0;
        warm_up(&mut engine, sr, &mut sample, &mut time);
        let build =
            |engine: &Engine, name: &str| engine.scene_build_builtin(name).unwrap().run().unwrap();

        // A dressed cut, a punch and an overlay under way are cleared by the next switch.
        engine.transitions.dressed = Some(crate::transition::Dressed {
            kind: Transition::Fade,
            durations: DISSOLVE,
            start: time,
        });
        engine.transitions.punch = Some(Punch {
            start: time,
            fill: 1,
        });
        engine.start_overlay(Overlay::Glitch);
        let next = build(&engine, "Torii Sea");
        engine
            .switch_to(next, Transition::Dissolve, DISSOLVE)
            .unwrap();
        assert!(engine.transitions.dressed.is_none());
        assert!(engine.transitions.punch.is_none());
        assert!(engine.transitions.overlay.is_none());

        // The dissolve captures, then runs; cuts and overlays asked for during it start nothing.
        let mut captured = false;
        for _ in 0..20 {
            time += 1.0 / 60.0;
            push_tone(&mut engine, sr, &mut sample, 1.0 / 60.0);
            engine.set_song(time, true);
            engine.cut_now();
            engine.start_overlay(Overlay::Mosaic);
            engine.cut_dressed(Transition::Fade);
            let _ = engine.step(time).unwrap();
            assert!(engine.switching(), "the dissolve is still under way");
            assert!(engine.transitions.dressed.is_none(), "dressed");
            assert!(engine.transitions.punch.is_none(), "punch");
            assert!(engine.transitions.overlay.is_none(), "overlay");
            captured |= engine.transitions.captured();
        }
        assert!(captured, "the dissolve captured the picture");

        // A second switch while the first holds a captured picture: it captures again.
        let second = build(&engine, "Growth");
        engine
            .switch_to(second, Transition::Dissolve, DISSOLVE)
            .unwrap();
        assert!(!engine.transitions.captured());
        time += 1.0 / 60.0;
        assert_eq!(engine.advance_transition(time), Plan::Capture);
    }

    #[test]
    fn non_instant_switch_keeps_outgoing_analyzer_during_fade_out_and_transfers_on_install() {
        let sr = 48_000;
        let mut engine = Engine::new(sr).unwrap();
        let mut sample = 0u64;
        let mut time = 0.0;
        warm_up(&mut engine, sr, &mut sample, &mut time);

        let before = engine.step(time).unwrap();
        assert_eq!(before.scene_name, "Armillary");
        assert!(before.music.bass > 0.5 && before.music.bass < 1.5);
        assert!(before.music.mids > 0.5 && before.music.mids < 1.5);

        let next = engine
            .scene_build_builtin("Torii Sea")
            .unwrap()
            .run()
            .unwrap();
        engine
            .switch_to(
                next,
                Transition::Fade,
                Durations {
                    out: 0.4,
                    into: 0.4,
                },
            )
            .unwrap();

        // Fade-out frames: outgoing scene keeps its live analyzer and does not clamp to 4.0.
        for _ in 0..18 {
            time += 1.0 / 60.0;
            push_tone(&mut engine, sr, &mut sample, 1.0 / 60.0);
            engine.set_song(time, true);
            let snap = engine.step(time).unwrap();
            assert_eq!(snap.scene_name, "Armillary");
            assert!(
                snap.music.bass > 0.5 && snap.music.bass < 2.0,
                "outgoing scene analyzer reset during fade-out (bass={})",
                snap.music.bass
            );
            assert!(
                snap.music.mids > 0.5 && snap.music.mids < 2.0,
                "outgoing scene analyzer reset during fade-out (mids={})",
                snap.music.mids
            );
            assert!(snap.spectrum.iter().any(|&v| v > 0.0));
        }

        // Advance past fade-out (0.4 s) into fade-in so install_pending installs Torii Sea.
        for _ in 0..10 {
            time += 1.0 / 60.0;
            push_tone(&mut engine, sr, &mut sample, 1.0 / 60.0);
            engine.set_song(time, true);
            let _ = engine.step(time).unwrap();
        }
        let installed = engine.step(time).unwrap();
        assert_eq!(installed.scene_name, "Torii Sea");
        assert!(
            installed.music.bass > 0.5 && installed.music.bass < 2.0,
            "incoming scene did not inherit warmed analyzer (bass={})",
            installed.music.bass
        );
        assert!(installed.music.mids > 0.5 && installed.music.mids < 2.0);
        assert!(installed.spectrum.iter().any(|&v| v > 0.0));
    }

    #[test]
    fn pending_scene_receives_analyzer_after_sample_rate_change_during_transition() {
        let mut engine = Engine::new(48_000).unwrap();
        let mut sample = 0u64;
        let mut time = 0.0;
        warm_up(&mut engine, 48_000, &mut sample, &mut time);

        // Built at 48 kHz before the sample rate changes mid-transition.
        let next = engine
            .scene_build_builtin("Torii Sea")
            .unwrap()
            .run()
            .unwrap();
        engine
            .switch_to(
                next,
                Transition::Fade,
                Durations {
                    out: 0.4,
                    into: 0.4,
                },
            )
            .unwrap();

        // Start fade-out at 48 kHz, then switch engine sample rate to 44.1 kHz while pending waits.
        time += 1.0 / 60.0;
        push_tone(&mut engine, 48_000, &mut sample, 1.0 / 60.0);
        engine.set_song(time, true);
        let first_out = engine.step(time).unwrap();
        assert_eq!(first_out.scene_name, "Armillary");

        engine.set_sample_rate(44_100);
        // Pump 44.1 kHz PCM through the remaining fade-out so outgoing scene is warm at 44.1 kHz.
        for _ in 0..20 {
            time += 1.0 / 60.0;
            push_tone(&mut engine, 44_100, &mut sample, 1.0 / 60.0);
            engine.set_song(time, true);
            let snap = engine.step(time).unwrap();
            assert_eq!(snap.scene_name, "Armillary");
        }

        // Cross into fade-in without pushing extra PCM on this exact frame so spectrum and levels
        // must come from the transferred analyzer rather than fresh samples.
        time += 0.2;
        engine.set_song(time, true);
        let installed = engine.step(time).unwrap();
        assert_eq!(installed.scene_name, "Torii Sea");
        assert!(
            installed.spectrum.iter().any(|&v| v > 0.0),
            "incoming scene did not inherit analyzer after sample-rate change"
        );
        assert!(
            installed.music.bass > 0.5 && installed.music.bass < 2.0,
            "incoming scene bass after sample-rate change was {}",
            installed.music.bass
        );
        assert!(installed.music.mids > 0.5 && installed.music.mids < 2.0);
    }

    #[test]
    fn replacing_pending_scene_mid_transition_preserves_live_analyzer() {
        let sr = 48_000;
        let mut engine = Engine::new(sr).unwrap();
        let mut sample = 0u64;
        let mut time = 0.0;
        warm_up(&mut engine, sr, &mut sample, &mut time);

        let first_pending = engine
            .scene_build_builtin("Torii Sea")
            .unwrap()
            .run()
            .unwrap();
        engine
            .switch_to(
                first_pending,
                Transition::Fade,
                Durations {
                    out: 0.4,
                    into: 0.4,
                },
            )
            .unwrap();

        // Step part-way through fade-out.
        for _ in 0..10 {
            time += 1.0 / 60.0;
            push_tone(&mut engine, sr, &mut sample, 1.0 / 60.0);
            engine.set_song(time, true);
            let snap = engine.step(time).unwrap();
            assert_eq!(snap.scene_name, "Armillary");
            assert!(snap.music.bass > 0.5 && snap.music.bass < 2.0);
        }

        // Replace pending scene before fade-out completes.
        let second_pending = engine.scene_build_builtin("Growth").unwrap().run().unwrap();
        engine
            .switch_to(
                second_pending,
                Transition::Fade,
                Durations {
                    out: 0.4,
                    into: 0.4,
                },
            )
            .unwrap();

        // Remaining fade-out stays on Armillary with the intact analyzer.
        for _ in 0..15 {
            time += 1.0 / 60.0;
            push_tone(&mut engine, sr, &mut sample, 1.0 / 60.0);
            engine.set_song(time, true);
            let snap = engine.step(time).unwrap();
            assert_eq!(snap.scene_name, "Armillary");
            assert!(snap.music.bass > 0.5 && snap.music.bass < 2.0);
            assert!(snap.music.mids > 0.5 && snap.music.mids < 2.0);
        }

        // Cross into fade-in: Growth should be installed with the live analyzer.
        time += 0.25;
        push_tone(&mut engine, sr, &mut sample, 1.0 / 60.0);
        engine.set_song(time, true);
        let installed = engine.step(time).unwrap();
        assert_eq!(installed.scene_name, "Growth");
        assert!(installed.music.bass > 0.5 && installed.music.bass < 2.0);
        assert!(installed.music.mids > 0.5 && installed.music.mids < 2.0);
        assert!(installed.spectrum.iter().any(|&v| v > 0.0));
    }
}
