//! The app's visualizer, each node's handle on it, and the covers its scenes read.
//!
//! Pure-CPU frame snapshots and cover bytes are pushed to Flutter via `rinf` signals and rendered
//! by the unified `FragmentProgram` shader graph.

use crate::{
    node::NodeContext,
    utils::{Broadcaster, playback_implementation_for_item},
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use ::database::actions::semantic_tone::SongTone;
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
    /// The lab's view of the song the local player plays: its Semantic Tone and prior, by song
    /// name.
    song_info: Mutex<Option<LabSongInfo>>,
    /// Bumped whenever `song_info` changes; added to the plan's version, so a reader that watches
    /// one number fetches again when either changes.
    song_info_version: AtomicU64,
}

/// What the lab shows of a song's semantic prior.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum LabPriorState {
    /// The analysis went by the signal alone.
    DspOnly,
    /// The prior has an `acoustic_solo` head; `used` is whether the analysis reads it.
    Given {
        acoustic_solo: f32,
        confidence: f32,
        used: bool,
    },
}

impl LabPriorState {
    pub(crate) fn of(prior: Option<&visualizer::SemanticPrior>) -> Self {
        match prior.and_then(visualizer::prior_acoustic_solo) {
            Some((acoustic_solo, confidence, used)) => Self::Given {
                acoustic_solo,
                confidence,
                used,
            },
            None => Self::DspOnly,
        }
    }
}

/// The lab's view of one song of the local player.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LabSongInfo {
    /// The song's name as the visualizer has it (its file's path).
    pub song: String,
    pub tone: Option<Arc<SongTone>>,
    pub prior: LabPriorState,
}

/// Floats are the same when their bits order equal (`total_cmp`): unlike `==`, a NaN is the same
/// as itself, so a view that holds one does not look changed on every report.
fn same_f64(a: f64, b: f64) -> bool {
    a.total_cmp(&b).is_eq()
}

fn same_f32(a: f32, b: f32) -> bool {
    a.total_cmp(&b).is_eq()
}

fn same_pairs(a: &[(String, f64)], b: &[(String, f64)]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|((n, x), (m, y))| n == m && same_f64(*x, *y))
}

fn same_tone(a: &SongTone, b: &SongTone) -> bool {
    same_pairs(&a.tones, &b.tones)
        && same_pairs(&a.tags, &b.tags)
        && a.calibrated_model == b.calibrated_model
        && a.channels.len() == b.channels.len()
        && a.channels.iter().zip(&b.channels).all(|(x, y)| {
            x.slug == y.slug
                && x.name == y.name
                && x.mood == y.mood
                && same_f64(x.score, y.score)
                && same_f64(x.threshold, y.threshold)
        })
}

impl LabPriorState {
    /// Equal as `==` has it, but a NaN is the same as a NaN.
    fn same_as(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::DspOnly, Self::DspOnly) => true,
            (
                Self::Given {
                    acoustic_solo: a,
                    confidence: c,
                    used: u,
                },
                Self::Given {
                    acoustic_solo: b,
                    confidence: d,
                    used: v,
                },
            ) => same_f32(*a, *b) && same_f32(*c, *d) && u == v,
            _ => false,
        }
    }
}

impl LabSongInfo {
    /// Equal as `==` has it, but a NaN (of the prior or of the tone) is the same as a NaN, so the
    /// version of the view is not bumped by every status report of a view that holds one.
    fn same_as(&self, other: &Self) -> bool {
        self.song == other.song
            && self.prior.same_as(&other.prior)
            && match (&self.tone, &other.tone) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b) || same_tone(a, b),
                _ => false,
            }
    }
}

impl NodeVisualizer {
    pub(crate) fn new(visualizer: Arc<Visualizer>) -> Self {
        visualizer.set_local_time(device_local_time);
        Self {
            visualizer,
            cover_source: Mutex::new(None),
            playing_cover: Mutex::new(None),
            song_info: Mutex::new(None),
            song_info_version: AtomicU64::new(0),
        }
    }

    pub(crate) fn visualizer(&self) -> &Arc<Visualizer> {
        &self.visualizer
    }

    /// Keep `info` as the lab's view of the song playing (none: no song, or one with no view).
    /// The version moves only when the view differs.
    pub(crate) fn set_song_info(&self, info: Option<LabSongInfo>) {
        let mut kept = self.song_info.lock().unwrap_or_else(|e| e.into_inner());
        let same = match (&*kept, &info) {
            (None, None) => true,
            (Some(a), Some(b)) => a.same_as(b),
            _ => false,
        };
        if !same {
            *kept = info;
            self.song_info_version.fetch_add(1, Ordering::AcqRel);
        }
    }

    /// The view of the song called `song` (the name the visualizer gives the song it plays),
    /// when it is the one kept; none for any other song or for none.
    pub(crate) fn song_info_for(&self, song: Option<&str>) -> Option<LabSongInfo> {
        let song = song?;
        self.song_info
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .filter(|info| info.song == song)
    }

    /// How often the view changed.
    pub(crate) fn song_info_version(&self) -> u64 {
        self.song_info_version.load(Ordering::Acquire)
    }

    /// What the lab sees change: the plan's version and the song view's together. Both only grow,
    /// so the sum changes when either does.
    pub(crate) fn lab_version(&self) -> u64 {
        self.visualizer
            .plan_version()
            .wrapping_add(self.song_info_version())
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

#[cfg(test)]
mod song_info_tests {
    use super::*;

    fn info(song: &str, acoustic_solo: f32) -> LabSongInfo {
        LabSongInfo {
            song: song.to_owned(),
            tone: None,
            prior: LabPriorState::Given {
                acoustic_solo,
                confidence: 0.9,
                used: true,
            },
        }
    }

    #[test]
    fn song_info_answers_only_for_the_playing_song() {
        let node = NodeVisualizer::new(Arc::new(Visualizer::new()));
        assert_eq!(node.song_info_for(Some("a.flac")), None);
        node.set_song_info(Some(info("a.flac", 0.8)));
        assert_eq!(
            node.song_info_for(Some("a.flac")),
            Some(info("a.flac", 0.8))
        );
        assert_eq!(node.song_info_for(Some("b.flac")), None);
        assert_eq!(node.song_info_for(None), None);
        node.set_song_info(None);
        assert_eq!(node.song_info_for(Some("a.flac")), None);
    }

    #[test]
    fn a_nan_in_the_song_info_does_not_bump_the_version_each_time() {
        use ::database::actions::semantic_tone::SongToneChannel;
        let nan_info = || LabSongInfo {
            song: "a.flac".to_owned(),
            tone: Some(Arc::new(SongTone {
                tones: vec![("energy".to_owned(), f64::NAN)],
                channels: vec![SongToneChannel {
                    slug: "calm".to_owned(),
                    name: "Calm".to_owned(),
                    mood: true,
                    score: f64::NAN,
                    threshold: 0.5,
                }],
                tags: vec![("mood:happy".to_owned(), f64::NAN)],
                calibrated_model: true,
            })),
            prior: LabPriorState::Given {
                acoustic_solo: f32::NAN,
                confidence: f32::NAN,
                used: false,
            },
        };
        let node = NodeVisualizer::new(Arc::new(Visualizer::new()));
        node.set_song_info(Some(nan_info()));
        let after_first = node.song_info_version();
        // A new value with the same NaNs (as every report makes it): the same view.
        node.set_song_info(Some(nan_info()));
        node.set_song_info(Some(nan_info()));
        assert_eq!(node.song_info_version(), after_first);
        // A real change still counts.
        let mut changed = nan_info();
        changed.prior = LabPriorState::DspOnly;
        node.set_song_info(Some(changed));
        assert_eq!(node.song_info_version(), after_first + 1);
    }

    #[test]
    fn setting_the_same_song_info_does_not_bump_the_version() {
        let node = NodeVisualizer::new(Arc::new(Visualizer::new()));
        let before = node.song_info_version();
        node.set_song_info(None);
        assert_eq!(node.song_info_version(), before);
        node.set_song_info(Some(info("a.flac", 0.8)));
        assert_eq!(node.song_info_version(), before + 1);
        node.set_song_info(Some(info("a.flac", 0.8)));
        assert_eq!(node.song_info_version(), before + 1);
        node.set_song_info(Some(info("a.flac", 0.7)));
        assert_eq!(node.song_info_version(), before + 2);
        assert_eq!(
            node.lab_version(),
            node.visualizer().plan_version() + before + 2
        );
        node.set_song_info(None);
        assert_eq!(node.song_info_version(), before + 3);
    }
}
