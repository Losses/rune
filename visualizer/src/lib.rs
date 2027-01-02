//! A pure-CPU scene visualizer engine that turns PCM audio, beat tracking, and charts into
//! [`FrameSnapshot`] frames and [`CoverPayload`] updates for Flutter's `FragmentProgram` shader
//! graph renderer.

mod assets;
pub mod bind;
mod builtin;
pub mod character;
mod chart;
mod course;
mod engine;
mod inspect;
mod lab;
pub mod lyrics;
mod moments;
mod plan;
mod presets;
#[cfg(test)]
mod probe;
mod rhythm;
mod scene;

/// What the signal tests (`tests/clock_and_level.rs`, `tests/flash_limit.rs`) drive: the signals
/// of a frame. Not part of the API.
#[doc(hidden)]
pub mod frame_probe {
    pub use crate::chart::{Playback, SongClock};
    pub use crate::rhythm::Rhythm;
    pub use crate::scene::inputs::MusicValues;
    pub use crate::scene::signals::{FLASH_COUNT, FLASH_WINDOW, MAX_WALL_DT, SignalInput, Signals};
}
mod switching;
#[cfg(test)]
mod test_songs;
mod transition;

use std::collections::VecDeque;
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Error, Result, bail};
use fsio::FsIo;
use log::{debug, error, info, warn};
use rtrb::Consumer;

pub use assets::builtin_texture;
pub use bind::{Level, RuntimeBindings, Used};
pub use character::{
    CharacterError, CharacterRuntime, CharacterState, Event, Frame, Outcome, Request, RequestId,
    RequestKind, RequestType,
};

/// The runtime's decisions as the visualizer is built with them (`runtime.toml`), the text a lab
/// edits and sends with [`LabCommand::RuntimeBindings`].
pub const RUNTIME_TOML: &str = bind::RUNTIME_TOML;
pub use builtin::{Credit, credits as builtin_credits};
pub use chart::{
    Chart, ChartEvent, ChartEventKind, ChartItem, ChartSource, ChartState, KickRollFact,
    MeterLabel, SectionFacts, SongProfile, TempoState, Whole, WholeAudio,
};
use chart::{ChartFollower, Playback};
pub use chart_analyzer::MediaSource;
pub use chart_analyzer::SemanticPrior;
use engine::SceneBuild;
pub use engine::{DEFAULT_PRESET_NAME, Engine, FrameSnapshot, Transport, probe_gpu};
pub use inspect::{
    Inspect, InspectBinding, InspectDirector, InspectEffects, InspectInput, InspectLens,
    InspectLooks, InspectMusic, InspectSection, InspectShot, InspectSignal, InspectSwitching,
    InspectTransition, LabCommand, LabEvent, LabEventKind, LabLens, LabOverrides, LabPace,
    LabTransition,
};
pub use lab::RATE as LAB_RATE;
pub use lab::{ColumnGroup, ColumnKind, ColumnPlan, LabColumn, LabColumns, LabSample, PlanSeries};
pub use moments::{Chances, EffectLevel, Strength};
pub use plan::{PlanCut, PlanLook, PlanMoment, PlanSection, SongPlan, plan_builtin};
pub use presets::{Location, PresetInfo, PresetLoadError, VisualizerInputs};
use presets::{Preset, PresetList};
pub use rhythm::{BeatTracker, Rhythm};
pub use scene::SceneInputs;
pub use scene::builtin_states::meadow;
pub use scene::{CUE_GAP, DYNAMICS_UNKNOWN, DeviceTier, LRA_HALF, MusicValues, ShotSize, Tier};
pub use scene::{LiveFrame, LiveReplay};
pub use transition::{CutInStyle, TransitionUniforms};
use transition::{Durations, Transition};

pub const DEFAULT_FPS: u32 = 60;
/// Maximum number of random album covers requested alongside the playing cover.
pub const RANDOM_COVERS: usize = 63;

/// What a lab shows of a semantic prior's `acoustic_solo`: its value, its confidence, and whether
/// the analysis reads it (the analyzer's own check of range and confidence). None when the prior
/// has no such field.
pub fn prior_acoustic_solo(prior: &SemanticPrior) -> Option<(f32, f32, bool)> {
    let given = prior.acoustic_solo?;
    let used = prior
        .sanitize(&chart_analyzer::Params::default())
        .acoustic_solo
        .is_some();
    Some((given.value as f32, given.confidence as f32, used))
}

/// Analyse a track once and encode the chart for a renderer feed.
pub fn analyze_chart_file(fsio: &FsIo, path: &Path) -> anyhow::Result<Vec<u8>> {
    analyze_chart_file_with_prior(fsio, path, None)
}

/// [`analyze_chart_file`] with a semantic prior (see [`chart_analyzer::SemanticPrior`]); `None`
/// is the signal alone.
pub fn analyze_chart_file_with_prior(
    fsio: &FsIo,
    path: &Path,
    prior: Option<&SemanticPrior>,
) -> anyhow::Result<Vec<u8>> {
    let cancelled = AtomicBool::new(false);
    Chart::from_bundle(&chart_analyzer::analyze_file_bundle_with_prior(
        fsio,
        path,
        &cancelled,
        prior,
        &chart_analyzer::Params::default(),
    )?)
    .encode()
}

/// [`analyze_chart_file`] of audio that is no file here, such as the whole of a streamed track
/// (see [`chart_analyzer::analyze_source_bundle`]); `name` names it. It stops, with an error, once
/// `cancel` is set.
pub fn analyze_chart_source(
    reader: Box<dyn MediaSource>,
    extension: Option<&str>,
    name: &str,
    cancel: &AtomicBool,
) -> anyhow::Result<Vec<u8>> {
    Chart::from_bundle(&chart_analyzer::analyze_source_bundle(
        reader, extension, name, cancel,
    )?)
    .encode()
}

/// Raw encoded cover bytes pushed to Flutter for cut-in bands and `CRT Wall`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CoverPayload {
    pub playing_cover: Option<Vec<u8>>,
    pub covers: Vec<Vec<u8>>,
}

/// Receives each evaluated [`FrameSnapshot`] at the visualizer cadence.
pub type FrameListener = Arc<dyn Fn(FrameSnapshot) + Send + Sync>;

/// Receives the music of each frame, in the order of [`FrameSnapshot::music_floats`].
pub type MusicListener = Arc<dyn Fn(Vec<f32>) + Send + Sync>;

/// Receives updated [`CoverPayload`] images when covers change.
pub type CoversListener = Arc<dyn Fn(CoverPayload) + Send + Sync>;

/// Told how frames leave the engine (see [`Visualizer::set_transport_listener`]).
pub type TransportListener = Arc<dyn Fn(Transport) + Send + Sync>;

/// Told every error (see [`Visualizer::set_error_listener`]): what was being done and the error.
pub type ErrorListener = Arc<dyn Fn(&'static str, &str) + Send + Sync>;

/// Reads the hours since local midnight on the device's clock (0 to 24). It gives `None` when it
/// cannot read them.
pub type LocalTimeReader = Arc<dyn Fn() -> Option<f32> + Send + Sync>;

/// How long the render thread keeps a time of day it read before it reads it again: the sky of a
/// scene that follows the clock moves in minutes, and reading the zone's offset costs a system
/// call.
const LOCAL_TIME_EVERY: Duration = Duration::from_secs(1);

/// Sample rate assumed until the first track tells the real one.
const FALLBACK_SAMPLE_RATE: u32 = 44_100;

/// How often the measured fps in [`Status`] is refreshed.
const FPS_WINDOW: Duration = Duration::from_millis(500);
/// How far the paused song's place must move to count as sought.
const SOUGHT: Duration = Duration::from_millis(10);

/// See [`PcmInput::track_starts`].
pub type TrackStarts = Box<dyn Fn(usize, &mut Vec<(usize, u64)>) + Send + Sync>;

/// The audio the visualizer listens to.
pub struct PcmInput {
    /// Interleaved samples, `-1..1`.
    pub consumer: Consumer<f32>,
    /// Channel count of the interleaved samples (0 while unknown).
    pub channels: Arc<AtomicU32>,
    /// Sample rate of the samples (0 while unknown).
    pub sample_rate: Arc<AtomicU32>,
    /// Where each track starts in the ring, which only the producer knows: called with the number
    /// of samples the consumer has just taken, it fills the list with `(index of the first
    /// sample, track)` for each track that starts among them. So the tail of one track is never
    /// taken for the head of the next. `Box::new(|_, starts| starts.clear())` for a ring with no
    /// tracks in it.
    pub track_starts: TrackStarts,
    /// Callback to get a new consumer when the old one is abandoned.
    /// The new consumer comes with the track starts of its own ring.
    pub on_consumer_abandoned: Box<dyn Fn() -> Option<(Consumer<f32>, TrackStarts)> + Send + Sync>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    pub running: bool,
    pub target_fps: u32,
    pub measured_fps: f32,
    pub preset_name: String,
    /// Where the scene on screen is, as [`Location`]'s text (`builtin:<name>` or `app:cover-wall`).
    pub preset_path: String,
    /// Built-in scenes (and cover wall if offered).
    pub preset_count: usize,
    /// Inputs available to installed scenes.
    pub inputs: VisualizerInputs,
    pub adapter: String,
    pub transport: Option<Transport>,
    pub last_error: Option<String>,
}

enum Command {
    LoadScene(Location),
    Lab(LabCommand),
    /// Wake a paused worker so it redraws its still frame at a new viewport.
    Wake,
    Stop,
}

/// The built-in scenes and those of the folders the user chose, if any.
struct Library {
    folder: PresetList,
}

impl Default for Library {
    fn default() -> Self {
        let names = builtin::scenes()
            .into_iter()
            .map(|scene| {
                let inputs = scene.source.required_inputs().unwrap_or_default();
                (scene.name, inputs)
            })
            .collect();
        Self {
            folder: PresetList::with_builtins(names),
        }
    }
}

impl Library {
    /// The scene after `current` in the order, for a scene lab's switch, if there are scenes to
    /// choose from.
    fn next_after(&mut self, current: &Location) -> Option<Result<Preset>> {
        (self.folder.len() > 0).then(|| self.folder.next_other(current))
    }
}

struct Shared {
    status: Mutex<Status>,
    /// Whether the music plays. While it does not, the picture and its clock stand still.
    playing: AtomicBool,
    /// Whether the picture can be seen. While it cannot, nothing is drawn and the clock stands
    /// still, as while the music is paused.
    visible: AtomicBool,
    /// Whether somebody follows the music without a picture (see [`Visualizer::set_followed`]).
    followed: AtomicBool,
    /// Who is told the music of every frame while it is followed.
    music_listener: Mutex<Option<MusicListener>>,
    /// The app's accent colour (0xAARRGGBB) for scenes, or 0 before the app tells it.
    accent: AtomicU32,
    /// The lyrics of the song that plays, while a scene is to draw them.
    lyrics: Mutex<Option<Arc<lyrics::SongLyrics>>>,
    /// Render viewport width in physical pixels (default 1280).
    viewport_width: AtomicU32,
    /// Render viewport height in physical pixels (default 720).
    viewport_height: AtomicU32,
    /// Packed `f32` quality (`0.0..=1.0`, default `1.0`) for `frame.quality`.
    quality_bits: AtomicU32,
    /// The device tier the app runs in (`DeviceTier::index`, default `T3`), which caps the
    /// render rate at its `target_fps`.
    device_tier: AtomicU8,
    /// How often effects play: the user's setting (0 default, 1 more).
    effect_level: AtomicU8,
    /// A scene lab's chance for every moment, in percent, or [`NO_LAB_CHANCE`] for the setting's.
    lab_chance: AtomicU8,
    /// Whether the worker fills [`Shared::inspect`] (see [`Visualizer::set_inspecting`]).
    inspecting: AtomicBool,
    /// What the worker saw in its last frame, while inspecting.
    inspect: Mutex<Option<Inspect>>,
    /// The song on screen played through ahead of time, while inspecting and it has a chart.
    plan: Mutex<PlanSlot>,
    /// The number of the latest plan job; an older job drops its result.
    plan_job: AtomicU64,
    /// What the visualizer decided and was told in the last moments, while inspecting, oldest
    /// first (see [`Visualizer::drain_lab_events`]).
    lab_events: Mutex<VecDeque<LabEvent>>,
    /// The lab's catalogue of columns and the frames folded into buckets, while inspecting (see
    /// [`Visualizer::lab_columns`]).
    lab: Mutex<lab::LabState>,
    /// The file that plays and where, for analysing it into a chart and the time in it.
    playback: Mutex<Playback>,
    /// The chart of the song while the visualizer is stopped, for when it starts again.
    kept_chart: chart::KeptChart,
    /// Whether the scene on screen reads the atlas of album covers.
    wants_covers: AtomicBool,
    /// Latest compressed cover image bytes for the atlas and playing cover.
    covers: Mutex<CoverAtlas>,
    /// The number of the latest `set_covers` job; an older job drops its result.
    covers_job: AtomicU64,
    /// Latest compressed cover bytes for the track playing.
    playing_cover: Mutex<PlayingCover>,
    /// The bounded encoded covers from the current renderer feed.
    feed_covers: Mutex<Option<FeedCovers>>,
    /// The number of the latest `set_playing_cover` job; an older job drops its result.
    playing_cover_job: AtomicU64,
    /// Asked to provide covers (by calling [`Visualizer::set_covers`]) when a scene that reads
    /// them is loaded.
    covers_requester: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    /// How to read the time of day on the device's clock (see [`Visualizer::set_local_time`]).
    local_time: Mutex<Option<LocalTimeReader>>,
    /// Receives each evaluated frame snapshot.
    frame_listener: Mutex<Option<FrameListener>>,
    /// Receives updated cover byte payloads.
    covers_listener: Mutex<Option<CoversListener>>,
    /// Told how frames leave the engine.
    transport_listener: Mutex<Option<TransportListener>>,
    /// Told every error.
    error_listener: Mutex<Option<ErrorListener>>,
    /// Latest realtime spectrum from the renderer feed, retained between display frames.
    feed_spectrum: Mutex<FeedSpectrum>,
}

/// Latest realtime spectrum payload and its monotonic change counter.
#[derive(Default)]
struct FeedSpectrum {
    values: Option<Vec<f32>>,
    version: u64,
}

/// The most events the lab's log keeps: when it is not read, the oldest go.
const LAB_EVENTS: usize = 512;
/// Maximum covers in the 8x8 atlas: 1 playing cover (cell 0) + 63 random covers.
const MAX_ATLAS_COVERS: usize = 64;
/// Upper bound per random cover file read for the CRT Wall atlas, keeping FFI
/// payloads bounded even when a library contains multi-megabyte covers.
const MAX_ATLAS_COVER_BYTES: usize = 512 * 1024;
/// Upper bound for the single playing cover read from disk.
const MAX_PLAYING_COVER_BYTES: usize = 2 * 1024 * 1024;
/// Total encoded byte budget across all random covers in one atlas payload.
const MAX_ATLAS_TOTAL_BYTES: usize = 8 * 1024 * 1024;

/// Reads a cover image file only when its size is within `max_bytes`, checking
/// metadata first so oversized files are never loaded into memory.
fn read_bounded_cover(path: &Path, max_bytes: usize) -> Option<Vec<u8>> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > max_bytes as u64 {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    if bytes.is_empty() || bytes.len() > max_bytes {
        return None;
    }
    Some(bytes)
}

/// The plan of the song made last (none: there is no chart) and how often it was replaced.
#[derive(Default)]
struct PlanSlot {
    plan: Option<Arc<SongPlan>>,
    version: u64,
}

/// Raw encoded cover images stored for `CRT Wall` and cut-in transitions.
#[derive(Default)]
struct CoverAtlas {
    current: Option<Vec<u8>>,
    random: Vec<Vec<u8>>,
    version: u64,
}

/// Raw encoded image bytes for the currently playing track.
#[derive(Default)]
struct PlayingCover {
    bytes: Option<Vec<u8>>,
    version: u64,
}

/// The feed item whose covers the atlas holds.
#[derive(Clone)]
struct FeedCovers {
    item: ChartItem,
}

impl Shared {
    /// The chances the moments get an effect with: a scene lab's, else the user's setting.
    fn effect_chances(&self) -> Chances {
        match self.lab_chance.load(Ordering::Relaxed) {
            NO_LAB_CHANCE => match self.effect_level.load(Ordering::Relaxed) {
                1 => EffectLevel::More,
                _ => EffectLevel::Default,
            }
            .chances(),
            percent => Chances::every(f32::from(percent) / 100.0),
        }
    }

    /// Put `events` in the lab's log, if a lab is inspecting; the log keeps the newest
    /// [`LAB_EVENTS`].
    fn log_events(&self, events: impl IntoIterator<Item = LabEvent>) {
        if !self.inspecting.load(Ordering::Relaxed) {
            return;
        }
        let mut log = lock(&self.lab_events);
        for event in events {
            if log.len() == LAB_EVENTS {
                log.pop_front();
            }
            log.push_back(event);
        }
    }

    /// Keep `plan`, made by job `job`, unless a later job was started since.
    fn store_plan(&self, job: u64, plan: SongPlan) {
        let mut slot = lock(&self.plan);
        if self.plan_job.load(Ordering::Relaxed) != job {
            return;
        }
        slot.version += 1;
        slot.plan = Some(Arc::new(plan));
    }

    /// Drop the plan, and the result of a job still running.
    fn clear_plan(&self) {
        let mut slot = lock(&self.plan);
        self.plan_job.fetch_add(1, Ordering::Relaxed);
        if slot.plan.take().is_some() {
            slot.version += 1;
        }
    }

    fn current_cover_payload(&self) -> CoverPayload {
        let atlas = lock(&self.covers);
        let playing = lock(&self.playing_cover);
        let playing_cover = playing.bytes.clone().or_else(|| atlas.current.clone());
        let max_random = MAX_ATLAS_COVERS.saturating_sub(1);
        let covers: Vec<Vec<u8>> = atlas.random.iter().take(max_random).cloned().collect();
        CoverPayload {
            playing_cover,
            covers,
        }
    }

    fn notify_covers(&self) {
        let listener = lock(&self.covers_listener).clone();
        if let Some(listener) = listener {
            listener(self.current_cover_payload());
        }
    }

    /// Keep covers read by job `job`, unless a later job was started or covers were dropped since.
    fn store_covers(&self, job: u64, current: Option<Vec<u8>>, random: Vec<Vec<u8>>) {
        {
            let mut state = lock(&self.covers);
            if self.covers_job.load(Ordering::Relaxed) != job {
                return;
            }
            state.current = current;
            state.random = random;
            state.version += 1;
        }
        self.notify_covers();
    }

    /// Keep playing cover bytes read by job `job`, unless a later job was started or covers were
    /// dropped since.
    fn store_playing_cover(&self, job: u64, bytes: Option<Vec<u8>>) {
        {
            let mut state = lock(&self.playing_cover);
            if self.playing_cover_job.load(Ordering::Relaxed) != job {
                return;
            }
            state.bytes = bytes;
            state.version += 1;
        }
        self.notify_covers();
    }

    /// Drop the atlas and the playing cover, and the results of jobs still running.
    fn clear_covers(&self) {
        {
            let mut covers = lock(&self.covers);
            self.covers_job.fetch_add(1, Ordering::Relaxed);
            covers.current = None;
            covers.random.clear();
            covers.version += 1;
        }
        {
            let mut playing_cover = lock(&self.playing_cover);
            self.playing_cover_job.fetch_add(1, Ordering::Relaxed);
            playing_cover.bytes = None;
            playing_cover.version += 1;
        }
        self.notify_covers();
    }

    fn status(&self) -> MutexGuard<'_, Status> {
        self.status.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Record an error of `operation` (see [`ErrorListener`]) for [`Status::last_error`] and the
    /// error listener.
    fn set_error(&self, operation: &'static str, message: String) {
        error!("Visualizer ({operation}): {message}");
        let listener = lock(&self.error_listener).clone();
        if let Some(listener) = listener {
            listener(operation, &message);
        }
        self.status().last_error = Some(message);
    }
}

struct Worker {
    commands: Sender<Command>,
    handle: JoinHandle<PcmInput>,
}

pub struct Visualizer {
    shared: Arc<Shared>,
    worker: Mutex<Option<Worker>>,
    /// Shared with the worker thread, which picks the scene to begin with and a lab's next one.
    library: Arc<Mutex<Library>>,
}

impl Default for Visualizer {
    fn default() -> Self {
        Self::new()
    }
}

impl Visualizer {
    pub fn new() -> Self {
        let library = Library::default();
        let status = Status {
            preset_count: library.folder.len(),
            ..Status::default()
        };
        Self {
            shared: Arc::new(Shared {
                status: Mutex::new(status),
                // Until the player says otherwise, draw.
                playing: AtomicBool::new(true),
                inspecting: AtomicBool::new(false),
                inspect: Mutex::new(None),
                plan: Mutex::default(),
                plan_job: AtomicU64::new(0),
                lab_events: Mutex::default(),
                lab: Mutex::default(),
                visible: AtomicBool::new(true),
                followed: AtomicBool::new(false),
                music_listener: Mutex::new(None),
                accent: AtomicU32::new(0),
                lyrics: Mutex::new(None),
                viewport_width: AtomicU32::new(1280),
                viewport_height: AtomicU32::new(720),
                quality_bits: AtomicU32::new(1.0_f32.to_bits()),
                device_tier: AtomicU8::new(DeviceTier::default().index() as u8),
                effect_level: AtomicU8::new(0),
                lab_chance: AtomicU8::new(NO_LAB_CHANCE),
                playback: Mutex::new(Playback::default()),
                kept_chart: chart::KeptChart::default(),
                wants_covers: AtomicBool::new(false),
                covers: Mutex::new(CoverAtlas::default()),
                covers_job: AtomicU64::new(0),
                playing_cover: Mutex::new(PlayingCover::default()),
                feed_covers: Mutex::new(None),
                playing_cover_job: AtomicU64::new(0),
                covers_requester: Mutex::new(None),
                local_time: Mutex::new(None),
                frame_listener: Mutex::new(None),
                covers_listener: Mutex::new(None),
                transport_listener: Mutex::new(None),
                error_listener: Mutex::new(None),
                feed_spectrum: Mutex::default(),
            }),
            worker: Mutex::new(None),
            library: Arc::new(Mutex::new(library)),
        }
    }

    /// Whether the render thread copies what it saw in each frame for [`Self::inspect`]. Off by
    /// default: the app pays nothing for it.
    pub fn set_inspecting(&self, inspecting: bool) {
        self.shared.inspecting.store(inspecting, Ordering::Relaxed);
        if !inspecting {
            *lock(&self.shared.inspect) = None;
            lock(&self.shared.lab_events).clear();
            lock(&self.shared.lab).reset();
            self.shared.clear_plan();
        }
    }

    /// A copy of what the render thread saw in its last frame, while inspecting (see
    /// [`Self::set_inspecting`]) and once a frame was drawn; else none.
    pub fn inspect(&self) -> Option<Inspect> {
        lock(&self.shared.inspect).clone()
    }

    /// Whether a lab inspects the render thread (see [`Self::set_inspecting`]).
    pub fn is_inspecting(&self) -> bool {
        self.shared.inspecting.load(Ordering::Relaxed)
    }

    /// The song on screen played through ahead of time with the scene's decisions, while
    /// inspecting (see [`Self::set_inspecting`]) and the song has a chart; else none. Made in the
    /// background after the song, the scene or what a lab set changes.
    pub fn plan(&self) -> Option<Arc<SongPlan>> {
        let plan = lock(&self.shared.plan).plan.clone()?;
        // The plan of a song that no longer plays (it changed while the visualizer was stopped or
        // showed the cover wall, and planned nothing) is not this song's.
        let playing = lock(&self.shared.playback).source.song_name();
        (playing.as_deref() == Some(plan.path.as_str())).then_some(plan)
    }

    /// How often the plan was replaced or dropped: a reader that has seen a version needs to
    /// fetch the plan again only when this changes.
    pub fn plan_version(&self) -> u64 {
        lock(&self.shared.plan).version
    }

    /// The name of the song the player plays (its file's path, or a streamed track's id), for a
    /// reader that keys what it keeps of the song by it; none for a song that is neither.
    pub fn playing_song_name(&self) -> Option<String> {
        lock(&self.shared.playback).source.song_name()
    }

    /// The columns of the scene on screen that a lab draws as series (see [`crate::lab`]), while
    /// inspecting and once a frame was drawn; else none. Its version changes with the scene, the
    /// runtime's bindings, the scene's bindings and its parameters, and with each new song.
    pub fn lab_columns(&self) -> Option<Arc<LabColumns>> {
        lock(&self.shared.lab).columns()
    }

    /// The buckets of song time (a twentieth of a second) finished since the last call, oldest
    /// first, with the catalogue each follows; at most the last two minutes. Empty while not
    /// inspecting.
    pub fn drain_lab_samples(&self) -> Vec<LabSample> {
        lock(&self.shared.lab).drain()
    }

    /// What the visualizer decided (a cut, a look, a moment's effect) and what a lab told it
    /// since the last call, oldest first; at most the last 512. Empty while not inspecting.
    pub fn drain_lab_events(&self) -> Vec<LabEvent> {
        lock(&self.shared.lab_events).drain(..).collect()
    }

    /// Tell the render thread to do something now (see [`LabCommand`]), for a scene lab.
    pub fn lab(&self, command: LabCommand) -> Result<()> {
        self.send(Command::Lab(command))
    }

    /// Follow the user's setting of how often effects play at the music's moments.
    pub fn set_effect_level(&self, level: EffectLevel) {
        let level = match level {
            EffectLevel::Default => 0,
            EffectLevel::More => 1,
        };
        self.shared.effect_level.store(level, Ordering::Relaxed);
    }

    /// Follow the app's accent colour (0xAARRGGBB), which scenes may draw in.
    pub fn set_accent(&self, argb: u32) {
        self.shared.accent.store(argb, Ordering::Relaxed);
    }

    /// Let scenes that can draw the lyrics of the song that plays draw these; `None` for none.
    pub fn set_lyrics(&self, lyrics: Option<lyrics::SongLyrics>) {
        *lock(&self.shared.lyrics) = lyrics.map(Arc::new);
        self.redraw_still();
    }

    /// Update the viewport pixel dimensions, tier quality (`0.0..=1.0`) and device tier for
    /// `frame`. The worker draws at the tier's `target_fps`, capped by the start fps, and picks
    /// up a new tier without restarting. A changed viewport redraws a paused worker's still
    /// frame at once.
    pub fn set_viewport(&self, width: u32, height: u32, quality: f32, tier: DeviceTier) {
        let width = width.max(1);
        let height = height.max(1);
        let quality_bits = quality.clamp(0.0, 1.0).to_bits();
        let tier_index = tier.index() as u8;
        let old_width = self.shared.viewport_width.swap(width, Ordering::Relaxed);
        let old_height = self.shared.viewport_height.swap(height, Ordering::Relaxed);
        let old_quality = self
            .shared
            .quality_bits
            .swap(quality_bits, Ordering::Relaxed);
        let old_tier = self.shared.device_tier.swap(tier_index, Ordering::Relaxed);
        let changed = old_width != width
            || old_height != height
            || old_quality != quality_bits
            || old_tier != tier_index;
        if changed {
            self.redraw_still();
        }
    }

    /// Draw the still frame of a paused worker anew. The worker blocks in `recv` and would not
    /// see the change until woken. While playing, the loop reads everything on its own next frame,
    /// and a command would cut its deadline wait short.
    fn redraw_still(&self) {
        if !self.shared.playing.load(Ordering::Relaxed)
            && self.shared.visible.load(Ordering::Relaxed)
        {
            let _ = self.send(Command::Wake);
        }
    }

    /// Whether the scene on screen reads the atlas of album covers (`covers = true`). Only then
    /// is it worth finding covers for [`Self::set_covers`].
    pub fn wants_covers(&self) -> bool {
        self.shared.wants_covers.load(Ordering::Relaxed)
    }

    /// `request` is called (from the render thread, so it must not block) whenever a scene that
    /// reads covers is loaded; it should end in [`Self::set_covers`].
    pub fn set_covers_requester(&self, request: impl Fn() + Send + Sync + 'static) {
        *lock(&self.shared.covers_requester) = Some(Arc::new(request));
    }

    /// How to read the time of day on the device's clock. Scenes take it from the bind source
    /// `local_time` (a sky that follows the time of day). The render thread calls `read` about
    /// once a second, so it must not block. Without it `local_time` is -1.
    pub fn set_local_time(&self, read: impl Fn() -> Option<f32> + Send + Sync + 'static) {
        *lock(&self.shared.local_time) = Some(Arc::new(read));
    }

    /// The album covers for scenes that read them: raw compressed image bytes read on a
    /// background thread and delivered via [`Self::set_covers_listener`].
    pub fn set_covers(&self, current: Option<PathBuf>, random: Vec<PathBuf>) {
        if lock(&self.shared.playback).source.is_remote() {
            return;
        }
        let job = self.shared.covers_job.fetch_add(1, Ordering::Relaxed) + 1;
        let shared = Arc::clone(&self.shared);
        let spawned = thread::Builder::new()
            .name("visualizer-covers".into())
            .spawn(move || {
                let current_bytes = current
                    .as_ref()
                    .and_then(|p| read_bounded_cover(p, MAX_PLAYING_COVER_BYTES));
                let mut random_bytes = Vec::new();
                let mut total_bytes = 0usize;
                for path in random {
                    if random_bytes.len() >= MAX_ATLAS_COVERS.saturating_sub(1) {
                        break;
                    }
                    let Some(bytes) = read_bounded_cover(&path, MAX_ATLAS_COVER_BYTES) else {
                        continue;
                    };
                    if total_bytes.saturating_add(bytes.len()) > MAX_ATLAS_TOTAL_BYTES {
                        continue;
                    }
                    total_bytes += bytes.len();
                    random_bytes.push(bytes);
                }
                shared.store_covers(job, current_bytes, random_bytes);
            });
        if let Err(e) = spawned {
            error!("Visualizer: no thread for the covers: {e}");
        }
    }

    /// The track playing changed: reads raw compressed cover bytes and updates the playing cover.
    pub fn set_playing_cover(&self, path: Option<PathBuf>) {
        if lock(&self.shared.playback).source.is_remote() {
            return;
        }
        let job = self
            .shared
            .playing_cover_job
            .fetch_add(1, Ordering::Relaxed)
            + 1;
        let shared = Arc::clone(&self.shared);
        let spawned = thread::Builder::new()
            .name("visualizer-cover".into())
            .spawn(move || {
                let bytes = path
                    .as_ref()
                    .and_then(|p| read_bounded_cover(p, MAX_PLAYING_COVER_BYTES));
                shared.store_playing_cover(job, bytes);
            });
        if let Err(e) = spawned {
            error!("Visualizer: no thread for the playing cover: {e}");
        }
    }

    /// Follow the player: while the music is paused or stopped the visualizer draws nothing and
    /// its clock stops, so scenes resume where they were. Ignored while a remote feed owns the
    /// playback (see [`Self::set_feed_playback`]), which reports its playing state itself.
    pub fn set_playing(&self, playing: bool) {
        // The store stays inside the lock so a feed report cannot slip between the ownership
        // check and the write.
        let playback = lock(&self.shared.playback);
        if playback.source.is_remote() {
            return;
        }
        let was_playing = self.shared.playing.swap(playing, Ordering::Relaxed);
        drop(playback);
        if !was_playing && playing {
            let _ = self.send(Command::Wake);
        }
    }

    /// Follow the player's file source and position (call it with every progress report). The file
    /// is analysed in the background; once that is done, scenes get
    /// the beats, bars and sections from the chart.
    ///
    /// This device's session reports it even while another player is current, where it holds a
    /// paused track the visualizer must not show. So while a remote feed owns the playback the
    /// report is ignored: taking it would jump the clock between two unrelated positions. The
    /// hub ends that ownership with [`Self::release_feed`] when this device's player is current
    /// again, and the next report takes over.
    pub fn set_playback(
        &self,
        path: Option<&Path>,
        position: Duration,
        playing: bool,
        fsio: Option<Arc<FsIo>>,
    ) {
        let _ = self.set_playback_with_prior(path, position, playing, fsio, None, String::new());
    }

    /// [`Self::set_playback`] with the semantic prior the file's chart is made with, and the key
    /// that names it (see [`ChartSource::LocalFile`]): a chart kept under another key is not the
    /// one of this playback, so a track whose semantic record changed is analysed again. An empty
    /// key and no prior are the signal alone. Returns whether the playback was taken: `false`
    /// where a remote source owns the visualizer and nothing changed.
    pub fn set_playback_with_prior(
        &self,
        path: Option<&Path>,
        position: Duration,
        playing: bool,
        fsio: Option<Arc<FsIo>>,
        prior: Option<SemanticPrior>,
        prior_key: String,
    ) -> bool {
        // The ownership check and the write share one lock acquisition, so a feed report
        // cannot install a remote source between them.
        let playback = lock(&self.shared.playback);
        if playback.source.is_remote() {
            return false;
        }
        let source = match path {
            Some(path) => ChartSource::LocalFile {
                path: path.to_path_buf(),
                fsio,
                prior,
                prior_key,
            },
            None => ChartSource::None,
        };
        self.take_local_playback(playback, source, position, playing);
        true
    }

    /// [`Self::set_playback`] for a track this device's player streams, which has no file here:
    /// `id` names the track, the same for every download of it, and `audio` is the player's
    /// download of it, once it has one. Its chart is analysed from the download once all of it is
    /// there. Returns whether this device's player took the playback: `false` while a remote
    /// source owns it, as [`Self::set_playback_with_prior`] does.
    pub fn set_stream_playback(
        &self,
        id: String,
        audio: Option<Arc<dyn WholeAudio>>,
        position: Duration,
        playing: bool,
    ) -> bool {
        let playback = lock(&self.shared.playback);
        if playback.source.is_remote() {
            return false;
        }
        self.take_local_playback(
            playback,
            ChartSource::Stream { id, audio },
            position,
            playing,
        );
        true
    }

    /// End the remote feed's ownership of the playback, as when this device's player becomes
    /// current again: the feed's source, covers and spectrum go, and the next
    /// [`Self::set_playback`] report of this device's player takes the clock over.
    pub fn release_feed(&self) {
        let playback = lock(&self.shared.playback);
        if !playback.source.is_remote() {
            return;
        }
        self.take_local_playback(playback, ChartSource::None, Duration::ZERO, false);
    }

    /// The local write behind [`Self::set_playback`], where the caller has decided that this
    /// device's player owns the playback and already holds the playback lock.
    fn take_local_playback(
        &self,
        mut playback: MutexGuard<'_, Playback>,
        source: ChartSource,
        position: Duration,
        playing: bool,
    ) {
        let leaving_feed = playback.source.is_remote();
        let track_changed = local_track(&playback.source) != local_track(&source);
        let old_position = playback.position;
        if track_changed {
            playback.generation += 1;
            let mut spectrum = lock(&self.shared.feed_spectrum);
            if spectrum.values.take().is_some() {
                spectrum.version = spectrum.version.wrapping_add(1);
            }
        }
        playback.source = source;
        playback.position = position;
        playback.playing = playing;
        playback.at = Some(Instant::now());
        // The render thread's flag follows the owner's write, here under the playback lock so
        // a feed report cannot interleave. The release path passes `false`, so it stops the
        // clock until this device's player reports again.
        let was_playing = self.shared.playing.swap(playing, Ordering::Relaxed);
        // The feed's covers go under the same lock as its source: a feed report slipping into
        // the gap would install covers the old release then wiped. `clear_covers` locks only
        // the covers states, which nothing takes before the playback lock, so this order is
        // safe. The covers request is user code and runs after the lock.
        if leaving_feed {
            *lock(&self.shared.feed_covers) = None;
            self.shared.clear_covers();
        }
        let request_covers = leaving_feed
            .then(|| lock(&self.shared.covers_requester).clone())
            .flatten();
        drop(playback);
        if (!was_playing && playing)
            || (!playing
                && self.shared.visible.load(Ordering::Relaxed)
                && (track_changed || position.abs_diff(old_position) > SOUGHT))
        {
            let _ = self.send(Command::Wake);
        }
        if self.wants_covers()
            && let Some(request) = request_covers
        {
            request();
        }
    }

    /// Follow playback on a remote renderer without inspecting its filesystem path.
    pub fn set_feed_playback(&self, item: Option<ChartItem>, position: Duration, playing: bool) {
        let mut playback = lock(&self.shared.playback);
        let chart = match (&playback.source, &item) {
            (
                ChartSource::Remote {
                    item: current,
                    chart,
                },
                Some(next),
            ) if current == next => chart.clone(),
            _ => None,
        };
        let source = item.map_or(ChartSource::RemoteWithoutItem, |item| ChartSource::Remote {
            item,
            chart,
        });
        let track_changed = !playback.source.same_item(&source);
        let old_position = playback.position;
        if track_changed {
            playback.generation += 1;
            let mut spectrum = lock(&self.shared.feed_spectrum);
            if spectrum.values.take().is_some() {
                spectrum.version = spectrum.version.wrapping_add(1);
            }
        }
        playback.source = source;
        playback.position = position;
        playback.playing = playing;
        playback.at = Some(Instant::now());
        // The render thread's flag follows the feed's own report, under the same lock as the
        // source write so a release cannot be overwritten by a late store.
        let was_playing = self.shared.playing.swap(playing, Ordering::Relaxed);
        let current_item = match &playback.source {
            ChartSource::Remote { item, .. } => Some(item.clone()),
            ChartSource::None
            | ChartSource::LocalFile { .. }
            | ChartSource::Stream { .. }
            | ChartSource::RemoteWithoutItem => None,
        };
        drop(playback);
        if (!was_playing && playing)
            || (!playing
                && self.shared.visible.load(Ordering::Relaxed)
                && (track_changed || position.abs_diff(old_position) > SOUGHT))
        {
            let _ = self.send(Command::Wake);
        }
        if track_changed {
            self.shared.clear_covers();
        }
        if lock(&self.shared.feed_covers)
            .as_ref()
            .is_some_and(|covers| Some(&covers.item) != current_item.as_ref())
        {
            *lock(&self.shared.feed_covers) = None;
        }
    }

    /// A realtime spectrum frame reached this visualizer from the player feed.
    pub fn set_feed_spectrum(&self, values: &[f32]) {
        if values.is_empty() || values.len() > 4096 {
            return;
        }
        let mut spectrum = lock(&self.shared.feed_spectrum);
        spectrum.values = Some(values.to_vec());
        spectrum.version = spectrum.version.wrapping_add(1);
    }

    /// Record what the current source can provide and replace an unsupported scene.
    pub fn set_inputs(&self, inputs: VisualizerInputs) {
        let mut library = lock(&self.library);
        let replacement = update_inputs(
            &self.shared,
            &mut library.folder,
            inputs,
            InputUpdateCause::SourceChanged,
        );
        if let Some(preset) = replacement {
            drop(library);
            let _ = self.load_entry(&preset);
        }
    }

    /// Give the visualizer a chart from the remote renderer for its current item.
    pub fn set_feed_chart(&self, item: ChartItem, bytes: &[u8]) -> anyhow::Result<()> {
        let chart = Arc::new(Chart::decode(bytes)?);
        let mut playback = lock(&self.shared.playback);
        if let ChartSource::Remote {
            item: current,
            chart: current_chart,
        } = &mut playback.source
            && current == &item
        {
            *current_chart = Some(chart);
        }
        Ok(())
    }

    /// Return a completed chart retained for `source`, if a previous visualizer run analysed it.
    pub fn cached_chart(&self, source: &ChartSource) -> anyhow::Result<Option<Vec<u8>>> {
        let kept = lock(&self.shared.kept_chart);
        let Some((cached_source, chart)) = kept.as_ref() else {
            return Ok(None);
        };
        if !cached_source.same_item(source) {
            return Ok(None);
        }
        chart.encode().map(Some)
    }

    /// Whether playback is currently owned by a remote renderer feed.
    pub fn is_feed_playback(&self) -> bool {
        lock(&self.shared.playback).source.is_remote()
    }

    /// Give the cover atlas for the current remote renderer item to the visualizer.
    pub fn set_feed_covers(
        &self,
        item: &ChartItem,
        current: Option<Vec<u8>>,
        random: Vec<Vec<u8>>,
    ) -> anyhow::Result<()> {
        const MAX_COVERS: usize = 63;
        const MAX_BYTES: usize = 16 * 1024 * 1024;
        let total_bytes = current
            .iter()
            .map(Vec::len)
            .chain(random.iter().map(Vec::len))
            .sum::<usize>();
        anyhow::ensure!(random.len() <= MAX_COVERS, "too many feed covers");
        anyhow::ensure!(total_bytes <= MAX_BYTES, "feed covers exceed byte limit");
        if !matches!(
            &lock(&self.shared.playback).source,
            ChartSource::Remote { item: current, .. } if current == item
        ) {
            return Ok(());
        }
        *lock(&self.shared.feed_covers) = Some(FeedCovers { item: item.clone() });

        let atlas_job = self.shared.covers_job.fetch_add(1, Ordering::Relaxed) + 1;
        let shared = Arc::clone(&self.shared);
        let current_atlas = current.clone();
        let random_atlas: Vec<Vec<u8>> = random
            .into_iter()
            .take(MAX_ATLAS_COVERS.saturating_sub(1))
            .collect();
        thread::Builder::new()
            .name("visualizer-feed-covers".into())
            .spawn(move || {
                shared.store_covers(atlas_job, current_atlas, random_atlas);
            })
            .map_err(Error::from)?;

        let cover_job = self
            .shared
            .playing_cover_job
            .fetch_add(1, Ordering::Relaxed)
            + 1;
        let shared = Arc::clone(&self.shared);
        thread::Builder::new()
            .name("visualizer-feed-cover".into())
            .spawn(move || {
                shared.store_playing_cover(cover_job, current);
            })
            .map_err(Error::from)?;
        Ok(())
    }

    /// Follow whether the picture is seen: while the app's window is minimised, hidden or covered,
    /// or shows no picture, the visualizer stands still like it does while the music is paused, and
    /// picks up where it was when it shows again.
    pub fn set_visible(&self, visible: bool) {
        let was_visible = self.shared.visible.swap(visible, Ordering::Relaxed);
        if !was_visible && visible {
            let _ = self.send(Command::Wake);
        }
    }

    /// Tell whether somebody follows the music besides the picture, as the desktop assistant does.
    /// They get it from the [`MusicListener`], also while nobody sees the picture or the Cover Wall
    /// is shown. Then only the music is heard and nothing is drawn.
    pub fn set_followed(&self, followed: bool) {
        if self.shared.followed.swap(followed, Ordering::Relaxed) != followed {
            // Without a worker there is nobody to wake.
            let _ = self.send(Command::Wake);
        }
    }

    /// Start the pure-CPU visualizer worker thread at `fps`.
    pub fn start(&self, input: PcmInput, fps: u32) -> Result<()> {
        let fps = fps.clamp(1, 240);
        let mut worker = lock(&self.worker);
        if worker.is_some() {
            bail!("The visualizer is already started");
        }
        let preset_count = self.shared.status().preset_count;
        let inputs = lock(&self.library).folder.available_inputs();
        {
            let mut status = self.shared.status();
            *status = Status {
                running: true,
                target_fps: fps,
                preset_count,
                inputs,
                ..Status::default()
            };
        }
        let (commands, receiver) = mpsc::channel();
        let shared = Arc::clone(&self.shared);
        let library = Arc::clone(&self.library);
        let handle = thread::Builder::new()
            .name("visualizer".into())
            .spawn(move || worker_main(shared, library, input, fps, receiver))
            .context("Failed to spawn the visualizer thread")?;
        *worker = Some(Worker { commands, handle });
        Ok(())
    }

    /// Stop the worker thread and hand back the PCM input so that it can be reused.
    pub fn stop(&self) -> Option<PcmInput> {
        let worker = lock(&self.worker).take()?;
        let _ = worker.commands.send(Command::Stop);
        worker.handle.join().ok()
    }

    /// Show the built-in scene (or Cover Wall) at `location`.
    pub fn load_preset(&self, location: Location) -> Result<()> {
        self.start_with(&location)?;
        self.send(Command::LoadScene(location))
    }

    /// Begin with the scene at `location` the next time the visualizer starts.
    pub fn start_with(&self, location: &Location) -> Result<()> {
        let mut library = lock(&self.library);
        anyhow::ensure!(
            library.folder.supports_source_inputs(location),
            PresetLoadError::InputsUnavailable
        );
        library.folder.remember_at(location);
        Ok(())
    }

    /// Show a scene the history already has.
    fn load_entry(&self, preset: &Preset) -> Result<()> {
        self.send(Command::LoadScene(preset.location.clone()))
    }

    /// Make the app's cover wall one of the scenes (see [`Location::CoverWall`]).
    pub fn offer_cover_wall(&self) {
        let mut library = lock(&self.library);
        library.folder.set_cover_wall(true);
        self.shared.status().preset_count = library.folder.len();
    }

    /// How the scenes are picked, replacing what was set before.
    pub fn set_scene_choice(&self, order: Vec<Location>, disabled: Vec<Location>) {
        let mut library = lock(&self.library);
        library.folder.set_order(order);
        library.folder.set_disabled(disabled);
    }

    /// The scene on screen when the app last ran, which a visualizer that starts resumes.
    pub fn resume_from(&self, location: Location) {
        lock(&self.library).folder.resume_from(&location);
    }

    /// Every scene, by group and name, for choosing one.
    pub fn list_presets(&self) -> Vec<PresetInfo> {
        lock(&self.library).folder.infos()
    }

    /// The next scene in the order after the one on screen. Nothing happens without scenes.
    pub fn next_preset(&self) -> Result<()> {
        let mut library = lock(&self.library);
        if library.folder.len() == 0 {
            return Ok(());
        }
        let current = Location::parse(&self.shared.status().preset_path);
        let preset = library.folder.next_other(&current)?;
        drop(library);
        self.load_entry(&preset)
    }

    /// One step back in the history of loaded scenes; nothing happens at its start or without
    /// scenes.
    pub fn previous_preset(&self) -> Result<()> {
        let mut library = lock(&self.library);
        if library.folder.len() == 0 {
            return Ok(());
        }
        let preset = library.folder.previous()?;
        drop(library);
        match preset {
            Some(preset) => self.load_entry(&preset),
            None => Ok(()),
        }
    }

    /// A new random scene; the history ahead of the current one is dropped.
    pub fn random_preset(&self) -> Result<()> {
        let mut library = lock(&self.library);
        if library.folder.len() == 0 {
            return Ok(());
        }
        let preset = library.folder.random(&mut rand::rng())?;
        drop(library);
        self.load_entry(&preset)
    }

    /// Record an error of `operation` that happened outside the worker thread.
    pub fn report_error(&self, operation: &'static str, message: String) {
        self.shared.set_error(operation, message);
    }

    pub fn status(&self) -> Status {
        self.shared.status().clone()
    }

    /// Register a listener notified with each evaluated [`FrameSnapshot`].
    pub fn set_frame_listener(&self, listener: Option<FrameListener>) {
        *lock(&self.shared.frame_listener) = listener;
    }

    /// Register a listener told the music of each frame while it is followed (see
    /// [`Self::set_followed`]).
    pub fn set_music_listener(&self, listener: Option<MusicListener>) {
        *lock(&self.shared.music_listener) = listener;
    }

    /// Register a listener notified whenever the cover payload changes.
    pub fn set_covers_listener(&self, listener: Option<CoversListener>) {
        *lock(&self.shared.covers_listener) = listener.clone();
        if let Some(listener) = listener {
            listener(self.shared.current_cover_payload());
        }
    }

    /// Tell `listener` how frames leave the visualizer.
    pub fn set_transport_listener(&self, listener: Option<TransportListener>) {
        *lock(&self.shared.transport_listener) = listener;
    }

    /// Tell `listener` every error from now on.
    pub fn set_error_listener(&self, listener: Option<ErrorListener>) {
        *lock(&self.shared.error_listener) = listener;
    }

    fn send(&self, command: Command) -> Result<()> {
        let worker = lock(&self.worker);
        let worker = worker.as_ref().context("The visualizer is not running")?;
        worker
            .commands
            .send(command)
            .ok()
            .context("The visualizer is not running")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InputUpdateCause {
    SourceChanged,
}

fn update_inputs(
    shared: &Shared,
    folder: &mut PresetList,
    inputs: VisualizerInputs,
    _cause: InputUpdateCause,
) -> Option<Preset> {
    let inputs_changed = folder.set_inputs(inputs);
    let available = folder.available_inputs();
    let (status_changed, running, current) = {
        let mut status = shared.status();
        let changed = status.inputs != available;
        status.inputs = available;
        (
            changed,
            status.running,
            Location::parse(&status.preset_path),
        )
    };
    if !running || !(inputs_changed || status_changed) {
        return None;
    }
    if !folder.supports_source_inputs(&current) {
        return Some(
            folder
                .next_other(&current)
                .unwrap_or_else(|_| Preset::cover_wall()),
        );
    }
    if current == Location::CoverWall && available != VisualizerInputs::None {
        let previous = if inputs == VisualizerInputs::Full {
            folder.previous().ok().flatten()
        } else {
            None
        };
        return previous.or_else(|| folder.next_other(&current).ok());
    }
    None
}

/// The track of this device's player that `source` follows, to tell one track from the next: a
/// file's path (whatever filesystem it is read through) or a stream's id. None for no track or a
/// remote feed's.
fn local_track(source: &ChartSource) -> Option<LocalTrack<'_>> {
    match source {
        ChartSource::LocalFile { path, .. } => Some(LocalTrack::File(path)),
        ChartSource::Stream { id, .. } => Some(LocalTrack::Stream(id)),
        ChartSource::None | ChartSource::Remote { .. } | ChartSource::RemoteWithoutItem => None,
    }
}

/// See [`local_track`].
#[derive(PartialEq)]
enum LocalTrack<'a> {
    File(&'a Path),
    Stream(&'a str),
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn worker_main(
    shared: Arc<Shared>,
    library: Arc<Mutex<Library>>,
    mut input: PcmInput,
    fps: u32,
    commands: Receiver<Command>,
) -> PcmInput {
    let result = catch_unwind(AssertUnwindSafe(|| {
        run(&shared, &library, &mut input, fps, &commands)
    }));
    let failure = match result {
        Ok(Ok(())) => None,
        Ok(Err(e)) => Some(format!("{e:#}")),
        Err(_) => Some("The visualizer thread panicked".to_string()),
    };
    if let Some(message) = failure {
        shared.set_error("run", message);
    }
    shared.status().running = false;
    input
}

fn run(
    shared: &Arc<Shared>,
    library: &Mutex<Library>,
    input: &mut PcmInput,
    fps: u32,
    commands: &Receiver<Command>,
) -> Result<()> {
    let sample_rate = match input.sample_rate.load(Ordering::Relaxed) {
        0 => FALLBACK_SAMPLE_RATE,
        rate => rate,
    };
    let mut engine = Engine::new(sample_rate)?;
    let mut tier = DeviceTier::from_index(u32::from(shared.device_tier.load(Ordering::Relaxed)));
    let mut paced_fps = fps.min(tier.target_fps());
    engine.set_target_fps(paced_fps);
    let transport = engine.transport();
    info!("Visualizer started ({transport:?})");
    {
        let mut status = shared.status();
        status.adapter = engine.adapter_name().to_string();
        status.transport = Some(transport);
        status.target_fps = paced_fps;
    }
    notify_transport(shared, transport);

    let mut interval = Duration::from_secs_f64(1.0 / f64::from(paced_fps));
    let started = Instant::now();
    let mut deadline = started;
    let mut pcm: Vec<f32> = Vec::new();
    let mut window_start = started;
    let mut window_frames = 0u32;
    let mut frozen = Duration::ZERO;
    let mut still_drawn = false;
    // Whether the picture was seen in the last frame.
    let mut still_seen = false;
    let mut drawn_position: Option<Duration> = None;
    // The viewport (width, height, quality bits, tier) of the last frame drawn,
    // so a paused worker redraws when the window or tier changes under it.
    let mut drawn_viewport: Option<(u32, u32, u32, u8)> = None;
    let mut drawn_lyrics: Option<Arc<lyrics::SongLyrics>> = None;
    let mut tracker = BeatTracker::new(sample_rate);
    // The track the tracker has heard (`PcmMarks`): the first sample of a new one starts it over.
    let mut tracker_source = 0u64;
    let mut source_starts: Vec<(usize, u64)> = Vec::new();
    // When the render thread last read the time of day, and what it read (see LOCAL_TIME_EVERY).
    let mut local_time: Option<(Instant, Option<f32>)> = None;
    let mut feed_spectrum_active = false;
    let mut feed_spectrum_seen: Option<u64> = None;
    let mut feed_spectrum_buf: Vec<f32> = Vec::new();
    let mut charts = ChartFollower::new(Arc::clone(&shared.kept_chart));
    let mut planner = Planner::default();
    let mut covers_seen: Option<u64> = None;
    let mut playing_cover_seen: Option<u64> = None;
    let mut cover_bytes_version: u64 = 0;
    let mut cached_atlas_current: Option<Arc<Vec<u8>>> = None;
    let mut cached_playing_cover: Option<Arc<Vec<u8>>> = None;
    let mut cached_random_covers: Arc<[Arc<Vec<u8>>]> = Arc::from([]);
    let mut hidden = false;

    let begin = Location::Builtin(engine.preset_name().to_string());
    let (first, begin_supported) = {
        let mut library = lock(library);
        let first = library.folder.resume();
        let begin_supported = library.folder.supports_source_inputs(&begin);
        (first, begin_supported)
    };
    if let Some(preset) = first.filter(|preset| preset.location != begin) {
        install_scene(shared, &mut engine, &mut hidden, preset.location, AT_ONCE);
    } else if !begin_supported {
        install_scene(
            shared,
            &mut engine,
            &mut hidden,
            Location::CoverWall,
            AT_ONCE,
        );
    } else {
        show_engine_scene(shared, &engine);
    }

    loop {
        let round = Instant::now();
        loop {
            match commands.try_recv() {
                Ok(Command::Stop) | Err(TryRecvError::Disconnected) => return Ok(()),
                Ok(command) => {
                    apply(shared, library, &mut engine, &mut hidden, command);
                    still_drawn = false;
                }
                Err(TryRecvError::Empty) => break,
            }
        }

        // A tier change re-paces the loop without a restart: the deadline starts over so the
        // new rate neither bursts catch-up frames nor waits out the old interval.
        let new_tier =
            DeviceTier::from_index(u32::from(shared.device_tier.load(Ordering::Relaxed)));
        if new_tier != tier {
            tier = new_tier;
            paced_fps = fps.min(tier.target_fps());
            interval = Duration::from_secs_f64(1.0 / f64::from(paced_fps));
            engine.set_target_fps(paced_fps);
            shared.status().target_fps = paced_fps;
            deadline = Instant::now();
        }

        let mut channels = match input.channels.load(Ordering::Relaxed) {
            0 => 2,
            n => n as usize,
        };

        if input.consumer.is_abandoned() {
            if let Some((new_consumer, new_starts)) = (input.on_consumer_abandoned)() {
                input.consumer = new_consumer;
                input.track_starts = new_starts;
                channels = match input.channels.load(Ordering::Relaxed) {
                    0 => 2,
                    n => n as usize,
                };
                drain(&mut input.consumer, &mut pcm);
            } else {
                pcm.clear();
            }
        } else {
            drain(&mut input.consumer, &mut pcm);
        }
        (input.track_starts)(pcm.len(), &mut source_starts);

        let sample_rate = input.sample_rate.load(Ordering::Relaxed);
        match sample_rate {
            0 => {}
            rate if rate != tracker.sample_rate() => {
                tracker = BeatTracker::new(rate);
                engine.set_sample_rate(rate);
            }
            _ => {}
        }
        push_by_track(
            &mut tracker,
            &mut tracker_source,
            &pcm,
            channels,
            &source_starts,
        );
        keep_recent(&mut pcm, channels, sample_rate);
        let spectrum_changed = {
            let state = lock(&shared.feed_spectrum);
            if feed_spectrum_seen != Some(state.version) {
                feed_spectrum_seen = Some(state.version);
                match &state.values {
                    Some(values) => {
                        feed_spectrum_buf.clear();
                        feed_spectrum_buf.extend_from_slice(values);
                        Some(true)
                    }
                    None => Some(false),
                }
            } else {
                None
            }
        };
        match spectrum_changed {
            Some(true) => {
                engine.set_feed_spectrum(&feed_spectrum_buf);
                feed_spectrum_active = true;
            }
            Some(false) if feed_spectrum_active => {
                engine.clear_feed_spectrum();
                feed_spectrum_active = false;
            }
            _ => {}
        }

        let wants = engine.wants_covers();
        let prev_wants = shared.wants_covers.swap(wants, Ordering::Relaxed);
        if wants && !prev_wants {
            let remote_feed = matches!(
                &lock(&shared.playback).source,
                ChartSource::Remote { .. } | ChartSource::RemoteWithoutItem
            );
            if !remote_feed && let Some(request) = lock(&shared.covers_requester).clone() {
                request();
            }
        }
        let mut cover_bytes_dirty = false;
        {
            let state = lock(&shared.covers);
            if covers_seen != Some(state.version) {
                covers_seen = Some(state.version);
                let playing = lock(&shared.playing_cover);
                let has_cover =
                    state.current.is_some() || !state.random.is_empty() || playing.bytes.is_some();
                let count = if !has_cover {
                    0
                } else {
                    (1 + state.random.len()).min(MAX_ATLAS_COVERS) as u32
                };
                cached_atlas_current = state.current.as_ref().map(|b| Arc::new(b.clone()));
                cached_random_covers = state
                    .random
                    .iter()
                    .take(MAX_ATLAS_COVERS.saturating_sub(1))
                    .map(|b| Arc::new(b.clone()))
                    .collect::<Vec<_>>()
                    .into();
                cover_bytes_dirty = true;
                engine.set_covers(has_cover);
                engine.set_cover_count(count);
            }
        }
        {
            let state = lock(&shared.playing_cover);
            if playing_cover_seen != Some(state.version) {
                playing_cover_seen = Some(state.version);
                let covers_state = lock(&shared.covers);
                let has_cover = state.bytes.is_some()
                    || covers_state.current.is_some()
                    || !covers_state.random.is_empty();
                let count = if !has_cover {
                    0
                } else {
                    (1 + covers_state.random.len()).min(MAX_ATLAS_COVERS) as u32
                };
                cached_playing_cover = state.bytes.as_ref().map(|b| Arc::new(b.clone()));
                cover_bytes_dirty = true;
                engine.set_playing_cover(has_cover);
                engine.set_cover_count(count);
            }
        }
        if cover_bytes_dirty {
            cover_bytes_version = cover_bytes_version.wrapping_add(1);
            engine.set_cover_bytes(scene::rv::CoverBytes {
                version: cover_bytes_version,
                playing: cached_playing_cover
                    .clone()
                    .or_else(|| cached_atlas_current.clone()),
                random: Arc::clone(&cached_random_covers),
            });
        }

        if hidden && !shared.followed.load(Ordering::Relaxed) {
            let since = Instant::now();
            match commands.recv() {
                Ok(Command::Stop) | Err(_) => return Ok(()),
                Ok(command) => {
                    apply(shared, library, &mut engine, &mut hidden, command);
                    still_drawn = false;
                }
            }
            frozen += since.elapsed();
            deadline = Instant::now();
            window_start = deadline;
            window_frames = 0;
            continue;
        }
        // Only tick chart analysis while a non-Cover-Wall scene is active, or while somebody
        // follows the music, so entering Cover Wall does not spin up background audio decoding.
        let chart = charts.tick(&lock(&shared.playback), Instant::now());
        let followed = shared.followed.load(Ordering::Relaxed);
        let visible = shared.visible.load(Ordering::Relaxed);
        let seen = visible && !hidden;
        let paused = !shared.playing.load(Ordering::Relaxed) || !(visible || followed);
        let viewport = (
            shared.viewport_width.load(Ordering::Relaxed),
            shared.viewport_height.load(Ordering::Relaxed),
            shared.quality_bits.load(Ordering::Relaxed),
            shared.device_tier.load(Ordering::Relaxed),
        );
        let needs_still_redraw =
            if paused && still_drawn && still_seen == seen && seen && !engine.switching() {
                let position = lock(&shared.playback).position;
                let lyrics = lock(&shared.lyrics).clone();
                let same_lyrics = match (&lyrics, &drawn_lyrics) {
                    (Some(new), Some(drawn)) => Arc::ptr_eq(new, drawn),
                    (new, drawn) => new.is_none() && drawn.is_none(),
                };
                !same_lyrics
                    || drawn_position.is_none_or(|drawn| position.abs_diff(drawn) > SOUGHT)
                    || drawn_viewport != Some(viewport)
            } else {
                false
            };
        if paused
            && still_drawn
            && still_seen == seen
            && !(seen && engine.switching())
            && !needs_still_redraw
        {
            let since = Instant::now();
            match commands.recv() {
                Ok(Command::Stop) | Err(_) => return Ok(()),
                Ok(command) => {
                    apply(shared, library, &mut engine, &mut hidden, command);
                    still_drawn = false;
                }
            }
            frozen += since.elapsed();
            deadline = Instant::now();
            window_start = deadline;
            window_frames = 0;
            continue;
        }
        still_drawn = paused;
        still_seen = seen;
        drawn_position = Some(lock(&shared.playback).position);
        if !pcm.is_empty() {
            engine.push_pcm(&pcm, channels);
        }

        let time = (started.elapsed() - frozen).as_secs_f64();

        let chart = bind::forced_chart(engine.lab().level, chart);
        tracker.set_onsets_enabled(chart.is_none());
        let rhythm = chart::trusted_rhythm(tracker.rhythm(), chart.as_ref());
        engine.set_rhythm(&rhythm);
        engine.set_chart(chart.as_ref());

        let song_seed = charts.song_name().map(|name| scene::song_seed(&name));
        let song_chart = charts
            .chart()
            .filter(|_| uses_song_chart(engine.lab().level))
            .zip(song_seed)
            .map(|((_, chart, _), seed)| scene::SongChart { chart, seed });
        engine.set_song_chart(song_chart);
        engine.set_song_seed(song_seed);
        engine.set_song(charts.song_time(), shared.playing.load(Ordering::Relaxed));
        engine.set_accent(shared.accent.load(Ordering::Relaxed));
        drawn_lyrics = lock(&shared.lyrics).clone();
        engine.set_lyrics(drawn_lyrics.clone());
        let now = Instant::now();
        if local_time.is_none_or(|(read_at, _)| now.duration_since(read_at) >= LOCAL_TIME_EVERY) {
            let reader = lock(&shared.local_time).clone();
            local_time = Some((now, reader.and_then(|read| read())));
        }
        engine.set_local_time(local_time.and_then(|(_, hours)| hours));
        engine.set_viewport(viewport.0, viewport.1, f32::from_bits(viewport.2), tier);
        engine.set_effect_chances(shared.effect_chances());
        engine.record_events(shared.inspecting.load(Ordering::Relaxed));

        let music = if seen {
            let snapshot = engine.step(time)?;
            let music = followed.then(|| snapshot.music_floats.clone());
            drawn_viewport = Some(viewport);
            let mut status = shared.status();
            if status.preset_name != engine.preset_name() {
                status.preset_name = engine.preset_name().to_string();
            }
            drop(status);
            if let Some(listener) = lock(&shared.frame_listener).clone() {
                listener(snapshot);
            }
            music
        } else {
            // The clock of the picture stands still meanwhile.
            Some(engine.listen(started.elapsed().as_secs_f64()))
        };
        if let Some(music) = music
            && followed
            && let Some(listener) = lock(&shared.music_listener).clone()
        {
            listener(music);
        }

        let events = engine.take_events();
        shared.log_events(events);
        let inspecting = shared.inspecting.load(Ordering::Relaxed);
        if inspecting {
            let song = lock(&shared.playback).generation;
            let (scene, runtime, edits) = engine.lab_key();
            lock(&shared.lab).follow((scene, runtime, edits, song), || engine.lab_scene());
        }
        planner.update(shared, &engine, &charts);
        if inspecting {
            let seen = inspection(shared, &engine, &charts, time);
            let in_roll = charts
                .chart()
                .is_some_and(|(_, chart, _)| chart.in_roll(engine.song_time()));
            lock(&shared.lab).record(
                engine.song_time(),
                &seen,
                bind::Level::of(engine.music()),
                in_roll,
            );
            *lock(&shared.inspect) = Some(seen);
        }

        window_frames += 1;
        let elapsed = window_start.elapsed();
        if elapsed >= FPS_WINDOW {
            shared.status().measured_fps = window_frames as f32 / elapsed.as_secs_f32();
            window_start = Instant::now();
            window_frames = 0;
        }

        deadline += interval;
        let now = Instant::now();
        if deadline > now {
            match commands.recv_timeout(deadline - now) {
                Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
                Ok(command) => {
                    apply(shared, library, &mut engine, &mut hidden, command);
                    still_drawn = false;
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        } else if now - deadline >= interval {
            deadline = now;
        }
        if !seen {
            frozen += round.elapsed();
        }
    }
}

/// How a scene switch looks: the transition and how long it takes.
#[derive(Clone, Copy)]
struct Switch(Transition, Durations);

const MANUAL_SWITCH: Switch = Switch(
    Transition::Fade,
    Durations {
        out: 0.25,
        into: 0.25,
    },
);

const AT_ONCE: Switch = Switch(
    Transition::Cut,
    Durations {
        out: 0.0,
        into: 0.0,
    },
);

fn install_scene(
    shared: &Shared,
    engine: &mut Engine,
    hidden: &mut bool,
    location: Location,
    switch: Switch,
) {
    let paused = !shared.playing.load(Ordering::Relaxed) || !shared.visible.load(Ordering::Relaxed);
    match location.clone() {
        Location::CoverWall => {
            engine.set_cover_wall(true);
            *hidden = true;
            {
                let mut status = shared.status();
                status.preset_name = Preset::cover_wall().name;
                status.preset_path = location.to_string();
                status.last_error = None;
            }
            if let Some(listener) = lock(&shared.frame_listener).clone() {
                listener(FrameSnapshot::cover_wall());
            }
        }
        Location::Builtin(name) => {
            let result = engine
                .scene_build_builtin(&name)
                .and_then(SceneBuild::run)
                .and_then(|scene| {
                    let Switch(transition, durations) =
                        if *hidden || paused { AT_ONCE } else { switch };
                    engine.switch_to(scene, transition, durations)
                });
            match result {
                Ok(()) => {
                    *hidden = false;
                    {
                        let mut status = shared.status();
                        status.preset_name = engine.preset_name().to_string();
                        status.preset_path = location.to_string();
                    }
                    let remote_feed = matches!(
                        &lock(&shared.playback).source,
                        ChartSource::Remote { .. } | ChartSource::RemoteWithoutItem
                    );
                    if engine.wants_covers() && !remote_feed {
                        shared.wants_covers.store(true, Ordering::Relaxed);
                        if let Some(request) = lock(&shared.covers_requester).clone() {
                            request();
                        }
                    }
                    shared.status().last_error = None;
                }
                Err(e) => {
                    if shared.status().preset_path != Location::CoverWall.to_string() {
                        if *hidden {
                            show_engine_scene(shared, engine);
                        }
                        *hidden = false;
                    }
                    shared.set_error("load_scene", format!("{e:#}"));
                }
            }
        }
    }
}

fn show_engine_scene(shared: &Shared, engine: &Engine) {
    let mut status = shared.status();
    status.preset_name = engine.preset_name().to_string();
    status.preset_path = Location::Builtin(status.preset_name.clone()).to_string();
}

/// Carry out a command.
fn apply(
    shared: &Shared,
    library: &Mutex<Library>,
    engine: &mut Engine,
    hidden: &mut bool,
    command: Command,
) {
    match command {
        Command::LoadScene(location) => {
            install_scene(shared, engine, hidden, location, MANUAL_SWITCH);
        }
        Command::Lab(command) => {
            lab(shared, library, engine, hidden, command);
        }
        Command::Wake | Command::Stop => {}
    }
}

/// [`Shared::lab_chance`] when no scene lab set a chance.
const NO_LAB_CHANCE: u8 = u8::MAX;

/// Carry out a scene lab's request.
fn lab(
    shared: &Shared,
    library: &Mutex<Library>,
    engine: &mut Engine,
    hidden: &mut bool,
    command: LabCommand,
) {
    match command {
        LabCommand::Cut => engine.cut_now(),
        LabCommand::EffectChance(percent) => {
            let percent = percent.map_or(NO_LAB_CHANCE, |p| p.min(100));
            shared.lab_chance.store(percent, Ordering::Relaxed);
        }
        LabCommand::CutDressed(transition) => engine.cut_dressed(transition.into()),
        LabCommand::Flare => engine.start_flare(),
        LabCommand::Leak => engine.start_leak(),
        LabCommand::LensGlitch => engine.start_overlay(transition::Overlay::Glitch),
        LabCommand::LensMosaic => engine.start_overlay(transition::Overlay::Mosaic),
        LabCommand::Burst => engine.start_burst(),
        LabCommand::Shot(index) => {
            if !engine.hold_shot(index) {
                info!("The scene has no shot {index:?} to hold");
            }
        }
        LabCommand::Look(index) => {
            if !engine.hold_look(index) {
                info!("The scene has no look {index:?} to hold");
            }
        }
        LabCommand::CyclePace => engine.cycle_pace(),
        LabCommand::PaceWith(pace) => engine.set_pace(pace),
        LabCommand::SwitchWith(transition) => engine.set_lab_switch(transition),
        LabCommand::CutsWith(transition) => engine.set_lab_cuts(transition),
        LabCommand::BurstsWith(bursts) => engine.set_lab_bursts(bursts),
        LabCommand::LensWith(lens) => engine.set_lab_lens(lens),
        LabCommand::ForceLevel(level) => engine.set_lab_level(level),
        LabCommand::RuntimeBindings(text) => match bind::RuntimeBindings::parse(&text) {
            Ok(runtime) => {
                engine.set_runtime(Arc::new(runtime));
                shared.status().last_error = None;
            }
            Err(e) => shared.set_error("lab", format!("{e:#}")),
        },
        LabCommand::SceneBindings(text) => match engine.set_scene_bindings(&text) {
            Ok(()) => shared.status().last_error = None,
            Err(e) => shared.set_error("lab", format!("{e:#}")),
        },
        LabCommand::NextScene(transition) => {
            let current = Location::parse(&shared.status().preset_path);
            let next = lock(library).next_after(&current);
            match next {
                Some(Ok(preset)) => {
                    let (transition, durations) = switching::replaced(
                        engine.lab().switch.map(Into::into),
                        switching::requested(transition.into(), engine.music()),
                        engine.music(),
                    );
                    install_scene(
                        shared,
                        engine,
                        hidden,
                        preset.location,
                        Switch(transition, durations),
                    );
                }
                Some(Err(e)) => shared.set_error("lab", format!("{e:#}")),
                None => info!("There is no scene to switch to"),
            }
        }
    }
}

/// Live bindings and the plan need the same whole-song timeline when a lab
/// leaves the chart intact. Levels B and C suppress the measured beat.
fn uses_song_chart(level: Option<Level>) -> bool {
    matches!(level, None | Some(Level::A))
}

/// What a plan of the song depends on: when it changes, the song is played through again.
#[derive(Clone, PartialEq)]
struct PlanKey {
    chart: u64,
    scene: u64,
    runtime: u64,
    edits: u64,
    columns: u64,
    level: Option<Level>,
    settings: scene::DeciderSettings,
}

fn clears(old: Option<&PlanKey>, new: &PlanKey) -> bool {
    old.is_none_or(|old| old.columns != new.columns)
}

#[derive(Default)]
struct Planner {
    key: Option<PlanKey>,
}

impl Planner {
    fn update(&mut self, shared: &Arc<Shared>, engine: &Engine, charts: &ChartFollower) {
        let chart = charts.chart().filter(|_| {
            shared.inspecting.load(Ordering::Relaxed) && uses_song_chart(engine.lab().level)
        });
        let Some((arrival, chart, path)) = chart else {
            if self.key.take().is_some() {
                shared.clear_plan();
            }
            return;
        };
        let (columns, lab_scene) = {
            let lab = lock(&shared.lab);
            (lab.columns(), lab.scene())
        };
        let Some(lab) = columns
            .zip(lab_scene)
            .map(|(columns, scene)| plan::PlanLab { columns, scene })
        else {
            return;
        };
        let (scene, runtime, settings) = engine.plan_parts();
        let key = PlanKey {
            chart: arrival,
            scene,
            runtime,
            edits: engine.lab_key().2,
            columns: lab.columns.version,
            level: engine.lab().level,
            settings,
        };
        if self.key.as_ref() == Some(&key) {
            return;
        }
        if clears(self.key.as_ref(), &key) {
            shared.clear_plan();
        }
        self.key = Some(key);
        let job = shared.plan_job.fetch_add(1, Ordering::Relaxed) + 1;
        let decider = engine.plan_decider();
        let scene = engine.preset_name().to_string();
        let shared = Arc::clone(shared);
        let spawned = thread::Builder::new()
            .name("song plan".into())
            .spawn(move || {
                let start = Instant::now();
                let seed = scene::song_seed(&path);
                let wanted = || shared.plan_job.load(Ordering::Relaxed) == job;
                let Some(mut plan) = plan::plan_song(&chart, decider, seed, Some(&lab), wanted)
                else {
                    debug!("Planning {path} was superseded");
                    return;
                };
                debug!(
                    "Planned {path} in {:.2?}: {} cuts, {} looks, {} moments",
                    start.elapsed(),
                    plan.cuts.len(),
                    plan.looks.len(),
                    plan.moments.len()
                );
                plan.path = path;
                plan.scene = scene;
                shared.store_plan(job, plan);
            });
        if let Err(e) = spawned {
            warn!("Failed to start the song plan: {e}");
        }
    }
}

/// What the worker saw in the frame at `time`, for [`Visualizer::inspect`].
fn inspection(shared: &Shared, engine: &Engine, charts: &ChartFollower, time: f64) -> Inspect {
    Inspect {
        scene: engine.preset_name().to_string(),
        fps: shared.status().measured_fps,
        gpu_ms: None,
        music: InspectMusic::of(engine.music()),
        signals: InspectSignal::all(engine.music(), &engine.bound_frame()),
        sections: charts.sections(),
        director: engine.director_view().map(InspectDirector::of),
        looks: engine.looks_view().map(InspectLooks::of),
        effects: InspectEffects::of(engine.effects()),
        lens: {
            let mut lens = InspectLens::from(engine.lens_view());
            let running = engine.overlay_running();
            lens.glitch_running = running == Some(transition::Overlay::Glitch);
            lens.mosaic_running = running == Some(transition::Overlay::Mosaic);
            lens
        },
        overrides: engine.lab(),
        bindings: engine
            .bindings()
            .into_iter()
            .map(InspectBinding::from)
            .collect(),
        inputs: engine.inputs(),
        runtime_bindings: engine.runtime().report(engine.music()),
        chance: match shared.lab_chance.load(Ordering::Relaxed) {
            NO_LAB_CHANCE => None,
            percent => Some(percent),
        },
        switching: InspectSwitching {
            transition: engine.transition_progress(time).map(|(kind, progress)| {
                InspectTransition {
                    kind: kind.into(),
                    progress,
                }
            }),
        },
    }
}

/// Move everything the ring holds into `pcm`.
fn drain(consumer: &mut Consumer<f32>, pcm: &mut Vec<f32>) {
    pcm.clear();
    let available = consumer.slots();
    if available == 0 {
        return;
    }
    if let Ok(chunk) = consumer.read_chunk(available) {
        let (first, second) = chunk.as_slices();
        pcm.extend_from_slice(first);
        pcm.extend_from_slice(second);
        chunk.commit_all();
    }
}

/// Feed `pcm` to the tracker, track by track. `starts` says where each track begins in `pcm`
/// (`PcmMarks::consume`): the samples before the first start go to the track the tracker has
/// heard (`heard`), and the tracker starts over just before the first sample of a track it has
/// not heard, so the tail of the old track never reaches the new one and the head of the new
/// one is heard whole.
fn push_by_track(
    tracker: &mut BeatTracker,
    heard: &mut u64,
    pcm: &[f32],
    channels: usize,
    starts: &[(usize, u64)],
) {
    let mut at = 0;
    for &(start, source) in starts {
        // A start in the middle of a frame is not one; marks come at frame edges.
        let start = start.min(pcm.len()).max(at);
        tracker.push(&pcm[at..start], channels);
        at = start;
        if source != *heard {
            *heard = source;
            tracker.restart();
        }
    }
    tracker.push(&pcm[at..], channels);
}

/// Keep at most the last quarter second of `pcm`.
fn keep_recent(pcm: &mut Vec<f32>, channels: usize, sample_rate: u32) {
    let keep = (sample_rate as usize / 4) * channels;
    if pcm.len() > keep {
        let skip = pcm.len() - keep;
        pcm.drain(..skip - skip % channels);
    }
}

/// Tell the transport listener how frames leave the engine.
fn notify_transport(shared: &Shared, transport: Transport) {
    let listener = lock(&shared.transport_listener).clone();
    if let Some(listener) = listener {
        listener(transport);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    use std::env;
    #[cfg(target_os = "linux")]
    use std::process as std_process;

    use hand_puppet::music::Music;

    fn feed_item(track: &str) -> ChartItem {
        ChartItem::LibraryTrack {
            library_id: "library".into(),
            track: track.into(),
        }
    }

    fn feed_chart_bytes() -> Vec<u8> {
        let analysis = serde_json::from_str(
            r#"{
                "version": 1, "title": "t", "audio": "/a.wav", "duration": 2,
                "analysis_seconds": 1, "analyzer": "test",
                "tempo": {"bpm": 120, "confidence": 0.9, "feel": 5.0},
                "beats": [{"t": 0.5, "bar": 0, "pos": 0, "strength": 1, "confidence": 0.8}],
                "meter": {"beats_per_bar": 4, "confidence": 0.7},
                "sections": [],
                "streams": {
                    "low": {"name": "x", "events": []},
                    "mid": {"name": "x", "events": []},
                    "high": {"name": "x", "events": []},
                    "harmonic": {"name": "x", "events": []},
                    "phrase": {"name": "x", "events": []}
                },
                "lead": [],
                "curves": {"hop": 0.5, "loudness": [0], "brightness": [0], "percussive": [0],
                           "beat_conf": [0], "feel": [4]}
            }"#,
        )
        .unwrap();
        Chart::from_analysis(analysis).encode().unwrap()
    }

    /// The feed item whose chart the visualizer holds, if any.
    fn feed_chart_item(visualizer: &Visualizer) -> Option<ChartItem> {
        match &lock(&visualizer.shared.playback).source {
            ChartSource::Remote {
                item,
                chart: Some(_),
            } => Some(item.clone()),
            _ => None,
        }
    }

    /// The feed item whose covers the visualizer holds.
    fn feed_covers_item(visualizer: &Visualizer) -> Option<ChartItem> {
        lock(&visualizer.shared.feed_covers)
            .as_ref()
            .map(|covers| covers.item.clone())
    }

    #[test]
    fn a_feed_chart_is_kept_only_for_the_feed_item_playing() {
        let visualizer = Visualizer::new();
        let (first, next) = (feed_item("first"), feed_item("next"));
        let chart = feed_chart_bytes();
        // No feed item plays yet, so a chart has nothing to belong to.
        visualizer.set_feed_chart(first.clone(), &chart).unwrap();
        assert_eq!(feed_chart_item(&visualizer), None);

        visualizer.set_feed_playback(Some(first.clone()), Duration::ZERO, true);
        visualizer.set_feed_chart(next.clone(), &chart).unwrap();
        assert_eq!(feed_chart_item(&visualizer), None);
        visualizer.set_feed_chart(first.clone(), &chart).unwrap();
        assert_eq!(feed_chart_item(&visualizer), Some(first.clone()));
        // Another report of the same item keeps its chart.
        visualizer.set_feed_playback(Some(first.clone()), Duration::from_secs(1), true);
        assert_eq!(feed_chart_item(&visualizer), Some(first.clone()));

        // The next item drops the old chart, and a late chart of the old item is ignored.
        visualizer.set_feed_playback(Some(next.clone()), Duration::ZERO, true);
        assert_eq!(feed_chart_item(&visualizer), None);
        visualizer.set_feed_chart(first, &chart).unwrap();
        assert_eq!(feed_chart_item(&visualizer), None);
        visualizer.set_feed_chart(next.clone(), &chart).unwrap();
        assert_eq!(feed_chart_item(&visualizer), Some(next));
        assert!(
            visualizer
                .set_feed_chart(feed_item("bad"), b"not a chart")
                .is_err()
        );
    }

    #[test]
    fn a_retained_chart_is_returned_only_for_the_same_file_and_filesystem() {
        let visualizer = Visualizer::new();
        let path = Path::new("/music/song.flac");
        let fsio = Arc::new(FsIo::new());
        let source = ChartSource::LocalFile {
            path: path.to_path_buf(),
            fsio: Some(Arc::clone(&fsio)),
            prior: None,
            prior_key: String::new(),
        };
        let chart = Arc::new(Chart::decode(&feed_chart_bytes()).unwrap());
        *lock(&visualizer.shared.kept_chart) = Some((source.clone(), chart));

        assert!(visualizer.cached_chart(&source).unwrap().is_some());

        let other_filesystem = ChartSource::LocalFile {
            path: path.to_path_buf(),
            fsio: Some(Arc::new(FsIo::new())),
            prior: None,
            prior_key: String::new(),
        };
        assert!(
            visualizer
                .cached_chart(&other_filesystem)
                .unwrap()
                .is_none()
        );

        let other_path = ChartSource::LocalFile {
            path: Path::new("/music/other.flac").to_path_buf(),
            fsio: Some(Arc::clone(&fsio)),
            prior: None,
            prior_key: String::new(),
        };
        assert!(visualizer.cached_chart(&other_path).unwrap().is_none());
    }

    #[test]
    fn a_retained_chart_is_returned_only_for_the_same_prior_key() {
        let visualizer = Visualizer::new();
        let fsio = Arc::new(FsIo::new());
        let local = |key: &str| ChartSource::LocalFile {
            path: Path::new("/music/song.flac").to_path_buf(),
            fsio: Some(Arc::clone(&fsio)),
            prior: (!key.is_empty()).then(SemanticPrior::default),
            prior_key: key.to_string(),
        };
        let chart = Arc::new(Chart::decode(&feed_chart_bytes()).unwrap());
        *lock(&visualizer.shared.kept_chart) = Some((local(""), chart));
        assert!(visualizer.cached_chart(&local("")).unwrap().is_some());
        assert!(
            visualizer
                .cached_chart(&local("full_285d:abc"))
                .unwrap()
                .is_none(),
            "a cold, signal-only chart is stale once the track has a prior"
        );
    }

    #[test]
    fn feed_covers_are_kept_only_for_the_feed_item_playing_and_within_their_limits() {
        let visualizer = Visualizer::new();
        let (first, next) = (feed_item("first"), feed_item("next"));
        visualizer.set_feed_playback(Some(first.clone()), Duration::ZERO, true);
        visualizer
            .set_feed_covers(&next, Some(vec![1]), vec![vec![2]])
            .unwrap();
        assert_eq!(feed_covers_item(&visualizer), None);
        visualizer
            .set_feed_covers(&first, Some(vec![4]), vec![vec![5]])
            .unwrap();
        assert_eq!(feed_covers_item(&visualizer), Some(first.clone()));

        // Too many covers, or too many bytes, are refused and leave the kept ones.
        assert!(
            visualizer
                .set_feed_covers(&first, None, vec![vec![0]; 64])
                .is_err()
        );
        assert!(
            visualizer
                .set_feed_covers(&first, Some(vec![0; 16 * 1024 * 1024 + 1]), Vec::new())
                .is_err()
        );
        assert_eq!(feed_covers_item(&visualizer), Some(first));

        // The next item drops the old item's covers.
        visualizer.set_feed_playback(Some(next), Duration::ZERO, true);
        assert_eq!(feed_covers_item(&visualizer), None);
    }

    #[test]
    fn the_feed_keeps_the_playback_clock_from_local_reports_until_it_is_released() {
        let visualizer = Visualizer::new();
        let remote = feed_item("remote");
        visualizer.set_feed_playback(Some(remote.clone()), Duration::from_secs(30), true);
        assert!(visualizer.is_feed_playback());

        // This device's paused session keeps reporting its frozen position; it is not the
        // current player, so it must not move the clock or replace the remote source.
        let local = Path::new("/music/paused.flac");
        visualizer.set_playback(Some(local), Duration::from_secs(9), false, None);
        visualizer.set_playing(false);
        let playback = lock(&visualizer.shared.playback);
        assert!(matches!(
            playback.source,
            ChartSource::Remote { ref item, .. } if item == &remote
        ));
        assert_eq!(playback.position, Duration::from_secs(30));
        assert!(playback.playing);
        drop(playback);
        assert!(visualizer.shared.playing.load(Ordering::Relaxed));

        // The feed goes on owning the clock.
        visualizer.set_feed_playback(Some(remote.clone()), Duration::from_secs(36), true);
        assert_eq!(
            lock(&visualizer.shared.playback).position,
            Duration::from_secs(36)
        );

        // Once the hub says this device's player is current again, its reports take over, and
        // the release stops the clock the feed left playing.
        visualizer.release_feed();
        assert!(!visualizer.shared.playing.load(Ordering::Relaxed));
        assert!(!lock(&visualizer.shared.playback).playing);
        visualizer.set_playback(Some(local), Duration::from_secs(9), false, None);
        let playback = lock(&visualizer.shared.playback);
        assert!(matches!(
            playback.source,
            ChartSource::LocalFile { ref path, .. } if path == local
        ));
        assert_eq!(playback.position, Duration::from_secs(9));
        drop(playback);
        assert!(!visualizer.is_feed_playback());
    }

    #[test]
    fn spectrum_only_with_only_chart_scenes_is_hidden() {
        let visualizer = Visualizer::new();
        visualizer.offer_cover_wall();
        visualizer.set_inputs(VisualizerInputs::SpectrumOnly);
        assert_eq!(visualizer.status().inputs, VisualizerInputs::None);
    }

    #[test]
    fn a_source_without_inputs_hides_the_visualizer() {
        let visualizer = Visualizer::new();
        visualizer.offer_cover_wall();
        visualizer.set_inputs(VisualizerInputs::None);
        assert_eq!(visualizer.status().inputs, VisualizerInputs::None);
        assert_eq!(
            visualizer.library.lock().unwrap().folder.available_inputs(),
            VisualizerInputs::None
        );
    }

    #[test]
    fn a_full_source_makes_chart_scenes_available_before_the_chart_arrives() {
        let visualizer = Visualizer::new();
        visualizer.set_inputs(VisualizerInputs::Full);
        assert_eq!(visualizer.status().inputs, VisualizerInputs::Full);
        assert!(
            visualizer
                .library
                .lock()
                .unwrap()
                .folder
                .supports_source_inputs(&Location::Builtin("Armillary".into()))
        );
    }

    #[test]
    fn loading_a_chart_scene_is_rejected_when_source_lacks_chart() {
        let visualizer = Visualizer::new();
        visualizer.set_inputs(VisualizerInputs::SpectrumOnly);
        let error = visualizer
            .load_preset(Location::Builtin("Armillary".into()))
            .unwrap_err();
        assert_eq!(
            error.downcast_ref::<PresetLoadError>(),
            Some(&PresetLoadError::InputsUnavailable)
        );
    }

    #[test]
    fn local_track_changes_keep_the_source_inputs_full() {
        let visualizer = Visualizer::new();
        visualizer.set_inputs(VisualizerInputs::Full);
        visualizer.set_playback(Some(Path::new("/music/a.flac")), Duration::ZERO, true, None);
        assert_eq!(visualizer.status().inputs, VisualizerInputs::Full);
        visualizer.set_playback(Some(Path::new("/music/b.flac")), Duration::ZERO, true, None);
        assert_eq!(visualizer.status().inputs, VisualizerInputs::Full);
    }

    fn plan_key(columns: u64) -> PlanKey {
        PlanKey {
            chart: 1,
            scene: 1,
            runtime: 0,
            edits: 0,
            columns,
            level: None,
            settings: scene::DeciderSettings {
                chances: moments::Chances::default(),
                pace: None,
                bursts: None,
                shot: None,
                look: None,
                lens: Default::default(),
            },
        }
    }

    #[test]
    fn a_plan_is_dropped_only_when_the_catalogue_changes() {
        let old = plan_key(3);
        assert!(clears(None, &old));
        assert!(clears(Some(&old), &plan_key(4)));
        // A held shot, another level or any other setting keeps the old plan on show.
        let mut held = plan_key(3);
        held.settings.shot = Some(2);
        held.level = Some(Level::default());
        held.edits = 1;
        held.chart = 2;
        assert!(!clears(Some(&old), &held));
    }

    fn event(i: u32) -> LabEvent {
        LabEvent {
            time: f64::from(i),
            kind: LabEventKind::Look {
                look: i.to_string(),
            },
        }
    }

    #[test]
    fn the_event_log_keeps_the_newest_and_is_read_once() {
        let visualizer = Visualizer::new();
        visualizer.set_inspecting(true);
        let over = LAB_EVENTS as u32 + 10;
        visualizer.shared.log_events((0..over).map(event));
        let events = visualizer.drain_lab_events();
        assert_eq!(events.len(), LAB_EVENTS);
        assert_eq!(events[0], event(10));
        assert_eq!(events[LAB_EVENTS - 1], event(over - 1));
        assert!(visualizer.drain_lab_events().is_empty());
    }

    #[test]
    fn nothing_is_logged_while_not_inspecting() {
        let visualizer = Visualizer::new();
        visualizer.shared.log_events([event(1)]);
        assert!(visualizer.drain_lab_events().is_empty());
        visualizer.set_inspecting(true);
        visualizer.shared.log_events([event(2)]);
        visualizer.set_inspecting(false);
        assert!(visualizer.drain_lab_events().is_empty());
    }

    #[test]
    fn a_plan_of_an_older_job_is_dropped_and_each_kept_one_has_a_new_version() {
        let visualizer = Visualizer::new();
        let shared = &visualizer.shared;
        visualizer.set_playback(Some(Path::new("/music/a.flac")), Duration::ZERO, true, None);
        let plan = || SongPlan {
            path: "/music/a.flac".to_string(),
            ..SongPlan::default()
        };
        assert_eq!((visualizer.plan_version(), visualizer.plan()), (0, None));
        shared.plan_job.store(2, Ordering::Relaxed);
        shared.store_plan(1, plan());
        assert!(visualizer.plan().is_none());
        shared.store_plan(2, plan());
        assert!(visualizer.plan().is_some());
        assert_eq!(visualizer.plan_version(), 1);
        shared.plan_job.store(3, Ordering::Relaxed);
        shared.store_plan(3, plan());
        assert_eq!(visualizer.plan_version(), 2);
        // A song without a chart has no plan, and a job still running for the one before does not
        // bring it back.
        shared.clear_plan();
        shared.store_plan(3, plan());
        assert_eq!((visualizer.plan_version(), visualizer.plan()), (3, None));
    }

    #[test]
    fn the_plan_is_of_the_song_that_plays_and_goes_with_the_lab() {
        let visualizer = Visualizer::new();
        let shared = &visualizer.shared;
        visualizer.set_inspecting(true);
        visualizer.set_playback(Some(Path::new("/music/a.flac")), Duration::ZERO, true, None);
        let job = shared.plan_job.load(Ordering::Relaxed);
        shared.store_plan(
            job,
            SongPlan {
                path: "/music/a.flac".to_string(),
                ..SongPlan::default()
            },
        );
        assert!(visualizer.plan().is_some());
        // Another song started while nothing planned it: the plan is not shown on it.
        visualizer.set_playback(Some(Path::new("/music/b.flac")), Duration::ZERO, true, None);
        assert!(visualizer.plan().is_none());
        visualizer.set_playback(Some(Path::new("/music/a.flac")), Duration::ZERO, true, None);
        assert!(visualizer.plan().is_some());
        // Turning the lab off drops it.
        visualizer.set_inspecting(false);
        assert!(lock(&shared.plan).plan.is_none());
    }

    #[test]
    fn a_new_song_is_a_new_catalogue_and_the_old_ones_last_bucket_keeps_the_old_version() {
        let visualizer = Visualizer::new();
        let shared = &visualizer.shared;
        let song = || lock(&shared.playback).generation;
        let key = |song| (1, 1, 0, song);
        let play =
            |path| visualizer.set_playback(Some(Path::new(path)), Duration::ZERO, true, None);
        play("/music/a.flac");
        let a = song();
        play("/music/a.flac");
        assert_eq!(song(), a);
        lock(&shared.lab).follow(key(a), scene::fixtures::lab_scene);
        let old = lock(&shared.lab).columns().unwrap().version;
        // The old song's bucket at 4:00 is still open when the next song's first frame comes.
        lock(&shared.lab).record(240.0, &Inspect::default(), Level::A, false);
        play("/music/b.flac");
        assert_ne!(song(), a);
        let mut lab = lock(&shared.lab);
        lab.follow(key(song()), scene::fixtures::lab_scene);
        lab.record(0.0, &Inspect::default(), Level::A, false);
        lab.record(0.5, &Inspect::default(), Level::A, false);
        let new = lab.columns().unwrap().version;
        assert_ne!(new, old);
        let samples = lab.drain();
        let [last, first] = &samples[..] else {
            panic!("two buckets: {}", samples.len())
        };
        assert_eq!((last.bucket, last.columns_version), (4800, old));
        assert_eq!((first.bucket, first.columns_version), (0, new));
    }

    /// Audio that is never whole, for the playback of a streamed track.
    #[derive(Debug)]
    struct PendingAudio(u64);

    impl WholeAudio for PendingAudio {
        fn id(&self) -> u64 {
            self.0
        }

        fn whole(&self) -> Whole {
            Whole::Pending
        }

        fn extension(&self) -> Option<String> {
            None
        }
    }

    #[test]
    fn a_streamed_track_is_a_new_song_by_its_id_not_by_its_download() {
        let visualizer = Visualizer::new();
        let song = || lock(&visualizer.shared.playback).generation;
        let stream = |id: &str, download: Option<u64>| {
            visualizer.set_stream_playback(
                id.into(),
                download.map(|id| Arc::new(PendingAudio(id)) as Arc<dyn WholeAudio>),
                Duration::ZERO,
                true,
            );
        };
        stream("library/a", None);
        let a = song();
        // The player's download comes, and another download of the same track: the same song.
        stream("library/a", Some(1));
        stream("library/a", Some(2));
        assert_eq!(song(), a);
        // Another track is another song, and so is a file after it and a stream after a file.
        stream("library/b", Some(3));
        let b = song();
        assert_ne!(b, a);
        visualizer.set_playback(Some(Path::new("/music/a.flac")), Duration::ZERO, true, None);
        let file = song();
        assert_ne!(file, b);
        stream("library/b", Some(3));
        assert_ne!(song(), file);
    }

    #[test]
    fn a_streamed_track_does_not_take_the_playback_from_a_remote_feed() {
        let visualizer = Visualizer::new();
        let song = || lock(&visualizer.shared.playback).generation;
        visualizer.set_feed_playback(Some(feed_item("remote")), Duration::ZERO, true);
        let remote = song();
        assert!(!visualizer.set_stream_playback(
            "library/a".into(),
            Some(Arc::new(PendingAudio(1))),
            Duration::ZERO,
            true,
        ));
        assert_eq!(song(), remote);
        assert!(visualizer.is_feed_playback());
        // Once the feed lets go, this device's stream is a new song.
        visualizer.release_feed();
        let released = song();
        assert!(visualizer.set_stream_playback("library/a".into(), None, Duration::ZERO, true));
        assert_ne!(song(), released);
        assert!(matches!(
            lock(&visualizer.shared.playback).source,
            ChartSource::Stream { .. }
        ));
    }

    #[test]
    fn a_local_playback_says_whether_it_was_taken() {
        let visualizer = Visualizer::new();
        let path = Path::new("/music/a.flac");
        let taken = visualizer.set_playback_with_prior(
            Some(path),
            Duration::ZERO,
            true,
            None,
            None,
            String::new(),
        );
        assert!(taken);
        // A remote renderer owns the visualizer: nothing changes, and the caller is told.
        visualizer.set_feed_playback(Some(feed_item("remote")), Duration::ZERO, true);
        let generation = lock(&visualizer.shared.playback).generation;
        let taken = visualizer.set_playback_with_prior(
            Some(path),
            Duration::ZERO,
            true,
            None,
            None,
            String::new(),
        );
        assert!(!taken);
        assert_eq!(lock(&visualizer.shared.playback).generation, generation);
        assert!(visualizer.is_feed_playback());
        // Once the feed lets go, the local playback is taken again.
        visualizer.release_feed();
        assert!(visualizer.set_playback_with_prior(
            Some(path),
            Duration::ZERO,
            true,
            None,
            None,
            String::new()
        ));
    }

    #[test]
    fn a_new_feed_item_is_a_new_catalogue_and_a_repeated_report_keeps_the_old_one() {
        let visualizer = Visualizer::new();
        let shared = &visualizer.shared;
        let song = || lock(&shared.playback).generation;
        let key = |song| (1, 1, 0, song);
        let (first, next) = (feed_item("first"), feed_item("next"));
        visualizer.set_feed_playback(Some(first.clone()), Duration::ZERO, true);
        let a = song();
        // Another report of the same item keeps the song, and with it the catalogue.
        visualizer.set_feed_playback(Some(first.clone()), Duration::from_secs(1), true);
        assert_eq!(song(), a);
        lock(&shared.lab).follow(key(a), scene::fixtures::lab_scene);
        let old = lock(&shared.lab).columns().unwrap().version;
        // The first item's bucket at 4:00 is still open when the next item's first frame comes.
        lock(&shared.lab).record(240.0, &Inspect::default(), Level::A, false);
        visualizer.set_feed_playback(Some(next), Duration::ZERO, true);
        assert_ne!(song(), a);
        let mut lab = lock(&shared.lab);
        lab.follow(key(song()), scene::fixtures::lab_scene);
        lab.record(0.0, &Inspect::default(), Level::A, false);
        lab.record(0.5, &Inspect::default(), Level::A, false);
        let new = lab.columns().unwrap().version;
        assert_ne!(new, old);
        let samples = lab.drain();
        let [last, first] = &samples[..] else {
            panic!("two buckets: {}", samples.len())
        };
        assert_eq!((last.bucket, last.columns_version), (4800, old));
        assert_eq!((first.bucket, first.columns_version), (0, new));
    }

    #[test]
    fn the_cover_wall_only_sends_the_music_to_somebody_who_follows_it() {
        let visualizer = Visualizer::new();
        let (frames, music) = start_with_listeners(&visualizer);
        visualizer
            .send(Command::LoadScene(Location::CoverWall))
            .unwrap();
        while !frames.recv_timeout(LONG).unwrap().is_cover_wall {}
        assert!(rests(&music));

        visualizer.set_followed(true);
        for _ in 0..5 {
            assert!(hears_playing(&music));
        }
        // The worker shows it by itself when it starts with no scene for the source, so one more
        // of these may come.
        assert!(rests(&frames));

        visualizer.set_followed(false);
        assert!(rests(&music));
        visualizer.stop();
    }

    #[test]
    fn a_picture_that_nobody_sees_is_not_drawn_while_the_music_is_followed() {
        let visualizer = Visualizer::new();
        let (frames, music) = start_with_listeners(&visualizer);
        visualizer
            .send(Command::LoadScene(Location::Builtin("Armillary".into())))
            .unwrap();
        while frames.recv_timeout(LONG).unwrap().scene_name != "Armillary" {}
        assert!(music.try_recv().is_err());
        visualizer.set_followed(true);
        assert!(hears_playing(&music));

        visualizer.set_visible(false);
        thread::sleep(Duration::from_millis(200));
        let last = frames.try_iter().last().expect("it was drawn until now");
        assert!(rests(&frames));
        while music.try_recv().is_ok() {}
        for _ in 0..5 {
            assert!(hears_playing(&music));
        }

        // It goes on where it stopped, and the music goes with it.
        visualizer.set_visible(true);
        let next = frames.recv_timeout(LONG).unwrap();
        assert!((0.0..0.3).contains(&(next.time - last.time)));
        while music.try_recv().is_ok() {}
        assert!(hears_playing(&music));

        // A pause is told once, and then there is nothing to tell.
        visualizer.set_visible(false);
        visualizer.set_playing(false);
        assert!(rests(&frames) && rests(&music));
        // The picture is drawn for whoever comes to see it, though nothing plays.
        visualizer.set_visible(true);
        assert!(frames.recv_timeout(LONG).is_ok());
        assert!(rests(&frames));
        visualizer.stop();
    }

    #[test]
    fn feed_spectrum_version_gates_updates_and_resets_on_track_change() {
        let visualizer = Visualizer::new();
        {
            let state = lock(&visualizer.shared.feed_spectrum);
            assert_eq!(state.version, 0);
            assert!(state.values.is_none());
        }

        // Invalid lengths are ignored without bumping the version.
        visualizer.set_feed_spectrum(&[]);
        visualizer.set_feed_spectrum(&vec![0.5; 4097]);
        assert_eq!(lock(&visualizer.shared.feed_spectrum).version, 0);

        let first = vec![0.1, 0.25, 0.75, 1.0];
        visualizer.set_feed_spectrum(&first);
        let mut seen = None;
        let mut buf = Vec::new();
        let mut copies = 0usize;
        let sync = |seen: &mut Option<u64>, buf: &mut Vec<f32>, copies: &mut usize| {
            let state = lock(&visualizer.shared.feed_spectrum);
            if *seen != Some(state.version) {
                *seen = Some(state.version);
                *copies += 1;
                match &state.values {
                    Some(values) => {
                        buf.clear();
                        buf.extend_from_slice(values);
                        true
                    }
                    None => false,
                }
            } else {
                false
            }
        };
        assert!(sync(&mut seen, &mut buf, &mut copies));
        assert_eq!(buf, first);
        assert_eq!(copies, 1);

        // Repeated polling without a new frame skips copy and keeps buffer identical.
        assert!(!sync(&mut seen, &mut buf, &mut copies));
        assert_eq!(buf, first);
        assert_eq!(copies, 1);

        // Updating with a new frame bumps the version and reuses the scratch buffer.
        let second = vec![0.9, 0.3];
        visualizer.set_feed_spectrum(&second);
        let ptr_before = buf.as_ptr();
        assert!(sync(&mut seen, &mut buf, &mut copies));
        assert_eq!(buf, second);
        assert_eq!(buf.as_ptr(), ptr_before);
        assert_eq!(copies, 2);

        // Changing track clears values and bumps version once.
        visualizer.set_playback(Some(Path::new("/music/a.flac")), Duration::ZERO, true, None);
        let cleared_version = lock(&visualizer.shared.feed_spectrum).version;
        assert!(lock(&visualizer.shared.feed_spectrum).values.is_none());
        assert!(cleared_version > 2);
        // Changing track again while already cleared does not bump version redundantly.
        visualizer.set_playback(Some(Path::new("/music/b.flac")), Duration::ZERO, true, None);
        assert_eq!(
            lock(&visualizer.shared.feed_spectrum).version,
            cleared_version
        );
    }

    #[test]
    fn paused_worker_wakes_on_resume_seek_visibility_and_stops_cleanly() {
        let visualizer = Visualizer::new();
        let (frames, music) = start_with_listeners(&visualizer);
        visualizer
            .send(Command::LoadScene(Location::Builtin("Armillary".into())))
            .unwrap();
        while frames.recv_timeout(LONG).unwrap().scene_name != "Armillary" {}

        // Pausing draws at most one still frame, then produces zero wake-driven frames.
        visualizer.set_playing(false);
        assert!(rests(&frames));
        assert!(music.try_recv().is_err());

        // Seeking while paused and visible wakes the worker for a still redraw, then rests.
        visualizer.set_playback(None, Duration::from_secs(5), false, None);
        assert!(frames.recv_timeout(LONG).is_ok());
        assert!(rests(&frames));

        // Hiding and showing while paused wakes cleanly without stalling.
        visualizer.set_visible(false);
        assert!(rests(&frames));
        visualizer.set_visible(true);
        assert!(frames.recv_timeout(LONG).is_ok());
        assert!(rests(&frames));

        // Resuming via set_playing(true) wakes the blocking recv immediately.
        visualizer.set_playing(true);
        assert!(frames.recv_timeout(LONG).is_ok());

        // Stopping while paused returns promptly without deadlock.
        visualizer.set_playing(false);
        assert!(rests(&frames));
        let stop_started = Instant::now();
        assert!(visualizer.stop().is_some());
        assert!(stop_started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn music_floats_clone_is_conditional_on_followed() {
        let snapshot = vec![0.1, 0.2, 0.3, 0.4];
        let unfollowed = false.then(|| snapshot.clone());
        let followed = true.then(|| snapshot.clone());
        assert!(unfollowed.is_none());
        assert_eq!(followed.as_deref(), Some(snapshot.as_slice()));
    }

    const LONG: Duration = Duration::from_secs(10);

    /// Play a song without a file, and get every frame and the music of those that are followed.
    fn start_with_listeners(
        visualizer: &Visualizer,
    ) -> (Receiver<FrameSnapshot>, Receiver<Vec<f32>>) {
        let (sender, frames) = mpsc::channel();
        visualizer.set_frame_listener(Some(Arc::new(move |frame| {
            let _ = sender.send(frame);
        })));
        let (sender, music) = mpsc::channel();
        visualizer.set_music_listener(Some(Arc::new(move |heard| {
            let _ = sender.send(heard);
        })));
        visualizer.set_playback(None, Duration::ZERO, true, None);
        let (_producer, consumer) = rtrb::RingBuffer::new(1024);
        let input = PcmInput {
            consumer,
            channels: Arc::new(AtomicU32::new(2)),
            sample_rate: Arc::new(AtomicU32::new(44_100)),
            track_starts: Box::new(|_, starts| starts.clear()),
            on_consumer_abandoned: Box::new(|| None),
        };
        visualizer.start(input, 60).unwrap();
        (frames, music)
    }

    fn rests<T>(told: &Receiver<T>) -> bool {
        thread::sleep(Duration::from_millis(200));
        while told.try_recv().is_ok() {}
        told.recv_timeout(Duration::from_millis(300)).is_err()
    }

    fn hears_playing(music: &Receiver<Vec<f32>>) -> bool {
        let heard = music.recv_timeout(LONG).unwrap();
        Music::from_signal(&heard).is_some_and(|music| music.playing)
    }

    /// Cover jobs that are overtaken while they wait for the lock of their slot. Linux shows which
    /// lock a thread waits on, so a test knows the job has decoded its cover and passed every check
    /// it makes before it takes that lock.
    #[cfg(target_os = "linux")]
    mod cover_jobs {
        use super::*;
        use std::mem;

        const OLD: &[u8] = b"old-cover-bytes";
        const NEW: &[u8] = b"new-cover-bytes";

        /// A file of raw cover bytes, named `name`.
        fn cover_file(name: &str, bytes: &[u8]) -> PathBuf {
            let dir = env::temp_dir().join(format!("rune-visualizer-covers-{}", std_process::id()));
            fs::create_dir_all(&dir).unwrap();
            let path = dir.join(name);
            fs::write(&path, bytes).unwrap();
            path
        }

        fn wait_until(what: &str, done: impl Fn() -> bool) {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !done() {
                assert!(Instant::now() < deadline, "timed out waiting for {what}");
                thread::yield_now();
            }
        }

        /// Whether a thread of this process is blocked in a system call on the memory of `mutex`,
        /// that is waiting to lock it.
        fn waits_on<T>(mutex: &Mutex<T>) -> bool {
            let start = mutex as *const Mutex<T> as usize;
            let memory = start..start + mem::size_of::<Mutex<T>>();
            fs::read_dir("/proc/self/task")
                .unwrap()
                .filter_map(|task| fs::read_to_string(task.ok()?.path().join("syscall")).ok())
                .any(|syscall| {
                    syscall
                        .split_whitespace()
                        .nth(1)
                        .and_then(|arg| {
                            usize::from_str_radix(arg.trim_start_matches("0x"), 16).ok()
                        })
                        .is_some_and(|arg| memory.contains(&arg))
                })
        }

        /// Run the cover job `start` begins until it waits for `slot`, held here. Then do what a
        /// newer job or a source change does under that lock, here because the lock is held:
        /// count a newer job in `job` and `replace` what the slot holds. Let the old job go and
        /// wait until every job has ended.
        fn invalidate_waiting_job<T>(
            visualizer: &Visualizer,
            slot: &Mutex<T>,
            job: &AtomicU64,
            start: impl FnOnce(),
            replace: impl FnOnce(&mut T),
        ) {
            let mut held = lock(slot);
            start();
            wait_until("the cover job to wait for its slot", || waits_on(slot));
            job.fetch_add(1, Ordering::Relaxed);
            replace(&mut held);
            drop(held);
            wait_until("the cover jobs to end", || {
                Arc::strong_count(&visualizer.shared) == 1
            });
        }

        #[test]
        fn a_local_atlas_job_overtaken_while_waiting_for_its_slot_keeps_the_newer_atlas() {
            let visualizer = Visualizer::new();
            let shared = &visualizer.shared;
            let old = cover_file("old-atlas.png", OLD);
            invalidate_waiting_job(
                &visualizer,
                &shared.covers,
                &shared.covers_job,
                || visualizer.set_covers(Some(old), Vec::new()),
                |state| {
                    state.current = Some(NEW.to_vec());
                    state.version += 1;
                },
            );
            let current = lock(&shared.covers).current.clone().unwrap();
            assert_eq!(current.as_slice(), NEW);
        }

        #[test]
        fn a_local_playing_cover_job_overtaken_while_waiting_for_its_slot_keeps_it_cleared() {
            let visualizer = Visualizer::new();
            let shared = &visualizer.shared;
            let old = cover_file("old-cell.png", OLD);
            invalidate_waiting_job(
                &visualizer,
                &shared.playing_cover,
                &shared.playing_cover_job,
                || visualizer.set_playing_cover(Some(old)),
                |state| {
                    state.bytes = None;
                    state.version += 1;
                },
            );
            assert!(lock(&shared.playing_cover).bytes.is_none());
        }

        #[test]
        fn a_feed_atlas_job_overtaken_while_waiting_for_its_slot_keeps_it_cleared() {
            let visualizer = Visualizer::new();
            let shared = &visualizer.shared;
            let item = feed_item("first");
            visualizer.set_feed_playback(Some(item.clone()), Duration::ZERO, true);
            invalidate_waiting_job(
                &visualizer,
                &shared.covers,
                &shared.covers_job,
                || {
                    visualizer
                        .set_feed_covers(&item, Some(OLD.to_vec()), Vec::new())
                        .unwrap()
                },
                |state| {
                    state.current = None;
                    state.version += 1;
                },
            );
            assert!(lock(&shared.covers).current.is_none());
        }

        #[test]
        fn a_feed_playing_cover_job_overtaken_while_waiting_for_its_slot_keeps_the_newer_cover() {
            let visualizer = Visualizer::new();
            let shared = &visualizer.shared;
            let item = feed_item("first");
            visualizer.set_feed_playback(Some(item.clone()), Duration::ZERO, true);
            invalidate_waiting_job(
                &visualizer,
                &shared.playing_cover,
                &shared.playing_cover_job,
                || {
                    visualizer
                        .set_feed_covers(&item, Some(OLD.to_vec()), Vec::new())
                        .unwrap()
                },
                |state| {
                    state.bytes = Some(NEW.to_vec());
                    state.version += 1;
                },
            );
            let bytes = lock(&shared.playing_cover).bytes.clone().unwrap();
            assert_eq!(bytes.as_slice(), NEW);
        }

        #[test]
        fn read_bounded_cover_rejects_empty_and_oversized_files() {
            let dir = std::env::temp_dir().join(format!(
                "rune-visualizer-cover-limit-test-{}",
                std::process::id()
            ));
            let _ = fs::create_dir_all(&dir);

            let empty_path = dir.join("empty.bin");
            let small_path = dir.join("small.bin");
            let large_path = dir.join("large.bin");

            fs::write(&empty_path, []).unwrap();
            fs::write(&small_path, vec![0xAB; 1024]).unwrap();
            fs::write(&large_path, vec![0xCD; MAX_ATLAS_COVER_BYTES + 1]).unwrap();

            assert!(read_bounded_cover(&empty_path, MAX_ATLAS_COVER_BYTES).is_none());
            assert_eq!(
                read_bounded_cover(&small_path, MAX_ATLAS_COVER_BYTES).map(|b| b.len()),
                Some(1024)
            );
            assert!(read_bounded_cover(&large_path, MAX_ATLAS_COVER_BYTES).is_none());
            assert_eq!(
                read_bounded_cover(&large_path, MAX_PLAYING_COVER_BYTES).map(|b| b.len()),
                Some(MAX_ATLAS_COVER_BYTES + 1)
            );

            let _ = fs::remove_dir_all(&dir);
        }
    }
}

/// A change of track in the PCM ring: the tail of the old one and the head of the new one can
/// be in it at once, and the tracker must hear the new track from its first sample as a tracker
/// made for it would, bit for bit.
#[cfg(test)]
mod track_change {
    use super::*;
    use playback::pcm_tap::PcmTap;
    use rodio::buffer::SamplesBuffer;
    use std::num::NonZero;

    const RATE: u32 = 44_100;
    const CHANNELS: usize = 2;

    /// Interleaved stereo with a click every half second over low noise, `frames` long.
    fn music(frames: usize, seed: u32, level: f32) -> Vec<f32> {
        let mut state = seed;
        let mut out = Vec::with_capacity(frames * CHANNELS);
        for frame in 0..frames {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (state >> 8) as f32 / (1 << 24) as f32 * 2.0 - 1.0;
            let into_beat = frame % (RATE as usize / 2);
            let click = if into_beat < 2_000 {
                (1.0 - into_beat as f32 / 2_000.0) * (into_beat as f32 * 0.05).sin()
            } else {
                0.0
            };
            let sample = (noise * 0.05 + click) * level;
            out.extend([sample, sample * 0.9]);
        }
        out
    }

    fn source(samples: &[f32]) -> SamplesBuffer {
        SamplesBuffer::new(
            NonZero::new(CHANNELS as u16).unwrap(),
            NonZero::new(RATE).unwrap(),
            samples.to_vec(),
        )
    }

    fn snapshot(tracker: &BeatTracker) -> [u64; 4] {
        let r = tracker.rhythm();
        [r.kick, r.snare, r.hat, r.energy].map(f64::to_bits)
    }

    /// What the render loop does with the ring each frame (`run`), in the same order.
    struct Listener {
        tap: Arc<PcmTap>,
        channels: usize,
        consumer: Consumer<f32>,
        starts: TrackStarts,
        tracker: BeatTracker,
        heard: u64,
        pcm: Vec<f32>,
        marks: Vec<(usize, u64)>,
        /// Whether the marks are used (the old behaviour is a test of the test).
        by_track: bool,
    }

    impl Listener {
        fn new(tap: &Arc<PcmTap>, by_track: bool) -> Self {
            let (consumer, marks) = tap.take_consumer_with_marks().unwrap();
            Self {
                tap: Arc::clone(tap),
                channels: CHANNELS,
                consumer,
                starts: Box::new(move |count, starts| marks.consume(count, starts)),
                tracker: BeatTracker::new(RATE),
                heard: 0,
                pcm: Vec::new(),
                marks: Vec::new(),
                by_track,
            }
        }

        /// The first half of a frame of the loop: take what the ring holds (a new ring first,
        /// when the old one was dropped).
        fn take(&mut self) {
            self.channels = match self.tap.channels().load(Ordering::Relaxed) {
                0 => 2,
                n => n as usize,
            };
            if self.consumer.is_abandoned() {
                if let Some((consumer, marks)) = self.tap.take_consumer_with_marks() {
                    self.consumer = consumer;
                    self.starts = Box::new(move |count, starts| marks.consume(count, starts));
                } else {
                    self.pcm.clear();
                    return;
                }
            }
            drain(&mut self.consumer, &mut self.pcm);
        }

        /// The second half: where the tracks start, and the tracker.
        fn finish(&mut self) {
            (self.starts)(self.pcm.len(), &mut self.marks);
            if !self.by_track {
                self.marks.clear();
            }
            push_by_track(
                &mut self.tracker,
                &mut self.heard,
                &self.pcm,
                self.channels,
                &self.marks,
            );
        }

        fn frame(&mut self) {
            self.take();
            self.finish();
        }
    }

    fn fresh(b: &[f32]) -> [u64; 4] {
        let mut tracker = BeatTracker::new(RATE);
        tracker.push(b, CHANNELS);
        snapshot(&tracker)
    }

    /// The tail of A and the head of B are in the ring when the loop drains it once.
    #[test]
    fn the_tail_of_one_track_and_the_head_of_the_next_in_one_drain_are_told_apart() {
        // A ends in the middle of a hop and of a batch of the tap; B is quieter.
        let a = music(RATE as usize / 2 + 123, 1, 1.0);
        let b = music(RATE as usize * 6 / 10 + 77, 2, 0.1);
        let expect = fresh(&b);
        let run = |by_track: bool| {
            let tap = PcmTap::new();
            tap.set_enabled(true);
            let mut listener = Listener::new(&tap, by_track);
            tap.wrap(source(&a)).for_each(drop);
            tap.wrap(source(&b)).for_each(drop);
            listener.frame();
            assert_eq!(
                listener.pcm.len(),
                a.len() + b.len(),
                "both are in the ring"
            );
            snapshot(&listener.tracker)
        };
        assert_eq!(run(true), expect, "B is heard from its first sample, alone");
        assert_ne!(
            run(false),
            expect,
            "without the marks A's tail is in B's tracker"
        );
    }

    /// The change of track falls inside, or exactly at the edge of, a drain, wherever the loop
    /// happens to look: the output after B is always that of a tracker made for B.
    #[test]
    fn a_change_of_track_during_the_drain_never_loses_the_head_or_keeps_the_tail() {
        let a = music(RATE as usize / 2 + 123, 3, 1.0);
        let b = music(RATE as usize * 7 / 10 + 31, 4, 0.1);
        let expect = fresh(&b);
        // Samples the audio thread plays between two looks of the loop (an even number, whole
        // frames); the tap hands its batches over as they fill (1024 samples) or at the end.
        for step in [2, 500, 1_024, 1_026, 4_000, 20_001 & !1, 100_000] {
            let tap = PcmTap::new();
            tap.set_enabled(true);
            let mut listener = Listener::new(&tap, true);
            for samples in [&a, &b] {
                let mut played = tap.wrap(source(samples));
                loop {
                    let mut taken = 0;
                    while taken < step && played.next().is_some() {
                        taken += 1;
                    }
                    listener.frame();
                    if taken < step {
                        break;
                    }
                }
            }
            listener.frame();
            assert_eq!(
                snapshot(&listener.tracker),
                expect,
                "looks every {step} samples"
            );
            assert_eq!(listener.heard, 2, "the second track the tap saw");
        }
    }

    fn mono(frames: usize, seed: u32, level: f32) -> Vec<f32> {
        music(frames, seed, level)
            .iter()
            .step_by(CHANNELS)
            .copied()
            .collect()
    }

    /// The format changes (a new ring) between the loop taking samples from the old ring and
    /// asking where the tracks start: the old ring's marks answer, so the place the new ring has
    /// been read to is not moved, and the cut between B and C in it is where it was.
    #[test]
    fn a_new_ring_between_the_take_and_the_marks_leaves_the_new_cuts_where_they_are() {
        let a = music(RATE as usize / 2 + 123, 5, 1.0);
        let b = mono(RATE as usize / 3 + 11, 6, 0.5);
        let c = mono(RATE as usize / 2 + 59, 7, 0.1);
        let mut fresh = BeatTracker::new(RATE);
        fresh.push(&c, 1);
        let expect = snapshot(&fresh);
        let tap = PcmTap::new();
        tap.set_enabled(true);
        let mut listener = Listener::new(&tap, true);
        tap.wrap(source(&a)).for_each(drop);
        listener.take();
        assert_eq!(listener.pcm.len(), a.len());
        // Mono follows stereo: the tap drops the old ring, and B and C go into the new one.
        let mono_source = |samples: &[f32]| {
            SamplesBuffer::new(
                NonZero::new(1).unwrap(),
                NonZero::new(RATE).unwrap(),
                samples.to_vec(),
            )
        };
        tap.wrap(mono_source(&b)).for_each(drop);
        tap.wrap(mono_source(&c)).for_each(drop);
        assert!(listener.consumer.is_abandoned());
        listener.finish();
        listener.frame();
        assert_eq!(listener.pcm.len(), b.len() + c.len());
        assert_eq!(snapshot(&listener.tracker), expect);
    }
}
