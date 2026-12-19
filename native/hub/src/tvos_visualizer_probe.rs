//! Feeds the tvOS visualizer probe page a known sequence of renderer inputs.
//!
//! The renderer animates built-in defaults while nothing is published, so a
//! picture that moves does not show that inputs reach it. What is published
//! here follows only from the calls the probe page makes: a fixed seed, a
//! clock counted in frames and one of two input sets, which lets a screenshot
//! be tied to the input that produced it.
//!
//! The slots it publishes to are the ones the product's visualizer writes, so
//! it keeps to what its own session put there: the first publish of a session
//! hands out a token, later calls name it, and removing the inputs touches a
//! slot only while that slot still holds what the session published.

use std::ffi::{CStr, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use log::{error, warn};
use visualizer::{CoverPayload, DeviceTier, Engine, FrameSnapshot};
use visualizer_gl::TierRenderProfile;
use visualizer_gl::scenes::ActiveScene;
use visualizer_gl::state;

const FRAMES_PER_SECOND: f64 = 60.0;
const PROBE_SEED: u32 = 0x5EED_0001;
const PROBE_SONG_SEED: u32 = 0x5EED_0002;
const SAMPLE_RATE: u32 = 48_000;
const SPECTRUM_BINS: usize = 64;
/// The engine lays scenes out for a 16:9 picture, as the probe textures are.
const VIEWPORT: (u32, u32) = (1280, 720);
const COVER_SIDE: u32 = 64;
/// The atlas holds 63 library covers next to the playing one.
const LIBRARY_COVER_COUNT: usize = 63;

/// The call succeeded and `out` is filled in.
const STATUS_OK: i32 = 0;
const STATUS_NULL_ARGUMENT: i32 = -1;
const STATUS_INVALID_ARGUMENT: i32 = -2;
/// The published snapshot is not the one this probe published last.
const STATUS_COMPETING_PRODUCER: i32 = -3;
const STATUS_SOURCE_FAILED: i32 = -4;
/// The session token is not the one of the session that owns the inputs.
const STATUS_NOT_OWNER: i32 = -5;
/// The session's inputs are gone, and a slot holds what another producer
/// published, which was left alone.
const STATUS_LEFT_OTHER_PRODUCER: i32 = 1;
const STATUS_PANICKED: i32 = -99;

/// What the renderer can read after one call to [`rune_tvos_probe_publish_inputs`].
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RuneTvosProbeInputs {
    /// The token of the session that owns the inputs, for later calls.
    pub session: u64,
    pub snapshot_generation: u64,
    pub covers_generation: u64,
    pub library_generation: u64,
    pub playing_generation: u64,
    /// `1` when the library covers decoded into an atlas.
    pub library_atlas_decoded: u8,
    /// `1` when the playing cover decoded.
    pub playing_cover_decoded: u8,
}

enum Failure {
    InvalidArgument(String),
    CompetingProducer {
        expected: Option<u64>,
        seen: Option<u64>,
    },
    NotOwner {
        given: u64,
        owner: Option<u64>,
    },
    Source(anyhow::Error),
}

impl Failure {
    fn status(&self) -> i32 {
        match self {
            Self::InvalidArgument(_) => STATUS_INVALID_ARGUMENT,
            Self::CompetingProducer { .. } => STATUS_COMPETING_PRODUCER,
            Self::NotOwner { .. } => STATUS_NOT_OWNER,
            Self::Source(_) => STATUS_SOURCE_FAILED,
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidArgument(reason) => write!(f, "invalid argument: {reason}"),
            Self::CompetingProducer { expected, seen } => write!(
                f,
                "another producer is publishing: expected generation {expected:?}, saw {seen:?}"
            ),
            Self::NotOwner { given, owner } => write!(
                f,
                "session {given} does not own the inputs: the owner is {owner:?}"
            ),
            Self::Source(source) => write!(f, "{source:#}"),
        }
    }
}

/// Where the snapshots of the running probe come from.
enum Source {
    /// The validation scene reads a few fields straight from the snapshot and
    /// has no simulation, so its snapshot is written field by field.
    Fields,
    /// Every other scene is stepped by the engine that feeds it in the
    /// product: the shaders draw nothing visible from parameters and state
    /// that no simulation produced.
    Engine {
        engine: Box<Engine>,
        started: Instant,
    },
}

struct Active {
    scene: ActiveScene,
    tier: DeviceTier,
    source: Source,
}

/// The slots the renderer reads its inputs from. The product's visualizer
/// publishes to the same ones.
trait Slots {
    fn snapshot_generation(&self) -> Option<u64>;
    fn publish_snapshot(&self, snapshot: Arc<FrameSnapshot>) -> u64;
    fn clear_snapshot(&self);
    fn covers_generation(&self) -> Option<u64>;
    fn publish_covers(&self, payload: Arc<CoverPayload>) -> u64;
    fn clear_covers(&self);
}

/// The process-wide slots of `visualizer_gl`.
struct RendererSlots;

impl Slots for RendererSlots {
    fn snapshot_generation(&self) -> Option<u64> {
        state::latest_snapshot().map(|published| published.generation)
    }

    fn publish_snapshot(&self, snapshot: Arc<FrameSnapshot>) -> u64 {
        state::publish_snapshot(snapshot)
    }

    fn clear_snapshot(&self) {
        state::clear_snapshot();
    }

    fn covers_generation(&self) -> Option<u64> {
        state::latest_covers().map(|published| published.generation)
    }

    fn publish_covers(&self, payload: Arc<CoverPayload>) -> u64 {
        state::publish_covers(payload)
    }

    fn clear_covers(&self) {
        state::clear_covers();
    }
}

struct ProbeState {
    /// The token of the session that owns what is published, if one does.
    session: Option<u64>,
    last_session: u64,
    /// The generation of the snapshot the session published last.
    snapshot_generation: Option<u64>,
    /// The generation of the covers the session published last.
    covers_generation: Option<u64>,
    covers_variant: Option<u32>,
    active: Option<Active>,
}

impl ProbeState {
    const fn new() -> Self {
        Self {
            session: None,
            last_session: 0,
            snapshot_generation: None,
            covers_generation: None,
            covers_variant: None,
            active: None,
        }
    }

    /// Empties the covers slot if it still holds what the session published.
    /// Returns whether the slot is empty afterwards.
    fn remove_covers(&mut self, slots: &impl Slots) -> bool {
        self.covers_variant = None;
        let own = self.covers_generation.take();
        let seen = slots.covers_generation();
        if seen.is_some() && seen == own {
            slots.clear_covers();
            return true;
        }
        seen.is_none()
    }

    /// Ends the session and empties each slot that still holds what it
    /// published. Returns whether both slots are empty afterwards.
    fn remove_inputs(&mut self, slots: &impl Slots) -> bool {
        self.session = None;
        self.active = None;
        let own = self.snapshot_generation.take();
        let seen = slots.snapshot_generation();
        let snapshot_empty = if seen.is_some() && seen == own {
            slots.clear_snapshot();
            true
        } else {
            seen.is_none()
        };
        let covers_empty = self.remove_covers(slots);
        snapshot_empty && covers_empty
    }
}

static STATE: Mutex<ProbeState> = Mutex::new(ProbeState::new());

/// One of the two input sets a probe run switches between.
struct InputSet {
    energy: f32,
    bass: f32,
    mids: f32,
    treble: f32,
    accent: [f32; 3],
    accent_argb: u32,
    /// The level of the lowest and of the highest spectrum bin.
    spectrum: (f32, f32),
}

fn input_set(variant: u32) -> InputSet {
    if variant == 0 {
        InputSet {
            energy: 0.2,
            bass: 0.1,
            mids: 0.2,
            treble: 0.2,
            accent: [1.0, 0.1, 0.1],
            accent_argb: 0xFFFF_1A1A,
            spectrum: (0.05, 0.3),
        }
    } else {
        InputSet {
            energy: 1.6,
            bass: 1.8,
            mids: 0.9,
            treble: 0.8,
            accent: [0.1, 1.0, 0.1],
            accent_argb: 0xFF1A_FF1A,
            spectrum: (1.0, 0.6),
        }
    }
}

fn spectrum(inputs: &InputSet) -> Vec<f32> {
    let (low, high) = inputs.spectrum;
    (0..SPECTRUM_BINS)
        .map(|bin| low + (high - low) * bin as f32 / (SPECTRUM_BINS - 1) as f32)
        .collect()
}

fn tier_from_index(tier: u32) -> Option<DeviceTier> {
    match tier {
        0 => Some(DeviceTier::T0),
        1 => Some(DeviceTier::T1),
        2 => Some(DeviceTier::T2),
        3 => Some(DeviceTier::T3),
        _ => None,
    }
}

fn frame_time(frame_index: u32) -> f64 {
    f64::from(frame_index) / FRAMES_PER_SECOND
}

fn validation_snapshot(tier: DeviceTier, variant: u32, frame_index: u32) -> FrameSnapshot {
    let inputs = input_set(variant);
    let time = frame_time(frame_index) as f32;

    let mut snapshot = FrameSnapshot::cover_wall();
    snapshot.is_cover_wall = false;
    snapshot.scene_name = ActiveScene::Validation.display_name().to_string();
    snapshot.tier = tier;
    snapshot.time = time;
    snapshot.dt = (1.0 / FRAMES_PER_SECOND) as f32;
    snapshot.song_time = time;
    snapshot.seed = PROBE_SEED;
    snapshot.song_seed = PROBE_SONG_SEED;
    snapshot.frame_index = frame_index;
    snapshot.first_frame = frame_index == 0;
    snapshot.accent = inputs.accent;
    snapshot.has_accent = true;
    snapshot.music.energy = inputs.energy;
    snapshot.music.bass = inputs.bass;
    snapshot.music.mids = inputs.mids;
    snapshot.music.treble = inputs.treble;
    snapshot.music.tempo = 120.0;
    snapshot.music.beat = time * 2.0;
    snapshot.music.pulse = (time * 2.0).fract();
    snapshot.spectrum = spectrum(&inputs);
    snapshot
}

fn source_for(scene: ActiveScene, tier: DeviceTier) -> Result<Source> {
    if scene == ActiveScene::Validation {
        return Ok(Source::Fields);
    }
    let name = scene.display_name();
    let mut engine = Engine::new(SAMPLE_RATE).context("Failed to create the engine")?;
    engine
        .load_builtin(name)
        .with_context(|| format!("Failed to load the built-in scene {name}"))?;
    engine.set_viewport(
        VIEWPORT.0,
        VIEWPORT.1,
        TierRenderProfile::from_tier(tier).frame_quality,
        tier,
    );
    engine.set_song_seed(Some(PROBE_SONG_SEED));
    if scene == ActiveScene::CrtWall {
        engine.set_covers(true);
        engine.set_playing_cover(true);
        engine.set_cover_count(LIBRARY_COVER_COUNT as u32);
    }
    Ok(Source::Engine {
        engine: Box::new(engine),
        started: Instant::now(),
    })
}

/// Steps `engine` to the time of `frame_index`. The engine keeps state from
/// one step to the next, so a picture follows from the whole sequence of calls
/// since the scene was started, which the probe page makes the same each run.
fn engine_snapshot(
    engine: &mut Engine,
    started: Instant,
    variant: u32,
    frame_index: u32,
) -> Result<FrameSnapshot> {
    let inputs = input_set(variant);
    let time = frame_time(frame_index);
    engine.set_song(time, true);
    engine.set_accent(inputs.accent_argb);
    engine.set_feed_spectrum(&spectrum(&inputs));
    let snapshot = engine
        .step_at(time, started + Duration::from_secs_f64(time))
        .context("The engine failed to step")?;
    // The same snapshots the product keeps from the GL renderer.
    if snapshot.is_cover_wall || snapshot.surface.is_some() {
        bail!(
            "the scene {} is not drawn by the GL renderer",
            snapshot.scene_name
        );
    }
    Ok(snapshot)
}

/// Cover A is magenta on the left and yellow on the right; cover B is cyan on
/// top and blue below. Neither colour pair nor split direction is shared, so
/// one sampled region tells them apart.
fn cover_png(variant: u32) -> Result<Vec<u8>> {
    let mut pixels = Vec::with_capacity((COVER_SIDE * COVER_SIDE * 3) as usize);
    for y in 0..COVER_SIDE {
        for x in 0..COVER_SIDE {
            let rgb: [u8; 3] = if variant == 0 {
                if x < COVER_SIDE / 2 {
                    [255, 0, 255]
                } else {
                    [255, 255, 0]
                }
            } else if y < COVER_SIDE / 2 {
                [0, 255, 255]
            } else {
                [0, 0, 255]
            };
            pixels.extend_from_slice(&rgb);
        }
    }

    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, COVER_SIDE, COVER_SIDE);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .context("Failed to write the probe cover header")?;
        writer
            .write_image_data(&pixels)
            .context("Failed to write the probe cover pixels")?;
    }
    Ok(bytes)
}

fn cover_payload(variant: u32) -> Result<CoverPayload> {
    let cover = cover_png(variant)?;
    Ok(CoverPayload {
        playing_cover: Some(cover.clone()),
        covers: vec![cover; LIBRARY_COVER_COUNT],
    })
}

/// What one publish left in the snapshot slot, and for which session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Published {
    session: u64,
    snapshot_generation: u64,
}

/// Publishes one frame for `session`, or for a new session when `session` is
/// 0. A new session that fails here owns nothing afterwards: its caller never
/// learns a token to remove the inputs with.
fn publish(
    probe: &mut ProbeState,
    slots: &impl Slots,
    session: u64,
    scene_id: &str,
    tier: u32,
    variant: u32,
    frame_index: u32,
) -> Result<Published, Failure> {
    let scene = ActiveScene::parse(scene_id)
        .ok_or_else(|| Failure::InvalidArgument(format!("unknown scene '{scene_id}'")))?;
    let tier = tier_from_index(tier)
        .ok_or_else(|| Failure::InvalidArgument(format!("tier {tier} is not in 0..=3")))?;

    if session != 0 {
        if probe.session != Some(session) {
            return Err(Failure::NotOwner {
                given: session,
                owner: probe.session,
            });
        }
        let snapshot_generation = publish_frame(probe, slots, scene, tier, variant, frame_index)?;
        return Ok(Published {
            session,
            snapshot_generation,
        });
    }

    // A session nobody ended, as a hot restart of the page leaves one, gives
    // way to the new one, which starts every scene from nothing.
    probe.remove_inputs(slots);
    probe.last_session += 1;
    let session = probe.last_session;
    probe.session = Some(session);
    match publish_frame(probe, slots, scene, tier, variant, frame_index) {
        Ok(snapshot_generation) => Ok(Published {
            session,
            snapshot_generation,
        }),
        Err(failure) => {
            probe.remove_inputs(slots);
            Err(failure)
        }
    }
}

fn publish_frame(
    probe: &mut ProbeState,
    slots: &impl Slots,
    scene: ActiveScene,
    tier: DeviceTier,
    variant: u32,
    frame_index: u32,
) -> Result<u64, Failure> {
    let seen = slots.snapshot_generation();
    if seen != probe.snapshot_generation {
        return Err(Failure::CompetingProducer {
            expected: probe.snapshot_generation,
            seen,
        });
    }

    if scene == ActiveScene::CrtWall {
        if probe.covers_variant != Some(variant) {
            let payload = cover_payload(variant).map_err(Failure::Source)?;
            probe.covers_generation = Some(slots.publish_covers(Arc::new(payload)));
            probe.covers_variant = Some(variant);
        }
    } else if probe.covers_variant.is_some() {
        probe.remove_covers(slots);
    }

    if !probe
        .active
        .as_ref()
        .is_some_and(|active| active.scene == scene && active.tier == tier)
    {
        probe.active = Some(Active {
            scene,
            tier,
            source: source_for(scene, tier).map_err(Failure::Source)?,
        });
    }
    let snapshot = match probe.active.as_mut().map(|active| &mut active.source) {
        Some(Source::Engine { engine, started }) => {
            engine_snapshot(engine, *started, variant, frame_index).map_err(Failure::Source)?
        }
        Some(Source::Fields) | None => validation_snapshot(tier, variant, frame_index),
    };

    let snapshot_generation = slots.publish_snapshot(Arc::new(snapshot));
    probe.snapshot_generation = Some(snapshot_generation);
    Ok(snapshot_generation)
}

/// What removing a session's inputs did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cleared {
    /// The session's inputs are gone and both slots are empty.
    Everything,
    /// The session's inputs are gone; a slot holds what another producer
    /// published, which was left alone.
    LeftOtherProducer,
    /// `session` does not own the inputs, so nothing was touched.
    NotOwner,
}

impl Cleared {
    fn status(self) -> i32 {
        match self {
            Self::Everything => STATUS_OK,
            Self::LeftOtherProducer => STATUS_LEFT_OTHER_PRODUCER,
            Self::NotOwner => STATUS_NOT_OWNER,
        }
    }
}

fn clear(probe: &mut ProbeState, slots: &impl Slots, session: u64) -> Cleared {
    if session == 0 || probe.session != Some(session) {
        return Cleared::NotOwner;
    }
    if probe.remove_inputs(slots) {
        Cleared::Everything
    } else {
        Cleared::LeftOtherProducer
    }
}

/// Publishes the inputs of frame `frame_index` of input set `variant` for
/// `scene_id` at `tier` (`0..=3`), and writes what the renderer can now read
/// into `out`.
///
/// `session` is 0 to begin a session, whose token is then in `out`, and that
/// token on every later call.
///
/// Returns `0` on success and a negative status otherwise: `-3` means the
/// published snapshot was not the one this session published last, so another
/// producer is running, and `-5` that `session` is not the session that owns
/// the inputs. Nothing was published in either case.
///
/// # Safety
/// `scene_id` must be null or a valid NUL-terminated string, and `out` null or
/// valid for one write of [`RuneTvosProbeInputs`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rune_tvos_probe_publish_inputs(
    session: u64,
    scene_id: *const c_char,
    tier: u32,
    variant: u32,
    frame_index: u32,
    out: *mut RuneTvosProbeInputs,
) -> i32 {
    if scene_id.is_null() || out.is_null() {
        return STATUS_NULL_ARGUMENT;
    }
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let scene_id = unsafe { CStr::from_ptr(scene_id) };
        let Ok(scene_id) = scene_id.to_str() else {
            return STATUS_INVALID_ARGUMENT;
        };
        let mut probe = STATE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match publish(
            &mut probe,
            &RendererSlots,
            session,
            scene_id,
            tier,
            variant,
            frame_index,
        ) {
            Ok(published) => {
                let covers = state::latest_covers();
                let inputs = RuneTvosProbeInputs {
                    session: published.session,
                    snapshot_generation: published.snapshot_generation,
                    covers_generation: covers.as_ref().map_or(0, |c| c.generation),
                    library_generation: covers.as_ref().map_or(0, |c| c.library_generation),
                    playing_generation: covers.as_ref().map_or(0, |c| c.playing_generation),
                    library_atlas_decoded: u8::from(
                        covers
                            .as_ref()
                            .is_some_and(|c| c.library_atlas_rgba.is_some()),
                    ),
                    playing_cover_decoded: u8::from(
                        covers.as_ref().is_some_and(|c| c.playing_rgba.is_some()),
                    ),
                };
                unsafe { out.write(inputs) };
                STATUS_OK
            }
            Err(failure) => {
                error!("tvOS probe inputs were not published: {failure}");
                failure.status()
            }
        }
    }));
    outcome.unwrap_or(STATUS_PANICKED)
}

/// Removes what the session `session` published, so the renderer falls back
/// to its defaults and the next session starts from empty slots.
///
/// Returns `0` when both slots are empty afterwards, `1` when the session's
/// inputs are gone and a slot holds what another producer published since,
/// which is left alone, and `-5` when `session` is not the session that owns
/// the inputs, in which case nothing is touched.
#[unsafe(no_mangle)]
pub extern "C" fn rune_tvos_probe_clear_inputs(session: u64) -> i32 {
    let mut probe = STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let owner = probe.session;
    let cleared = clear(&mut probe, &RendererSlots, session);
    match cleared {
        Cleared::Everything => {}
        Cleared::LeftOtherProducer => {
            warn!("tvOS probe session {session} left another producer's inputs in place");
        }
        Cleared::NotOwner => warn!(
            "tvOS probe inputs were not cleared: session {session} does not own them, the owner is {owner:?}"
        ),
    }
    cleared.status()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use visualizer_gl::covers::{COVER_ATLAS_SIZE, COVER_CELL_SIZE, decode_library_atlas_rgba};

    /// Slots of a test's own, so it is not disturbed by the tests that start
    /// the product's visualizer in this process.
    #[derive(Default)]
    struct FakeSlots {
        snapshot: Cell<Option<u64>>,
        covers: Cell<Option<u64>>,
        last_generation: Cell<u64>,
        published_frame: Cell<Option<u32>>,
        published_library_covers: Cell<Option<usize>>,
    }

    impl FakeSlots {
        fn next_generation(&self) -> u64 {
            self.last_generation.set(self.last_generation.get() + 1);
            self.last_generation.get()
        }

        /// What the product's visualizer does when it publishes both inputs.
        fn publish_as_other_producer(&self) -> (u64, u64) {
            let snapshot = self.next_generation();
            let covers = self.next_generation();
            self.snapshot.set(Some(snapshot));
            self.covers.set(Some(covers));
            (snapshot, covers)
        }
    }

    impl Slots for FakeSlots {
        fn snapshot_generation(&self) -> Option<u64> {
            self.snapshot.get()
        }

        fn publish_snapshot(&self, snapshot: Arc<FrameSnapshot>) -> u64 {
            self.published_frame.set(Some(snapshot.frame_index));
            let generation = self.next_generation();
            self.snapshot.set(Some(generation));
            generation
        }

        fn clear_snapshot(&self) {
            self.snapshot.set(None);
        }

        fn covers_generation(&self) -> Option<u64> {
            self.covers.get()
        }

        fn publish_covers(&self, payload: Arc<CoverPayload>) -> u64 {
            self.published_library_covers
                .set(Some(payload.covers.len()));
            let generation = self.next_generation();
            self.covers.set(Some(generation));
            generation
        }

        fn clear_covers(&self) {
            self.covers.set(None);
        }
    }

    fn publish_validation(
        probe: &mut ProbeState,
        slots: &FakeSlots,
        session: u64,
        frame_index: u32,
    ) -> Result<Published, Failure> {
        publish(probe, slots, session, "validation", 2, 0, frame_index)
    }

    fn status_of(outcome: Result<Published, Failure>) -> i32 {
        outcome.map_or_else(|failure| failure.status(), |_| STATUS_OK)
    }

    #[test]
    fn clear_without_ownership_leaves_another_producers_state() {
        let slots = FakeSlots::default();
        let mut probe = ProbeState::new();
        let (snapshot, covers) = slots.publish_as_other_producer();

        assert_eq!(clear(&mut probe, &slots, 0), Cleared::NotOwner);
        assert_eq!(clear(&mut probe, &slots, 7), Cleared::NotOwner);
        assert_eq!(slots.snapshot.get(), Some(snapshot));
        assert_eq!(slots.covers.get(), Some(covers));
    }

    #[test]
    fn failed_publish_then_clear_leaves_another_producers_state() {
        let slots = FakeSlots::default();
        let mut probe = ProbeState::new();
        let (snapshot, covers) = slots.publish_as_other_producer();

        let refused = publish_validation(&mut probe, &slots, 0, 0);
        assert_eq!(status_of(refused), STATUS_COMPETING_PRODUCER);
        assert_eq!(probe.session, None);
        // The page was told no token, so it clears with none.
        assert_eq!(clear(&mut probe, &slots, 0), Cleared::NotOwner);
        assert_eq!(slots.snapshot.get(), Some(snapshot));
        assert_eq!(slots.covers.get(), Some(covers));
    }

    #[test]
    fn owner_clears_its_own_snapshot_and_covers() -> Result<()> {
        let slots = FakeSlots::default();
        let mut probe = ProbeState::new();

        let Ok(first) = publish(&mut probe, &slots, 0, "crt_wall", 2, 0, 0) else {
            bail!("the first publish failed");
        };
        assert!(slots.snapshot.get().is_some());
        assert!(slots.covers.get().is_some());
        let Ok(second) = publish(&mut probe, &slots, first.session, "crt_wall", 2, 0, 1) else {
            bail!("the second publish failed");
        };
        assert_eq!(second.session, first.session);
        assert!(second.snapshot_generation > first.snapshot_generation);
        assert_eq!(slots.published_frame.get(), Some(1));
        assert_eq!(
            slots.published_library_covers.get(),
            Some(LIBRARY_COVER_COUNT)
        );

        assert_eq!(
            clear(&mut probe, &slots, first.session),
            Cleared::Everything
        );
        assert_eq!(slots.snapshot.get(), None);
        assert_eq!(slots.covers.get(), None);
        // The session ended with the clear, so its token owns nothing now.
        assert_eq!(clear(&mut probe, &slots, first.session), Cleared::NotOwner);
        Ok(())
    }

    #[test]
    fn owner_leaves_what_another_producer_published_over_it() -> Result<()> {
        let slots = FakeSlots::default();
        let mut probe = ProbeState::new();
        let Ok(own) = publish_validation(&mut probe, &slots, 0, 0) else {
            bail!("the first publish failed");
        };
        let (snapshot, covers) = slots.publish_as_other_producer();

        let refused = publish_validation(&mut probe, &slots, own.session, 1);
        assert_eq!(status_of(refused), STATUS_COMPETING_PRODUCER);
        assert_eq!(
            clear(&mut probe, &slots, own.session),
            Cleared::LeftOtherProducer
        );
        assert_eq!(slots.snapshot.get(), Some(snapshot));
        assert_eq!(slots.covers.get(), Some(covers));
        Ok(())
    }

    #[test]
    fn a_session_that_ended_can_neither_publish_nor_clear() -> Result<()> {
        let slots = FakeSlots::default();
        let mut probe = ProbeState::new();
        let Ok(old) = publish_validation(&mut probe, &slots, 0, 0) else {
            bail!("the first publish failed");
        };
        assert_eq!(clear(&mut probe, &slots, old.session), Cleared::Everything);

        // A frame of the old page that arrives after its release.
        let late = publish_validation(&mut probe, &slots, old.session, 1);
        assert_eq!(status_of(late), STATUS_NOT_OWNER);
        assert_eq!(slots.snapshot.get(), None);

        let Ok(new) = publish_validation(&mut probe, &slots, 0, 0) else {
            bail!("the new session's publish failed");
        };
        assert_ne!(new.session, old.session);
        let late = publish_validation(&mut probe, &slots, old.session, 2);
        assert_eq!(status_of(late), STATUS_NOT_OWNER);
        assert_eq!(clear(&mut probe, &slots, old.session), Cleared::NotOwner);
        assert_eq!(slots.snapshot.get(), Some(new.snapshot_generation));
        Ok(())
    }

    #[test]
    fn a_new_session_replaces_one_nobody_ended() -> Result<()> {
        let slots = FakeSlots::default();
        let mut probe = ProbeState::new();
        let Ok(abandoned) = publish(&mut probe, &slots, 0, "crt_wall", 2, 0, 0) else {
            bail!("the first publish failed");
        };

        let Ok(new) = publish_validation(&mut probe, &slots, 0, 0) else {
            bail!("the new session's publish failed");
        };
        assert_ne!(new.session, abandoned.session);
        assert_eq!(slots.snapshot.get(), Some(new.snapshot_generation));
        assert_eq!(slots.covers.get(), None);
        assert_eq!(
            clear(&mut probe, &slots, abandoned.session),
            Cleared::NotOwner
        );
        assert_eq!(clear(&mut probe, &slots, new.session), Cleared::Everything);
        assert_eq!(slots.snapshot.get(), None);
        Ok(())
    }

    #[test]
    fn the_validation_snapshot_follows_the_frame_and_the_input_set() {
        let quiet = validation_snapshot(DeviceTier::T2, 0, 90);
        let loud = validation_snapshot(DeviceTier::T2, 1, 90);

        assert_eq!(quiet.frame_index, 90);
        assert!((quiet.time - 1.5).abs() < 1e-6);
        assert_eq!(quiet.seed, PROBE_SEED);
        assert_eq!(quiet.accent, [1.0, 0.1, 0.1]);
        assert_eq!(loud.accent, [0.1, 1.0, 0.1]);
        assert!(loud.music.bass > quiet.music.bass);
        assert!(quiet.spectrum.first() < quiet.spectrum.last());
        assert!(loud.spectrum.first() > loud.spectrum.last());
    }

    /// The snapshots of frames `0..frames` of a scene started from nothing.
    fn run(scene: ActiveScene, tier: DeviceTier, frames: u32) -> Result<Vec<FrameSnapshot>> {
        let Source::Engine {
            mut engine,
            started,
        } = source_for(scene, tier)?
        else {
            bail!("{} has no engine", scene.display_name());
        };
        (0..frames)
            .map(|frame| engine_snapshot(&mut engine, started, frame % 2, frame))
            .collect()
    }

    #[test]
    fn engine_scenes_are_stepped_with_the_probe_tier_and_covers() -> Result<()> {
        let sea = run(ActiveScene::ToriiSea, DeviceTier::T0, 3)?;
        let last = sea.last().context("no snapshot")?;
        assert_eq!(last.scene_name, ActiveScene::ToriiSea.display_name());
        assert_eq!(last.tier, DeviceTier::T0);
        assert_eq!(last.song_seed, PROBE_SONG_SEED);
        assert!(!last.state.is_empty());
        assert!((last.time - 2.0 / 60.0).abs() < 1e-6);

        let wall = run(ActiveScene::CrtWall, DeviceTier::T2, 2)?;
        let last = wall.last().context("no snapshot")?;
        assert!(last.wants_covers);
        assert_eq!(last.covers_count, LIBRARY_COVER_COUNT as u32);
        Ok(())
    }

    #[test]
    fn the_same_calls_give_the_same_snapshots() -> Result<()> {
        let first = run(ActiveScene::ToriiSea, DeviceTier::T2, 30)?;
        let second = run(ActiveScene::ToriiSea, DeviceTier::T2, 30)?;
        for (a, b) in first.iter().zip(&second) {
            assert_eq!(a.seed, b.seed);
            assert_eq!(a.params, b.params);
            assert_eq!(a.state, b.state);
            assert_eq!(a.shot, b.shot);
        }
        Ok(())
    }

    /// The pixel at (`x`, `y`) of library slot 1, which is the first one filled.
    fn first_library_cell_pixel(atlas: &[u8], x: usize, y: usize) -> [u8; 3] {
        let at = (y * COVER_ATLAS_SIZE + COVER_CELL_SIZE + x) * 4;
        [atlas[at], atlas[at + 1], atlas[at + 2]]
    }

    #[test]
    fn the_two_covers_decode_to_different_atlases() -> Result<()> {
        let quarter = COVER_CELL_SIZE / 4;
        let far = COVER_CELL_SIZE - quarter;

        let a = decode_library_atlas_rgba(&cover_payload(0)?.covers)
            .context("cover A did not decode")?;
        assert_eq!(
            first_library_cell_pixel(&a, quarter, quarter),
            [255, 0, 255]
        );
        assert_eq!(first_library_cell_pixel(&a, far, quarter), [255, 255, 0]);

        let b = decode_library_atlas_rgba(&cover_payload(1)?.covers)
            .context("cover B did not decode")?;
        assert_eq!(
            first_library_cell_pixel(&b, quarter, quarter),
            [0, 255, 255]
        );
        assert_eq!(first_library_cell_pixel(&b, quarter, far), [0, 0, 255]);
        Ok(())
    }
}
