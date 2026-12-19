//! A device that only remote-controls another Rune device starts its visualizer without a
//! library of its own: over two real paired nodes, the controlled one really playing, these
//! tests assert what the start, the stop and the log request do there, that the hub asks the
//! playing device for its spectrum by itself, and that the frames follow that device's feed.

use super::visualizer_remote_feed_probe::{
    COPIES, FEED_DEADLINE, FLOWING, Marks, Peers, Probe, Track, changing, demo_cover, open_remote,
    play_remote, start_local_visualizer,
};
use super::visualizer_start_probe::{
    ConsumerState, OBSERVE_DEADLINE, Outcome, PROBE_TURN, SPECTRUM_DEADLINE, consumer_state,
};
use super::*;
use crate::messages::{
    PauseRequest, PlayRequest, SetRealtimeFFTEnabledRequest, SetVisualizerLogRequest,
    StartVisualizerRequest, StopVisualizerRequest,
};
use crate::utils::LocalLibrary;
use crate::visualizer::{RemoteSpectrumGate, resend_remote_spectrum};
use anyhow::ensure;
use database::connection::MainDbConnection;
use playback::player::PlaybackState as PlayerPlaybackState;

const TAP_IN_USE: &str = "The PCM tap is in use";

async fn start_visualizer(ui: &GlobalParams) -> Outcome {
    Outcome::of(
        &dispatch_gui_request(
            ui,
            &StartVisualizerRequest {
                fps: 30,
                call_id: None,
            },
        )
        .await,
    )
}

async fn stop_visualizer(ui: &GlobalParams) -> Outcome {
    Outcome::of(&dispatch_gui_request(ui, &StopVisualizerRequest { call_id: None }).await)
}

/// The controller's visualizer and this device's tap, as a start or a stop left them.
#[derive(Debug, PartialEq, Eq)]
struct Left {
    running: bool,
    last_error: Option<String>,
    consumer: ConsumerState,
    tap_enabled: bool,
}

async fn left(peers: &Peers) -> Left {
    let params = &peers.a.global_params;
    let status = params.node.node_visualizer().visualizer().status();
    let tap = params.player.lock().await.pcm_tap();
    Left {
        running: status.running,
        last_error: status.last_error,
        consumer: consumer_state(&tap, false, status.running),
        tap_enabled: tap.is_enabled(),
    }
}

/// Running on the feed alone: the consumer is held because a start needs an input, and the tap
/// of this device, which does not play, copies nothing.
fn fed_remotely() -> Left {
    Left {
        running: true,
        last_error: None,
        consumer: ConsumerState::HeldByVisualizer,
        tap_enabled: false,
    }
}

fn stopped() -> Left {
    Left {
        running: false,
        last_error: None,
        consumer: ConsumerState::Free,
        tap_enabled: false,
    }
}

/// Whether the UI is in remote control with no library of this device: every other request
/// about this device's data is refused there.
fn only_remote_control(ui: &GlobalParams) -> bool {
    ui.library.is_none()
        && LocalLibrary::from_global(ui).or_service().is_err()
        && LocalLibrary::from_global(ui).for_visualizer().is_ok()
}

async fn queued_track(peers: &Peers, file: &str) -> Result<[Track; 1]> {
    let tracks = [Track::new(&peers.b, "track 1", file, demo_cover()?).await?];
    queue_session(&peers.b, &[tracks[0].id; 2 * COPIES]).await?;
    Ok(tracks)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn visualizer_cold_start_under_remote_control_draws_the_playing_device_feed() -> Result<()> {
    let _turn = PROBE_TURN.lock().await;
    let peers = step("create the paired devices", Box::pin(Peers::new(false))).await?;
    let body = Box::pin(cold_start_draws_the_feed(&peers)).await;
    peers.finish(body).await
}

async fn cold_start_draws_the_feed(peers: &Peers) -> Result<()> {
    let node = peers.a.global_params.node.clone();
    let tracks = queued_track(peers, "start-one.ogg").await?;
    let before = Probe::new(peers, &tracks, false).await;
    let marks = before.marks();
    let ui = open_remote(peers).await?;
    ensure!(only_remote_control(&ui));
    play_remote(peers, &ui).await?;
    let (fed, arrived) = before
        .watch(&marks, FEED_DEADLINE, |seen| {
            seen.chart_of(&tracks[0]) && seen.covers_of(&tracks[0])
        })
        .await?;
    ensure!(arrived, "the chart and the covers did not come");
    // Nothing asked the playing device for its spectrum so far, and it produced none.
    ensure!(fed.produced.is_empty() && fed.spectra.is_empty());
    ensure!(left(peers).await == stopped());

    ensure!(start_visualizer(&ui).await == Outcome::Done);
    let started = left(peers).await;
    ensure!(started == fed_remotely(), "{started:?}");
    // The covers come with the feed: nothing binds them to a library of this device.
    ensure!(!node.node_visualizer().has_cover_source());

    // No viewport request and no spectrum request of a UI from here on: the playing device
    // produces its spectrum because the start asked it to, and the worker draws by itself.
    let probe = Probe::new(peers, &tracks, true).await;
    let marks = probe.marks();
    let (playing, follows) = probe
        .watch(&marks, FEED_DEADLINE, |seen| {
            seen.produced.len() >= FLOWING
                && seen.spectrum_arrives()
                && seen.frames_move()
                && seen
                    .frames
                    .last()
                    .is_some_and(|frame| frame.has_chart && frame.covers > 0)
        })
        .await?;
    ensure!(
        follows,
        "the frames do not follow the feed: produced {}, arrived {}, snapshots {}, last with a chart {:?}, covers {:?}",
        playing.produced.len(),
        playing.spectra.len(),
        playing.frames.len(),
        playing.frames.last().map(|frame| frame.has_chart),
        playing.frames.last().map(|frame| frame.covers),
    );
    // This device's own tap gives the picture nothing.
    ensure!(!changing(&playing.frame_waveforms()));
    ensure!(left(peers).await == fed_remotely());

    dispatch_gui_request(&ui, &PauseRequest { call_id: None }).await?;
    wait_player(&peers.b, |status| {
        status.state == PlayerPlaybackState::Paused
    })
    .await?;
    probe.quiet(true).await?;
    let marks = probe.marks();
    let paused = probe.window(&marks, SPECTRUM_DEADLINE).await?;
    ensure!(paused.produced.is_empty() && paused.spectra.is_empty());
    ensure!(
        paused.frames.is_empty(),
        "{} snapshots while paused",
        paused.frames.len()
    );

    ensure!(stop_visualizer(&ui).await == Outcome::Done);
    let after_stop = left(peers).await;
    ensure!(after_stop == stopped(), "{after_stop:?}");

    // The stop did not turn the spectrum off on the playing device, whose own UI may show it.
    let marks = probe.marks();
    play_remote(peers, &ui).await?;
    let (resumed, produces) = probe
        .watch(&marks, OBSERVE_DEADLINE, |seen| {
            seen.produced.len() >= FLOWING && seen.spectrum_arrives()
        })
        .await?;
    ensure!(
        produces,
        "the playing device stopped producing its spectrum: {} frames",
        resumed.produced.len()
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn visualizer_log_request_under_remote_control_writes_no_local_log() -> Result<()> {
    let _turn = PROBE_TURN.lock().await;
    let peers = step("create the paired devices", Box::pin(Peers::new(true))).await?;
    let body = Box::pin(log_request_writes_no_local_log(&peers)).await;
    // The log's target is one for the process: no later test finds this node's database in it.
    crate::visualizer_log::detach();
    peers.finish(body).await
}

async fn log_request(ui: &GlobalParams) -> Outcome {
    Outcome::of(
        &dispatch_gui_request(
            ui,
            &SetVisualizerLogRequest {
                enabled: false,
                call_id: None,
            },
        )
        .await,
    )
}

/// Whether the visualizer's log writes to `main_db` now.
fn logs_to(main_db: &Arc<MainDbConnection>) -> bool {
    crate::visualizer_log::target().is_some_and(|target| Arc::ptr_eq(&target, main_db))
}

async fn log_request_writes_no_local_log(peers: &Peers) -> Result<()> {
    let node = peers.a.global_params.node.clone();
    let local = node.current_ui().await?;
    let main_db = Arc::clone(&local.library.as_ref().context("the local library")?.main_db);

    // Beside this device's library the request attaches the log to that library's database.
    ensure!(log_request(&local).await == Outcome::Done);
    ensure!(logs_to(&main_db));

    // Under remote control it answers the same and detaches the log, as beside a service
    // library: what the visualizer reports from then on is written to no database here.
    let remote = open_remote(peers).await?;
    ensure!(only_remote_control(&remote));
    ensure!(logs_to(&main_db));
    let outcome = log_request(&remote).await;
    ensure!(outcome == Outcome::Done, "{outcome:?}");
    ensure!(crate::visualizer_log::target().is_none());
    ensure!(left(peers).await == stopped());

    // So does a start there, whose own log target is the same.
    crate::visualizer_log::write_to(Arc::clone(&main_db));
    ensure!(start_visualizer(&remote).await == Outcome::Done);
    ensure!(crate::visualizer_log::target().is_none());
    ensure!(stop_visualizer(&remote).await == Outcome::Done);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn visualizer_under_remote_control_asks_for_the_spectrum_whenever_the_link_comes_back()
-> Result<()> {
    let _turn = PROBE_TURN.lock().await;
    let peers = step("create the paired devices", Box::pin(Peers::new(false))).await?;
    let body = Box::pin(start_while_reconnecting(&peers)).await;
    peers.finish(body).await
}

async fn start_while_reconnecting(peers: &Peers) -> Result<()> {
    let node = peers.a.global_params.node.clone();
    let tracks = queued_track(peers, "start-reconnect.ogg")
        .await
        .context("queue the track")?;
    let before = Probe::new(peers, &tracks, false).await;
    let from_the_beginning = before.marks();
    let ui = open_remote(peers)
        .await
        .context("open the remote library")?;
    play_remote(peers, &ui).await.context("play")?;

    peers.disconnect().await.context("the first disconnect")?;
    ensure!(matches!(
        node.current_library()?,
        OpenLibrary::RunePeer {
            reconnecting: Some(_),
            ..
        }
    ));
    let current = node
        .current_ui()
        .await
        .context("the UI while reconnecting")?;
    ensure!(Arc::ptr_eq(&current, &ui));
    ensure!(only_remote_control(&ui));

    ensure!(start_visualizer(&ui).await == Outcome::Done);
    let started = left(peers).await;
    ensure!(started == fed_remotely(), "{started:?}");
    // The request could not leave, and the playing device, which was never asked, has produced
    // no spectrum.
    ensure!(node.node_visualizer().remote_spectrum_wanted());
    ensure!(matches!(
        node.current_library()?,
        OpenLibrary::RunePeer {
            reconnecting: Some(_),
            ..
        }
    ));
    ensure!(before.seen(&from_the_beginning)?.produced.is_empty());

    let probe = Probe::new(peers, &tracks, true).await;
    let marks = probe.marks();
    peers.reconnect().await.context("the first reconnect")?;
    let (back, follows) = probe
        .watch(&marks, FEED_DEADLINE, |seen| {
            seen.produced.len() >= FLOWING && seen.spectrum_arrives() && seen.frames_move()
        })
        .await?;
    ensure!(
        follows,
        "no spectrum after the reconnect: produced {}, arrived {}, snapshots {}",
        back.produced.len(),
        back.spectra.len(),
        back.frames.len(),
    );
    ensure!(left(peers).await == fed_remotely());

    // The switch is one flag on the playing device, and the last writer wins: turned off as the
    // spectrum bar of a UI does when it hides, here through this controller, it cuts the
    // spectrum of the running visualizer too, and nothing turns it on again by itself.
    let off = Outcome::of(
        &dispatch_gui_request(
            &ui,
            &SetRealtimeFFTEnabledRequest {
                enabled: false,
                call_id: None,
            },
        )
        .await,
    );
    ensure!(off == Outcome::Done, "{off:?}");
    probe.quiet(true).await.context("the spectrum to stop")?;
    let marks = probe.marks();
    let cut = probe.window(&marks, SPECTRUM_DEADLINE).await?;
    ensure!(cut.produced.is_empty() && cut.spectra.is_empty());
    ensure!(left(peers).await == fed_remotely());

    // A link that comes back asks again for the visualizer that still runs.
    peers.disconnect().await.context("the second disconnect")?;
    let marks = probe.marks();
    peers.reconnect().await.context("the second reconnect")?;
    let (again, follows) = probe
        .watch(&marks, FEED_DEADLINE, |seen| {
            seen.produced.len() >= FLOWING && seen.spectrum_arrives() && seen.frames_move()
        })
        .await?;
    ensure!(
        follows,
        "no spectrum after the second reconnect: produced {}, arrived {}",
        again.produced.len(),
        again.spectra.len(),
    );

    ensure!(stop_visualizer(&ui).await == Outcome::Done);
    ensure!(left(peers).await == stopped());
    ensure!(!node.node_visualizer().remote_spectrum_wanted());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn visualizer_starts_cleanly_across_local_and_remote_control() -> Result<()> {
    let _turn = PROBE_TURN.lock().await;
    let peers = step("create the paired devices", Box::pin(Peers::new(true))).await?;
    let body = Box::pin(starts_across_local_and_remote_control(&peers)).await;
    peers.finish(body).await
}

async fn starts_across_local_and_remote_control(peers: &Peers) -> Result<()> {
    let node = peers.a.global_params.node.clone();
    let visualizer = Arc::clone(node.node_visualizer().visualizer());
    let local_library_id = peers.a.global_params.library_id.context("library id")?;
    let tracks = queued_track(peers, "start-switch.ogg").await?;

    // Local, then remote control, a stop, and a cold start there.
    drop(start_local_visualizer(peers, &tracks, "start-local.ogg").await?);
    let remote = open_remote(peers).await?;
    ensure!(only_remote_control(&remote));
    ensure!(stop_visualizer(&remote).await == Outcome::Done);
    ensure!(left(peers).await == stopped());
    ensure!(start_visualizer(&remote).await == Outcome::Done);
    let cold = left(peers).await;
    ensure!(cold == fed_remotely(), "{cold:?}");
    // The library the local start bound finds no covers for this one.
    ensure!(!node.node_visualizer().has_cover_source());
    let probe = Probe::new(peers, &tracks, true).await;
    let marks = probe.marks();
    play_remote(peers, &remote).await?;
    let (_, follows) = probe
        .watch(&marks, FEED_DEADLINE, |seen| {
            seen.produced.len() >= FLOWING && seen.spectrum_arrives() && seen.frames_move()
        })
        .await?;
    ensure!(follows, "the frames do not follow the feed's spectrum");

    // A start over the one that runs, still under remote control.
    ensure!(start_visualizer(&remote).await == Outcome::Done);
    let again = left(peers).await;
    ensure!(again == fed_remotely(), "{again:?}");

    // Local again with that visualizer still running: a start takes the tap as any local one.
    let back = fixture_open_replica(&peers.a, local_library_id).await?;
    let local = node.current_ui().await?;
    ensure!(Arc::ptr_eq(&local, &back.global_params));
    ensure!(local.library.is_some());
    ensure!(matches!(node.current_library()?, OpenLibrary::Local));
    ensure!(matches!(node.current_player()?, CurrentPlayer::Local));
    let carried = left(peers).await;
    ensure!(carried == fed_remotely(), "{carried:?}");
    ensure!(start_visualizer(&local).await == Outcome::Done);
    let fed_locally = Left {
        running: true,
        last_error: None,
        consumer: ConsumerState::HeldByVisualizer,
        tap_enabled: true,
    };
    let restarted = left(peers).await;
    ensure!(restarted == fed_locally, "{restarted:?}");
    ensure!(node.node_visualizer().has_cover_source());
    ensure!(!node.node_visualizer().remote_spectrum_wanted());

    let probe = Probe::new(peers, &tracks, true).await;
    let marks = probe.marks();
    dispatch_gui_request(&local, &PlayRequest { call_id: None }).await?;
    wait_player(&peers.a, |status| {
        status.state == PlayerPlaybackState::Playing
    })
    .await?;
    let (local_playing, moves) = probe
        .watch(&marks, OBSERVE_DEADLINE, |seen| {
            seen.frames_move() && changing(&seen.frame_waveforms())
        })
        .await?;
    ensure!(
        moves,
        "this device's samples do not move the picture: {} snapshots",
        local_playing.frames.len()
    );
    ensure!(!visualizer.is_feed_playback());

    // And once more over the one that runs.
    ensure!(start_visualizer(&local).await == Outcome::Done);
    let once_more = left(peers).await;
    ensure!(once_more == fed_locally, "{once_more:?}");

    ensure!(stop_visualizer(&local).await == Outcome::Done);
    ensure!(left(peers).await == stopped());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn visualizer_cold_start_under_remote_control_reports_a_busy_consumer() -> Result<()> {
    let _turn = PROBE_TURN.lock().await;
    let peers = step("create the paired devices", Box::pin(Peers::new(false))).await?;
    let body = Box::pin(cold_start_reports_a_busy_consumer(&peers)).await;
    peers.finish(body).await
}

async fn cold_start_reports_a_busy_consumer(peers: &Peers) -> Result<()> {
    let node = peers.a.global_params.node.clone();
    let ui = open_remote(peers).await?;
    ensure!(only_remote_control(&ui));
    let tap = ui.player.lock().await.pcm_tap();

    let held = tap.take_consumer().context("the consumer to hold")?;
    let outcome = start_visualizer(&ui).await;
    let status = node.node_visualizer().visualizer().status();
    let wanted = node.node_visualizer().remote_spectrum_wanted();
    let enabled = tap.is_enabled();
    tap.restore_consumer(held);
    // The start answers as it does beside any other library, and only the status tells.
    ensure!(outcome == Outcome::Done, "{outcome:?}");
    ensure!(!status.running);
    ensure!(
        status.last_error.as_deref() == Some(TAP_IN_USE),
        "{:?}",
        status.last_error
    );
    ensure!(!enabled);
    // A start that did not happen asks the other device for nothing.
    ensure!(!wanted);

    // With the consumer back the same start runs, and clears the error.
    ensure!(start_visualizer(&ui).await == Outcome::Done);
    let started = left(peers).await;
    ensure!(started == fed_remotely(), "{started:?}");
    ensure!(stop_visualizer(&ui).await == Outcome::Done);
    ensure!(left(peers).await == stopped());
    Ok(())
}

/// How the next of the requests held at `gate` ended: whether it asked the playing device.
async fn request_ended(gate: &RemoteSpectrumGate) -> Result<bool> {
    tokio::time::timeout(OBSERVE_DEADLINE, gate.ended())
        .await
        .context("a held request did not end")?
}

/// Whether the playing device, which plays, produced no spectrum since `marks` and for
/// [`SPECTRUM_DEADLINE`] from now on: nothing asked it to.
async fn never_asked(peers: &Peers, probe: &Probe<'_>, marks: &Marks) -> Result<()> {
    let seen = probe.window(marks, SPECTRUM_DEADLINE).await?;
    ensure!(
        seen.produced.is_empty() && seen.spectra.is_empty(),
        "the playing device was asked for its spectrum: produced {}, arrived {}",
        seen.produced.len(),
        seen.spectra.len(),
    );
    let state = peers.b.global_params.player.lock().await.get_status().state;
    ensure!(
        state == PlayerPlaybackState::Playing,
        "the playing device stopped playing, and would have produced nothing anyway"
    );
    Ok(())
}

/// Whether the playing device produces its spectrum and the controller receives it. The probes
/// of these stages are made before the starts whose requests they watch, so they listen to no
/// frames, whose listener every start sets anew.
async fn spectrum_flows(probe: &Probe<'_>) -> Result<()> {
    let marks = probe.marks();
    let (seen, flows) = probe
        .watch(&marks, FEED_DEADLINE, |seen| {
            seen.produced.len() >= FLOWING && seen.spectrum_arrives()
        })
        .await?;
    ensure!(
        flows,
        "no spectrum: produced {}, arrived {}",
        seen.produced.len(),
        seen.spectra.len(),
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn visualizer_start_under_remote_control_does_not_wait_for_the_playing_device() -> Result<()>
{
    let _turn = PROBE_TURN.lock().await;
    let peers = step("create the paired devices", Box::pin(Peers::new(false))).await?;
    let body = Box::pin(start_does_not_wait(&peers)).await;
    peers.finish(body).await
}

async fn start_does_not_wait(peers: &Peers) -> Result<()> {
    let node = peers.a.global_params.node.clone();
    let tracks = queued_track(peers, "start-held.ogg").await?;
    let ui = open_remote(peers).await?;
    play_remote(peers, &ui).await?;
    let probe = Probe::new(peers, &tracks, false).await;
    let marks = probe.marks();

    // The request to the playing device is held as by a device that does not answer: the start
    // answers all the same.
    let gate = node.node_visualizer().gate_remote_spectrum();
    let outcome = tokio::time::timeout(OBSERVE_DEADLINE, start_visualizer(&ui))
        .await
        .context("the start waited for the playing device")?;
    ensure!(outcome == Outcome::Done, "{outcome:?}");
    let started = left(peers).await;
    ensure!(started == fed_remotely(), "{started:?}");
    ensure!(node.node_visualizer().remote_spectrum_wanted());

    // A stop before the request leaves withdraws it.
    ensure!(stop_visualizer(&ui).await == Outcome::Done);
    ensure!(left(peers).await == stopped());
    ensure!(!node.node_visualizer().remote_spectrum_wanted());
    gate.release(1);
    ensure!(!request_ended(&gate).await?);
    ensure!(!node.node_visualizer().remote_spectrum_wanted());
    never_asked(peers, &probe, &marks).await?;

    // The same request of a start that nothing withdrew does reach the playing device.
    ensure!(start_visualizer(&ui).await == Outcome::Done);
    gate.release(1);
    ensure!(request_ended(&gate).await?);
    spectrum_flows(&probe).await?;
    ensure!(stop_visualizer(&ui).await == Outcome::Done);
    ensure!(left(peers).await == stopped());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn visualizer_started_twice_under_remote_control_asks_for_the_last_start_only() -> Result<()>
{
    let _turn = PROBE_TURN.lock().await;
    let peers = step("create the paired devices", Box::pin(Peers::new(false))).await?;
    let body = Box::pin(two_starts_ask_once(&peers)).await;
    peers.finish(body).await
}

async fn two_starts_ask_once(peers: &Peers) -> Result<()> {
    let node = peers.a.global_params.node.clone();
    let tracks = queued_track(peers, "start-twice.ogg").await?;
    let ui = open_remote(peers).await?;
    play_remote(peers, &ui).await?;
    let probe = Probe::new(peers, &tracks, false).await;

    let gate = node.node_visualizer().gate_remote_spectrum();
    ensure!(start_visualizer(&ui).await == Outcome::Done);
    ensure!(start_visualizer(&ui).await == Outcome::Done);
    gate.release(2);
    let mut asked = [request_ended(&gate).await?, request_ended(&gate).await?];
    asked.sort_unstable();
    // The request of the first start found the second in its place and left nothing to send.
    ensure!(asked == [false, true], "{asked:?}");
    let twice = left(peers).await;
    ensure!(twice == fed_remotely(), "{twice:?}");
    ensure!(node.node_visualizer().remote_spectrum_wanted());
    spectrum_flows(&probe).await?;

    ensure!(stop_visualizer(&ui).await == Outcome::Done);
    ensure!(left(peers).await == stopped());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn visualizer_carried_to_a_local_library_no_longer_asks_for_the_spectrum() -> Result<()> {
    let _turn = PROBE_TURN.lock().await;
    let peers = step("create the paired devices", Box::pin(Peers::new(true))).await?;
    let body = Box::pin(carried_to_local_asks_no_more(&peers)).await;
    peers.finish(body).await
}

async fn carried_to_local_asks_no_more(peers: &Peers) -> Result<()> {
    let node = peers.a.global_params.node.clone();
    let local_library_id = peers.a.global_params.library_id.context("library id")?;
    let tracks = queued_track(peers, "start-carried.ogg").await?;
    let remote = open_remote(peers).await?;
    play_remote(peers, &remote).await?;
    let probe = Probe::new(peers, &tracks, false).await;
    let marks = probe.marks();

    let gate = node.node_visualizer().gate_remote_spectrum();
    ensure!(start_visualizer(&remote).await == Outcome::Done);
    ensure!(node.node_visualizer().remote_spectrum_wanted());

    // A library of this device opens before the request leaves: the feed ends, and with it
    // what the start wanted of the playing device.
    let back = fixture_open_replica(&peers.a, local_library_id).await?;
    ensure!(matches!(node.current_player()?, CurrentPlayer::Local));
    ensure!(!node.node_visualizer().remote_spectrum_wanted());
    gate.release(1);
    ensure!(!request_ended(&gate).await?);
    drop(back);

    // Under remote control again with that visualizer still running, a link that comes back is
    // not one of a start made for it.
    let again = open_remote(peers).await?;
    ensure!(node.node_visualizer().visualizer().status().running);
    ensure!(!node.node_visualizer().remote_spectrum_wanted());
    peers.disconnect().await.context("the disconnect")?;
    peers.reconnect().await.context("the reconnect")?;
    never_asked(peers, &probe, &marks).await?;

    // A start there does ask.
    ensure!(start_visualizer(&again).await == Outcome::Done);
    gate.release(1);
    ensure!(request_ended(&gate).await?);
    spectrum_flows(&probe).await?;
    ensure!(stop_visualizer(&again).await == Outcome::Done);
    ensure!(left(peers).await == stopped());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn visualizer_asks_again_only_the_device_it_was_started_for() -> Result<()> {
    let _turn = PROBE_TURN.lock().await;
    let peers = step("create the paired devices", Box::pin(Peers::new(false))).await?;
    let body = Box::pin(asks_again_only_its_device(&peers)).await;
    peers.finish(body).await
}

async fn asks_again_only_its_device(peers: &Peers) -> Result<()> {
    let node = peers.a.global_params.node.clone();
    let tracks = queued_track(peers, "start-resend.ogg").await?;
    let ui = open_remote(peers).await?;
    play_remote(peers, &ui).await?;
    let probe = Probe::new(peers, &tracks, false).await;
    let marks = probe.marks();

    // The request of the start stays held: only what a restored link sends can ask.
    let gate = node.node_visualizer().gate_remote_spectrum();
    ensure!(start_visualizer(&ui).await == Outcome::Done);
    let link = node.renderer_link()?.context("the link")?;

    // Wanted of another device, the link of this one asks for nothing when it is restored.
    node.node_visualizer()
        .want_remote_spectrum("another device".to_owned());
    resend_remote_spectrum(&node, &link).await;
    never_asked(peers, &probe, &marks).await?;

    // After a stop a link that comes back asks for nothing either.
    ensure!(stop_visualizer(&ui).await == Outcome::Done);
    ensure!(!node.node_visualizer().remote_spectrum_wanted());
    peers.disconnect().await.context("the disconnect")?;
    peers.reconnect().await.context("the reconnect")?;
    never_asked(peers, &probe, &marks).await?;
    ensure!(!node.node_visualizer().remote_spectrum_wanted());

    // Wanted of this device, its restored link does ask.
    ensure!(start_visualizer(&ui).await == Outcome::Done);
    let link = node.renderer_link()?.context("the restored link")?;
    resend_remote_spectrum(&node, &link).await;
    spectrum_flows(&probe).await?;
    ensure!(stop_visualizer(&ui).await == Outcome::Done);
    ensure!(left(peers).await == stopped());
    gate.release(2);
    ensure!(!request_ended(&gate).await?);
    ensure!(!request_ended(&gate).await?);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn visualizer_start_under_remote_control_drops_what_a_local_start_left() -> Result<()> {
    let _turn = PROBE_TURN.lock().await;
    let peers = step("create the paired devices", Box::pin(Peers::new(true))).await?;
    let body = Box::pin(start_drops_what_a_local_start_left(&peers)).await;
    peers.finish(body).await
}

async fn start_drops_what_a_local_start_left(peers: &Peers) -> Result<()> {
    let node = peers.a.global_params.node.clone();
    let tracks = queued_track(peers, "start-over.ogg").await?;

    drop(start_local_visualizer(peers, &tracks, "start-over-local.ogg").await?);
    ensure!(node.node_visualizer().has_cover_source());
    let remote = open_remote(peers).await?;
    let carried = left(peers).await;
    ensure!(carried.running && carried.tap_enabled, "{carried:?}");

    // A start over the visualizer the local library left running: this device's tap copies no
    // more samples, and its library finds no more covers.
    ensure!(start_visualizer(&remote).await == Outcome::Done);
    let over = left(peers).await;
    ensure!(over == fed_remotely(), "{over:?}");
    ensure!(!node.node_visualizer().has_cover_source());

    ensure!(stop_visualizer(&remote).await == Outcome::Done);
    ensure!(left(peers).await == stopped());
    Ok(())
}
