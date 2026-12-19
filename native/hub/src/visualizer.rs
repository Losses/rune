//! The app's visualizer, each node's handle on it, and the covers its scenes read.
//!
//! Pure-CPU frame snapshots and cover bytes are pushed to Flutter via `rinf` signals and rendered
//! by the unified `FragmentProgram` shader graph.

use crate::{
    backends::remote::RendererLink,
    messages::SetRealtimeFFTEnabledRequest,
    node::NodeContext,
    request_owner::CurrentPlayer,
    utils::{Broadcaster, GlobalParams, playback_implementation_for_item},
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use ::database::{
    actions::{cover_art::bake_cover_art_by_media_files, mixes::query_mix_media_files},
    connection::{MainDbConnection, RecommendationDbConnection},
};
use ::fsio::FsIo;
use ::playback::player::PlayingItem;
use ::playback::stream_audio::{self, WeakStreamAudio};
pub use ::visualizer::ChartItem;
use anyhow::Result;
use log::warn;
use std::path as std_path;
use tokio::fs;
use tokio::runtime;
use visualizer::Visualizer;

/// The app's visualizer, which its window shows. The app's node writes it through its
/// [`NodeVisualizer`]. The app's cover wall is one of its scenes, and its errors go to the Log
/// page.
pub static VISUALIZER: LazyLock<Arc<Visualizer>> = LazyLock::new(|| {
    let visualizer = Visualizer::new();
    visualizer.offer_cover_wall();
    visualizer.set_error_listener(Some(Arc::new(|operation, message| {
        crate::visualizer_log::error(operation, message.to_string())
    })));
    Arc::new(visualizer)
});

/// How many random covers a scene that reads covers gets besides the one of the track playing.
pub(crate) const RANDOM_COVERS: usize = 63;
const MAX_FEED_COVER_BYTES: usize = 4 * 1024 * 1024;
const MAX_FEED_BYTES: usize = 16 * 1024 * 1024;

/// One node's visualizer: the instance that node's session, feeds and current player write, and
/// where that node's scenes take their covers from. Each node owns one; the app's node holds the
/// app's [`VISUALIZER`], and every other node an instance of its own.
pub(crate) struct NodeVisualizer {
    visualizer: Arc<Visualizer>,
    cover_source: Mutex<Option<Arc<CoverSource>>>,
    /// The cover file of the track playing, once its cover is baked.
    playing_cover: Mutex<Option<PathBuf>>,
    remote_spectrum: Mutex<RemoteSpectrum>,
    #[cfg(test)]
    remote_spectrum_gate: Mutex<Option<Arc<RemoteSpectrumGate>>>,
}

/// Whose spectrum the visualizer draws when it was started under remote control: that device
/// sends it only once asked.
#[derive(Default)]
struct RemoteSpectrum {
    /// Advanced by every start, every stop and the end of the feed, so that a request prepared
    /// before one of them finds out that it is no longer due.
    generation: u64,
    /// The fingerprint of the controlled device, from a start under remote control until a stop,
    /// another start or the end of that device's feed. The fingerprint and not the link, which
    /// is another one after every reconnect.
    peer: Option<String>,
}

/// Holds back the requests that starts send to the controlled device, so that a test decides
/// when each of them is due, and tells how each ended.
#[cfg(test)]
pub(crate) struct RemoteSpectrumGate {
    due: tokio::sync::Semaphore,
    ended: tokio::sync::Semaphore,
    asked: Mutex<std::collections::VecDeque<bool>>,
}

#[cfg(test)]
impl RemoteSpectrumGate {
    /// Lets `requests` more of the held requests go on.
    pub(crate) fn release(&self, requests: usize) {
        self.due.add_permits(requests);
    }

    /// Waits for the next request to end, and tells whether it asked the controlled device.
    pub(crate) async fn ended(&self) -> Result<bool> {
        self.ended.acquire().await?.forget();
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
            .ok_or_else(|| anyhow::anyhow!("A request ended without telling how"))
    }
}

impl NodeVisualizer {
    pub(crate) fn new(visualizer: Arc<Visualizer>) -> Self {
        visualizer.set_local_time(device_local_time);
        Self {
            visualizer,
            cover_source: Mutex::new(None),
            playing_cover: Mutex::new(None),
            remote_spectrum: Mutex::default(),
            #[cfg(test)]
            remote_spectrum_gate: Mutex::new(None),
        }
    }

    pub(crate) fn visualizer(&self) -> &Arc<Visualizer> {
        &self.visualizer
    }

    fn remote_spectrum(&self) -> MutexGuard<'_, RemoteSpectrum> {
        self.remote_spectrum
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The visualizer stopped or starts anew, or the controlled device's feed ended: that
    /// device's spectrum is no longer asked for, neither by a request already on its way nor
    /// when a link comes back.
    pub(crate) fn forget_remote_spectrum(&self) {
        let mut wanted = self.remote_spectrum();
        wanted.generation += 1;
        wanted.peer = None;
    }

    /// The visualizer was started to draw the spectrum of the device `peer`. Gives the
    /// generation a request for it must still find.
    pub(crate) fn want_remote_spectrum(&self, peer: String) -> u64 {
        let mut wanted = self.remote_spectrum();
        wanted.generation += 1;
        wanted.peer = Some(peer);
        wanted.generation
    }

    /// The device whose spectrum is wanted, and the generation it is wanted in.
    fn wanted_remote_spectrum(&self) -> Option<(u64, String)> {
        let wanted = self.remote_spectrum();
        wanted.peer.clone().map(|peer| (wanted.generation, peer))
    }

    /// No scene finds its covers in a library of this device any more.
    pub(crate) fn forget_cover_source(&self) {
        *self
            .cover_source
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// Whether scenes are bound to find their covers in a library of this device.
    #[cfg(test)]
    pub(crate) fn has_cover_source(&self) -> bool {
        self.cover_source
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// Whether the controlled device's spectrum is asked for again when a link comes back.
    #[cfg(test)]
    pub(crate) fn remote_spectrum_wanted(&self) -> bool {
        self.wanted_remote_spectrum().is_some()
    }

    /// Holds back the requests of the starts from now on (see [`RemoteSpectrumGate`]).
    #[cfg(test)]
    pub(crate) fn gate_remote_spectrum(&self) -> Arc<RemoteSpectrumGate> {
        let gate = Arc::new(RemoteSpectrumGate {
            due: tokio::sync::Semaphore::new(0),
            ended: tokio::sync::Semaphore::new(0),
            asked: Mutex::default(),
        });
        *self
            .remote_spectrum_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&gate));
        gate
    }

    #[cfg(test)]
    fn remote_spectrum_gate(&self) -> Option<Arc<RemoteSpectrumGate>> {
        self.remote_spectrum_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// Asks the Rune device that `params`' node controls to produce its spectrum, which it sends to
/// its controllers only while its realtime FFT is on, for the visualizer just started here. Call
/// it within the turn of that start, so that no stop or other start comes between the start and
/// the mark it leaves. The request itself leaves on a task of its own, since the other device
/// may take as long as the link's timeouts to answer and neither this start nor the next request
/// of the UI waits for it. It never fails the caller, whose visualizer draws the rest of the feed
/// meanwhile: while the link is down it cannot leave, and [`resend_remote_spectrum`] sends it
/// once the link is back.
///
/// The switch is never turned off from here: it is one flag on the playing device, shared with
/// its own UI and its other controllers.
pub(crate) fn request_remote_spectrum(params: &GlobalParams) {
    let node = &params.node;
    let covers = node.node_visualizer();
    // The library changed since the start chose remote control: no device to ask.
    let Some(peer) = node.controlled_peer() else {
        return;
    };
    let generation = covers.want_remote_spectrum(peer.clone());
    // A library that changes clears the mark only once it has changed. Read again after the mark
    // is left, the library tells of every change whose clearing came before the mark.
    if node.controlled_peer().as_deref() != Some(peer.as_str()) {
        covers.forget_remote_spectrum();
        return;
    }
    let params = params.clone();
    // One call, which the link's timeouts bound: the tasks of repeated starts end by themselves.
    tokio::spawn(async move {
        #[cfg(test)]
        let gate = params.node.node_visualizer().remote_spectrum_gate();
        #[cfg(test)]
        if let Some(gate) = &gate
            && let Ok(due) = gate.due.acquire().await
        {
            due.forget();
        }
        let ask = ask_for_remote_spectrum(&params, generation, None);
        #[cfg(not(test))]
        ask.await;
        #[cfg(test)]
        {
            let asked = ask.await;
            if let Some(gate) = &gate {
                gate.asked
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push_back(asked);
                gate.ended.add_permits(1);
            }
        }
    });
}

/// Sends the request for the spectrum if it is still due: the mark is the one of `generation`,
/// the visualizer runs, and the current player is the device the mark names, over `restored` if
/// a link was just restored. Tells whether that device took the request. A request that fails is
/// left to the next link that comes back.
async fn ask_for_remote_spectrum(
    params: &GlobalParams,
    generation: u64,
    restored: Option<&RendererLink>,
) -> bool {
    let node = &params.node;
    let covers = node.node_visualizer();
    let Some((wanted, peer)) = covers.wanted_remote_spectrum() else {
        return false;
    };
    if wanted != generation || !covers.visualizer.status().running {
        return false;
    }
    let player = match node.current_player() {
        Ok(player) => player,
        Err(error) => {
            warn!("Could not resolve the player to ask for its spectrum: {error:#}");
            return false;
        }
    };
    // Another player by now, or the same device with its link down: the first needs no such
    // request from this visualizer, the second gets it when its link is back.
    let CurrentPlayer::RunePeer {
        link: Some(link), ..
    } = &player
    else {
        return false;
    };
    if link.fingerprint() != peer || restored.is_some_and(|restored| restored.id() != link.id()) {
        return false;
    }
    let request = SetRealtimeFFTEnabledRequest {
        enabled: true,
        call_id: None,
    };
    match Box::pin(player.implementation().run(params, &request)).await {
        Ok(_) => true,
        Err(error) => {
            log::info!("The controlled device's spectrum is asked for once it is back: {error:#}");
            false
        }
    }
}

/// `node`'s link `restored` to the device it controls is back: asks for that device's spectrum
/// again if the visualizer started for that device under remote control still runs. The device
/// may never have been asked, when the start came while the link was down, or may have lost the
/// switch meanwhile, as one that was restarted has.
pub(crate) async fn resend_remote_spectrum(node: &Arc<NodeContext>, restored: &RendererLink) {
    let Some((generation, _)) = node.node_visualizer().wanted_remote_spectrum() else {
        return;
    };
    match node.current_ui().await {
        Ok(params) => {
            ask_for_remote_spectrum(&params, generation, Some(restored)).await;
        }
        Err(error) => warn!("No UI to ask the controlled device's spectrum for: {error:#}"),
    }
}

/// The hours since local midnight on this device's clock. Scenes that follow the day read them
/// from the bind source `local_time`.
fn device_local_time() -> Option<f32> {
    use chrono::Timelike;
    Some(chrono::Local::now().num_seconds_from_midnight() as f32 / 3600.0)
}

/// What finding the covers for scenes needs. The library of the playing item finds them, as
/// `refresh_covers` asks it, so a library without files on this device finds its own.
struct CoverSource {
    runtime: runtime::Handle,
    /// The library open in the UI, which finds the covers while the item playing is not one of a
    /// library's tracks.
    library_id: Uuid,
    item: Arc<Mutex<Option<PlayingItem>>>,
}

/// Let `node`'s visualizer scenes read covers from this library: whenever a scene that asks for
/// them loads they are found and handed over, and whenever the playing track changes while one is
/// on screen, so is its cover. Call it within the runtime.
pub fn provide_covers(node: &Arc<NodeContext>, library_id: Uuid, item: Option<PlayingItem>) {
    let covers = node.node_visualizer();
    *covers
        .cover_source
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(CoverSource {
        runtime: Handle::current(),
        library_id,
        item: Arc::new(Mutex::new(item)),
    }));
    let weak = Arc::downgrade(node);
    covers.visualizer.set_covers_requester(move || {
        if let Some(node) = weak.upgrade() {
            refresh_covers(&node);
        }
    });
}

/// `node`'s player moved to another track, whose cover file is `cover` (none if it has none): a
/// scene that reads covers gets it in cell 0, the random covers stay.
pub fn playing_cover_changed(
    node: &Arc<NodeContext>,
    item: Option<&PlayingItem>,
    cover: Option<&str>,
) {
    let covers = node.node_visualizer();
    let cover = cover.filter(|path| !path.is_empty()).map(PathBuf::from);
    let refresh = item.is_some() && cover.is_none();
    *covers
        .playing_cover
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = cover.clone();
    if let Some(source) = covers
        .cover_source
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        *source.item.lock().unwrap_or_else(|e| e.into_inner()) = item.cloned();
    }
    if covers.visualizer.wants_covers() {
        covers.visualizer.set_playing_cover(cover);
        if refresh {
            refresh_covers(node);
        }
    }
}

/// Ask the playing item's owning library for covers and give them to `node`'s visualizer.
fn refresh_covers(node: &Arc<NodeContext>) {
    let covers = node.node_visualizer();
    let visualizer = Arc::clone(&covers.visualizer);
    // The cell of the track playing too: it may have changed while no such scene was on screen,
    // and the one the visualizer kept would cover the new atlas's.
    let playing_cover = covers
        .playing_cover
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    visualizer.set_playing_cover(playing_cover);
    let source = covers
        .cover_source
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let Some(source) = source else {
        return;
    };
    let runtime = source.runtime.clone();
    // The node owns its cover source, so the task must not keep the node alive.
    let node_handle = Arc::downgrade(node);
    runtime.spawn(async move {
        let item = source
            .item
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(item) = item else {
            visualizer.set_covers(None, Vec::new());
            return;
        };
        let library_id = match &item {
            PlayingItem::LibraryTrack { library_id, .. } => *library_id,
            _ => source.library_id,
        };
        let Some(node) = node_handle.upgrade() else {
            return;
        };
        match async {
            let implementation = playback_implementation_for_item(&node, library_id).await?;
            implementation.visualizer_covers(&item, &node).await
        }
        .await
        {
            Ok((playing, random)) => {
                if source
                    .item
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_ref()
                    != Some(&item)
                {
                    return;
                }
                let playing = playing.map(PathBuf::from).or_else(|| {
                    node.node_visualizer()
                        .playing_cover
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone()
                });
                visualizer.set_covers(playing, random.into_iter().map(PathBuf::from).collect());
            }
            Err(e) => warn!("Failed to find covers for the visualizer: {e:#}"),
        }
    });
}

/// The same query as the cover wall's, for the cover files of random tracks of a local library.
async fn random_covers(
    fsio: &FsIo,
    main_db: &MainDbConnection,
    recommend_db: &RecommendationDbConnection,
) -> Result<Vec<PathBuf>> {
    let files = query_mix_media_files(
        main_db,
        recommend_db,
        vec![
            ("lib::random".to_string(), RANDOM_COVERS.to_string()),
            ("filter::with_cover_art".to_string(), "true".to_string()),
        ],
        0,
        RANDOM_COVERS,
        // The query has no `lib::queue`, so it selects nothing from a queue.
        &[],
    )
    .await?;
    let ids: Vec<i32> = files.iter().map(|file| file.id).collect();
    let paths = bake_cover_art_by_media_files(fsio, main_db, &files).await?;
    Ok(ids
        .iter()
        .filter_map(|id| paths.get(id))
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .collect())
}

/// Read the playing cover and the same bounded random selection as the cover wall for a feed.
pub async fn feed_cover_bytes(
    fsio: Arc<FsIo>,
    main_db: Arc<MainDbConnection>,
    recommend_db: Arc<RecommendationDbConnection>,
    playing_path: Option<PathBuf>,
) -> Result<(Option<Vec<u8>>, Vec<Vec<u8>>)> {
    let playing = read_cover_bytes(playing_path.as_deref()).await?;
    let mut used_bytes = playing.as_ref().map_or(0, Vec::len);
    let mut random = Vec::with_capacity(RANDOM_COVERS);
    for path in random_covers(&fsio, &main_db, &recommend_db)
        .await?
        .into_iter()
        .take(RANDOM_COVERS)
    {
        if used_bytes >= MAX_FEED_BYTES {
            break;
        }
        if let Some(bytes) = read_cover_bytes(Some(&path)).await?
            && bytes.len() <= MAX_FEED_COVER_BYTES
            && used_bytes.saturating_add(bytes.len()) <= MAX_FEED_BYTES
        {
            used_bytes += bytes.len();
            random.push(bytes);
        }
    }
    Ok((playing, random))
}

async fn read_cover_bytes(path: Option<&std_path::Path>) -> Result<Option<Vec<u8>>> {
    let Some(path) = path else {
        return Ok(None);
    };
    let metadata = fs::metadata(path).await?;
    if usize::try_from(metadata.len()).unwrap_or(usize::MAX) > MAX_FEED_COVER_BYTES {
        return Ok(None);
    }
    Ok(Some(fs::read(path).await?))
}

/// A streamed track's audio as this device's player keeps it, which the visualizer analyses once
/// all of it is there. It does not keep the audio: once the player lets it go, it is lost.
#[derive(Debug)]
pub(crate) struct PlayerStreamAudio(pub(crate) WeakStreamAudio);

impl visualizer::WholeAudio for PlayerStreamAudio {
    fn id(&self) -> u64 {
        self.0.id()
    }

    fn whole(&self) -> visualizer::Whole {
        whole(self.0.whole())
    }

    fn extension(&self) -> Option<String> {
        self.0.extension().map(str::to_owned)
    }
}

/// The player's word for how far a stream's audio is, in the visualizer's.
pub(crate) fn whole(whole: stream_audio::Whole) -> visualizer::Whole {
    match whole {
        stream_audio::Whole::Pending => visualizer::Whole::Pending,
        stream_audio::Whole::Ready(reader) => visualizer::Whole::Ready(reader),
        stream_audio::Whole::Lost => visualizer::Whole::Lost,
    }
}

/// The id the visualizer knows a streamed track by, the same for every download of it and every
/// run, which the song's seed is made from: the library and the track, or for an online file a
/// hash of its address (which can carry a token, and goes to the log).
pub(crate) fn stream_id(item: &PlayingItem) -> Option<String> {
    match item {
        PlayingItem::LibraryTrack { library_id, track } => Some(format!("{library_id}/{track}")),
        PlayingItem::Online(url, _) => {
            let hash = url.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
            });
            Some(format!("online/{hash:016x}"))
        }
        PlayingItem::IndependentFile(_) | PlayingItem::Unknown => None,
    }
}

/// Analyse the whole audio of a streamed track once and encode the chart for a renderer feed. It
/// waits for the download without keeping it, and stops once `analysis` is cancelled, waiting or
/// analysing.
pub(crate) async fn analyze_stream_chart(
    audio: WeakStreamAudio,
    id: String,
    analysis: FeedAnalysis,
) -> Option<Vec<u8>> {
    let stream_audio::Whole::Ready(reader) = analysis.until_cancelled(audio.wait()).await? else {
        return None;
    };
    if analysis.is_cancelled() {
        return None;
    }
    let extension = audio.extension().map(str::to_owned);
    let stop = Arc::clone(&analysis.flag);
    let analysed = tokio::task::spawn_blocking(move || {
        visualizer::analyze_chart_source(reader, extension.as_deref(), &id, &stop)
    })
    .await;
    match analysed {
        Ok(Ok(chart)) => Some(chart),
        // Cancelled: another download, or none, took its place.
        Ok(Err(_)) if analysis.is_cancelled() => None,
        Ok(Err(error)) => {
            warn!("Could not analyse the streamed track for the controllers: {error:#}");
            None
        }
        Err(error) => {
            warn!("The analysis of the streamed track for the controllers failed: {error}");
            None
        }
    }
}

/// One analysis of a download's chart for the controllers. Cancelling it stops the analyser
/// (which reads the flag) and wakes the wait for the download (which watches the token).
#[derive(Debug, Clone, Default)]
pub(crate) struct FeedAnalysis {
    flag: Arc<AtomicBool>,
    token: CancellationToken,
}

impl FeedAnalysis {
    fn cancel(&self) {
        self.flag.store(true, Ordering::Relaxed);
        self.token.cancel();
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::Relaxed)
    }

    /// What `future` gives, unless the analysis is cancelled first: then none, at once, however
    /// long `future` would still take (a download that is not over).
    pub(crate) async fn until_cancelled<F: Future>(&self, future: F) -> Option<F::Output> {
        self.token.run_until_cancelled(future).await
    }

    /// Whether `other` is this same analysis, not another of the same download.
    fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.flag, &other.flag)
    }
}

/// The chart of the streamed track a session plays, as it goes to the controllers: one analysis
/// per download, however often the session reports the track or shows itself again, or
/// controllers come and go. The session's event loop decides which download that is: another,
/// or none, cancels the analysis of the one before and forgets its chart. With no controllers
/// left the analysis stops too, but a chart already analysed is kept for the controllers that
/// come back while the same download plays.
/// `W` is who waits for the chart: where it is to go once analysed.
#[derive(Debug)]
pub(crate) struct StreamFeedChart<W = Arc<dyn Broadcaster>>(Mutex<Option<(u64, FeedChart<W>)>>);

impl<W> Default for StreamFeedChart<W> {
    fn default() -> Self {
        Self(Mutex::new(None))
    }
}

#[derive(Debug)]
enum FeedChart<W> {
    /// Being analysed by `analysis`. The chart goes to `waiting` once done.
    Pending {
        analysis: FeedAnalysis,
        waiting: Vec<W>,
    },
    /// Analysed, as it goes to the controllers.
    Done(Vec<u8>),
    /// The download was lost, or its analysis failed: not tried again.
    Failed,
}

/// Who waits for a chart, told apart from another.
pub(crate) trait FeedWaiter {
    fn same(&self, other: &Self) -> bool;
}

impl FeedWaiter for Arc<dyn Broadcaster> {
    fn same(&self, other: &Self) -> bool {
        std::ptr::addr_eq(Arc::as_ptr(self), Arc::as_ptr(other))
    }
}

/// What to do for the controllers about a download's chart (see [`StreamFeedChart::step`]).
#[derive(Debug)]
pub(crate) enum FeedChartStep {
    /// Nothing: its analysis runs and sends the chart once done, or it has none, or (for a
    /// caller that does not decide the download) another download is in hand.
    Wait,
    /// Send them its chart.
    Send(Vec<u8>),
    /// Run this analysis, and [`StreamFeedChart::finish`] it then.
    Analyse(FeedAnalysis),
}

impl<W: FeedWaiter> StreamFeedChart<W> {
    fn lock(&self) -> MutexGuard<'_, Option<(u64, FeedChart<W>)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps only what is of `download` (none: nothing), cancelling the analysis of another. Only
    /// the session's event loop, which follows the player, decides this.
    pub(crate) fn keep_only(&self, download: Option<u64>) {
        let mut state = self.lock();
        if state.as_ref().map(|(kept, _)| *kept) == download {
            return;
        }
        if let Some((_, FeedChart::Pending { analysis, .. })) = state.take() {
            analysis.cancel();
        }
    }

    /// Cancels the analysis running, if any, as no controller waits for it any more; the
    /// download may be taken in hand again later. A chart already analysed, or a download known
    /// to have none, is kept. Only the session's event loop decides this.
    pub(crate) fn cancel_analysis(&self) {
        let mut state = self.lock();
        if let Some((_, FeedChart::Pending { analysis, .. })) = state.as_ref() {
            analysis.cancel();
            *state = None;
        }
    }

    /// Whether `download` was taken in hand, whatever came of it.
    pub(crate) fn holds(&self, download: u64) -> bool {
        self.lock()
            .as_ref()
            .is_some_and(|(kept, _)| *kept == download)
    }

    /// What to do for `waiter` about the chart of `download`, which may already be known as
    /// `cached`. An analysis it asks for counts as running from now on; while one runs, `waiter`
    /// gets the chart once it is done. Another download in hand gives way only if `displace`
    /// (the event loop's say): a session shown again from an older report must not stop the
    /// analysis of the download that plays now.
    pub(crate) fn step(
        &self,
        download: u64,
        cached: Option<Vec<u8>>,
        waiter: W,
        displace: bool,
    ) -> FeedChartStep {
        let mut state = self.lock();
        match state.as_mut() {
            Some((kept, chart)) if *kept == download => {
                return match chart {
                    FeedChart::Done(chart) => FeedChartStep::Send(chart.clone()),
                    FeedChart::Pending { waiting, .. } => {
                        if !waiting.iter().any(|other| other.same(&waiter)) {
                            waiting.push(waiter);
                        }
                        FeedChartStep::Wait
                    }
                    FeedChart::Failed => FeedChartStep::Wait,
                };
            }
            Some(_) if !displace => return FeedChartStep::Wait,
            Some(_) | None => {}
        }
        if let Some((_, FeedChart::Pending { analysis, .. })) = state.take() {
            analysis.cancel();
        }
        if let Some(chart) = cached {
            *state = Some((download, FeedChart::Done(chart.clone())));
            return FeedChartStep::Send(chart);
        }
        let analysis = FeedAnalysis::default();
        *state = Some((
            download,
            FeedChart::Pending {
                analysis: analysis.clone(),
                waiting: vec![waiter],
            },
        ));
        FeedChartStep::Analyse(analysis)
    }

    /// Records how `analysis` of `download` ended, and tells where its chart is to go: nowhere
    /// when it has none, or it is no longer the analysis in hand (it was cancelled, and another
    /// may run for the same download since).
    pub(crate) fn finish(
        &self,
        download: u64,
        analysis: &FeedAnalysis,
        chart: Option<&[u8]>,
    ) -> Vec<W> {
        let mut state = self.lock();
        match state.as_ref() {
            Some((
                kept,
                FeedChart::Pending {
                    analysis: running, ..
                },
            )) if *kept == download && running.is(analysis) => {}
            _ => return Vec::new(),
        }
        let done = match chart {
            Some(chart) => FeedChart::Done(chart.to_vec()),
            None => FeedChart::Failed,
        };
        match state.replace((download, done)) {
            Some((_, FeedChart::Pending { waiting, .. })) if chart.is_some() => waiting,
            _ => Vec::new(),
        }
    }
}
