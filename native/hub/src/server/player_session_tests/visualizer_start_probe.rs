//! Probes of where starting the visualizer is refused or fails for each kind of playback input.
//! The ones named `characterizes_` assert what the hub does today, so that a change of it shows
//! up here, without saying that the behaviour is wanted; the others assert that a device which
//! remote-controls another Rune device starts its visualizer. Every probed stage prints one
//! `P5ROW` line (see [`Row::print`]) with everything it observed.

use super::*;
use crate::messages::{
    PlayRequest, SetVisualizerLogRequest, SetVisualizerViewportRequest, StartVisualizerRequest,
    StopVisualizerRequest, VisualizerDeviceTier, VisualizerRuntimeStatus, VisualizerStatusRequest,
};
use crate::utils::LocalLibrary;
use playback::player::PlaybackState as PlayerPlaybackState;

/// The start, stop and log handlers share process-wide state (the start-or-stop turn, the
/// database the visualizer log writes to, and the latest-snapshot slot of the texture view), so
/// the probes run one at a time whatever `--test-threads` says.
pub(super) static PROBE_TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// How long a probe waits for the first frame of a running visualizer, and for the samples of a
/// playing track.
pub(super) const OBSERVE_DEADLINE: Duration = Duration::from_secs(10);
/// How long a probe waits for a feed message that may never come.
pub(super) const SPECTRUM_DEADLINE: Duration = Duration::from_secs(3);

const NO_LIBRARY: &str = "no library is open on this device unavailable";
const TAP_IN_USE: &str = "The PCM tap is in use";

/// What a dispatch returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Outcome {
    /// `Ok(Some(()))`, which the start handler also returns after it reported a failure.
    Done,
    /// `Ok(None)`.
    NoResponse,
    Failed {
        /// The variant of `ExpectedRequestError`, or `untyped`.
        kind: String,
        text: String,
    },
}

impl Outcome {
    pub(super) fn of(result: &Result<Option<()>>) -> Self {
        match result {
            Ok(Some(())) => Self::Done,
            Ok(None) => Self::NoResponse,
            Err(error) => Self::Failed {
                kind: match error.downcast_ref::<ExpectedRequestError>() {
                    Some(expected) => format!(
                        "ExpectedRequestError::{expected:?} (kind {:?})",
                        classify(error)
                    ),
                    None => "untyped".to_owned(),
                },
                text: format!("{error:#}"),
            },
        }
    }

    pub(super) fn returned(&self) -> &'static str {
        match self {
            Self::Done => "Ok(Some(()))",
            Self::NoResponse => "Ok(None)",
            Self::Failed { .. } => "Err",
        }
    }

    fn error(&self) -> Option<String> {
        match self {
            Self::Failed { kind, text } => Some(format!("{kind}: \"{text}\"")),
            Self::Done | Self::NoResponse => None,
        }
    }

    pub(super) fn is_no_library(&self) -> bool {
        matches!(self, Self::Failed { kind, text }
            if kind.starts_with("ExpectedRequestError::Unavailable") && text == NO_LIBRARY)
    }
}

/// The first step of the start that did not let it through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refusal {
    /// Started: nothing refused.
    Nowhere,
    /// `LocalLibrary::for_visualizer`, the first statement of both handlers.
    LibraryCheck,
    /// `PcmTap::take_consumer` gave nothing.
    Consumer,
    /// `Visualizer::start`, or its thread afterwards.
    Start,
    Other,
}

impl Refusal {
    fn not_reached(self) -> &'static str {
        match self {
            Self::Nowhere => "none",
            Self::LibraryCheck => {
                "log target, covers, PCM tap, restart stop, consumer, listeners, start, frames"
            }
            Self::Consumer => "tap enable, listeners, start, frames",
            Self::Start => "frames",
            Self::Other => "not determined",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Frame {
    /// A snapshot reached a listener on the node's own visualizer.
    Observed,
    /// The visualizer ran, and no snapshot came within [`OBSERVE_DEADLINE`].
    NotObserved,
    /// The visualizer did not run after the start.
    NotReached,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ConsumerState {
    /// In the tap, for whoever takes it.
    Free,
    HeldByProbe,
    /// Taken, and not by the probe: the running visualizer has it.
    HeldByVisualizer,
    /// Taken, by neither the probe nor a running visualizer.
    Lost,
}

/// Everything one stage observed, as its row of the result table.
struct Attempt {
    log: Option<Outcome>,
    start: Option<Outcome>,
    /// What `or_service`, which every other request about this device's data uses, gives for the
    /// same parameters, asked on its own.
    or_service_refuses: bool,
    /// What the library check of the two visualizer handlers gives for the same parameters,
    /// asked on its own: it has no effect, so it tells a refusal there from one by the dispatch.
    library_check_refuses: bool,
    /// Whether the node still gave these parameters as its current UI at the dispatch.
    ui_current: bool,
    error_before: Option<String>,
    error_after: Option<String>,
    running: bool,
    inputs: VisualizerInputs,
    consumer: ConsumerState,
    /// Whether this device's PCM tap copies samples after the dispatches.
    tap_enabled: bool,
    frame: Frame,
    refusal: Refusal,
}

impl Attempt {
    /// The `last_error` this stage set: the handlers set no error that equals the one before in
    /// any stage probed here, because a start that succeeds clears it.
    fn new_error(&self) -> Option<&str> {
        (self.error_after != self.error_before)
            .then_some(self.error_after.as_deref())
            .flatten()
    }
}

struct Row<'a> {
    case: &'a str,
    stage: &'a str,
    precondition: &'a str,
    attempt: &'a Attempt,
    cleanup: &'a str,
}

impl Row<'_> {
    /// One markdown row of the result table, on a line of its own that starts with `P5ROW`.
    fn print(&self) {
        let attempt = self.attempt;
        let test = thread::current().name().unwrap_or("?").to_owned();
        let log = attempt
            .log
            .as_ref()
            .map_or("not dispatched", Outcome::returned);
        let errors = [
            attempt
                .log
                .as_ref()
                .and_then(Outcome::error)
                .map(|error| format!("Log: {error}")),
            attempt
                .start
                .as_ref()
                .and_then(Outcome::error)
                .map(|error| format!("Start: {error}")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        let errors = if errors.is_empty() {
            "none".to_owned()
        } else {
            errors.join("; ")
        };
        eprintln!(
            "P5ROW | {} / {} | {}; or_service alone refuses: {}; the visualizer's library check alone refuses: {}; params are current UI: {} | {} | {} | {} | {} (before: {:?}) | {} | {:?} | {:?}, tap enabled {} | {:?} | {:?} | {} | {} | `{}` |",
            self.case,
            self.stage,
            self.precondition,
            attempt.or_service_refuses,
            attempt.library_check_refuses,
            attempt.ui_current,
            log,
            attempt
                .start
                .as_ref()
                .map_or("not dispatched", Outcome::returned),
            errors,
            attempt
                .new_error()
                .map_or("none".to_owned(), |error| format!("\"{error}\"")),
            attempt.error_before,
            attempt.running,
            attempt.inputs,
            attempt.consumer,
            attempt.tap_enabled,
            attempt.frame,
            attempt.refusal,
            attempt.refusal.not_reached(),
            self.cleanup,
            test,
        );
    }
}

fn open_library_name(node: &NodeContext) -> Result<&'static str> {
    Ok(match node.current_library()? {
        OpenLibrary::Closed => "Closed",
        OpenLibrary::Local => "Local",
        OpenLibrary::RunePeer {
            reconnecting: Some(_),
            ..
        } => "RunePeer(reconnecting)",
        OpenLibrary::RunePeer { link: Some(_), .. } => "RunePeer(linked)",
        OpenLibrary::RunePeer { .. } => "RunePeer(no link)",
        OpenLibrary::Service(_) => "Service",
    })
}

fn current_player_name(node: &NodeContext) -> Result<&'static str> {
    Ok(match node.current_player()? {
        CurrentPlayer::Local => "Local",
        CurrentPlayer::RunePeer {
            reconnecting: Some(_),
            ..
        } => "RunePeer(reconnecting)",
        CurrentPlayer::RunePeer { link: Some(_), .. } => "RunePeer(linked)",
        CurrentPlayer::RunePeer { .. } => "RunePeer(no link)",
        CurrentPlayer::ServicePlayer(_) => "ServicePlayer",
    })
}

/// The state a stage starts from, read from the node and the parameters and not assumed.
async fn precondition(ui: &GlobalParams) -> Result<String> {
    let node = &ui.node;
    let state = ui.player.lock().await.get_status().state;
    Ok(format!(
        "local library handle: {}; service open: {}; params library id: {}; open library: {}; current player: {} (inputs {:?}); this device's player: {state:?}; UI token cancelled: {}",
        if ui.library.is_some() { "some" } else { "none" },
        node.service_library_open(),
        if ui.library_id.is_some() {
            "some"
        } else {
            "none"
        },
        open_library_name(node)?,
        current_player_name(node)?,
        node.current_player()?.visualizer_inputs(),
        ui.main_token.is_cancelled(),
    ))
}

/// Where the consumer is, found by taking it and giving it straight back.
pub(super) fn consumer_state(
    tap: &playback::pcm_tap::PcmTap,
    held_by_probe: bool,
    running: bool,
) -> ConsumerState {
    match tap.take_consumer() {
        Some(consumer) => {
            tap.restore_consumer(consumer);
            ConsumerState::Free
        }
        None if held_by_probe => ConsumerState::HeldByProbe,
        None if running => ConsumerState::HeldByVisualizer,
        None => ConsumerState::Lost,
    }
}

/// Whether a running visualizer hands a snapshot to a listener set on the node's own instance.
/// The listener replaces the one the start handler set, which would write to the snapshot slot
/// every test of this process shares; the viewport request is what makes a visualizer that
/// stands still, because nothing plays, draw once more.
async fn first_frame(ui: &GlobalParams, width: u32) -> Result<Frame> {
    let visualizer = Arc::clone(ui.node.node_visualizer().visualizer());
    let frames = Arc::new(AtomicUsize::new(0));
    visualizer.set_frame_listener(Some(Arc::new({
        let frames = Arc::clone(&frames);
        move |_| {
            frames.fetch_add(1, Ordering::SeqCst);
        }
    })));
    dispatch_gui_request(
        ui,
        &SetVisualizerViewportRequest {
            width,
            height: 360,
            quality: 1.0,
            tier: VisualizerDeviceTier::T3,
            call_id: None,
        },
    )
    .await?
    .context("the viewport request")?;
    let seen = tokio_time::timeout(
        OBSERVE_DEADLINE,
        wait_until("a frame snapshot", || async {
            Ok((frames.load(Ordering::SeqCst) > 0).then_some(()))
        }),
    )
    .await;
    Ok(match seen {
        Ok(Ok(())) => Frame::Observed,
        Ok(Err(_)) | Err(_) => Frame::NotObserved,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    StartAlone,
    LogThenStart,
    LogAlone,
}

/// Dispatches the requests of `order` as the UI's listener does, with the consumer taken
/// beforehand if `hold_consumer`, and observes the node's visualizer before and after.
async fn attempt(ui: &Arc<GlobalParams>, order: Order, hold_consumer: bool) -> Result<Attempt> {
    static WIDTH: AtomicUsize = AtomicUsize::new(640);

    let node = &ui.node;
    let visualizer = Arc::clone(node.node_visualizer().visualizer());
    let tap = ui.player.lock().await.pcm_tap();
    let or_service_refuses = LocalLibrary::from_global(ui).or_service().is_err();
    let library_check_refuses = LocalLibrary::from_global(ui).for_visualizer().is_err();
    let ui_current = node
        .current_ui()
        .await
        .is_ok_and(|current| Arc::ptr_eq(&current, ui));
    // A dispatch on parameters the node has replaced would say nothing about its current UI.
    assert!(
        ui_current,
        "the node no longer gives these parameters as its current UI"
    );
    let error_before = visualizer.status().last_error;
    let held = if hold_consumer {
        Some(tap.take_consumer().context("the consumer to hold")?)
    } else {
        None
    };
    let log = if order == Order::StartAlone {
        None
    } else {
        Some(Outcome::of(
            &dispatch_gui_request(
                ui,
                &SetVisualizerLogRequest {
                    enabled: false,
                    call_id: None,
                },
            )
            .await,
        ))
    };
    let start = if order == Order::LogAlone {
        None
    } else {
        Some(Outcome::of(
            &dispatch_gui_request(
                ui,
                &StartVisualizerRequest {
                    fps: 30,
                    call_id: None,
                },
            )
            .await,
        ))
    };
    let status = visualizer.status();
    let consumer = consumer_state(&tap, held.is_some(), status.running);
    let tap_enabled = tap.is_enabled();
    if let Some(held) = held {
        tap.restore_consumer(held);
    }
    let frame = if status.running && start.is_some() {
        let width = u32::try_from(WIDTH.fetch_add(2, Ordering::SeqCst))?;
        first_frame(ui, width).await?
    } else {
        Frame::NotReached
    };
    let after = visualizer.status();
    let new_error = (after.last_error != error_before)
        .then_some(after.last_error.as_deref())
        .flatten();
    // Without a start the log request is the one judged: it is refused at the library check or
    // nowhere.
    let refusal = match (start.as_ref().or(log.as_ref()), new_error) {
        (Some(outcome), _) if outcome.is_no_library() && library_check_refuses => {
            Refusal::LibraryCheck
        }
        (Some(Outcome::Done), Some(TAP_IN_USE)) => Refusal::Consumer,
        (Some(Outcome::Done), None) if after.running || start.is_none() => Refusal::Nowhere,
        (Some(Outcome::Done), _) => Refusal::Start,
        _ => Refusal::Other,
    };
    Ok(Attempt {
        log,
        start,
        or_service_refuses,
        library_check_refuses,
        ui_current,
        error_before,
        error_after: after.last_error,
        running: after.running,
        inputs: after.inputs,
        consumer,
        tap_enabled,
        frame,
        refusal,
    })
}

/// The status and the stop a UI sends, and what is left afterwards, as the cleanup column.
pub(super) async fn status_then_stop(ui: &GlobalParams, running_before: bool) -> Result<String> {
    let status = dispatch_gui_request(ui, &VisualizerStatusRequest { call_id: None })
        .await?
        .context("the status response")?;
    assert_eq!(
        matches!(status.runtime, VisualizerRuntimeStatus::Running { .. }),
        running_before,
        "the status request disagrees with the visualizer: {:?}",
        status.runtime
    );
    let runtime = match status.runtime {
        VisualizerRuntimeStatus::NotRunningYet => "NotRunningYet",
        VisualizerRuntimeStatus::Stopped { .. } => "Stopped",
        VisualizerRuntimeStatus::Running { .. } => "Running",
    };
    let stopped =
        Outcome::of(&dispatch_gui_request(ui, &StopVisualizerRequest { call_id: None }).await);
    let visualizer = Arc::clone(ui.node.node_visualizer().visualizer());
    let tap = ui.player.lock().await.pcm_tap();
    let after = visualizer.status();
    let consumer = consumer_state(&tap, false, after.running);
    assert_eq!(stopped, Outcome::Done);
    assert!(!after.running);
    assert_eq!(consumer, ConsumerState::Free);
    assert!(!tap.is_enabled());
    Ok(format!(
        "Status: Ok({runtime}, inputs {:?}, last_error {:?}); Stop: {}; then running {}, consumer {consumer:?}, tap enabled {}",
        status.inputs,
        status.last_error,
        stopped.returned(),
        after.running,
        tap.is_enabled(),
    ))
}

/// One stage from the dispatches to its printed row. It leaves the visualizer stopped and the
/// consumer in the tap.
async fn stage(
    case: &str,
    name: &str,
    ui: &Arc<GlobalParams>,
    order: Order,
    hold_consumer: bool,
) -> Result<Attempt> {
    let precondition = precondition(ui).await?;
    let attempt = attempt(ui, order, hold_consumer).await?;
    let cleanup = status_then_stop(ui, attempt.running).await?;
    Row {
        case,
        stage: name,
        precondition: &precondition,
        attempt: &attempt,
        cleanup: &cleanup,
    }
    .print();
    Ok(attempt)
}

fn assert_running(attempt: &Attempt) {
    assert_eq!(attempt.start, Some(Outcome::Done));
    assert_eq!(attempt.error_after, None);
    assert!(attempt.running);
    assert_eq!(attempt.consumer, ConsumerState::HeldByVisualizer);
    assert_eq!(attempt.frame, Frame::Observed);
    assert_eq!(attempt.refusal, Refusal::Nowhere);
}

/// Started beside a library of this device or a service library: this device's tap feeds it.
fn assert_started(attempt: &Attempt) {
    assert!(!attempt.library_check_refuses);
    assert_running(attempt);
    assert!(attempt.tap_enabled);
}

/// Started under remote control: every other request about this device's data is still refused
/// there, and the tap of this device, which does not play, is not made to copy samples.
fn assert_started_under_remote_control(attempt: &Attempt) {
    assert!(attempt.or_service_refuses);
    assert!(!attempt.library_check_refuses);
    assert_running(attempt);
    assert!(!attempt.tap_enabled);
}

/// The start answers as if it had started, and only the status tells that it did not.
fn assert_tap_in_use(attempt: &Attempt) {
    assert_eq!(attempt.start, Some(Outcome::Done));
    assert_eq!(attempt.new_error(), Some(TAP_IN_USE));
    assert!(!attempt.running);
    assert_eq!(attempt.consumer, ConsumerState::HeldByProbe);
    assert_eq!(attempt.frame, Frame::NotReached);
    assert_eq!(attempt.refusal, Refusal::Consumer);
}

fn assert_refused_by_library_check(attempt: &Attempt) {
    assert!(attempt.or_service_refuses);
    assert!(attempt.library_check_refuses);
    for outcome in [&attempt.start, &attempt.log].into_iter().flatten() {
        assert!(outcome.is_no_library(), "{outcome:?}");
    }
    assert_eq!(attempt.new_error(), None);
    assert_eq!(attempt.frame, Frame::NotReached);
    assert_eq!(attempt.refusal, Refusal::LibraryCheck);
}

/// The four stages of a library whose start reaches the PCM tap: started alone, refused for a
/// consumer taken beforehand, started after the log request, and refused again on its own.
async fn consumer_stages(case: &str, ui: &Arc<GlobalParams>) -> Result<()> {
    let alone = stage(
        case,
        "Start alone, consumer free",
        ui,
        Order::StartAlone,
        false,
    )
    .await?;
    assert_started(&alone);

    let held = stage(
        case,
        "Log then Start, consumer taken beforehand",
        ui,
        Order::LogThenStart,
        true,
    )
    .await?;
    assert_eq!(held.log, Some(Outcome::Done));
    assert_eq!(held.error_before, None);
    assert_tap_in_use(&held);

    let after_log = stage(
        case,
        "Log then Start, consumer free",
        ui,
        Order::LogThenStart,
        false,
    )
    .await?;
    assert_eq!(after_log.log, Some(Outcome::Done));
    assert_eq!(after_log.error_before.as_deref(), Some(TAP_IN_USE));
    assert_started(&after_log);

    let held_alone = stage(
        case,
        "Start alone, consumer taken beforehand",
        ui,
        Order::StartAlone,
        true,
    )
    .await?;
    assert_eq!(held_alone.error_before, None);
    assert_tap_in_use(&held_alone);

    let log = stage(case, "Log alone", ui, Order::LogAlone, false).await?;
    assert_eq!(log.log, Some(Outcome::Done));
    assert_eq!(log.start, None);
    assert_eq!(log.new_error(), None);
    assert_eq!(log.refusal, Refusal::Nowhere);
    assert!(!log.running);
    Ok(())
}

/// The stages of remote control of another Rune device, whose handlers let the start through
/// without a library of this device: started alone, started after the log request, and the log
/// request on its own.
async fn remote_control_stages(case: &str, ui: &Arc<GlobalParams>) -> Result<()> {
    let alone = stage(case, "Start alone", ui, Order::StartAlone, false).await?;
    assert_started_under_remote_control(&alone);

    let after_log = stage(case, "Log then Start", ui, Order::LogThenStart, false).await?;
    assert_eq!(after_log.log, Some(Outcome::Done));
    assert_started_under_remote_control(&after_log);

    let log = stage(case, "Log alone", ui, Order::LogAlone, false).await?;
    assert_eq!(log.log, Some(Outcome::Done));
    assert_eq!(log.start, None);
    assert_eq!(log.new_error(), None);
    assert_eq!(log.refusal, Refusal::Nowhere);
    assert!(!log.running);
    assert!(!log.tap_enabled);
    assert_eq!(log.consumer, ConsumerState::Free);
    Ok(())
}

/// The stages of a UI with no library at all, whose handlers stop at the library check.
async fn refused_stages(case: &str, ui: &Arc<GlobalParams>) -> Result<()> {
    for (name, order) in [
        ("Start alone", Order::StartAlone),
        ("Log then Start", Order::LogThenStart),
        ("Log alone", Order::LogAlone),
    ] {
        let refused = stage(case, name, ui, order, false).await?;
        assert_eq!(refused.start.is_some(), order != Order::LogAlone);
        assert_eq!(refused.log.is_some(), order != Order::StartAlone);
        assert_refused_by_library_check(&refused);
        assert!(!refused.running);
        assert_eq!(refused.consumer, ConsumerState::Free);
    }
    Ok(())
}

/// Marks `f`'s library as the one the node has open. A fixture attaches its UI without it, and
/// the node then answers that no library is open.
pub(super) async fn open_local_catalog(f: &Fixture) -> Result<()> {
    let library_id = f.global_params.library_id.context("the local library id")?;
    let node = &f.global_params.node;
    node.set_open_local_catalog(None, library_id).await?;
    assert!(matches!(node.current_library()?, OpenLibrary::Local));
    Ok(())
}

/// Queues `name` enough times to outlast a probe and plays it on `f`'s own player.
pub(super) async fn play_local(f: &Fixture, ui: &GlobalParams, name: &str) -> Result<()> {
    let track = session_audio(f, name).await?;
    queue_session(f, &[track; 8]).await?;
    dispatch_gui_request(
        ui,
        &SwitchRequest {
            index: 0,
            expected_revision: None,
            call_id: None,
        },
    )
    .await?;
    wait_player(f, |status| status.state == PlayerPlaybackState::Playing).await?;
    Ok(())
}

/// Whether the playing player writes samples into its tap: the consumer is taken, watched and
/// given back, with the tap enabled only meanwhile.
pub(super) async fn samples_flow(ui: &GlobalParams) -> Result<bool> {
    let tap = ui.player.lock().await.pcm_tap();
    let consumer = tap.take_consumer().context("the consumer to watch")?;
    tap.set_enabled(true);
    let flowed = tokio_time::timeout(
        OBSERVE_DEADLINE,
        wait_until("samples in the tap", || async {
            Ok((consumer.slots() > 0).then_some(()))
        }),
    )
    .await;
    tap.set_enabled(false);
    tap.restore_consumer(consumer);
    Ok(matches!(flowed, Ok(Ok(()))))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn characterizes_visualizer_start_with_a_playing_local_library() -> Result<()> {
    let _turn = PROBE_TURN.lock().await;
    let dir = tempfile::tempdir()?;
    let f = fixture(dir.path()).await?;
    open_local_catalog(&f).await?;
    let node = f.global_params.node.clone();
    let ui = node.current_ui().await?;
    assert!(ui.library.is_some());
    assert!(!node.service_library_open());
    play_local(&f, &ui, "probe-local.ogg").await?;
    let flowing = samples_flow(&ui).await?;
    eprintln!("P5NOTE local library: samples reached the PCM tap while playing: {flowing}");
    assert!(flowing);

    consumer_stages("1 local library, playing", &ui).await?;
    assert_eq!(
        ui.player.lock().await.get_status().state,
        PlayerPlaybackState::Playing,
        "the track ended before the last stage"
    );

    node.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn characterizes_visualizer_start_with_a_service_library() -> Result<()> {
    let _turn = PROBE_TURN.lock().await;
    let dir = tempfile::tempdir()?;
    let f = fixture(dir.path()).await?;
    let node = f.global_params.node.clone();
    let (endpoint, _, _, _, _, server) = subsonic_hub_mock(false).await;
    let library_id = open_subsonic_library_here(&node, endpoint).await?;
    let ui = node.current_ui().await?;
    assert!(ui.library.is_none());
    assert!(node.service_library_open());
    assert_eq!(ui.library_id, Some(library_id));
    assert!(matches!(node.current_library()?, OpenLibrary::Service(_)));

    consumer_stages("3 service library, nothing playing", &ui).await?;

    server.abort();
    node.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn visualizer_starts_under_remote_control_without_a_local_library() -> Result<()> {
    use crate::messages::RealtimeFFT;

    let _turn = PROBE_TURN.lock().await;
    let f = step(
        "create the remote control fixture",
        Box::pin(ReconnectFixture::new(Duration::from_secs(10))),
    )
    .await?;
    let node = f.a.global_params.node.clone();
    let ui = node.current_ui().await?;
    assert!(Arc::ptr_eq(&ui, &f.remote));
    assert!(ui.library.is_none());
    assert!(!node.service_library_open());
    assert_eq!(ui.library_id, f.b.global_params.library_id);
    assert!(ui.library_id.is_some());
    assert!(matches!(
        node.current_library()?,
        OpenLibrary::RunePeer { link: Some(_), .. }
    ));
    assert!(matches!(
        node.current_player()?,
        CurrentPlayer::RunePeer { link: Some(_), .. }
    ));
    assert!(Arc::ptr_eq(&ui.player, &f.a.global_params.player));

    // The renderer plays, and its feed reaches this node's visualizer through the receive path
    // of the remote backend alone: the probe never hands the visualizer a feed message itself.
    let visualizer = Arc::clone(node.node_visualizer().visualizer());
    let renderer_session = f.b.global_params.node.session()?.session_id().await;
    dispatch_gui_request(&ui, &PlayRequest { call_id: None }).await?;
    wait_player(&f.b, |status| status.state == PlayerPlaybackState::Playing).await?;
    wait_until(
        "the renderer's playing status in the visualizer",
        || async {
            let reported = f
                .signals
                .decoded::<PlaybackStatus>("PlaybackStatus")
                .iter()
                .any(|status| {
                    status.session_id == renderer_session && status.state == PlaybackState::Playing
                });
            Ok((reported && visualizer.is_feed_playback()).then_some(()))
        },
    )
    .await?;
    let spectrum = tokio_time::timeout(
        SPECTRUM_DEADLINE,
        wait_until("a spectrum of the renderer", || async {
            Ok((!f.signals.decoded::<RealtimeFFT>("RealtimeFFT").is_empty()).then_some(()))
        }),
    )
    .await;
    let spectrum_arrived = matches!(spectrum, Ok(Ok(())));
    eprintln!(
        "P5NOTE remote control: feed through the real receive path: PlaybackStatus arrived and made the visualizer follow the feed (is_feed_playback {}); RealtimeFFT arrived within {SPECTRUM_DEADLINE:?}: {spectrum_arrived}; published visualizer inputs of the current player: {:?}; visualizer status inputs: {:?}",
        visualizer.is_feed_playback(),
        node.current_player()?.visualizer_inputs(),
        visualizer.status().inputs,
    );
    assert_eq!(
        node.current_player()?.visualizer_inputs(),
        VisualizerInputs::Full
    );

    remote_control_stages(
        "2 RunePeer remote control, no local library, renderer playing",
        &ui,
    )
    .await?;
    assert!(visualizer.is_feed_playback());

    // What the UI is told: sent through its request listener, the start runs the visualizer.
    let gui = start::<StartVisualizerRequest>(&ui);
    gui.send(StartVisualizerRequest {
        fps: 30,
        call_id: None,
    });
    // The status request tells a running visualizer only once its thread has named how its
    // frames reach the screen.
    wait_until("the visualizer to run", || async {
        let status = visualizer.status();
        Ok((status.running && status.transport.is_some()).then_some(()))
    })
    .await?;
    gui.stop().await;
    assert_eq!(visualizer.status().last_error, None);
    let cleanup = status_then_stop(&ui, true).await?;
    eprintln!("P5NOTE remote control: StartVisualizerRequest through the GUI listener: {cleanup}");

    f.shutdown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn characterizes_visualizer_start_while_a_hosted_track_plays() -> Result<()> {
    use crate::messages::VisualizerInputsChanged;

    let _turn = PROBE_TURN.lock().await;
    let dir = tempfile::tempdir()?;
    let (f, signals, _host, library_id) = hosted_fixture(dir.path()).await?;
    open_local_catalog(&f).await?;
    let node = f.global_params.node.clone();
    let ui = node.current_ui().await?;
    let hosted = PlayingItem::LibraryTrack {
        library_id,
        track: "1440".to_owned(),
    };
    ui.player.lock().await.add_to_playlist_with_sources(
        vec![(hosted.clone(), PlaybackSource::LibraryStream)],
        AddMode::AppendToEnd,
    );
    wait_player(&f, |status| status.playlist.len() == 1).await?;
    dispatch_gui_request(
        &ui,
        &SwitchRequest {
            index: 0,
            expected_revision: None,
            call_id: None,
        },
    )
    .await?;
    wait_player(&f, |status| {
        status.item.as_ref() == Some(&hosted)
            && status.state == PlayerPlaybackState::Playing
            && status.hosted_by.as_deref() == Some("host")
    })
    .await?;
    latest_signal(
        &signals,
        "VisualizerInputsChanged",
        |changed: &VisualizerInputsChanged| {
            changed.inputs == crate::messages::VisualizerInputs::None
        },
    )
    .await?;
    assert!(ui.library.is_some());
    assert!(matches!(node.current_player()?, CurrentPlayer::Local));
    assert_eq!(
        node.node_visualizer().visualizer().status().inputs,
        VisualizerInputs::None
    );

    // The start is not refused: it runs and hands out frames, with no input to draw from.
    let case = "4 hosted track playing on its host";
    let alone = stage(case, "Start alone", &ui, Order::StartAlone, false).await?;
    assert_started(&alone);
    assert_eq!(alone.inputs, VisualizerInputs::None);
    let after_log = stage(case, "Log then Start", &ui, Order::LogThenStart, false).await?;
    assert_eq!(after_log.log, Some(Outcome::Done));
    assert_started(&after_log);
    assert_eq!(after_log.inputs, VisualizerInputs::None);

    node.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn visualizer_starts_across_a_remote_disconnect_and_reconnect() -> Result<()> {
    let _turn = PROBE_TURN.lock().await;
    let f = step(
        "create the reconnect fixture",
        Box::pin(ReconnectFixture::new(Duration::from_secs(10))),
    )
    .await?;
    let node = f.a.global_params.node.clone();
    let ui = node.current_ui().await?;
    assert!(Arc::ptr_eq(&ui, &f.remote));
    assert!(ui.library.is_none());
    assert!(!node.service_library_open());

    remote_control_stages("5 RunePeer, connected (baseline)", &ui).await?;

    f.disconnect().await?;
    assert!(matches!(
        node.current_library()?,
        OpenLibrary::RunePeer {
            reconnecting: Some(_),
            ..
        }
    ));
    let reconnecting = node.current_ui().await?;
    assert!(Arc::ptr_eq(&reconnecting, &ui));
    // The handlers answer for this node alone, so the reconnect does not answer in their place,
    // and a link that is being restored still counts as remote control.
    remote_control_stages("5 RunePeer, reconnecting", &reconnecting).await?;
    assert!(matches!(
        node.current_library()?,
        OpenLibrary::RunePeer {
            reconnecting: Some(_),
            ..
        }
    ));

    f.signals.clear();
    f.b.manager
        .clone()
        .start(
            f.address,
            DiscoveryParams {
                device_info: info(&f.b).await?,
            },
            true,
        )
        .await?;
    let event: RemoteLibraryReconnected = f.wait_signal("RemoteLibraryReconnected").await?;
    assert_eq!(event.fingerprint, f.fingerprint);
    let renderer_session = f.b.global_params.node.session()?.session_id().await;
    let status: PlaybackStatus = f.wait_signal("PlaybackStatus").await?;
    assert_eq!(status.session_id, renderer_session);
    assert!(matches!(
        node.current_library()?,
        OpenLibrary::RunePeer {
            reconnecting: None,
            link: Some(_)
        }
    ));
    let reconnected = node.current_ui().await?;
    assert!(Arc::ptr_eq(&reconnected, &ui));
    assert!(reconnected.library.is_none());
    remote_control_stages("5 RunePeer, after reconnect", &reconnected).await?;

    f.shutdown().await
}

/// Without anything open the two handlers still refuse as before: here the remote library whose
/// link was lost for good, which leaves the UI with no library and no device to follow.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn characterizes_visualizer_start_refused_after_the_remote_link_is_lost_for_good()
-> Result<()> {
    let _turn = PROBE_TURN.lock().await;
    let f = step(
        "create the reconnect fixture",
        Box::pin(ReconnectFixture::new(Duration::from_millis(300))),
    )
    .await?;
    let node = f.a.global_params.node.clone();
    let ui = node.current_ui().await?;
    assert!(Arc::ptr_eq(&ui, &f.remote));

    f.b.manager.stop().await?;
    let _: RemoteConnectionLost = f.wait_signal("RemoteConnectionLost").await?;
    assert!(matches!(
        node.current_library()?,
        OpenLibrary::RunePeer {
            reconnecting: None,
            link: None
        }
    ));
    let lost = node.current_ui().await?;
    assert!(Arc::ptr_eq(&lost, &ui));
    assert!(lost.library.is_none());
    assert!(!node.service_library_open());
    refused_stages("7 RunePeer, link lost for good", &lost).await?;

    f.shutdown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn visualizer_starts_from_local_to_remote_control_and_back() -> Result<()> {
    let _turn = PROBE_TURN.lock().await;
    let a_dir = tempfile::tempdir()?;
    let b_dir = tempfile::tempdir()?;
    let a = fixture(a_dir.path()).await?;
    let b = fixture(b_dir.path()).await?;
    open_local_catalog(&a).await?;
    open_local_catalog(&b).await?;
    let node = a.global_params.node.clone();
    let local_library_id = a.global_params.library_id.context("local library id")?;
    let address = paired_full(&b, &a).await?;
    let fingerprint = info(&b).await?.fingerprint;
    a.global_params
        .cert_validator
        .read()
        .await
        .replace_hosts_for_fingerprint(&fingerprint, vec![format!("127.0.0.1:{}", address.port())])
        .await?;
    let case = "6 local, then remote control, then local";
    let visualizer = Arc::clone(node.node_visualizer().visualizer());
    let tap = a.global_params.player.lock().await.pcm_tap();

    // Local: the start takes the consumer, and the UI leaves for the remote library without
    // stopping it.
    let local = node.current_ui().await?;
    play_local(&a, &local, "probe-switch.ogg").await?;
    let precondition_local = precondition(&local).await?;
    let started = attempt(&local, Order::LogThenStart, false).await?;
    assert_eq!(started.log, Some(Outcome::Done));
    assert_started(&started);
    Row {
        case,
        stage: "local, Log then Start",
        precondition: &precondition_local,
        attempt: &started,
        cleanup: "none yet: left running for the switch",
    }
    .print();

    let remote = open_remote_control_record(node.clone(), &fingerprint).await?;
    assert!(remote.library.is_none());
    assert!(!node.service_library_open());
    assert!(matches!(
        node.current_library()?,
        OpenLibrary::RunePeer { link: Some(_), .. }
    ));
    let carried = visualizer.status();
    let carried_consumer = consumer_state(&tap, false, carried.running);
    eprintln!(
        "P5NOTE switch: after opening the remote library, the visualizer started for the local library: running {}, consumer {carried_consumer:?}, tap enabled {}, last_error {:?}, follows the feed {}",
        carried.running,
        tap.is_enabled(),
        carried.last_error,
        visualizer.is_feed_playback(),
    );
    assert!(carried.running);
    assert_eq!(carried_consumer, ConsumerState::HeldByVisualizer);

    // Remote: the start replaces the visualizer of the local stage. It takes the consumer again
    // and turns off the tap that stage left copying.
    let precondition_remote = precondition(&remote).await?;
    let replaced = attempt(&remote, Order::LogThenStart, false).await?;
    assert_eq!(replaced.error_before, None);
    assert!(replaced.or_service_refuses);
    assert!(!replaced.library_check_refuses);
    assert_eq!(replaced.log, Some(Outcome::Done));
    assert_running(&replaced);
    assert!(!replaced.tap_enabled);
    assert!(visualizer.is_feed_playback());
    let cleanup = status_then_stop(&remote, true).await?;
    Row {
        case,
        stage: "remote, Log then Start with the local stage's visualizer still running",
        precondition: &precondition_remote,
        attempt: &replaced,
        cleanup: &cleanup,
    }
    .print();

    // Remote, after the stop: a cold start, which runs without enabling the tap. It is left
    // running for the switch back.
    let precondition_cold = precondition(&remote).await?;
    let cold = attempt(&remote, Order::StartAlone, false).await?;
    assert_started_under_remote_control(&cold);
    Row {
        case,
        stage: "remote, Start alone after the stop",
        precondition: &precondition_cold,
        attempt: &cold,
        cleanup: "none yet: left running for the switch back",
    }
    .print();

    // Local again: the same record opens, the visualizer started under remote control runs on
    // with the tap still off, and a start takes the consumer again and enables the tap.
    let back = fixture_open_replica(&a, local_library_id).await?;
    let local_again = node.current_ui().await?;
    assert!(Arc::ptr_eq(&local_again, &back.global_params));
    assert!(local_again.library.is_some());
    assert!(matches!(node.current_library()?, OpenLibrary::Local));
    assert!(matches!(node.current_player()?, CurrentPlayer::Local));
    let carried_back = visualizer.status();
    eprintln!(
        "P5NOTE switch back: the visualizer started under remote control: running {}, consumer {:?}, tap enabled {}, follows the feed {}",
        carried_back.running,
        consumer_state(&tap, false, carried_back.running),
        tap.is_enabled(),
        visualizer.is_feed_playback(),
    );
    assert!(carried_back.running);
    assert!(!tap.is_enabled());
    let restarted = stage(
        case,
        "local again, Start alone with the remote stage's visualizer still running",
        &local_again,
        Order::StartAlone,
        false,
    )
    .await?;
    assert_started(&restarted);

    node.shutdown().await?;
    b.global_params.node.shutdown().await?;
    Ok(())
}
