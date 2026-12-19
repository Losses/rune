//! Characterization probes of which visualizer inputs a device receives from the Rune device it
//! remote-controls, and of what a visualizer that runs on the controlling device does with them.
//! Each asserts what the hub does today, so that a change of it shows up here; none of them says
//! that the behaviour is wanted. Every probed stage prints one `FEEDROW` line (see
//! [`Probe::row`]) with everything it observed. No probe here starts a visualizer under remote
//! control: `visualizer_remote_start` does, and with it the hub asks for the spectrum itself.

use super::visualizer_start_probe::{
    ConsumerState, OBSERVE_DEADLINE, Outcome, PROBE_TURN, SPECTRUM_DEADLINE, consumer_state,
    open_local_catalog, play_local, samples_flow, status_then_stop,
};
use super::*;
use crate::messages::{
    PauseRequest, PlayRequest, PlayingItemRef, RealtimeFFT, SetRealtimeFFTEnabledRequest,
    SetVisualizerLogRequest, StartVisualizerRequest, StopVisualizerRequest, VisualizerFeedChart,
    VisualizerFeedCovers,
};
use anyhow::ensure;
use playback::player::PlaybackState as PlayerPlaybackState;
use std::sync::PoisonError;
use visualizer::FrameSnapshot;

/// How long a probe waits for the chart and the covers of a track, which the playing device
/// analyses and reads before it sends them.
pub(super) const FEED_DEADLINE: Duration = Duration::from_secs(30);
/// How long the feed must have stood still before a window that expects nothing begins, so that
/// a message already on its way is not counted in it.
const QUIET: Duration = Duration::from_millis(500);
/// How long the controller keeps trying to reconnect: longer than every stage that watches it
/// meanwhile.
pub(super) const RECONNECT_DEADLINE: Duration = Duration::from_secs(60);
/// How many spectrum frames or frame snapshots a stage waits for before it says that they keep
/// coming: about a second of a feed that plays.
pub(super) const FLOWING: usize = 20;
/// How often a track is queued, so that it outlasts the stages that watch it play.
pub(super) const COPIES: usize = 12;

fn locked<T>(mutex: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The controlling device `a`, whose UI signals are recorded, and the device `b` it controls.
pub(super) struct Peers {
    pub(super) a: Fixture,
    pub(super) b: Fixture,
    pub(super) signals: Arc<RecordedSignals>,
    pub(super) address: SocketAddr,
    pub(super) fingerprint: String,
    pub(super) _directories: [TempDir; 2],
}

impl Peers {
    /// Two paired nodes, `b` with its library open. `a` opens its own when `a_local` says so,
    /// as a device that plays before it turns to remote control has.
    pub(super) async fn new(a_local: bool) -> Result<Self> {
        let directories = [tempfile::tempdir()?, tempfile::tempdir()?];
        let signals = Arc::new(RecordedSignals::default());
        let a = fixture_with_reconnect_config(
            directories[0].path(),
            Uuid::new_v4(),
            Duration::from_secs(300),
            signals.clone(),
            reconnect_config(RECONNECT_DEADLINE),
        )
        .await?;
        let b = match fixture(directories[1].path()).await {
            Ok(b) => b,
            Err(error) => {
                a.global_params.node.shutdown().await?;
                return Err(error);
            }
        };
        match Self::pair(&a, &b, a_local).await {
            Ok((address, fingerprint)) => Ok(Self {
                a,
                b,
                signals,
                address,
                fingerprint,
                _directories: directories,
            }),
            Err(error) => {
                a.global_params.node.shutdown().await?;
                b.global_params.node.shutdown().await?;
                Err(error)
            }
        }
    }

    async fn pair(a: &Fixture, b: &Fixture, a_local: bool) -> Result<(SocketAddr, String)> {
        if a_local {
            open_local_catalog(a).await?;
        }
        open_local_catalog(b).await?;
        let address = paired_full(b, a).await?;
        a.stop_worker().await?;
        b.stop_worker().await?;
        let fingerprint = info(b).await?.fingerprint;
        a.global_params
            .cert_validator
            .read()
            .await
            .replace_hosts_for_fingerprint(
                &fingerprint,
                vec![format!("127.0.0.1:{}", address.port())],
            )
            .await?;
        Ok((address, fingerprint))
    }

    /// How many signals the controller's UI was sent so far.
    pub(super) fn mark(&self) -> usize {
        locked(&self.signals.0).len()
    }

    fn sent_since(&self, mark: usize, name: &str) -> bool {
        locked(&self.signals.0)
            .iter()
            .skip(mark)
            .any(|(signal, _)| signal == name)
    }

    /// Stops the controlled device's server, which goes on playing, and waits for the
    /// controller to notice.
    pub(super) async fn disconnect(&self) -> Result<()> {
        let mark = self.mark();
        self.b.manager.stop().await?;
        wait_until("the controller to start reconnecting", || async {
            Ok(self
                .sent_since(mark, "RemoteLibraryReconnecting")
                .then_some(()))
        })
        .await
    }

    pub(super) async fn reconnect(&self) -> Result<()> {
        let mark = self.mark();
        self.b
            .manager
            .clone()
            .start(
                self.address,
                DiscoveryParams {
                    device_info: info(&self.b).await?,
                },
                true,
            )
            .await?;
        wait_until("the controller to reconnect", || async {
            Ok(self
                .sent_since(mark, "RemoteLibraryReconnected")
                .then_some(()))
        })
        .await
    }

    async fn shutdown(&self) -> Result<()> {
        let a = self.a.global_params.node.shutdown().await;
        let b = self.b.global_params.node.shutdown().await;
        a.and(b)
    }

    /// Ends a probe: the visualizer of the controller is stopped and both nodes shut down,
    /// whatever the probe's body returned.
    pub(super) async fn finish(&self, body: Result<()>) -> Result<()> {
        let node = &self.a.global_params.node;
        let stopped = match node.current_ui().await {
            Ok(ui) => dispatch_gui_request(&ui, &StopVisualizerRequest { call_id: None })
                .await
                .map(|_| ()),
            // The node holds its UI weakly. The request listeners that keep a UI alive in the
            // app end here as soon as any other test of the process starts listeners of its
            // own, so the UI may be gone with the body that held it: stop without one then.
            Err(_) => {
                let tap = self.a.global_params.player.lock().await.pcm_tap();
                let visualizer = node.node_visualizer().visualizer();
                tap.set_enabled(false);
                visualizer.set_frame_listener(None);
                visualizer.set_covers_listener(None);
                if let Some(input) = visualizer.stop() {
                    tap.restore_consumer(input.consumer);
                }
                Ok(())
            }
        };
        let down = self.shutdown().await;
        body.and(stopped.context("stop the visualizer when the probe ends"))
            .and(down.context("shut the devices down"))
    }
}

/// A track of the controlled device's library, with cover art of its own.
pub(super) struct Track {
    pub(super) name: &'static str,
    pub(super) id: i32,
    pub(super) item: PlayingItemRef,
    pub(super) playing: PlayingItem,
    pub(super) cover: Vec<u8>,
}

impl Track {
    pub(super) async fn new(
        b: &Fixture,
        name: &'static str,
        file: &str,
        cover: Vec<u8>,
    ) -> Result<Self> {
        let id = session_audio(b, file).await?;
        attach_test_cover(b, id, &cover).await?;
        let item = library_track_for_id(b, id).await?;
        Ok(Self {
            name,
            id,
            item: item.into(),
            playing: PlayingItem::from(item),
            cover,
        })
    }
}

pub(super) fn demo_cover() -> Result<Vec<u8>> {
    Ok(fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/demo_cover.webp"),
    )?)
}

/// The spectrum frames the controlled device's player produces, read from a subscription of the
/// test's own beside the one its session holds.
pub(super) struct Produced {
    pub(super) frames: Arc<StdMutex<Vec<Vec<f32>>>>,
    pub(super) task: JoinHandle<()>,
}

impl Produced {
    pub(super) async fn of(b: &Fixture) -> Self {
        let receiver = b.global_params.player.lock().await.subscribe_realtime_fft();
        let frames = Arc::new(StdMutex::new(Vec::new()));
        let task = tokio::spawn({
            let frames = Arc::clone(&frames);
            async move {
                while let Ok(frame) = receiver.recv().await {
                    locked(&frames).push(frame);
                }
            }
        });
        Self { frames, task }
    }
}

impl Drop for Produced {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// What a cover payload of the controller's visualizer held.
#[derive(Clone)]
pub(super) struct CoverNote {
    pub(super) playing: Option<Vec<u8>>,
    pub(super) random: usize,
}

/// What a frame snapshot of the controller's visualizer held.
#[derive(Clone)]
pub(super) struct FrameNote {
    pub(super) scene: String,
    pub(super) song_time: f32,
    /// Whether the frame was drawn with a chart of the song.
    pub(super) has_chart: bool,
    pub(super) covers: u32,
    pub(super) spectrum: Vec<f32>,
    /// The newest samples the worker read from this device's own tap: nothing in the feed
    /// stands in for them.
    pub(super) waveform: Vec<f32>,
}

impl FrameNote {
    fn of(snapshot: &FrameSnapshot) -> Self {
        Self {
            scene: if snapshot.is_cover_wall {
                format!("{} (cover wall)", snapshot.scene_name)
            } else {
                snapshot.scene_name.clone()
            },
            song_time: snapshot.song_time,
            has_chart: snapshot.music.has_chart != 0,
            covers: snapshot.covers_count,
            spectrum: snapshot.spectrum.clone(),
            waveform: snapshot.waveform.clone(),
        }
    }
}

pub(super) fn non_zero(spectra: &[&[f32]]) -> bool {
    spectra
        .iter()
        .any(|spectrum| spectrum.iter().any(|value| *value > f32::EPSILON))
}

pub(super) fn changing(spectra: &[&[f32]]) -> bool {
    spectra.windows(2).any(|pair| pair[0] != pair[1])
}

fn slices(spectra: &[Vec<f32>]) -> Vec<&[f32]> {
    spectra.iter().map(Vec::as_slice).collect()
}

/// Where a stage begins in everything a probe records.
pub(super) struct Marks {
    pub(super) wire: usize,
    pub(super) produced: usize,
    pub(super) payloads: usize,
    pub(super) frames: usize,
}

/// Everything recorded since the marks of a stage.
pub(super) struct Seen {
    /// The controlled device's reports that reached the controller's UI.
    pub(super) statuses: Vec<PlaybackStatus>,
    /// The `RealtimeFFT` values that reached the controller's UI.
    pub(super) spectra: Vec<Vec<f32>>,
    /// The items of the `VisualizerFeedChart`s that reached the controller's UI and decode.
    pub(super) charts: Vec<PlayingItemRef>,
    pub(super) covers: Vec<VisualizerFeedCovers>,
    /// The spectrum frames the controlled device's player produced.
    pub(super) produced: Vec<Vec<f32>>,
    /// The cover payloads the controller's visualizer handed to its listener.
    pub(super) payloads: Vec<CoverNote>,
    /// The frame snapshots the controller's visualizer handed to its listener.
    pub(super) frames: Vec<FrameNote>,
}

impl Seen {
    pub(super) fn spectrum_arrives(&self) -> bool {
        let spectra = slices(&self.spectra);
        spectra.len() >= FLOWING && non_zero(&spectra) && changing(&spectra)
    }

    pub(super) fn chart_of(&self, track: &Track) -> bool {
        self.charts.contains(&track.item)
    }

    pub(super) fn covers_of(&self, track: &Track) -> bool {
        self.covers.iter().any(|covers| covers.item == track.item)
    }

    pub(super) fn frame_spectra(&self) -> Vec<&[f32]> {
        self.frames
            .iter()
            .map(|frame| frame.spectrum.as_slice())
            .collect()
    }

    pub(super) fn frame_waveforms(&self) -> Vec<&[f32]> {
        self.frames
            .iter()
            .map(|frame| frame.waveform.as_slice())
            .collect()
    }

    /// Whether snapshots keep coming with a spectrum that moves, as one fed by audio does.
    pub(super) fn frames_move(&self) -> bool {
        let spectra = self.frame_spectra();
        spectra.len() >= FLOWING && non_zero(&spectra) && changing(&spectra)
    }

    /// Whether snapshots keep coming with one spectrum that never moves: the last one the
    /// visualizer was given, drawn on. Whether it is silence depends on where the music was.
    fn frames_keep_one_spectrum(&self) -> bool {
        let spectra = self.frame_spectra();
        spectra.len() >= FLOWING && !changing(&spectra)
    }
}

/// The recorders of one probe: the controller's UI signals, the controlled device's spectrum
/// frames, and the listeners on the controller's own visualizer.
pub(super) struct Probe<'a> {
    pub(super) peers: &'a Peers,
    pub(super) tracks: &'a [Track],
    pub(super) produced: Produced,
    pub(super) payloads: Arc<StdMutex<Vec<CoverNote>>>,
    /// The frame snapshots, if the probe has a visualizer running on the controller.
    pub(super) frames: Option<Arc<StdMutex<Vec<FrameNote>>>>,
}

impl<'a> Probe<'a> {
    /// Sets the listeners on the controller's visualizer in place of the ones a start set, which
    /// write to the snapshot and cover slots every test of this process shares. The frame
    /// listener is set only `with_frames`, for a visualizer that runs.
    pub(super) async fn new(peers: &'a Peers, tracks: &'a [Track], with_frames: bool) -> Self {
        let visualizer = Arc::clone(peers.a.global_params.node.node_visualizer().visualizer());
        let payloads = Arc::new(StdMutex::new(Vec::new()));
        visualizer.set_covers_listener(Some(Arc::new({
            let payloads = Arc::clone(&payloads);
            move |payload| {
                locked(&payloads).push(CoverNote {
                    playing: payload.playing_cover,
                    random: payload.covers.len(),
                });
            }
        })));
        let frames = with_frames.then(|| {
            let frames = Arc::new(StdMutex::new(Vec::new()));
            visualizer.set_frame_listener(Some(Arc::new({
                let frames = Arc::clone(&frames);
                move |snapshot| locked(&frames).push(FrameNote::of(&snapshot))
            })));
            frames
        });
        Self {
            peers,
            tracks,
            produced: Produced::of(&peers.b).await,
            payloads,
            frames,
        }
    }

    pub(super) fn marks(&self) -> Marks {
        Marks {
            wire: self.peers.mark(),
            produced: locked(&self.produced.frames).len(),
            payloads: locked(&self.payloads).len(),
            frames: self
                .frames
                .as_ref()
                .map_or(0, |frames| locked(frames).len()),
        }
    }

    pub(super) fn seen(&self, marks: &Marks) -> Result<Seen> {
        let mut seen = Seen {
            statuses: Vec::new(),
            spectra: Vec::new(),
            charts: Vec::new(),
            covers: Vec::new(),
            produced: locked(&self.produced.frames)
                .iter()
                .skip(marks.produced)
                .cloned()
                .collect(),
            payloads: locked(&self.payloads)
                .iter()
                .skip(marks.payloads)
                .cloned()
                .collect(),
            frames: self.frames.as_ref().map_or_else(Vec::new, |frames| {
                locked(frames).iter().skip(marks.frames).cloned().collect()
            }),
        };
        for (name, payload) in locked(&self.peers.signals.0).iter().skip(marks.wire) {
            match name.as_str() {
                "PlaybackStatus" => seen.statuses.push(rinf::deserialize(payload)?),
                "RealtimeFFT" => seen
                    .spectra
                    .push(rinf::deserialize::<RealtimeFFT>(payload)?.value),
                "VisualizerFeedChart" => {
                    let chart: VisualizerFeedChart = rinf::deserialize(payload)?;
                    Chart::decode(&chart.chart)?;
                    seen.charts.push(chart.item);
                }
                "VisualizerFeedCovers" => seen.covers.push(rinf::deserialize(payload)?),
                _ => {}
            }
        }
        Ok(seen)
    }

    /// Reads what came since `marks` until `done` says so or `window` has passed, whichever is
    /// first, and tells which it was. With a `done` that never holds this is a bounded window
    /// for something that may not come at all.
    pub(super) async fn watch(
        &self,
        marks: &Marks,
        window: Duration,
        done: impl Fn(&Seen) -> bool,
    ) -> Result<(Seen, bool)> {
        let end = Instant::now() + window;
        loop {
            let seen = self.seen(marks)?;
            if done(&seen) {
                return Ok((seen, true));
            }
            if Instant::now() >= end {
                return Ok((seen, false));
            }
            sleep(Duration::from_millis(20)).await;
        }
    }

    /// The whole of `window`, for a stage in which something is expected not to come.
    pub(super) async fn window(&self, marks: &Marks, window: Duration) -> Result<Seen> {
        Ok(self.watch(marks, window, |_| false).await?.0)
    }

    /// Waits until no spectrum has reached the controller's UI for [`QUIET`], and, if
    /// `production_too`, until the controlled device has produced none for as long either.
    pub(super) async fn quiet(&self, production_too: bool) -> Result<()> {
        let count = || {
            let arrived = locked(&self.peers.signals.0)
                .iter()
                .filter(|(name, _)| name == "RealtimeFFT")
                .count();
            let produced = if production_too {
                locked(&self.produced.frames).len()
            } else {
                0
            };
            arrived + produced
        };
        let mut last = (count(), Instant::now());
        wait_until("the spectrum feed to stand still", || {
            let now = count();
            if now != last.0 {
                last = (now, Instant::now());
            }
            let still = last.1.elapsed() >= QUIET;
            async move { Ok(still.then_some(())) }
        })
        .await
    }

    fn track_name(&self, item: &PlayingItemRef) -> &'static str {
        self.tracks
            .iter()
            .find(|track| &track.item == item)
            .map_or("another item", |track| track.name)
    }

    fn cover_name(&self, bytes: Option<&[u8]>) -> String {
        match bytes {
            None => "none".to_owned(),
            Some(bytes) => self
                .tracks
                .iter()
                .find(|track| track.cover == bytes)
                .map_or("other bytes".to_owned(), |track| {
                    format!("cover of {}", track.name)
                }),
        }
    }

    /// One markdown row of the result table, on a line of its own that starts with `FEEDROW`.
    /// `window` is how long the stage watched for what it did not see.
    async fn row(
        &self,
        case: &str,
        stage: &str,
        seen: &Seen,
        window: Duration,
        start: &str,
    ) -> Result<()> {
        let observed = |count: usize| {
            if count > 0 {
                "observed".to_owned()
            } else {
                format!("not observed within {}s", window.as_secs())
            }
        };
        let node = &self.peers.a.global_params.node;
        let visualizer = node.node_visualizer().visualizer();
        let status = visualizer.status();
        let playing_side = self.peers.b.global_params.player.lock().await.get_status();
        let reports = seen
            .statuses
            .iter()
            .map(|status| format!("{:?}", status.state))
            .fold(Vec::<String>::new(), |mut states, state| {
                if states.last() != Some(&state) {
                    states.push(state);
                }
                states
            });
        let spectra = slices(&seen.spectra);
        let charts = seen
            .charts
            .iter()
            .map(|item| self.track_name(item))
            .collect::<Vec<_>>();
        let covers = seen
            .covers
            .iter()
            .map(|covers| {
                format!(
                    "{} (playing: {}, random: {})",
                    self.track_name(&covers.item),
                    self.cover_name(covers.playing.as_deref()),
                    covers.random.len()
                )
            })
            .collect::<Vec<_>>();
        let payloads = seen
            .payloads
            .iter()
            .map(|payload| {
                format!(
                    "{}+{}",
                    self.cover_name(payload.playing.as_deref()),
                    payload.random
                )
            })
            .collect::<Vec<_>>();
        let (inside, frames) = if self.frames.is_some() {
            let spectra = seen.frame_spectra();
            let frames = match (seen.frames.first(), seen.frames.last()) {
                (Some(first), Some(last)) => format!(
                    "{} new snapshots (observed); scene {}; song time {:.1}s to {:.1}s; spectrum non-zero {}, changing {}; waveform of this device's tap non-zero {}, changing {}; drawn with a chart: {} of {}; covers_count {}",
                    seen.frames.len(),
                    last.scene,
                    first.song_time,
                    last.song_time,
                    non_zero(&spectra),
                    changing(&spectra),
                    non_zero(&seen.frame_waveforms()),
                    changing(&seen.frame_waveforms()),
                    seen.frames.iter().filter(|frame| frame.has_chart).count(),
                    seen.frames.len(),
                    last.covers,
                ),
                _ => format!("no new snapshot ({})", observed(0)),
            };
            ("chart and spectrum in it: see the frames", frames)
        } else {
            (
                "chart and spectrum in it: not determined (nothing reads them while it is stopped)",
                "none: no visualizer runs".to_owned(),
            )
        };
        eprintln!(
            "FEEDROW | {case} / {stage} | player {:?}; spectrum frames produced: {} ({}) | reports: [{}]; RealtimeFFT: {} ({}), non-zero {}, changing {} | {} ({}): [{}] | {} ({}): [{}] | feed playback {}; running {}; inputs {:?} (current player publishes {:?}); cover payloads: [{}]; {inside} | {frames} | {start} | `{}` |",
            playing_side.state,
            seen.produced.len(),
            observed(seen.produced.len()),
            reports.join(", "),
            spectra.len(),
            observed(spectra.len()),
            non_zero(&spectra),
            changing(&spectra),
            charts.len(),
            observed(charts.len()),
            charts.join(", "),
            covers.len(),
            observed(covers.len()),
            covers.join("; "),
            visualizer.is_feed_playback(),
            status.running,
            status.inputs,
            node.current_player()?.visualizer_inputs(),
            payloads.join(", "),
            thread::current().name().unwrap_or("?"),
        );
        Ok(())
    }
}

/// Opens the controlled device's library on the controller and checks that it is remote control
/// with no library of this device behind it.
pub(super) async fn open_remote(peers: &Peers) -> Result<Arc<GlobalParams>> {
    let node = peers.a.global_params.node.clone();
    let ui = open_remote_control_record(node.clone(), &peers.fingerprint).await?;
    ensure!(ui.library.is_none());
    ensure!(!node.service_library_open());
    ensure!(ui.library_id == peers.b.global_params.library_id);
    ensure!(matches!(
        node.current_library()?,
        OpenLibrary::RunePeer { link: Some(_), .. }
    ));
    ensure!(matches!(
        node.current_player()?,
        CurrentPlayer::RunePeer { link: Some(_), .. }
    ));
    ensure!(Arc::ptr_eq(&ui.player, &peers.a.global_params.player));
    Ok(ui)
}

/// Plays on the controlled device through the controller's UI and waits until its player plays,
/// its tap carries samples, and its playing report has reached the controller's visualizer
/// through the receive path of the remote backend alone.
pub(super) async fn play_remote(peers: &Peers, ui: &GlobalParams) -> Result<()> {
    let mark = peers.mark();
    dispatch_gui_request(ui, &PlayRequest { call_id: None }).await?;
    wait_player(&peers.b, |status| {
        status.state == PlayerPlaybackState::Playing
    })
    .await?;
    ensure!(
        samples_flow(&peers.b.global_params).await?,
        "the controlled device plays without samples in its tap"
    );
    let session = peers.b.global_params.node.session()?.session_id().await;
    let visualizer = Arc::clone(peers.a.global_params.node.node_visualizer().visualizer());
    wait_until("the playing report in the controller", || async {
        let reported = locked(&peers.signals.0)
            .iter()
            .skip(mark)
            .filter(|(name, _)| name == "PlaybackStatus")
            .filter_map(|(_, payload)| rinf::deserialize::<PlaybackStatus>(payload).ok())
            .any(|status| status.session_id == session && status.state == PlaybackState::Playing);
        Ok((reported && visualizer.is_feed_playback()).then_some(()))
    })
    .await
}

/// Sends the spectrum switch as the spectrum widget of the controller's UI does, through the
/// request listener of the UI, and watches until `done` or for [`OBSERVE_DEADLINE`].
async fn switch_spectrum_as_the_ui(
    probe: &Probe<'_>,
    ui: &Arc<GlobalParams>,
    marks: &Marks,
    enabled: bool,
    done: impl Fn(&Seen) -> bool,
) -> Result<(Seen, bool)> {
    let gui = start::<SetRealtimeFFTEnabledRequest>(ui);
    gui.send(SetRealtimeFFTEnabledRequest {
        enabled,
        call_id: None,
    });
    let watched = probe.watch(marks, OBSERVE_DEADLINE, done).await;
    gui.stop().await;
    watched
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn characterizes_visualizer_feed_under_remote_control_without_a_local_library() -> Result<()>
{
    let _turn = PROBE_TURN.lock().await;
    let peers = step("create the paired devices", Box::pin(Peers::new(false))).await?;
    let body = Box::pin(feed_without_a_local_library(&peers)).await;
    peers.finish(body).await
}

async fn feed_without_a_local_library(peers: &Peers) -> Result<()> {
    let case = "A RunePeer, no local library on the controller, nothing started";
    let node = peers.a.global_params.node.clone();
    let visualizer = Arc::clone(node.node_visualizer().visualizer());
    let tracks = [Track::new(&peers.b, "track 1", "feed-one.ogg", demo_cover()?).await?];
    queue_session(&peers.b, &[tracks[0].id; 2 * COPIES]).await?;
    let probe = Probe::new(peers, &tracks, false).await;
    let session = peers.b.global_params.node.session()?;

    let marks = probe.marks();
    let ui = open_remote(peers).await?;
    eprintln!(
        "FEEDNOTE remote control: controllers attached to the controlled device's session: {}; the controller's slot for SetRealtimeFFTEnabledRequest: {:?}",
        session.attached_controller_count(),
        node.request_slot::<SetRealtimeFFTEnabledRequest>()?,
    );
    ensure!(session.attached_controller_count() == 1);
    ensure!(node.request_slot::<SetRealtimeFFTEnabledRequest>()? == Slot::Forward);
    let queued = probe.window(&marks, SPECTRUM_DEADLINE).await?;
    ensure!(queued.produced.is_empty() && queued.spectra.is_empty());
    ensure!(queued.charts.is_empty() && queued.covers.is_empty());
    ensure!(visualizer.is_feed_playback());
    probe
        .row(
            case,
            "connected, tracks queued, not playing",
            &queued,
            SPECTRUM_DEADLINE,
            "not dispatched",
        )
        .await?;

    // Nothing but the play is sent: no spectrum switch and no subscription of any kind.
    let marks = probe.marks();
    play_remote(peers, &ui).await?;
    let (_, fed) = probe
        .watch(&marks, FEED_DEADLINE, |seen| {
            seen.chart_of(&tracks[0]) && seen.covers_of(&tracks[0])
        })
        .await?;
    let default = probe.window(&marks, SPECTRUM_DEADLINE).await?;
    ensure!(
        fed,
        "the chart and the covers did not come with the play alone"
    );
    ensure!(default.produced.is_empty() && default.spectra.is_empty());
    let cover = Some(tracks[0].cover.as_slice());
    ensure!(
        default
            .covers
            .iter()
            .all(|covers| covers.playing.as_deref() == cover)
    );
    // The covers went into the visualizer, which is stopped, through the receive path.
    ensure!(
        default
            .payloads
            .last()
            .is_some_and(|payload| payload.playing.as_deref() == cover)
    );
    probe
        .row(
            case,
            "playing, spectrum switch left at its default",
            &default,
            SPECTRUM_DEADLINE,
            "not dispatched",
        )
        .await?;
    eprintln!(
        "FEEDNOTE remote control: chart and covers of the playing track arrived within {FEED_DEADLINE:?} of the play alone: {fed}"
    );

    let marks = probe.marks();
    let (enabled, arrives) = switch_spectrum_as_the_ui(&probe, &ui, &marks, true, |seen| {
        seen.produced.len() >= FLOWING && seen.spectrum_arrives()
    })
    .await?;
    ensure!(arrives, "no moving spectrum came after the switch");
    probe
        .row(
            case,
            "playing, spectrum switched on through the controller's UI listener",
            &enabled,
            OBSERVE_DEADLINE,
            "not dispatched",
        )
        .await?;

    let disabled = Outcome::of(
        &dispatch_gui_request(
            &ui,
            &SetRealtimeFFTEnabledRequest {
                enabled: false,
                call_id: None,
            },
        )
        .await,
    );
    ensure!(disabled == Outcome::Done, "{disabled:?}");
    probe.quiet(true).await?;
    let marks = probe.marks();
    let off = probe.window(&marks, SPECTRUM_DEADLINE).await?;
    ensure!(off.produced.is_empty() && off.spectra.is_empty());
    probe
        .row(
            case,
            "playing, spectrum switched off again through the controller",
            &off,
            SPECTRUM_DEADLINE,
            "not dispatched",
        )
        .await?;

    ensure!(!visualizer.status().running);
    ensure!(
        peers.b.global_params.player.lock().await.get_status().state
            == PlayerPlaybackState::Playing,
        "the queue ended before the last stage"
    );
    Ok(())
}

/// Starts the visualizer for the controller's own library while a local track plays, as its UI
/// does, and returns the probe that listens to it from then on.
pub(super) async fn start_local_visualizer<'a>(
    peers: &'a Peers,
    tracks: &'a [Track],
    file: &str,
) -> Result<Probe<'a>> {
    let node = peers.a.global_params.node.clone();
    let local = node.current_ui().await?;
    ensure!(local.library.is_some());
    play_local(&peers.a, &local, file).await?;
    let log = Outcome::of(
        &dispatch_gui_request(
            &local,
            &SetVisualizerLogRequest {
                enabled: false,
                call_id: None,
            },
        )
        .await,
    );
    ensure!(log == Outcome::Done, "{log:?}");
    let start = Outcome::of(
        &dispatch_gui_request(
            &local,
            &StartVisualizerRequest {
                fps: 30,
                call_id: None,
            },
        )
        .await,
    );
    ensure!(start == Outcome::Done, "{start:?}");
    let status = node.node_visualizer().visualizer().status();
    ensure!(status.running, "{:?}", status.last_error);
    Ok(Probe::new(peers, tracks, true).await)
}

/// Whether the visualizer the local stage started still runs and still holds this device's
/// consumer.
async fn carried(peers: &Peers) -> Result<()> {
    let params = &peers.a.global_params;
    let status = params.node.node_visualizer().visualizer().status();
    let tap = params.player.lock().await.pcm_tap();
    ensure!(status.running, "{:?}", status.last_error);
    ensure!(consumer_state(&tap, false, status.running) == ConsumerState::HeldByVisualizer);
    ensure!(tap.is_enabled());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn characterizes_visualizer_frames_from_local_to_a_playing_remote_and_back() -> Result<()> {
    let _turn = PROBE_TURN.lock().await;
    let peers = step("create the paired devices", Box::pin(Peers::new(true))).await?;
    let body = Box::pin(frames_from_local_to_a_playing_remote_and_back(&peers)).await;
    peers.finish(body).await
}

async fn frames_from_local_to_a_playing_remote_and_back(peers: &Peers) -> Result<()> {
    let case = "B local, then a playing remote, then local; visualizer started while local";
    let node = peers.a.global_params.node.clone();
    let visualizer = Arc::clone(node.node_visualizer().visualizer());
    let local_library_id = peers.a.global_params.library_id.context("library id")?;
    let tracks = [Track::new(&peers.b, "track 1", "feed-one.ogg", demo_cover()?).await?];
    queue_session(&peers.b, &[tracks[0].id; 2 * COPIES]).await?;

    let probe = start_local_visualizer(peers, &tracks, "feed-local.ogg").await?;
    let marks = probe.marks();
    let (local, moves) = probe
        .watch(&marks, OBSERVE_DEADLINE, Seen::frames_move)
        .await?;
    ensure!(moves, "the local samples do not move the spectrum");
    ensure!(changing(&local.frame_waveforms()));
    ensure!(!visualizer.is_feed_playback());
    probe
        .row(
            case,
            "local, playing, Log then Start",
            &local,
            OBSERVE_DEADLINE,
            "Ok(Some(())), started",
        )
        .await?;

    // No stage from here on sends a viewport request: a snapshot comes only if the worker
    // draws by itself.
    let marks = probe.marks();
    let remote = open_remote(peers).await?;
    carried(peers).await?;
    probe.quiet(true).await?;
    let marks_idle = probe.marks();
    let idle = probe.window(&marks_idle, SPECTRUM_DEADLINE).await?;
    // The feed of a device that does not play stops the picture: the worker stands still.
    ensure!(visualizer.is_feed_playback());
    ensure!(idle.frames.is_empty() && idle.spectra.is_empty());
    let opened = probe.seen(&marks)?;
    eprintln!(
        "FEEDNOTE switch: snapshots between opening the remote library and the feed standing still: {}",
        opened.frames.len() - idle.frames.len()
    );
    probe
        .row(
            case,
            "remote, controlled device not playing",
            &idle,
            SPECTRUM_DEADLINE,
            "not dispatched",
        )
        .await?;

    let marks = probe.marks();
    play_remote(peers, &remote).await?;
    let (fed, arrived) = probe
        .watch(&marks, FEED_DEADLINE, |seen| {
            seen.chart_of(&tracks[0])
                && seen.covers_of(&tracks[0])
                && seen.frames.last().is_some_and(|frame| frame.covers > 0)
        })
        .await?;
    ensure!(arrived, "the chart and the covers did not reach the frames");
    ensure!(fed.produced.is_empty() && fed.spectra.is_empty());
    probe
        .row(
            case,
            "remote, playing, spectrum switch at its default, until chart and covers arrived",
            &fed,
            FEED_DEADLINE,
            "not dispatched",
        )
        .await?;
    let marks = probe.marks();
    let default = probe.window(&marks, SPECTRUM_DEADLINE).await?;
    // The worker draws by itself, with the feed's chart and covers, and with the spectrum of
    // the last samples this device's own player gave it before it paused.
    ensure!(default.produced.is_empty() && default.spectra.is_empty());
    ensure!(default.frames_keep_one_spectrum());
    ensure!(default.frames.last().is_some_and(|frame| frame.has_chart));
    probe
        .row(
            case,
            "remote, playing, spectrum switch at its default, afterwards",
            &default,
            SPECTRUM_DEADLINE,
            "not dispatched",
        )
        .await?;

    let marks = probe.marks();
    let (enabled, follows) = switch_spectrum_as_the_ui(&probe, &remote, &marks, true, |seen| {
        seen.spectrum_arrives() && seen.frames_move()
    })
    .await?;
    ensure!(follows, "the frames do not follow the feed's spectrum");
    // The spectrum is the feed's; the samples are still those this device's player left in
    // its tap when it paused.
    ensure!(!changing(&enabled.frame_waveforms()));
    carried(peers).await?;
    probe
        .row(
            case,
            "remote, playing, spectrum switched on",
            &enabled,
            OBSERVE_DEADLINE,
            "not dispatched",
        )
        .await?;

    dispatch_gui_request(&remote, &PauseRequest { call_id: None }).await?;
    wait_player(&peers.b, |status| {
        status.state == PlayerPlaybackState::Paused
    })
    .await?;
    probe.quiet(true).await?;
    let marks = probe.marks();
    let paused = probe.window(&marks, SPECTRUM_DEADLINE).await?;
    ensure!(paused.produced.is_empty() && paused.spectra.is_empty());
    ensure!(paused.frames.is_empty());
    probe
        .row(
            case,
            "remote, paused",
            &paused,
            SPECTRUM_DEADLINE,
            "not dispatched",
        )
        .await?;

    let marks = probe.marks();
    play_remote(peers, &remote).await?;
    let (resumed, follows) = probe
        .watch(&marks, OBSERVE_DEADLINE, |seen| {
            seen.spectrum_arrives() && seen.frames_move()
        })
        .await?;
    ensure!(
        follows,
        "the spectrum did not come back with the play alone"
    );
    probe
        .row(
            case,
            "remote, playing again, switch not sent again",
            &resumed,
            OBSERVE_DEADLINE,
            "not dispatched",
        )
        .await?;

    // Local again: the same record opens while the controlled device goes on playing.
    let marks = probe.marks();
    let back = fixture_open_replica(&peers.a, local_library_id).await?;
    let local_again = node.current_ui().await?;
    ensure!(Arc::ptr_eq(&local_again, &back.global_params));
    ensure!(local_again.library.is_some());
    ensure!(matches!(node.current_library()?, OpenLibrary::Local));
    ensure!(matches!(node.current_player()?, CurrentPlayer::Local));
    carried(peers).await?;
    probe.quiet(false).await?;
    let opened = probe.seen(&marks)?;
    let marks = probe.marks();
    let returned = probe.window(&marks, SPECTRUM_DEADLINE).await?;
    // The controlled device plays on and produces its spectrum, which no longer reaches this
    // UI; this device's own player is paused, so the worker stands still.
    ensure!(!visualizer.is_feed_playback());
    ensure!(!returned.produced.is_empty() && returned.spectra.is_empty());
    ensure!(returned.frames.is_empty());
    eprintln!(
        "FEEDNOTE switch back: between reopening the local library and the feed standing still the controller's UI got {} RealtimeFFT and {} snapshots; follows the feed afterwards: {}",
        opened.spectra.len(),
        opened.frames.len(),
        visualizer.is_feed_playback(),
    );
    probe
        .row(
            case,
            "local again, this device paused, controlled device still playing",
            &returned,
            SPECTRUM_DEADLINE,
            "not dispatched",
        )
        .await?;

    let marks = probe.marks();
    dispatch_gui_request(&local_again, &PlayRequest { call_id: None }).await?;
    wait_player(&peers.a, |status| {
        status.state == PlayerPlaybackState::Playing
    })
    .await?;
    let (local_playing, moves) = probe
        .watch(&marks, OBSERVE_DEADLINE, Seen::frames_move)
        .await?;
    ensure!(moves, "the local samples do not move the spectrum again");
    ensure!(local_playing.spectra.is_empty());
    probe
        .row(
            case,
            "local again, this device playing",
            &local_playing,
            OBSERVE_DEADLINE,
            "not dispatched",
        )
        .await?;

    let cleanup = status_then_stop(&local_again, true).await?;
    eprintln!("FEEDNOTE switch back: {cleanup}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn characterizes_visualizer_feed_across_a_track_change_and_a_reconnect() -> Result<()> {
    let _turn = PROBE_TURN.lock().await;
    let peers = step("create the paired devices", Box::pin(Peers::new(true))).await?;
    let body = Box::pin(feed_across_a_track_change_and_a_reconnect(&peers)).await;
    peers.finish(body).await
}

async fn feed_across_a_track_change_and_a_reconnect(peers: &Peers) -> Result<()> {
    let case = "C remote track change, disconnect, reconnect; visualizer started while local";
    let node = peers.a.global_params.node.clone();
    let visualizer = Arc::clone(node.node_visualizer().visualizer());
    let tracks = [
        Track::new(&peers.b, "track 1", "feed-one.ogg", demo_cover()?).await?,
        Track::new(&peers.b, "track 2", "feed-two.ogg", red_bitmap()).await?,
    ];
    let queue = [vec![tracks[0].id; COPIES], vec![tracks[1].id; COPIES]].concat();
    queue_session(&peers.b, &queue).await?;

    let probe = start_local_visualizer(peers, &tracks, "feed-local.ogg").await?;
    let remote = open_remote(peers).await?;
    carried(peers).await?;

    let marks = probe.marks();
    play_remote(peers, &remote).await?;
    let (first, fed) = switch_spectrum_as_the_ui(&probe, &remote, &marks, true, |seen| {
        seen.chart_of(&tracks[0])
            && seen.covers_of(&tracks[0])
            && seen.spectrum_arrives()
            && seen.frames_move()
            && seen.frames.last().is_some_and(|frame| frame.covers > 0)
    })
    .await?;
    ensure!(
        fed,
        "the first track's chart, covers and spectrum did not all come"
    );
    probe
        .row(
            case,
            "track 1 playing, spectrum switched on",
            &first,
            OBSERVE_DEADLINE,
            "not dispatched",
        )
        .await?;

    let marks = probe.marks();
    dispatch_gui_request(
        &remote,
        &SwitchRequest {
            index: u32::try_from(COPIES)?,
            expected_revision: None,
            call_id: None,
        },
    )
    .await?;
    wait_player(&peers.b, |status| {
        status.item.as_ref() == Some(&tracks[1].playing)
            && status.state == PlayerPlaybackState::Playing
    })
    .await?;
    let (changed, fed) = probe
        .watch(&marks, FEED_DEADLINE, |seen| {
            seen.chart_of(&tracks[1])
                && seen.covers_of(&tracks[1])
                && seen.spectrum_arrives()
                && seen
                    .payloads
                    .last()
                    .is_some_and(|payload| payload.playing.as_deref() == Some(&tracks[1].cover))
        })
        .await?;
    ensure!(
        fed,
        "the second track's chart, covers and spectrum did not all come"
    );
    // The covers of the track before are dropped at the change, before the new ones come.
    ensure!(
        changed
            .payloads
            .first()
            .is_some_and(|payload| payload.playing.is_none() && payload.random == 0)
    );
    // Recorded and not asserted: how many snapshots show no spectrum depends on how soon the
    // next spectrum frame follows the change.
    let silent = changed
        .frames
        .iter()
        .filter(|frame| !non_zero(&[frame.spectrum.as_slice()]))
        .count();
    eprintln!(
        "FEEDNOTE track change: snapshots with an all-zero spectrum after the change: {silent} of {}",
        changed.frames.len()
    );
    probe
        .row(
            case,
            "changed to track 2, switch not sent again",
            &changed,
            FEED_DEADLINE,
            "not dispatched",
        )
        .await?;

    peers.disconnect().await?;
    ensure!(matches!(
        node.current_library()?,
        OpenLibrary::RunePeer {
            reconnecting: Some(_),
            ..
        }
    ));
    probe.quiet(false).await?;
    let marks = probe.marks();
    let lost = probe.window(&marks, SPECTRUM_DEADLINE).await?;
    carried(peers).await?;
    // Nothing is cleared while the controller reconnects: the worker draws on with the last
    // spectrum, the chart and the covers it had, and its song clock runs on.
    ensure!(visualizer.is_feed_playback());
    ensure!(lost.spectra.is_empty() && lost.charts.is_empty() && lost.covers.is_empty());
    ensure!(!lost.produced.is_empty());
    ensure!(lost.frames_keep_one_spectrum());
    ensure!(lost.payloads.is_empty());
    ensure!(
        lost.frames
            .iter()
            .all(|frame| frame.has_chart && frame.covers > 0)
    );
    ensure!(
        matches!((lost.frames.first(), lost.frames.last()), (Some(first), Some(last))
            if last.song_time > first.song_time + 1.0)
    );
    probe
        .row(
            case,
            "disconnected, controlled device goes on playing",
            &lost,
            SPECTRUM_DEADLINE,
            "not dispatched",
        )
        .await?;

    let marks = probe.marks();
    peers.reconnect().await?;
    let (back, fed) = probe
        .watch(&marks, FEED_DEADLINE, |seen| {
            seen.chart_of(&tracks[1])
                && seen.covers_of(&tracks[1])
                && seen.spectrum_arrives()
                && seen.frames_move()
        })
        .await?;
    ensure!(fed, "the feed did not come back whole after the reconnect");
    probe
        .row(
            case,
            "reconnected, switch not sent again",
            &back,
            FEED_DEADLINE,
            "not dispatched",
        )
        .await?;

    ensure!(Arc::ptr_eq(&node.current_ui().await?, &remote));
    ensure!(
        peers.b.global_params.player.lock().await.get_status().state
            == PlayerPlaybackState::Playing,
        "the queue ended before the last stage"
    );
    let cleanup = status_then_stop(&remote, true).await?;
    eprintln!(
        "FEEDNOTE reconnect: follows the feed {}; {cleanup}",
        visualizer.is_feed_playback()
    );
    Ok(())
}
