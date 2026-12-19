//! A device that only remote-controls another Rune device starts its visualizer without a
//! library of its own: over two real paired nodes, the controlled one really playing, these
//! tests assert what the start, the stop and the log request do there, that the hub asks the
//! playing device for its spectrum by itself, and that the frames follow that device's feed.

use super::visualizer_remote_feed_probe::{
    COPIES, FEED_DEADLINE, FLOWING, Peers, Probe, Track, changing, demo_cover, open_remote,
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
