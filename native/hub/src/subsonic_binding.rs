#[cfg(test)]
use crate::service::offline::offline_cache_root;
use crate::{
    macros::RequestSlots,
    messages::{
        AudioAvailability, LibraryContentChanged, LyricContentLine, PlaybackMode, PlaybackState,
        PlaybackStatus, PlayingItemRef, PlaylistItem, PlaylistUpdate, RequestErrorKind,
        RequestFailedResponse, RequestFailureCause, SetRealtimeFFTEnabledRequest,
    },
    node::ReconnectConfig,
    request_error::ExpectedRequestError,
    rpc::UnsupportedReason,
    service::{
        ProtectedTracksProvider, ServiceBinding, ServiceFuture, ServicePlayer,
        covers::{CoverSource, ServiceCoverCache, cover_cache_root},
        folder::prepare_service_library_folder,
        ids::RemoteIdMap,
        lists::{KeptList, ListSpec, ServiceLists, keep_value, kept_value, lists_folder},
        lrclib::SongQuery,
        offline::{
            OfflineCatalogTrack, OfflineCollectionRecord, OfflineDownloadSource, OfflineTrackMeta,
            OfflineTrackSummary, ProbeOutcome, ServiceOfflineCache, ServiceOfflineWorker,
            ServiceReach, sha256_hex,
        },
    },
    utils::Broadcaster,
    visualizer::RANDOM_COVERS,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::str;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;
use tokio::sync::{Notify, watch};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use visualizer::{Visualizer, VisualizerInputs};

use anyhow::Result;
use database::credentials::Credential;
use database::library_registry::ServiceKind;
use database::playing_item::PlayingItemMetadataSummary;
use futures::{FutureExt, SinkExt, StreamExt, future::BoxFuture};
use playback::player::{
    AudioPlaybackNote, AudioRequest, AudioSourceMode, PlayingItem, RemoteAudioError,
    RemoteAudioSource, ServiceTarget, UnavailableReason,
};
use subsonic::{
    SubsonicAlbum, SubsonicArtist, SubsonicClient, SubsonicCredentials, SubsonicJukebox,
    SubsonicProbe, SubsonicSong,
};
use tokio_tungstenite::{connect_async, tungstenite::Message};

use crate::backends::remote::{deliver_visualizer_feed_frame, encode_message};
use crate::subsonic_translate::{
    RESOLVE_PAGE_SIZE, jukebox_error_for_refresh, read_albums_by_name, read_newest_albums,
    read_song_list, read_song_page, subsonic_lyrics_to_lines,
};
use anyhow::Error;
use reqwest::{StatusCode, header};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::iter;
use std::sync as std_sync;
use subsonic::StreamError;
use subsonic::SubsonicError;
use subsonic::SubsonicServerError;
use tokio::time as tokio_time;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(crate) enum SubsonicIdKind {
    Artist,
    Album,
    Track,
    Playlist,
    CoverArt,
}

/// How many fetched songs a binding keeps at most.
const MAX_FETCHED_SONGS: usize = 2000;

/// How long a list read from the server stays current. Past it, the kept list is still given, and
/// read again in the background.
const LIST_TTL: Duration = Duration::from_secs(60);

/// The first songs of the song list, at most `mixes::MAX_COVER_POOL`, each once.
const SONGS: ListSpec = ListSpec {
    name: "songs",
    max_age: LIST_TTL,
};

/// Every album, by name.
const ALBUMS: ListSpec = ListSpec {
    name: "albums",
    max_age: LIST_TTL,
};

/// Every album, newest added first.
const NEWEST_ALBUMS: ListSpec = ListSpec {
    name: "newest-albums",
    max_age: LIST_TTL,
};

/// Every artist, in the order the server lists them.
const ARTISTS: ListSpec = ListSpec {
    name: "artists",
    max_age: LIST_TTL,
};

/// The name the probe is kept beside the lists under.
const PROBE: &str = "probe";

pub(crate) struct SubsonicBinding {
    pub(crate) library_id: Uuid,
    pub(crate) play_on_this_device: bool,
    pub(crate) client: Arc<SubsonicClient>,
    /// What the last check of the server found. A library opened from what it kept checks the
    /// server in the background, and the probe it gets replaces this one.
    pub(crate) probe: Arc<Mutex<SubsonicProbe>>,
    /// Cancelled once the sign-in is renewed, as what a check of the server found under the
    /// sign-in before says nothing of the new one, or the library closes, which takes nothing
    /// from a check any more.
    check_over: CancellationToken,
    /// Serializes credential rotation with epoch-checked auth rejection.
    /// Lock order: always acquire `self.probe` before `self.auth_lock`.
    auth_lock: Arc<Mutex<()>>,
    pub(crate) catalog: Arc<Mutex<SubsonicCatalog>>,
    pub(crate) lists: SubsonicLists,
    pub(crate) covers: Arc<ServiceCoverCache>,
    pub(crate) offline: Arc<ServiceOfflineCache>,
    pub(crate) offline_worker: Arc<ServiceOfflineWorker>,
    pub(crate) reach: Arc<ServiceReach>,
    jukebox_poll: Mutex<Option<CancellationToken>>,
    jukebox_wake: Arc<Notify>,
    /// Whether the jukebox is followed, as the UI's player, until the library closes.
    followed: AtomicBool,
    jukebox_state: Arc<Mutex<Option<JukeboxPollState>>>,
    playback_starts: Mutex<HashMap<String, u64>>,
    /// Songs fetched by id, kept so that what is asked about a song right after it was fetched,
    /// such as the cover of the track that just started, needs no second request.
    fetched_songs: Mutex<HashMap<String, SubsonicSong>>,
    visualizer_feed: Mutex<Option<ActiveFeed>>,
    /// Counts feed link changes, so the node can republish the visualizer inputs.
    feed_link_changes: watch::Sender<u64>,
    /// The visualizer of the node this jukebox plays for, which its feed writes.
    visualizer: Arc<Visualizer>,
    /// What the random groups of the home are drawn with, rotated over time.
    pub(crate) home_seed: u64,
}

/// The running visualizer feed connection loop.
struct ActiveFeed {
    cancel: CancellationToken,
    link: Arc<Mutex<FeedLink>>,
}

/// Whether the feed is expected to deliver data. A feed that is starting counts
/// as live, so opening the library does not flicker the scene; only a failed
/// connect or a dropped connection makes it lost.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FeedLink {
    Live,
    Lost,
}

/// One feed connection ended.
enum FeedSessionEnd {
    Cancelled,
    /// The server could not be reached or refused the subscription.
    NotConnected,
    /// A working connection ended.
    Dropped,
}

#[derive(Clone, Debug, PartialEq)]
struct JukeboxPollState {
    jukebox: SubsonicJukebox,
    /// The cached cover of the current song when this state was published.
    cover_art_path: Option<String>,
    // The server exposes no queue revision, so this local revision is best effort.
    revision: u64,
}

/// What differs from the jukebox state published before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JukeboxChange {
    /// The queue or the playback status changed.
    Queue,
    /// Only the cover of the current song became available.
    CoverOnly,
}

fn current_song(jukebox: &SubsonicJukebox) -> Option<&SubsonicSong> {
    jukebox
        .status
        .current_index
        .and_then(|index| jukebox.playlist.songs.get(index as usize))
}

fn current_cover_id(jukebox: &SubsonicJukebox) -> Option<&str> {
    current_song(jukebox)?.cover_art.as_deref()
}

/// Exponentially backs off idle jukebox polling: 15s -> 30s -> 60s -> 120s cap.
fn idle_poll_interval(consecutive_idle: usize) -> Duration {
    const IDLE_BACKOFF_SECS: [u64; 4] = [15, 30, 60, 120];
    let index = consecutive_idle
        .saturating_sub(1)
        .min(IDLE_BACKOFF_SECS.len() - 1);
    Duration::from_secs(IDLE_BACKOFF_SECS[index])
}

/// Exponentially backs off jukebox polling after errors: 3s -> 6s -> 12s -> 30s cap.
fn error_poll_backoff(consecutive_errors: usize) -> Duration {
    const ERROR_BACKOFF_SECS: [u64; 4] = [3, 6, 12, 30];
    let index = consecutive_errors
        .saturating_sub(1)
        .min(ERROR_BACKOFF_SECS.len() - 1);
    Duration::from_secs(ERROR_BACKOFF_SECS[index])
}

/// Applies +/-20% jitter to a backoff interval to avoid synchronized poll bursts.
fn apply_poll_jitter(duration: Duration) -> Duration {
    let factor = 0.8 + rand::random::<f64>() * 0.4;
    Duration::from_secs_f64((duration.as_secs_f64() * factor).max(0.1))
}

/// Remembers what was published. `None` means the state lock is poisoned;
/// `Some((revision, None))` means nothing changed.
fn record_jukebox(
    state: &Mutex<Option<JukeboxPollState>>,
    jukebox: &SubsonicJukebox,
    cover_art_path: Option<String>,
) -> Option<(u64, Option<JukeboxChange>)> {
    let mut state = state.lock().ok()?;
    let (revision, change) = match state.as_ref() {
        Some(current)
            if current.jukebox == *jukebox && current.cover_art_path == cover_art_path =>
        {
            return Some((current.revision, None));
        }
        Some(current) if current.jukebox == *jukebox => {
            (current.revision, JukeboxChange::CoverOnly)
        }
        Some(current) => (current.revision.saturating_add(1), JukeboxChange::Queue),
        None => (1, JukeboxChange::Queue),
    };
    *state = Some(JukeboxPollState {
        jukebox: jukebox.clone(),
        cover_art_path,
        revision,
    });
    Some((revision, Some(change)))
}

fn broadcast_jukebox(
    broadcaster: &dyn Broadcaster,
    library_id: Uuid,
    jukebox: &SubsonicJukebox,
    revision: u64,
    cover_art_path: Option<String>,
    change: JukeboxChange,
) {
    if change == JukeboxChange::Queue {
        broadcast_jukebox_queue(broadcaster, library_id, jukebox, revision);
    }
    broadcaster.broadcast(&jukebox_playback_status(
        library_id,
        jukebox,
        None,
        cover_art_path,
    ));
}

fn broadcast_jukebox_queue(
    broadcaster: &dyn Broadcaster,
    library_id: Uuid,
    jukebox: &SubsonicJukebox,
    revision: u64,
) {
    let session_id = library_id.to_string();
    let items = jukebox
        .playlist
        .songs
        .iter()
        .map(|song| PlaylistItem {
            unavailable: None,
            item: PlayingItemRef::LibraryTrack {
                library_id: session_id.clone(),
                track: song.id.clone(),
            },
            artist: song.artist.clone().unwrap_or_default(),
            album: song.album.clone().unwrap_or_default(),
            title: song.title.clone(),
            duration: f64::from(song.duration.unwrap_or_default()),
        })
        .collect();
    broadcaster.broadcast(&PlaylistUpdate {
        items,
        session_id: session_id.clone(),
        revision,
    });
}

fn jukebox_playback_status(
    library_id: Uuid,
    jukebox: &SubsonicJukebox,
    feed_position: Option<(PlaybackState, f32)>,
    cover_art_path: Option<String>,
) -> PlaybackStatus {
    let current = current_song(jukebox);
    let polled_position = jukebox.status.position_secs.unwrap_or_default() as f32;
    let position = feed_position.map_or(polled_position, |(_, position)| position);
    let duration = current
        .and_then(|song| song.duration)
        .map(f64::from)
        .unwrap_or_default();
    PlaybackStatus {
        session_id: library_id.to_string(),
        state: feed_position.map_or_else(
            || {
                if jukebox.status.playing {
                    PlaybackState::Playing
                } else if current.is_some() {
                    PlaybackState::Paused
                } else {
                    PlaybackState::Stopped
                }
            },
            |(state, _)| state,
        ),
        progress_seconds: position,
        progress_percentage: if duration > 0.0 {
            position / duration as f32
        } else {
            0.0
        },
        artist: current.and_then(|song| song.artist.clone()),
        album: current.and_then(|song| song.album.clone()),
        title: current.map(|song| song.title.clone()),
        duration,
        index: current
            .and(jukebox.status.current_index)
            .and_then(|index| i32::try_from(index).ok()),
        item: current.map(|song| song.id.clone()),
        item_request: current.map(|song| PlayingItemRef::LibraryTrack {
            library_id: library_id.to_string(),
            track: song.id.clone(),
        }),
        playback_mode: PlaybackMode::Sequential,
        ready: current.is_some(),
        buffering: false,
        cover_art_path,
        lib_path: String::new(),
    }
}

/// The only writer of a feed's link. The node republishes the visualizer inputs
/// when it hears of a change.
fn set_feed_link(
    binding: &Weak<SubsonicBinding>,
    link: &Mutex<FeedLink>,
    cancellation: &CancellationToken,
    next: FeedLink,
) {
    if cancellation.is_cancelled() {
        return;
    }
    {
        let Ok(mut current) = link.lock() else {
            return;
        };
        if *current == next {
            return;
        }
        *current = next;
    }
    if let Some(binding) = binding.upgrade() {
        binding.feed_link_changes.send_modify(|count| *count += 1);
    }
}

/// Connects to the feed and delivers its events until the connection ends.
async fn run_feed_session(
    binding: &Weak<SubsonicBinding>,
    visualizer: &Visualizer,
    client: &SubsonicClient,
    probe: &subsonic::SubsonicProbe,
    broadcaster: &Arc<dyn Broadcaster>,
    link: &Mutex<FeedLink>,
    cancellation: &CancellationToken,
) -> FeedSessionEnd {
    let connect = async {
        let url = match client.rune_visualizer_feed_url(probe).await {
            Ok(url) => url,
            Err(error) => {
                log::warn!("Could not resolve Subsonic visualizer feed: {error}");
                return None;
            }
        };
        match connect_async(url.as_str()).await {
            Ok((socket, _)) => Some(socket),
            Err(error) => {
                log::warn!("Could not connect to Subsonic visualizer feed: {error}");
                None
            }
        }
    };
    let socket = tokio::select! {
        _ = cancellation.cancelled() => return FeedSessionEnd::Cancelled,
        socket = connect => socket,
    };
    let Some(mut socket) = socket else {
        return FeedSessionEnd::NotConnected;
    };
    let fft_payload = match rinf::serialize(&SetRealtimeFFTEnabledRequest {
        enabled: true,
        call_id: None,
    }) {
        Ok(payload) => payload,
        Err(error) => {
            log::warn!("Could not encode Subsonic visualizer feed request: {error}");
            return FeedSessionEnd::NotConnected;
        }
    };
    for (name, body) in [
        ("SubscribeVisualizerFeedRequest", Vec::new()),
        ("SetRealtimeFFTEnabledRequest", fft_payload),
    ] {
        let frame = encode_message(name, &body, None);
        if let Err(error) = socket.send(Message::Binary(frame.into())).await {
            log::warn!("Could not subscribe to Subsonic visualizer feed: {error}");
            return FeedSessionEnd::NotConnected;
        }
    }
    set_feed_link(binding, link, cancellation, FeedLink::Live);
    loop {
        tokio::select! {
            _ = cancellation.cancelled() => {
                let frame = encode_message("UnsubscribeVisualizerFeedRequest", &[], None);
                let _ = socket.send(Message::Binary(frame.into())).await;
                let _ = socket.send(Message::Close(None)).await;
                return FeedSessionEnd::Cancelled;
            }
            message = socket.next() => match message {
                Some(Ok(Message::Binary(payload))) => {
                    if let Err(error) = deliver_visualizer_feed_frame(
                        visualizer,
                        &payload,
                        &**broadcaster,
                        |status| {
                            if let Some(binding) = binding.upgrade() {
                                binding.broadcast_visualizer_feed_status(status);
                            }
                        },
                    ) {
                        log::debug!("Ignoring Subsonic visualizer feed frame: {error:#}");
                    }
                }
                Some(Ok(Message::Close(_))) | None => return FeedSessionEnd::Dropped,
                Some(Err(error)) => {
                    log::debug!("Subsonic visualizer feed ended: {error}");
                    return FeedSessionEnd::Dropped;
                }
                Some(Ok(_)) => {}
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct SubsonicCatalog {
    /// Opaque catalog IDs are scoped to the lifetime of the open Subsonic binding.
    pub(crate) ids: RemoteIdMap<SubsonicIdKind>,
    pub(crate) artists: HashMap<i32, SubsonicArtist>,
    pub(crate) albums: HashMap<i32, SubsonicAlbum>,
    pub(crate) songs: HashMap<i32, SubsonicSong>,
}

impl SubsonicCatalog {
    fn keep_songs(&mut self, songs: &[SubsonicSong]) {
        keep_read(
            &mut self.ids,
            &mut self.songs,
            SubsonicIdKind::Track,
            songs,
            |song| song.id.as_str(),
        );
    }

    fn keep_albums(&mut self, albums: &[SubsonicAlbum]) {
        keep_read(
            &mut self.ids,
            &mut self.albums,
            SubsonicIdKind::Album,
            albums,
            |album| album.id.as_str(),
        );
    }

    /// Forgets what the server told of the items, which another account may not be let see. The
    /// ids stay, so an id the UI holds names the same item, which the server is asked about.
    fn forget_metadata(&mut self) {
        self.artists.clear();
        self.albums.clear();
        self.songs.clear();
    }

    fn keep_artists(&mut self, artists: &[SubsonicArtist]) {
        keep_read(
            &mut self.ids,
            &mut self.artists,
            SubsonicIdKind::Artist,
            artists,
            |artist| artist.id.as_str(),
        );
    }
}

/// Keeps the items of a list read from the server, under the ids this library gives them, in
/// place of what was kept of them. An item no id can be given to any more is left out here: the
/// request that shows it numbers it, and tells of it.
fn keep_read<T: Clone>(
    ids: &mut RemoteIdMap<SubsonicIdKind>,
    held: &mut HashMap<i32, T>,
    kind: SubsonicIdKind,
    items: &[T],
    remote_id: fn(&T) -> &str,
) {
    for item in items {
        if let Ok(id) = ids.intern(kind, remote_id(item)) {
            held.insert(id, item.clone());
        }
    }
}

/// The lists a Subsonic library keeps, each read as the server lists it. A read keeps what it
/// brings in the catalog too, in place of what was kept of the same items.
pub(crate) struct SubsonicLists {
    kept: Arc<ServiceLists>,
    pub(crate) songs: KeptList<Vec<SubsonicSong>, SubsonicError>,
    pub(crate) albums: KeptList<Vec<SubsonicAlbum>, SubsonicError>,
    pub(crate) newest_albums: KeptList<Vec<SubsonicAlbum>, SubsonicError>,
    pub(crate) artists: KeptList<Vec<SubsonicArtist>, SubsonicError>,
}

/// Reads a list with the client.
type ReadList<T> = fn(Arc<SubsonicClient>) -> BoxFuture<'static, Result<Vec<T>, SubsonicError>>;

impl SubsonicLists {
    fn new(
        dir: PathBuf,
        client: &Arc<SubsonicClient>,
        catalog: &Arc<Mutex<SubsonicCatalog>>,
        broadcaster: Arc<dyn Broadcaster>,
    ) -> Self {
        // The lists are the account's that signs in, which the username names on a server. A page
        // that shows a list reads it again once a read brings another.
        let kept = Arc::new(ServiceLists::new(
            dir,
            client.user().as_deref(),
            move || {
                broadcaster.broadcast(&LibraryContentChanged {
                    path: String::new(),
                });
            },
        ));
        Self {
            songs: declare_list(
                &kept,
                SONGS,
                (client, catalog),
                |client| async move { read_song_list(&client).await }.boxed(),
                SubsonicCatalog::keep_songs,
            ),
            albums: declare_list(
                &kept,
                ALBUMS,
                (client, catalog),
                |client| async move { read_albums_by_name(&client).await }.boxed(),
                SubsonicCatalog::keep_albums,
            ),
            newest_albums: declare_list(
                &kept,
                NEWEST_ALBUMS,
                (client, catalog),
                |client| async move { read_newest_albums(&client, usize::MAX).await }.boxed(),
                SubsonicCatalog::keep_albums,
            ),
            artists: declare_list(
                &kept,
                ARTISTS,
                (client, catalog),
                |client| async move { client.artists().await }.boxed(),
                SubsonicCatalog::keep_artists,
            ),
            kept,
        }
    }
}

/// Declares the list `spec` names on `lists`, which `read` reads with the client, and whose items
/// the catalog keeps with `keep` once the list keeps them.
fn declare_list<T>(
    lists: &ServiceLists,
    spec: ListSpec,
    (client, catalog): (&Arc<SubsonicClient>, &Arc<Mutex<SubsonicCatalog>>),
    read: ReadList<T>,
    keep: fn(&mut SubsonicCatalog, &[T]),
) -> KeptList<Vec<T>, SubsonicError>
where
    T: Serialize + DeserializeOwned + PartialEq + Send + Sync + 'static,
{
    let (client, catalog) = (Arc::clone(client), Arc::clone(catalog));
    lists.declare(
        spec,
        move || read(Arc::clone(&client)),
        // Only a list the list keeps, so never one read for the account signed in before.
        move |list: &Vec<T>| {
            keep(
                &mut catalog.lock().unwrap_or_else(PoisonError::into_inner),
                list,
            )
        },
    )
}

#[derive(Debug, thiserror::Error)]
enum SubsonicOfflineStreamError {
    #[error("Subsonic stream unreachable")]
    Unreachable,
    #[error("Subsonic stream server error")]
    ServerError,
    #[error("Subsonic stream credentials rejected")]
    CredentialsRejected,
    #[error("Subsonic stream track gone")]
    TrackGone,
    #[error("Subsonic stream rejected")]
    Rejected,
}

pub(crate) fn subsonic_account_scope(username: Option<&str>) -> String {
    sha256_hex(&format!("subsonic:{}", username.unwrap_or_default()))
}

pub(crate) fn reject_subsonic_auth_for_epoch(
    client: &SubsonicClient,
    auth_lock: &Mutex<()>,
    expected_epoch: Option<u64>,
    offline: &Arc<ServiceOfflineCache>,
    reach: Option<&ServiceReach>,
) -> bool {
    let newly_revoked = {
        let _auth = auth_lock.lock().unwrap_or_else(PoisonError::into_inner);
        if expected_epoch.is_some_and(|epoch| client.credentials_epoch() != epoch) {
            return false;
        }
        // Stop probing on any current-epoch auth rejection without acquiring `io_lock` or
        // running disk I/O while `auth_lock` (or `probe`) is held.
        let newly_revoked = offline.revoke_in_memory_and_spawn_purge();
        if let Some(reach) = reach {
            reach.stop_probe();
        }
        newly_revoked
    };
    if newly_revoked {
        offline.notify_changed();
    }
    true
}

const MAX_SUBSONIC_RULE_TRACKS: usize = 10_000;

async fn read_all_songs_for_rule(
    client: &SubsonicClient,
    page_size: u32,
    max_tracks: usize,
) -> Result<Vec<SubsonicSong>> {
    let mut songs = Vec::new();
    let mut seen = HashSet::new();
    let mut offset: u32 = 0;
    loop {
        let page = read_song_page(client, offset, page_size).await?;
        if page.is_empty() {
            break;
        }
        let page_len = page.len();
        let before = songs.len();
        for song in page {
            if song.id.is_empty() || !seen.insert(song.id.clone()) {
                continue;
            }
            if songs.len() >= max_tracks {
                return Err(ExpectedRequestError::invalid_input(format!(
                    "download rule exceeds maximum supported track count ({max_tracks})"
                ))
                .into());
            }
            songs.push(song);
        }
        if songs.len() == before {
            return Err(ExpectedRequestError::UnexpectedResponse {
                expected: "advancing Subsonic song page".into(),
                actual: "repeated song page".into(),
            }
            .into());
        }
        let Some(next_offset) = u32::try_from(page_len)
            .ok()
            .and_then(|n| offset.checked_add(n))
        else {
            return Err(ExpectedRequestError::invalid_input(format!(
                "download rule exceeds maximum supported track count ({max_tracks})"
            ))
            .into());
        };
        offset = next_offset;
    }
    Ok(songs)
}

struct SubsonicOfflineSource {
    client: Arc<SubsonicClient>,
    probe: Arc<dyn Fn() -> SubsonicProbe + Send + Sync>,
    reach: Arc<ServiceReach>,
}

impl OfflineDownloadSource for SubsonicOfflineSource {
    fn prepare_track<'a>(&'a self, track_key: &'a str) -> BoxFuture<'a, Result<OfflineTrackMeta>> {
        Box::pin(async move {
            let song = match self.client.song(track_key).await {
                Ok(song) => {
                    self.reach.mark_online();
                    song
                }
                Err(error) => {
                    if matches!(error, SubsonicError::Transport(_)) {
                        self.reach.mark_offline();
                    }
                    return Err(error.into());
                }
            };
            let raw_artist = song.artist.clone().unwrap_or_default();
            let raw_title = song.title.clone();
            Ok(OfflineTrackMeta {
                summary: OfflineTrackSummary {
                    title: if song.title.is_empty() {
                        "Unknown Title".to_owned()
                    } else {
                        song.title
                    },
                    artist: song.artist.unwrap_or_else(|| "Unknown Artist".to_owned()),
                    album: song.album.unwrap_or_else(|| "Unknown Album".to_owned()),
                    duration: f64::from(song.duration.unwrap_or_default()),
                    track_number: song
                        .track
                        .and_then(|n| i32::try_from(n).ok())
                        .unwrap_or_default(),
                },
                preferred_ext: song.suffix,
                cover_key: song.cover_art.filter(|c| !c.is_empty()),
                raw_artist: Some(raw_artist),
                raw_title: Some(raw_title),
            })
        })
    }

    fn open_stream<'a>(&'a self, track_key: &'a str) -> BoxFuture<'a, Result<reqwest::Response>> {
        Box::pin(async move {
            match self.client.stream(track_key, None).await {
                Ok(response) => {
                    self.reach.mark_online();
                    Ok(response)
                }
                Err(error) => {
                    let typed = match error {
                        StreamError::Unreachable => {
                            self.reach.mark_offline();
                            SubsonicOfflineStreamError::Unreachable
                        }
                        StreamError::ServerError => SubsonicOfflineStreamError::ServerError,
                        StreamError::CredentialsRejected => {
                            SubsonicOfflineStreamError::CredentialsRejected
                        }
                        StreamError::TrackGone => SubsonicOfflineStreamError::TrackGone,
                        StreamError::Rejected => SubsonicOfflineStreamError::Rejected,
                    };
                    Err(Error::new(typed))
                }
            }
        })
    }

    fn fetch_cover<'a>(&'a self, cover_key: &'a str) -> BoxFuture<'a, Result<Vec<u8>>> {
        let client = Arc::clone(&self.client);
        let reach = Arc::clone(&self.reach);
        let key = cover_key.to_owned();
        Box::pin(async move {
            match client.cover_art(&key, None).await {
                Ok(bytes) => {
                    reach.mark_online();
                    Ok(bytes)
                }
                Err(error) => {
                    if matches!(error, SubsonicError::Transport(_)) {
                        reach.mark_offline();
                    }
                    Err(error.into())
                }
            }
        })
    }

    fn fetch_lyrics<'a>(
        &'a self,
        track_key: &'a str,
        meta: &'a OfflineTrackMeta,
    ) -> BoxFuture<'a, Result<Option<Vec<LyricContentLine>>>> {
        let client = Arc::clone(&self.client);
        let probe = (self.probe)();
        let track = track_key.to_owned();
        let artist = meta
            .raw_artist
            .as_deref()
            .unwrap_or(&meta.summary.artist)
            .to_owned();
        let title = meta
            .raw_title
            .as_deref()
            .unwrap_or(&meta.summary.title)
            .to_owned();
        Box::pin(async move {
            let needs_extension = probe
                .extensions
                .iter()
                .any(|(name, _)| name == "songLyrics");
            let lyrics = if needs_extension {
                client.lyrics_by_song_id(&track).await
            } else {
                client.lyrics(&artist, &title).await
            };
            match lyrics {
                Ok(lyrics) => {
                    let lines = subsonic_lyrics_to_lines(lyrics);
                    Ok((!lines.is_empty()).then_some(lines))
                }
                Err(_) => Ok(None),
            }
        })
    }

    fn is_unreachable_error(&self, error: &anyhow::Error) -> bool {
        error.chain().any(|cause| {
            matches!(
                cause.downcast_ref::<SubsonicError>(),
                Some(SubsonicError::Transport(_))
            ) || matches!(
                cause.downcast_ref::<SubsonicOfflineStreamError>(),
                Some(SubsonicOfflineStreamError::Unreachable)
            )
        })
    }

    fn is_online(&self) -> bool {
        self.reach.is_online()
    }
}

pub(crate) fn is_subsonic_auth_rejection(error: &SubsonicError) -> bool {
    matches!(
        error,
        SubsonicError::Server {
            kind: SubsonicServerError::WrongCredentials
                | SubsonicServerError::NotAuthorized
                | SubsonicServerError::InvalidApiKey,
            ..
        } | SubsonicError::HttpStatus(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN)
    )
}

impl SubsonicBinding {
    #[cfg(test)]
    pub(crate) fn new(
        client: SubsonicClient,
        probe: subsonic::SubsonicProbe,
        config_dir: PathBuf,
        library_id: Uuid,
        play_on_this_device: bool,
        broadcaster: Arc<dyn Broadcaster>,
        visualizer: Arc<Visualizer>,
    ) -> Self {
        Self::new_with_reach(
            client,
            probe,
            config_dir,
            library_id,
            play_on_this_device,
            broadcaster,
            visualizer,
            true,
        )
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_with_reach(
        client: SubsonicClient,
        probe: subsonic::SubsonicProbe,
        config_dir: PathBuf,
        library_id: Uuid,
        play_on_this_device: bool,
        broadcaster: Arc<dyn Broadcaster>,
        visualizer: Arc<Visualizer>,
        initial_online: bool,
    ) -> Self {
        let scope = subsonic_account_scope(client.user().as_deref());
        let offline = ServiceOfflineCache::open_scoped(
            offline_cache_root(&config_dir, library_id),
            library_id,
            scope,
            Arc::clone(&broadcaster),
        );
        Self::new_with_cache(
            client,
            probe,
            config_dir,
            library_id,
            play_on_this_device,
            broadcaster,
            visualizer,
            offline,
            initial_online,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_with_cache(
        client: SubsonicClient,
        probe: subsonic::SubsonicProbe,
        config_dir: PathBuf,
        library_id: Uuid,
        play_on_this_device: bool,
        broadcaster: Arc<dyn Broadcaster>,
        visualizer: Arc<Visualizer>,
        offline: Arc<ServiceOfflineCache>,
        initial_online: bool,
        start_worker: bool,
    ) -> Self {
        prepare_service_library_folder(&config_dir, library_id);
        let client = Arc::new(client);
        let catalog = Arc::new(Mutex::new(SubsonicCatalog::default()));
        let lists = SubsonicLists::new(
            lists_folder(&config_dir, library_id),
            &client,
            &catalog,
            Arc::clone(&broadcaster),
        );
        let offline_worker = ServiceOfflineWorker::new(Arc::clone(&offline));
        let reach = ServiceReach::new(Arc::clone(&broadcaster), initial_online);
        let probe_state = Arc::new(Mutex::new(probe));
        let auth_lock = Arc::new(Mutex::new(()));
        let hook_client = Arc::downgrade(&client);
        let hook_auth_lock = Arc::clone(&auth_lock);
        let hook_offline = Arc::clone(&offline);
        let hook_reach = Arc::downgrade(&reach);
        client.set_auth_rejection_hook(Arc::new(move |epoch| {
            if let Some(client) = hook_client.upgrade() {
                let reach = hook_reach.upgrade();
                reject_subsonic_auth_for_epoch(
                    &client,
                    &hook_auth_lock,
                    Some(epoch),
                    &hook_offline,
                    reach.as_deref(),
                );
            }
        }));
        let probe_client = Arc::clone(&client);
        let probe_offline = Arc::clone(&offline);
        reach.set_probe(Arc::new(move || {
            let client = Arc::clone(&probe_client);
            let offline = Arc::clone(&probe_offline);
            Box::pin(async move {
                match client.probe().await {
                    Ok(_) => ProbeOutcome::Online,
                    Err(error) => {
                        if is_subsonic_auth_rejection(&error) && offline.is_revoked() {
                            return ProbeOutcome::Stop;
                        }
                        ProbeOutcome::Offline
                    }
                }
            })
        }));
        let wake_worker = Arc::downgrade(&offline_worker);
        reach.set_on_online(Arc::new(move || {
            if let Some(worker) = wake_worker.upgrade() {
                worker.wake();
            }
        }));
        if play_on_this_device && start_worker {
            let snapshot_probe = Arc::clone(&probe_state);
            offline_worker.start(Arc::new(SubsonicOfflineSource {
                client: Arc::clone(&client),
                probe: Arc::new(move || {
                    snapshot_probe
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .clone()
                }),
                reach: Arc::clone(&reach),
            }));
        }
        if !initial_online {
            reach.ensure_probe_running();
        }
        Self {
            library_id,
            play_on_this_device,
            lists,
            client,
            probe: probe_state,
            check_over: CancellationToken::new(),
            auth_lock,
            catalog,
            covers: Arc::new(ServiceCoverCache::new(
                cover_cache_root(&config_dir, library_id),
                broadcaster,
            )),
            offline,
            offline_worker,
            reach,
            jukebox_poll: Mutex::new(None),
            jukebox_wake: Arc::new(Notify::new()),
            followed: AtomicBool::new(false),
            jukebox_state: Arc::new(Mutex::new(None)),
            playback_starts: Mutex::new(HashMap::new()),
            fetched_songs: Mutex::new(HashMap::new()),
            visualizer_feed: Mutex::new(None),
            feed_link_changes: watch::channel(0).0,
            visualizer,
            home_seed: rand::random(),
        }
    }

    /// Revokes offline cache and stops reconnect probing after an auth rejection from the server,
    /// unless credentials rotated since `expected_epoch`. Same-account rejections keep `lists.kept`.
    pub(crate) fn handle_auth_rejection_for_epoch(&self, expected_epoch: Option<u64>) -> bool {
        reject_subsonic_auth_for_epoch(
            &self.client,
            &self.auth_lock,
            expected_epoch,
            &self.offline,
            Some(&self.reach),
        )
    }

    /// Revokes offline cache, clears kept lists/probe, and stops reconnect probing after an auth
    /// rejection from the server.
    pub(crate) fn handle_auth_rejection(&self) {
        let _ = self.handle_auth_rejection_for_epoch(None);
    }

    pub(crate) fn availability_for_track(&self, track_id: &str) -> AudioAvailability {
        if self.play_on_this_device && self.offline.is_cached(track_id) {
            AudioAvailability::Local
        } else if !self.reach.is_online() {
            AudioAvailability::Unavailable
        } else {
            AudioAvailability::RemoteOnly
        }
    }

    /// Replaces session-interned integer IDs in offline rule queries with stable remote
    /// Subsonic IDs so rules remain identifiable across restarts.
    pub(crate) fn canonicalize_rule_queries(
        &self,
        queries: &[(String, String)],
    ) -> Vec<(String, String)> {
        let catalog = self.catalog.lock().unwrap_or_else(PoisonError::into_inner);
        queries
            .iter()
            .map(|(op, param)| {
                let kind = match op.as_str() {
                    "lib::playlist" => Some(SubsonicIdKind::Playlist),
                    "lib::album" => Some(SubsonicIdKind::Album),
                    "lib::artist" => Some(SubsonicIdKind::Artist),
                    "lib::track" => Some(SubsonicIdKind::Track),
                    _ => None,
                };
                let resolved = kind
                    .and_then(|kind| {
                        param
                            .trim()
                            .parse::<i32>()
                            .ok()
                            .and_then(|id| catalog.ids.resolve(kind, id).ok())
                            .map(str::to_owned)
                    })
                    .unwrap_or_else(|| param.clone());
                (op.clone(), resolved)
            })
            .collect()
    }

    fn handle_rule_error(&self, error: SubsonicError) -> anyhow::Error {
        if matches!(error, SubsonicError::Transport(_)) {
            self.reach.mark_offline();
        }
        error.into()
    }

    async fn resolve_rule_tracks(
        &self,
        canonical_queries: &[(String, String)],
        mix_id: Option<i32>,
        expected_gen: u64,
    ) -> Result<Vec<String>> {
        if mix_id.is_some() || canonical_queries.len() != 1 {
            return Err(ExpectedRequestError::Unsupported {
                request: "SetDownloadRuleRequest",
                reason: UnsupportedReason::NotImplemented,
            }
            .into());
        }
        let resolve_epoch = self.client.credentials_epoch();
        let mut songs: Vec<SubsonicSong> = Vec::new();
        let mut playlist_occurrence_keys: Vec<String> = Vec::new();
        let mut col_playlist: Option<(i32, String, String)> = None;
        let mut col_album: Option<(i32, String, String)> = None;
        let mut col_artist: Option<(i32, String, String)> = None;

        let (op, param) = &canonical_queries[0];
        let trimmed = param.trim();
        match op.as_str() {
            "lib::playlist" => {
                let remote_id = trimmed.to_owned();
                let detail = self
                    .client
                    .playlist(&remote_id)
                    .await
                    .map_err(|e| self.handle_rule_error(e))?;
                self.reach.mark_online();
                let local_id = {
                    let mut cat = self.catalog.lock().unwrap_or_else(PoisonError::into_inner);
                    cat.ids
                        .intern(SubsonicIdKind::Playlist, &remote_id)
                        .unwrap_or(1)
                };
                col_playlist = Some((local_id, remote_id, detail.name));
                playlist_occurrence_keys = detail
                    .songs
                    .iter()
                    .filter(|s| !s.id.is_empty())
                    .map(|s| s.id.clone())
                    .collect();
                songs = detail.songs;
            }
            "lib::album" => {
                let remote_id = trimmed.to_owned();
                let mut detail = self
                    .client
                    .album(&remote_id)
                    .await
                    .map_err(|e| self.handle_rule_error(e))?;
                self.reach.mark_online();
                detail.songs.sort_by_key(|song| {
                    (
                        song.disc.unwrap_or_default(),
                        song.track.unwrap_or_default(),
                    )
                });
                let local_id = {
                    let mut cat = self.catalog.lock().unwrap_or_else(PoisonError::into_inner);
                    cat.ids
                        .intern(SubsonicIdKind::Album, &remote_id)
                        .unwrap_or(1)
                };
                col_album = Some((local_id, remote_id, detail.name));
                songs = detail.songs;
            }
            "lib::artist" => {
                let remote_id = trimmed.to_owned();
                let detail = self
                    .client
                    .artist(&remote_id)
                    .await
                    .map_err(|e| self.handle_rule_error(e))?;
                self.reach.mark_online();
                let local_id = {
                    let mut cat = self.catalog.lock().unwrap_or_else(PoisonError::into_inner);
                    cat.ids
                        .intern(SubsonicIdKind::Artist, &remote_id)
                        .unwrap_or(1)
                };
                col_artist = Some((local_id, remote_id, detail.name));
                for album in detail.albums {
                    let mut album_detail = self
                        .client
                        .album(&album.id)
                        .await
                        .map_err(|e| self.handle_rule_error(e))?;
                    album_detail.songs.sort_by_key(|song| {
                        (
                            song.disc.unwrap_or_default(),
                            song.track.unwrap_or_default(),
                        )
                    });
                    songs.extend(album_detail.songs);
                }
            }
            "lib::track" => {
                let remote_id = trimmed.to_owned();
                let song = self
                    .client
                    .song(&remote_id)
                    .await
                    .map_err(|e| self.handle_rule_error(e))?;
                self.reach.mark_online();
                songs.push(song);
            }
            "lib::all" => {
                songs = read_all_songs_for_rule(
                    &self.client,
                    RESOLVE_PAGE_SIZE,
                    MAX_SUBSONIC_RULE_TRACKS,
                )
                .await
                .inspect_err(|e| {
                    if matches!(
                        e.downcast_ref::<SubsonicError>(),
                        Some(SubsonicError::Transport(_))
                    ) {
                        self.reach.mark_offline();
                    }
                })?;
                self.reach.mark_online();
            }
            _ => {
                return Err(ExpectedRequestError::Unsupported {
                    request: "SetDownloadRuleRequest",
                    reason: UnsupportedReason::NotImplemented,
                }
                .into());
            }
        }

        let mut seen = HashSet::new();
        let mut track_keys = Vec::new();
        let mut snapshot_tracks = Vec::new();
        let mut songs_to_remember = Vec::new();
        for song in songs {
            if song.id.is_empty() || !seen.insert(song.id.clone()) {
                continue;
            }
            songs_to_remember.push((song.id.clone(), song.clone()));
            snapshot_tracks.push(OfflineCatalogTrack {
                track_key: song.id.clone(),
                peer_id: None,
                summary: OfflineTrackSummary {
                    title: if song.title.is_empty() {
                        "Unknown Title".to_owned()
                    } else {
                        song.title.clone()
                    },
                    artist: song
                        .artist
                        .clone()
                        .unwrap_or_else(|| "Unknown Artist".to_owned()),
                    album: song
                        .album
                        .clone()
                        .unwrap_or_else(|| "Unknown Album".to_owned()),
                    duration: f64::from(song.duration.unwrap_or_default()),
                    track_number: song
                        .track
                        .and_then(|n| i32::try_from(n).ok())
                        .unwrap_or_default(),
                },
                cover_key: song.cover_art.filter(|c| !c.is_empty()),
            });
            track_keys.push(song.id);
        }
        let album_track_keys = col_album.as_ref().map(|_| track_keys.clone());
        let artist_track_keys = col_artist.as_ref().map(|_| track_keys.clone());
        self.offline
            .update_catalog_for_gen_async(Some(expected_gen), move |catalog| {
                for track in snapshot_tracks {
                    catalog.upsert_track(track);
                }
                if let Some((id, remote_id, name)) = col_playlist {
                    catalog.upsert_playlist(OfflineCollectionRecord {
                        id,
                        remote_id: Some(remote_id),
                        name,
                        track_keys: playlist_occurrence_keys,
                    });
                }
                if let Some((id, remote_id, name)) = col_album {
                    catalog.upsert_album(OfflineCollectionRecord {
                        id,
                        remote_id: Some(remote_id),
                        name,
                        track_keys: album_track_keys.unwrap_or_default(),
                    });
                }
                if let Some((id, remote_id, name)) = col_artist {
                    catalog.upsert_artist(OfflineCollectionRecord {
                        id,
                        remote_id: Some(remote_id),
                        name,
                        track_keys: artist_track_keys.unwrap_or_default(),
                    });
                }
            })
            .await?;
        // Lock order matches `renew_sign_in`: `auth_lock` before `fetched_songs`.
        let _auth = self
            .auth_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.client.credentials_epoch() == resolve_epoch {
            for (id, song) in songs_to_remember {
                self.remember_song(&id, song);
            }
        }
        Ok(track_keys)
    }

    /// What the last check of the server of the library `library_id` found for the account
    /// `user`, kept when the library was opened before with that account. It reads the file, so
    /// it blocks.
    pub(crate) fn kept_probe(
        config_dir: &Path,
        library_id: Uuid,
        user: &str,
    ) -> Option<SubsonicProbe> {
        kept_value(config_dir, library_id, Some(user), PROBE)
    }

    /// Keeps `probe`, what the check of a new sign-in to the server of the library `library_id` as
    /// `user` found, so the library opens with it next time.
    pub(crate) fn keep_verified_probe(
        config_dir: &Path,
        library_id: Uuid,
        user: &str,
        probe: SubsonicProbe,
    ) {
        keep_value(config_dir, library_id, Some(user), PROBE, probe);
    }

    /// What the last check of the server found: the roles of the account and what the server
    /// declares.
    pub(crate) fn probe(&self) -> SubsonicProbe {
        self.probe
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Keeps the probe on disk, so the library opens from it next time.
    pub(crate) fn keep_probe(&self) {
        self.lists.kept.keep(PROBE, self.probe());
    }

    /// Takes what the check of the server, made under the sign-in the library opened with,
    /// found, unless the sign-in was renewed or the library closed since: a probe replaces the
    /// kept one, on disk too, and a sign-in the server rejects asks for a new one. A jukebox that
    /// is followed is followed again as the probe has it now. Says whether the probe changed.
    pub(crate) fn take_check(
        self: &Arc<Self>,
        probed: Result<SubsonicProbe, SubsonicError>,
    ) -> bool {
        // A renewal and a close cancel under this lock, so each comes wholly before the check is
        // taken, which it then ends, or wholly after.
        let mut kept = self.probe.lock().unwrap_or_else(PoisonError::into_inner);
        if self.check_over.is_cancelled() {
            return false;
        }
        match probed {
            Ok(probe) => {
                self.reach.mark_online();
                let changed = *kept != probe;
                let follow_again = probe.roles.jukebox_role != kept.roles.jukebox_role
                    || probe.supports_rune_visualizer_feed()
                        != kept.supports_rune_visualizer_feed();
                *kept = probe.clone();
                // Kept on disk under the lock, so a renewal to another account clears it after.
                self.lists.kept.keep(PROBE, probe);
                drop(kept);
                if follow_again && self.followed.load(Ordering::Acquire) {
                    // Followed again as the probe has it now: polled, with the feed the server
                    // declares, while the account has the role, and not at all without it.
                    self.stop_jukebox_polling();
                    self.start_jukebox_polling();
                    // A close meanwhile stops what this started.
                    if !self.followed.load(Ordering::Acquire) {
                        self.stop_jukebox_polling();
                    }
                }
                changed
            }
            // A server in front of Subsonic may refuse the sign-in by its HTTP status, as the
            // stream treats it.
            Err(
                SubsonicError::Server {
                    kind:
                        SubsonicServerError::WrongCredentials
                        | SubsonicServerError::NotAuthorized
                        | SubsonicServerError::InvalidApiKey,
                    ..
                }
                | SubsonicError::HttpStatus(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN),
            ) => {
                self.handle_auth_rejection();
                self.ask_for_sign_in("Subsonic server check");
                false
            }
            Err(error) => {
                if matches!(error, SubsonicError::Transport(_)) {
                    self.reach.mark_offline();
                }
                log::info!("Could not check the Subsonic server: {error}");
                false
            }
        }
    }

    /// Cancelled once the sign-in is renewed or the library closes, after which the check of the
    /// server under the sign-in it opened with is over.
    pub(crate) fn check_over(&self) -> CancellationToken {
        self.check_over.clone()
    }

    /// Asks the UI for a new sign-in, as the server rejects the one the library keeps, which
    /// `request` found.
    pub(crate) fn ask_for_sign_in(&self, request: &str) {
        self.covers.broadcaster.broadcast(&RequestFailedResponse {
            request: request.into(),
            call_id: None,
            kind: RequestErrorKind::PermissionDenied,
            detail: "Subsonic account is not authorized for this request".into(),
            cause: Some(RequestFailureCause::ServiceSignInRequired {
                record_id: self.library_id.to_string(),
            }),
        });
    }

    pub(crate) fn wake_jukebox_polling(&self) {
        self.jukebox_wake.notify_one();
    }

    pub(crate) fn start_jukebox_polling(self: &Arc<Self>) {
        if self.play_on_this_device {
            return;
        }
        if !self.probe().roles.jukebox_role {
            return;
        }
        let Ok(mut poll) = self.jukebox_poll.lock() else {
            return;
        };
        if let Some(token) = poll.take() {
            token.cancel();
        }
        let cancellation = self.covers.cancellation.child_token();
        *poll = Some(cancellation.clone());
        self.start_visualizer_feed();
        let client = Arc::clone(&self.client);
        let library_id = self.library_id;
        let broadcaster = Arc::clone(&self.covers.broadcaster);
        let covers = Arc::clone(&self.covers);
        let binding_state = Arc::clone(&self.jukebox_state);
        let jukebox_wake = Arc::clone(&self.jukebox_wake);
        tokio::spawn(async move {
            const ACTIVE_POLL_INTERVAL: Duration = Duration::from_secs(3);

            let mut consecutive_errors: usize = 0;
            let mut consecutive_idle: usize = 0;
            loop {
                let result = tokio::select! {
                    _ = cancellation.cancelled() => break,
                    result = async {
                        let status = client.jukebox_status().await?;
                        let cached = binding_state
                            .lock()
                            .ok()
                            .and_then(|state| state.as_ref().map(|entry| entry.jukebox.clone()));
                        let needs_playlist_refresh = match cached.as_ref() {
                            None => true,
                            Some(previous) => {
                                previous.status.current_index != status.current_index
                                    || previous.status.playing != status.playing
                                    || status.current_index.is_some_and(|index| {
                                        index as usize >= previous.playlist.songs.len()
                                    })
                            }
                        };
                        let mut jukebox = if needs_playlist_refresh {
                            client.jukebox_get().await?
                        } else {
                            cached.expect("cached jukebox present when refresh not needed")
                        };
                        jukebox.status = status;
                        Ok::<_, subsonic::SubsonicError>(jukebox)
                    } => result,
                };
                let next_sleep = match result {
                    Ok(jukebox) => {
                        consecutive_errors = 0;
                        let sleep_duration = if jukebox.status.playing {
                            consecutive_idle = 0;
                            ACTIVE_POLL_INTERVAL
                        } else {
                            consecutive_idle = consecutive_idle.saturating_add(1);
                            apply_poll_jitter(idle_poll_interval(consecutive_idle))
                        };
                        let cover_id = current_cover_id(&jukebox);
                        let cover = match cover_id {
                            Some(id) => covers.cached_path(id).await.ok().flatten(),
                            None => None,
                        };
                        if let Some((revision, Some(change))) =
                            record_jukebox(&binding_state, &jukebox, cover.clone())
                        {
                            if change == JukeboxChange::Queue {
                                let uncached = cover_id.filter(|_| cover.is_none());
                                covers.schedule_playing(
                                    Arc::clone(&client),
                                    uncached.map(str::to_owned),
                                );
                            }
                            broadcast_jukebox(
                                &*broadcaster,
                                library_id,
                                &jukebox,
                                revision,
                                cover,
                                change,
                            );
                        }
                        sleep_duration
                    }
                    Err(error) => {
                        log::debug!("Subsonic jukebox status poll failed: {error}");
                        consecutive_errors = consecutive_errors.saturating_add(1);
                        apply_poll_jitter(error_poll_backoff(consecutive_errors))
                    }
                };
                tokio::select! {
                    _ = cancellation.cancelled() => break,
                    _ = jukebox_wake.notified() => {
                        consecutive_idle = 0;
                        consecutive_errors = 0;
                    }
                    _ = tokio_time::sleep(next_sleep) => {}
                }
            }
        });
    }

    pub(crate) fn stop_jukebox_polling(&self) {
        if let Ok(mut poll) = self.jukebox_poll.lock()
            && let Some(token) = poll.take()
        {
            token.cancel();
        }
        if let Ok(mut feed) = self.visualizer_feed.lock()
            && let Some(active) = feed.take()
        {
            active.cancel.cancel();
        }
    }

    fn broadcast_visualizer_feed_status(&self, status: &PlaybackStatus) {
        let polled = self
            .jukebox_state
            .lock()
            .ok()
            .and_then(|state| state.as_ref().cloned());
        let Some(polled) = polled else {
            return;
        };
        let Some(current) = current_song(&polled.jukebox) else {
            return;
        };
        let matches_current_track = matches!(
            status.item_request.as_ref(),
            Some(PlayingItemRef::LibraryTrack { track, .. }) if track == &current.id
        );
        if !matches_current_track {
            return;
        }
        self.covers.broadcaster.broadcast(&jukebox_playback_status(
            self.library_id,
            &polled.jukebox,
            Some((status.state, status.progress_seconds)),
            polled.cover_art_path.clone(),
        ));
    }

    fn start_visualizer_feed(self: &Arc<Self>) {
        let probe = self.probe();
        if !probe.supports_rune_visualizer_feed() {
            return;
        }
        let Ok(mut feed) = self.visualizer_feed.lock() else {
            return;
        };
        if let Some(active) = feed.take() {
            active.cancel.cancel();
        }
        let cancellation = self.covers.cancellation.child_token();
        let link = Arc::new(Mutex::new(FeedLink::Live));
        *feed = Some(ActiveFeed {
            cancel: cancellation.clone(),
            link: Arc::clone(&link),
        });
        let client = Arc::clone(&self.client);
        let broadcaster = Arc::clone(&self.covers.broadcaster);
        let visualizer = Arc::clone(&self.visualizer);
        let binding = Arc::downgrade(self);
        tokio::spawn(async move {
            // Same waits as a Rune peer's reconnect; a feed has no deadline because it
            // lives as long as the jukebox is the current player.
            let config = ReconnectConfig::default();
            let backoff = || {
                config
                    .delays
                    .into_iter()
                    .chain(iter::repeat(config.interval))
            };
            let mut delays = backoff();
            loop {
                let end = run_feed_session(
                    &binding,
                    &visualizer,
                    &client,
                    &probe,
                    &broadcaster,
                    &link,
                    &cancellation,
                )
                .await;
                match end {
                    FeedSessionEnd::Cancelled => break,
                    FeedSessionEnd::Dropped => delays = backoff(),
                    FeedSessionEnd::NotConnected => {}
                }
                set_feed_link(&binding, &link, &cancellation, FeedLink::Lost);
                let delay = delays.next().unwrap_or(config.interval);
                tokio::select! {
                    _ = cancellation.cancelled() => break,
                    _ = tokio_time::sleep(delay) => {}
                }
            }
        });
    }

    pub(crate) async fn report_track_started_at(&self, track_id: &str, start_time: u64) {
        if !self.play_on_this_device {
            return;
        }
        if let Ok(mut starts) = self.playback_starts.lock() {
            starts.insert(track_id.to_owned(), start_time);
            while starts.len() > 64 {
                let Some(oldest_track) = starts
                    .iter()
                    .min_by_key(|(_, time)| *time)
                    .map(|(track, _)| track.clone())
                else {
                    break;
                };
                starts.remove(&oldest_track);
            }
        }
        self.report_scrobble(track_id, None, false).await;
    }

    pub(crate) async fn report_track_played(&self, track_id: &str) {
        let start_time = self
            .playback_starts
            .lock()
            .ok()
            .and_then(|mut starts| starts.remove(track_id));
        if let Some(start_time) = start_time {
            self.report_scrobble(track_id, Some(start_time), true).await;
        }
    }

    async fn report_scrobble(&self, track_id: &str, time: Option<u64>, submission: bool) {
        if !self.play_on_this_device {
            return;
        }
        if let Err(error) = self.client.scrobble(track_id, time, submission).await {
            log::warn!("Subsonic scrobble failed: {error:?}");
            if is_subsonic_auth_rejection(&error) && self.offline.is_revoked() {
                self.ask_for_sign_in("Subsonic scrobble");
            }
        }
    }

    pub(crate) async fn jukebox_snapshot(&self) -> Result<(SubsonicJukebox, u64)> {
        let jukebox = self
            .client
            .jukebox_get()
            .await
            .map_err(|error| jukebox_error_for_refresh(self, error))?;
        let cover_id = current_cover_id(&jukebox);
        let cover = match cover_id {
            Some(id) => self.covers.cached_path(id).await.ok().flatten(),
            None => None,
        };
        let (revision, change) = record_jukebox(&self.jukebox_state, &jukebox, cover.clone())
            .ok_or_else(|| anyhow::anyhow!("Subsonic jukebox state lock poisoned"))?;
        if let Some(change) = change {
            if change == JukeboxChange::Queue {
                let uncached = cover_id.filter(|_| cover.is_none());
                self.covers
                    .schedule_playing(Arc::clone(&self.client), uncached.map(str::to_owned));
            }
            broadcast_jukebox(
                &*self.covers.broadcaster,
                self.library_id,
                &jukebox,
                revision,
                cover,
                change,
            );
        }
        Ok((jukebox, revision))
    }

    pub(crate) async fn publish_jukebox_snapshot(&self) -> Result<()> {
        self.jukebox_snapshot().await.map(|_| ())
    }

    pub(crate) async fn song(&self, track_id: &str) -> Result<SubsonicSong> {
        let song = match self.client.song(track_id).await {
            Ok(song) => {
                self.reach.mark_online();
                song
            }
            Err(error) => {
                if matches!(error, SubsonicError::Transport(_)) {
                    self.reach.mark_offline();
                }
                return Err(subsonic_playback_error(error));
            }
        };
        self.remember_song(track_id, song.clone());
        Ok(song)
    }

    pub(crate) fn remember_song(&self, track_id: &str, song: SubsonicSong) {
        let mut fetched = self
            .fetched_songs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // The songs kept only spare the server a repeat, so a full set starts over.
        if fetched.len() >= MAX_FETCHED_SONGS {
            fetched.clear();
        }
        fetched.insert(track_id.to_owned(), song);
    }

    /// A song this binding holds already, from an earlier fetch or from the catalog.
    fn known_song(&self, track_id: &str) -> Option<SubsonicSong> {
        if let Some(song) = self
            .fetched_songs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(track_id)
        {
            return Some(song.clone());
        }
        let catalog = self.catalog.lock().unwrap_or_else(PoisonError::into_inner);
        let id = catalog.ids.lookup(SubsonicIdKind::Track, track_id)?;
        catalog.songs.get(&id).cloned()
    }

    fn song_summary(&self, track_id: &str, song: SubsonicSong) -> PlayingItemMetadataSummary {
        PlayingItemMetadataSummary {
            item: PlayingItem::LibraryTrack {
                library_id: self.library_id,
                track: track_id.to_owned(),
            },
            artist: song.artist.unwrap_or_else(|| "Unknown Artist".to_owned()),
            album: song.album.unwrap_or_else(|| "Unknown Album".to_owned()),
            title: if song.title.is_empty() {
                "Unknown Title".to_owned()
            } else {
                song.title
            },
            track_number: song
                .track
                .and_then(|number| i32::try_from(number).ok())
                .unwrap_or_default(),
            duration: f64::from(song.duration.unwrap_or_default()),
        }
    }

    pub(crate) async fn cover_path(&self, cover_id: Option<&str>) -> Option<String> {
        let cover_id = cover_id?;
        self.covers
            .schedule(Arc::clone(&self.client), cover_id.to_owned());
        self.covers.cached_path(cover_id).await.ok().flatten()
    }

    /// The path of a cover once it is cached, fetching it first if it is not.
    pub(crate) async fn cached_cover(&self, cover_id: &str) -> Result<Option<String>> {
        self.covers
            .ensure_cached(Arc::clone(&self.client), cover_id)
            .await
    }
}

impl ServiceBinding for SubsonicBinding {
    fn library_id(&self) -> Uuid {
        self.library_id
    }

    fn slots(&self) -> RequestSlots {
        RequestSlots::subsonic(&self.probe(), self.play_on_this_device)
    }

    fn service(&self) -> ServiceKind {
        ServiceKind::Subsonic
    }

    fn lyric_query<'a>(&'a self, track: &'a str) -> ServiceFuture<'a, Option<SongQuery>> {
        Box::pin(async move {
            let song = match self.known_song(track) {
                Some(song) => song,
                None if !self.reach.is_online() => {
                    return Ok(self.offline.summary_for_track(track).and_then(|s| {
                        let title = s.title.trim();
                        let artist = s.artist.trim();
                        if title.is_empty() || artist.is_empty() {
                            return None;
                        }
                        let album = s.album.trim();
                        let duration = (s.duration.is_finite() && s.duration > 0.0)
                            .then(|| Duration::try_from_secs_f64(s.duration).ok())
                            .flatten();
                        Some(SongQuery {
                            title: title.to_owned(),
                            artist: artist.to_owned(),
                            album: (!album.is_empty()).then(|| album.to_owned()),
                            duration,
                        })
                    }));
                }
                None => match self.song(track).await {
                    Ok(song) => song,
                    Err(err) => {
                        if let Some(s) = self.offline.summary_for_track(track) {
                            let title = s.title.trim();
                            let artist = s.artist.trim();
                            if title.is_empty() || artist.is_empty() {
                                return Ok(None);
                            }
                            let album = s.album.trim();
                            let duration = (s.duration.is_finite() && s.duration > 0.0)
                                .then(|| Duration::try_from_secs_f64(s.duration).ok())
                                .flatten();
                            return Ok(Some(SongQuery {
                                title: title.to_owned(),
                                artist: artist.to_owned(),
                                album: (!album.is_empty()).then(|| album.to_owned()),
                                duration,
                            }));
                        }
                        return Err(err);
                    }
                },
            };
            let title = song.title.trim();
            let artist = song.artist.as_deref().map(str::trim).unwrap_or_default();
            if title.is_empty() || artist.is_empty() {
                return Ok(None);
            }
            Ok(Some(SongQuery {
                title: title.to_owned(),
                artist: artist.to_owned(),
                album: song
                    .album
                    .as_deref()
                    .map(str::trim)
                    .filter(|album| !album.is_empty())
                    .map(str::to_owned),
                duration: song
                    .duration
                    .filter(|seconds| *seconds > 0)
                    .map(|seconds| Duration::from_secs(u64::from(seconds))),
            }))
        })
    }

    fn item_metadata<'a>(
        &'a self,
        track: &'a str,
        with_cover: bool,
    ) -> ServiceFuture<'a, (PlayingItemMetadataSummary, Option<String>)> {
        Box::pin(async move {
            let pinned_cover = with_cover
                .then(|| self.offline.cover_path_for_track(track))
                .flatten();
            if !self.reach.is_online()
                && let Some(summary) = self
                    .cached_summary(track)
                    .or_else(|| self.offline.summary_for_track(track))
            {
                return Ok((summary, pinned_cover));
            }
            let song = match self.song(track).await {
                Ok(song) => song,
                Err(err) => {
                    if let Some(summary) = self.offline.summary_for_track(track) {
                        return Ok((summary, pinned_cover));
                    }
                    return Err(err);
                }
            };
            let cover = if with_cover {
                if pinned_cover.is_some() {
                    pinned_cover
                } else {
                    self.cover_path(song.cover_art.as_deref()).await
                }
            } else {
                None
            };
            Ok((self.song_summary(track, song), cover))
        })
    }

    fn cached_summary(&self, track: &str) -> Option<PlayingItemMetadataSummary> {
        self.known_song(track)
            .map(|song| self.song_summary(track, song))
            .or_else(|| self.offline.summary_for_track(track))
    }

    fn cover_when_cached<'a>(&'a self, track: &'a str) -> ServiceFuture<'a, Option<String>> {
        Box::pin(async move {
            if let Some(path) = self.offline.cover_path_for_track(track) {
                return Ok(Some(path));
            }
            if !self.reach.is_online() {
                return Ok(None);
            }
            let song = match self.known_song(track) {
                Some(song) => song,
                None => self.song(track).await?,
            };
            match song.cover_art {
                Some(cover_id) => self.cached_cover(&cover_id).await,
                None => Ok(None),
            }
        })
    }

    fn visualizer_covers<'a>(
        &'a self,
        track: &'a str,
    ) -> ServiceFuture<'a, (Option<String>, Vec<String>)> {
        Box::pin(async move {
            let wall_covers = RANDOM_COVERS;
            let song = self.song(track).await?;
            let playing = match song.cover_art.as_deref() {
                Some(id) => {
                    self.covers
                        .ensure_cached(Arc::clone(&self.client), id)
                        .await?
                }
                None => None,
            };
            let albums = self.client.album_list(wall_covers as u32, 0).await?;
            let mut wall = Vec::with_capacity(wall_covers);
            let mut seen = HashSet::new();
            for album in albums.into_iter().take(wall_covers) {
                let Some(id) = album.cover_art else { continue };
                if song.cover_art.as_ref() == Some(&id) || !seen.insert(id.clone()) {
                    continue;
                }
                if let Some(path) = self
                    .covers
                    .ensure_cached(Arc::clone(&self.client), &id)
                    .await?
                {
                    wall.push(path);
                }
            }
            Ok((playing, wall))
        })
    }

    fn playback_source<'a>(&'a self, track: &'a str) -> ServiceFuture<'a, ServiceTarget> {
        Box::pin(async move {
            if self.play_on_this_device
                && let Some(path) = self.offline.audio_path(track)
            {
                return Ok(ServiceTarget::LocalFile(path));
            }
            self.playback_source_remote(track).await
        })
    }

    fn playback_source_remote<'a>(&'a self, track: &'a str) -> ServiceFuture<'a, ServiceTarget> {
        Box::pin(async move {
            let song = match self.client.song(track).await {
                Ok(song) => {
                    self.reach.mark_online();
                    song
                }
                Err(error) => {
                    if matches!(error, SubsonicError::Transport(_)) {
                        self.reach.mark_offline();
                    }
                    return Err(subsonic_playback_error(error));
                }
            };
            let extension = song
                .suffix
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "audio".to_owned());
            let cancellation = CancellationToken::new();
            let failure_reason = Arc::new(Mutex::new(None));
            Ok(ServiceTarget::Stream(RemoteAudioSource {
                request: Arc::new(SubsonicAudioRequest {
                    client: Arc::clone(&self.client),
                    reach: Arc::clone(&self.reach),
                    track_id: track.to_owned(),
                    failure_reason: failure_reason.clone(),
                }),
                // The request capability owns the authenticated URL. This parse-only URL has no
                // query, credentials, or server identity and is never requested directly.
                url: "https://subsonic.invalid/rest/stream".to_owned(),
                extension,
                size: song.size.unwrap_or_default(),
                cancellation,
                failure_reason,
            }))
        })
    }

    fn set_download_rule<'a>(
        &'a self,
        queries: Vec<(String, String)>,
        mix_id: Option<i32>,
        enabled: bool,
        delete_unselected_files: bool,
        protected_tracks: ProtectedTracksProvider,
    ) -> Option<ServiceFuture<'a, String>> {
        if !self.play_on_this_device {
            return None;
        }
        Some(Box::pin(async move {
            let _rule_guard = self.offline.lock_rules().await;
            let start_gen = self.offline.generation();
            let queries = self.canonicalize_rule_queries(&queries);
            let track_keys = if enabled {
                self.resolve_rule_tracks(&queries, mix_id, start_gen)
                    .await?
            } else {
                Vec::new()
            };
            let protected = if delete_unselected_files {
                protected_tracks().await?
            } else {
                HashSet::new()
            };
            let rule_id = self
                .offline
                .set_rule_for_gen_async(
                    Some(start_gen),
                    queries,
                    mix_id,
                    enabled,
                    track_keys,
                    delete_unselected_files,
                    protected,
                )
                .await?;
            if enabled {
                self.offline_worker.wake();
            }
            Ok(rule_id)
        }))
    }

    fn remove_download_rule<'a>(
        &'a self,
        rule_id: &'a str,
        delete_unselected_files: bool,
        protected_tracks: ProtectedTracksProvider,
    ) -> Option<ServiceFuture<'a, ()>> {
        if !self.play_on_this_device {
            return None;
        }
        Some(Box::pin(async move {
            let _rule_guard = self.offline.lock_rules().await;
            let protected = if delete_unselected_files {
                protected_tracks().await?
            } else {
                HashSet::new()
            };
            self.offline
                .remove_rule_async(rule_id.to_owned(), delete_unselected_files, protected)
                .await?;
            Ok(())
        }))
    }

    fn track_started<'a>(&'a self, track: &'a str, start_time: u64) -> BoxFuture<'a, ()> {
        Box::pin(self.report_track_started_at(track, start_time))
    }

    fn track_played_through<'a>(&'a self, track: &'a str) -> BoxFuture<'a, ()> {
        Box::pin(self.report_track_played(track))
    }

    fn own_player(self: Arc<Self>) -> Option<Arc<dyn ServicePlayer>> {
        if self.play_on_this_device {
            None
        } else {
            Some(self)
        }
    }

    fn renew_sign_in<'a>(&'a self, credential: &'a Credential) -> BoxFuture<'a, ()> {
        let username = credential.username.clone();
        let password = str::from_utf8(credential.secret.as_bytes())
            .ok()
            .map(str::to_owned);
        Box::pin(async move {
            let Some(password) = password else {
                return;
            };
            // Lock order: always acquire `self.probe` before `self.auth_lock` so credential
            // rotation and any in-flight rejection from the previous epoch never interleave.
            // Disk purge runs outside both locks on Tokio's blocking pool.
            let (expected_cred_epoch, reset_plan) = {
                let _probe = self.probe.lock().unwrap_or_else(PoisonError::into_inner);
                let _auth = self
                    .auth_lock
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let other_account = self.client.user().as_deref() != Some(username.as_str());
                self.client
                    .replace_credentials(SubsonicCredentials::Password {
                        user: username.clone(),
                        password,
                    });
                self.check_over.cancel();
                let expected_cred_epoch = self.client.credentials_epoch();
                let new_scope = subsonic_account_scope(Some(&username));
                if other_account {
                    let reset_gen = self
                        .offline
                        .begin_reset_account_scope_in_memory(new_scope.clone());
                    self.lists.kept.clear(Some(&username));
                    self.catalog
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .forget_metadata();
                    self.fetched_songs
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .clear();
                    (expected_cred_epoch, Some((reset_gen, new_scope)))
                } else if self.offline.is_revoked() {
                    let reset_gen = self
                        .offline
                        .begin_reset_account_scope_in_memory(new_scope.clone());
                    (expected_cred_epoch, Some((reset_gen, new_scope)))
                } else {
                    (expected_cred_epoch, None)
                }
            };
            if let Some((expected_gen, new_scope)) = reset_plan
                && let Err(error) = self
                    .offline
                    .finish_reset_account_scope_async(expected_gen, new_scope)
                    .await
            {
                log::warn!("Could not reset offline cache after Subsonic sign-in: {error}");
            }
            let should_resume = {
                let _auth = self
                    .auth_lock
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                self.client.credentials_epoch() == expected_cred_epoch && !self.offline.is_revoked()
            };
            if should_resume {
                self.reach.resume_probe();
                self.reach.mark_online();
            }
        })
    }

    fn close(&self) {
        {
            // Under the probe lock, so a check of the server is taken wholly before this or not at
            // all, and asks for no sign-in for a library that is closed.
            let _probe = self.probe.lock().unwrap_or_else(PoisonError::into_inner);
            self.check_over.cancel();
        }
        self.offline_worker.cancel();
        self.reach.close();
        self.followed.store(false, Ordering::Release);
        self.stop_jukebox_polling();
    }
}

impl ServicePlayer for SubsonicBinding {
    fn visualizer_inputs(&self) -> VisualizerInputs {
        if !self.probe().supports_rune_visualizer_feed() {
            return VisualizerInputs::None;
        }
        let lost = self.visualizer_feed.lock().is_ok_and(|feed| {
            feed.as_ref().is_some_and(|active| {
                active
                    .link
                    .lock()
                    .map_or(true, |link| *link == FeedLink::Lost)
            })
        });
        if lost {
            VisualizerInputs::None
        } else {
            VisualizerInputs::Full
        }
    }

    fn visualizer_input_changes(&self) -> watch::Receiver<u64> {
        self.feed_link_changes.subscribe()
    }

    fn follow(self: Arc<Self>) {
        self.followed.store(true, Ordering::Release);
        self.start_jukebox_polling();
    }
}

impl CoverSource for SubsonicClient {
    fn cover_bytes<'a>(&'a self, cover_id: &'a str) -> BoxFuture<'a, Result<Vec<u8>>> {
        Box::pin(async move { Ok(self.cover_art(cover_id, None).await?) })
    }
}

struct SubsonicAudioRequest {
    client: Arc<SubsonicClient>,
    reach: Arc<ServiceReach>,
    track_id: String,
    failure_reason: Arc<std_sync::Mutex<Option<UnavailableReason>>>,
}

impl AudioRequest for SubsonicAudioRequest {
    fn prepare(&self) -> BoxFuture<'static, Result<AudioSourceMode>> {
        let client = Arc::clone(&self.client);
        let reach = Arc::clone(&self.reach);
        let track_id = self.track_id.clone();
        let failure_reason = self.failure_reason.clone();
        Box::pin(async move {
            let response = match client.stream(&track_id, None).await {
                Ok(response) => {
                    reach.mark_online();
                    response
                }
                Err(error) => {
                    if matches!(error, StreamError::Unreachable) {
                        reach.mark_offline();
                    }
                    return Err(stream_playback_error(error, &failure_reason));
                }
            };
            let supports_range = response
                .headers()
                .get(header::ACCEPT_RANGES)
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| value.eq_ignore_ascii_case("bytes"));
            if supports_range {
                return Ok(AudioSourceMode::Ranged);
            }
            let bytes = response.bytes().await.map_err(|_| {
                if let Ok(mut reason) = failure_reason.lock() {
                    *reason = Some(UnavailableReason::SourceUnreachable);
                }
                Error::new(RemoteAudioError::unreachable("Subsonic stream read failed"))
            })?;
            Ok(AudioSourceMode::Buffered {
                bytes: bytes.to_vec(),
                note: AudioPlaybackNote::RangeUnsupportedBuffered,
            })
        })
    }

    fn get(
        &self,
        range: Option<(u64, Option<u64>)>,
    ) -> BoxFuture<'static, Result<reqwest::Response>> {
        let client = Arc::clone(&self.client);
        let reach = Arc::clone(&self.reach);
        let track_id = self.track_id.clone();
        let failure_reason = self.failure_reason.clone();
        Box::pin(async move {
            match client.stream(&track_id, range).await {
                Ok(response) => {
                    reach.mark_online();
                    Ok(response)
                }
                Err(error) => {
                    if matches!(error, StreamError::Unreachable) {
                        reach.mark_offline();
                    }
                    Err(stream_playback_error(error, &failure_reason))
                }
            }
        })
    }
}

fn stream_playback_error(
    error: subsonic::StreamError,
    failure_reason: &std_sync::Mutex<Option<UnavailableReason>>,
) -> anyhow::Error {
    let (reason, failure) = match error {
        StreamError::Unreachable => (
            UnavailableReason::SourceUnreachable,
            RemoteAudioError::unreachable("Subsonic server unreachable"),
        ),
        StreamError::ServerError => (
            UnavailableReason::SourceUnreachable,
            RemoteAudioError::unreachable("Subsonic server error"),
        ),
        StreamError::CredentialsRejected => (
            UnavailableReason::CredentialsRejected,
            RemoteAudioError::CredentialsRejected,
        ),
        StreamError::TrackGone => (UnavailableReason::TrackGone, RemoteAudioError::TrackGone),
        StreamError::Rejected => (
            UnavailableReason::SourceUnreachable,
            RemoteAudioError::unreachable("Subsonic stream rejected"),
        ),
    };
    if let Ok(mut stored) = failure_reason.lock() {
        *stored = Some(reason);
    }
    Error::new(failure)
}

fn subsonic_playback_error(error: subsonic::SubsonicError) -> anyhow::Error {
    match error {
        SubsonicError::HttpStatus(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => {
            Error::new(RemoteAudioError::CredentialsRejected)
        }
        SubsonicError::Transport(_) | SubsonicError::HttpStatus(_) => {
            Error::new(RemoteAudioError::unreachable("Subsonic server unreachable"))
        }
        SubsonicError::Server {
            kind:
                SubsonicServerError::WrongCredentials
                | SubsonicServerError::NotAuthorized
                | SubsonicServerError::InvalidApiKey,
            ..
        } => Error::new(RemoteAudioError::CredentialsRejected),
        SubsonicError::Server {
            kind: SubsonicServerError::NotFound,
            ..
        } => Error::new(RemoteAudioError::TrackGone),
        _ => Error::new(RemoteAudioError::TrackGone),
    }
}

impl Drop for SubsonicBinding {
    fn drop(&mut self) {
        self.reach.close();
        self.offline_worker.cancel();
        self.stop_jukebox_polling();
        self.covers.cancellation.cancel();
    }
}

#[cfg(test)]
mod visualizer_feed_tests {
    use bincode::config;
    use bincode::serde as bincode_serde;
    use reqwest::Client;
    use std::collections::HashMap;
    use std::fs;
    use std::path::Path as StdPath;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    use std::time::Duration;
    use tokio::task;
    use tokio::time as tokio_time;

    use crate::request_owner::CurrentPlayer;
    use axum::{
        Router,
        extract::{
            Path, Query, State,
            ws::{Message as AxumMessage, WebSocket, WebSocketUpgrade},
        },
        http::StatusCode,
        response::IntoResponse,
        routing::get,
    };
    use serde::Serialize;
    use tempfile::TempDir;
    use tokio::{net::TcpListener, sync::Notify, time::timeout};
    use url::Url;
    use uuid::Uuid;
    use visualizer::{Visualizer, VisualizerInputs};

    use super::SubsonicBinding;
    use crate::test_wait::TEST_DEADLINE;
    use crate::test_wait::wait_until;
    use crate::{
        backends::remote::{decode_message, encode_message},
        messages::{
            PlaybackMode, PlaybackState, PlaybackStatus, PlayingItemRef, RealtimeFFT,
            VisualizerFeedChart, VisualizerFeedCovers, VisualizerInputs as PushedInputs,
            VisualizerInputsChanged,
        },
        utils::{Broadcaster, RinfRustSignal},
    };
    use subsonic::{SubsonicClient, SubsonicCredentials};

    #[derive(Clone)]
    struct MockState {
        open: bool,
        declares_feed: bool,
        connections: Arc<AtomicUsize>,
        closed: Arc<AtomicBool>,
        auth: Arc<Mutex<Option<HashMap<String, String>>>>,
        requests: Arc<Mutex<Vec<String>>>,
        jukebox: Arc<Mutex<MockJukebox>>,
        feed_status: Arc<Mutex<PlaybackStatus>>,
        feed_release: Arc<Notify>,
        /// Ends the feed connection from the server side.
        feed_drop: Arc<Notify>,
        /// Makes the server answer feed connections with an error.
        refuse_feed: Arc<AtomicBool>,
        cover_calls: Arc<AtomicUsize>,
        cover_started: Arc<Notify>,
        release_cover: Arc<Notify>,
        delay_cover: Arc<AtomicBool>,
        fail_cover_once: Arc<AtomicBool>,
        jukebox_calls: Arc<AtomicUsize>,
        /// The cover id the jukebox's song carries, if any.
        song_cover: Arc<Mutex<Option<String>>>,
    }

    #[derive(Clone)]
    struct MockJukebox {
        playing: bool,
        current_index: Option<u32>,
        has_song: bool,
        song_id: String,
        title: String,
        duration: u32,
    }

    impl MockJukebox {
        fn song(song_id: &str, title: &str, duration: u32, playing: bool) -> Self {
            Self {
                playing,
                current_index: Some(0),
                has_song: true,
                song_id: song_id.into(),
                title: title.into(),
                duration,
            }
        }
    }

    #[derive(Default)]
    struct Signals {
        names: Mutex<Vec<String>>,
        playback_states: Mutex<Vec<PlaybackState>>,
        playback_statuses: Mutex<Vec<PlaybackStatus>>,
        pushed_inputs: Mutex<Vec<PushedInputs>>,
    }

    #[derive(Serialize)]
    struct FeedChart {
        beats: Vec<FeedBeat>,
        beats_per_bar: f64,
        meter_confidence: f64,
        sections: Vec<FeedSection>,
        song: Vec<FeedSongSection>,
        streams: [Vec<(f64, f64)>; 5],
        lead: Vec<FeedLead>,
        curves: FeedCurves,
        song_feel: f64,
    }

    #[derive(Serialize)]
    struct FeedBeat {
        t: f64,
        bar: i64,
        pos: i64,
        strength: f64,
        confidence: f64,
    }

    #[derive(Serialize)]
    struct FeedSection {
        start: f64,
        end: f64,
        label: f64,
        energy: f64,
        repeat: f64,
        confidence: f64,
        rank: f64,
    }

    #[derive(Serialize)]
    struct FeedSongSection {
        start: f32,
        end: f32,
        level: f32,
    }

    #[derive(Serialize)]
    struct FeedLead {
        start: f64,
        end: f64,
        stream: f64,
    }

    #[derive(Serialize)]
    struct FeedCurves {
        hop: f64,
        loudness: Vec<f64>,
        brightness: Vec<f64>,
        percussive: Vec<f64>,
        beat_conf: Vec<f64>,
        feel: Vec<f64>,
    }

    fn empty_feed_chart() -> Vec<u8> {
        bincode_serde::encode_to_vec(
            FeedChart {
                beats: Vec::new(),
                beats_per_bar: 4.0,
                meter_confidence: 0.0,
                sections: Vec::new(),
                song: Vec::new(),
                streams: [Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new()],
                lead: Vec::new(),
                curves: FeedCurves {
                    hop: 0.0,
                    loudness: Vec::new(),
                    brightness: Vec::new(),
                    percussive: Vec::new(),
                    beat_conf: Vec::new(),
                    feel: Vec::new(),
                },
                song_feel: 0.0,
            },
            config::standard(),
        )
        .unwrap()
    }

    impl Broadcaster for Signals {
        fn broadcast(&self, message: &dyn RinfRustSignal) {
            self.names.lock().unwrap().push(message.name().to_owned());
            if let Some(status) = message.as_any().downcast_ref::<PlaybackStatus>() {
                self.playback_states.lock().unwrap().push(status.state);
                self.playback_statuses.lock().unwrap().push(status.clone());
            }
            if let Some(changed) = message.as_any().downcast_ref::<VisualizerInputsChanged>() {
                self.pushed_inputs.lock().unwrap().push(changed.inputs);
            }
        }
    }

    fn default_feed_status() -> PlaybackStatus {
        PlaybackStatus {
            session_id: "feed".into(),
            state: PlaybackState::Playing,
            progress_seconds: 1.0,
            progress_percentage: 0.1,
            artist: Some("feed artist".into()),
            album: Some("feed album".into()),
            title: Some("feed title".into()),
            duration: 10.0,
            index: Some(9),
            item: Some("feed-item".into()),
            item_request: Some(PlayingItemRef::LibraryTrack {
                library_id: Uuid::new_v4().to_string(),
                track: "track-1".into(),
            }),
            playback_mode: PlaybackMode::Shuffle,
            ready: false,
            buffering: false,
            cover_art_path: Some("/feed/cover".into()),
            lib_path: "/feed/library".into(),
        }
    }

    async fn start_active_binding(
        jukebox: MockJukebox,
        feed_status: PlaybackStatus,
    ) -> (
        MockState,
        Arc<SubsonicBinding>,
        Arc<Signals>,
        TempDir,
        task::JoinHandle<()>,
    ) {
        let (url, state, server) = server(true, true).await;
        *state.jukebox.lock().unwrap() = jukebox;
        *state.feed_status.lock().unwrap() = feed_status;
        let root = TempDir::new().unwrap();
        let signals = Arc::new(Signals::default());
        let binding = open_binding(url, &root, signals.clone()).await;
        binding.start_jukebox_polling();
        let library_id = binding.library_id.to_string();
        wait_until("the initial jukebox poll", || async {
            let statuses = signals.playback_statuses.lock().unwrap();
            Ok(statuses
                .iter()
                .any(|status| status.session_id == library_id)
                .then_some(()))
        })
        .await
        .unwrap();
        (state, binding, signals, root, server)
    }

    async fn server(open: bool, declares_feed: bool) -> (Url, MockState, task::JoinHandle<()>) {
        let state = MockState {
            open,
            declares_feed,
            connections: Arc::new(AtomicUsize::new(0)),
            closed: Arc::new(AtomicBool::new(false)),
            auth: Arc::new(Mutex::new(None)),
            requests: Arc::new(Mutex::new(Vec::new())),
            jukebox: Arc::new(Mutex::new(MockJukebox {
                playing: false,
                current_index: Some(0),
                has_song: true,
                song_id: "track-1".into(),
                title: "song".into(),
                duration: 10,
            })),
            feed_status: Arc::new(Mutex::new(default_feed_status())),
            feed_release: Arc::new(Notify::new()),
            feed_drop: Arc::new(Notify::new()),
            refuse_feed: Arc::new(AtomicBool::new(false)),
            cover_calls: Arc::new(AtomicUsize::new(0)),
            cover_started: Arc::new(Notify::new()),
            release_cover: Arc::new(Notify::new()),
            delay_cover: Arc::new(AtomicBool::new(false)),
            fail_cover_once: Arc::new(AtomicBool::new(false)),
            jukebox_calls: Arc::new(AtomicUsize::new(0)),
            song_cover: Arc::new(Mutex::new(None)),
        };
        let app = Router::new()
            .route("/rest/{*endpoint}", get(http))
            .route("/feed", get(feed))
            .with_state(state.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (
            Url::parse(&format!("http://{address}")).unwrap(),
            state,
            task,
        )
    }

    async fn http(
        State(state): State<MockState>,
        Path(endpoint): Path<String>,
        Query(query): Query<HashMap<String, String>>,
    ) -> impl IntoResponse {
        let endpoint = endpoint.trim_end_matches(".view");
        if endpoint == "jukeboxControl" {
            state.jukebox_calls.fetch_add(1, Ordering::SeqCst);
        }
        if endpoint == "getCoverArt" {
            state.cover_calls.fetch_add(1, Ordering::SeqCst);
            state.cover_started.notify_one();
            if state.delay_cover.load(Ordering::SeqCst) {
                state.release_cover.notified().await;
            }
            if state.fail_cover_once.swap(false, Ordering::SeqCst) {
                return (StatusCode::INTERNAL_SERVER_ERROR, "cover fetch failed").into_response();
            }
            return (
                StatusCode::OK,
                [("content-type", "image/png")],
                vec![1_u8, 2, 3],
            )
                .into_response();
        }
        let response = match endpoint {
            "ping" => format!(r#"{{"subsonic-response":{{"status":"ok","version":"1.16.1","serverVersion":"1","openSubsonic":{}}}}}"#, state.open),
            "getOpenSubsonicExtensions" => {
                let ext = if state.declares_feed { r#",{"name":"runeVisualizerFeed","versions":[1]}"# } else { "" };
                format!(r#"{{"subsonic-response":{{"status":"ok","openSubsonicExtensions":[{{"name":"apiKeyAuthentication","versions":[1]}}{ext}]}}}}"#)
            }
            "getUser" => r#"{"subsonic-response":{"status":"ok","user":{"username":"alice","jukeboxRole":true}}}"#.into(),
            "getRuneVisualizerFeed" => r#"{"subsonic-response":{"status":"ok","runeVisualizerFeed":{"url":"/feed"}}}"#.into(),
            "jukeboxControl" if query.get("action").is_some_and(|action| action == "status") => {
                let jukebox = state.jukebox.lock().unwrap().clone();
                let current_index = jukebox.current_index.map(|index| format!(r#", "currentIndex": {index}"#)).unwrap_or_default();
                format!(r#"{{"subsonic-response":{{"status":"ok","jukeboxStatus":{{"playing":{},"position":0{current_index}}}}}}}"#, jukebox.playing)
            }
            "jukeboxControl" => {
                let jukebox = state.jukebox.lock().unwrap().clone();
                let current_index = jukebox.current_index.map(|index| format!(r#", "currentIndex": {index}"#)).unwrap_or_default();
                let cover = state.song_cover.lock().unwrap().as_ref().map(|id| format!(r#","coverArt":"{id}""#)).unwrap_or_default();
                let entry = if jukebox.has_song { format!(r#", "entry": {{"id":"{}","title":"{}","duration":{}{cover}}}"#, jukebox.song_id, jukebox.title, jukebox.duration) } else { String::new() };
                format!(r#"{{"subsonic-response":{{"status":"ok","jukeboxPlaylist":{{"playing":{},"position":0{current_index}{entry}}}}}}}"#, jukebox.playing)
            }
            _ => r#"{"subsonic-response":{"status":"ok","jukeboxStatus":{"playing":false}}}"#.into(),
        };
        (StatusCode::OK, response).into_response()
    }

    async fn feed(
        State(state): State<MockState>,
        Query(query): Query<HashMap<String, String>>,
        ws: WebSocketUpgrade,
    ) -> impl IntoResponse {
        if state.refuse_feed.load(Ordering::SeqCst) {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        *state.auth.lock().unwrap() = Some(query);
        ws.on_upgrade(move |socket| async move {
            let dropped = state.feed_drop.clone();
            tokio::select! {
                _ = dropped.notified() => {}
                _ = feed_socket(socket, state) => {}
            }
        })
        .into_response()
    }

    async fn feed_socket(mut socket: WebSocket, state: MockState) {
        state.connections.fetch_add(1, Ordering::SeqCst);
        state.feed_release.notified().await;
        let status = state.feed_status.lock().unwrap().clone();
        let item = status
            .item_request
            .clone()
            .unwrap_or_else(|| PlayingItemRef::LibraryTrack {
                library_id: Uuid::new_v4().to_string(),
                track: "track-1".into(),
            });
        let events = [
            event("PlaybackStatus", &status),
            event(
                "VisualizerFeedChart",
                &VisualizerFeedChart {
                    item: item.clone(),
                    chart: empty_feed_chart(),
                },
            ),
            event(
                "VisualizerFeedCovers",
                &VisualizerFeedCovers {
                    item,
                    playing: Some(vec![4]),
                    random: vec![vec![5]],
                },
            ),
            event(
                "RealtimeFFT",
                &RealtimeFFT {
                    value: vec![0.25, 0.5],
                },
            ),
        ];
        for event in events {
            if socket
                .send(AxumMessage::Binary(event.into()))
                .await
                .is_err()
            {
                return;
            }
        }
        while let Some(Ok(message)) = socket.recv().await {
            if let AxumMessage::Binary(payload) = &message
                && let Some((name, _, _)) = decode_message(payload)
            {
                state.requests.lock().unwrap().push(name);
            }
            if matches!(message, AxumMessage::Close(_)) {
                state.closed.store(true, Ordering::SeqCst);
                break;
            }
        }
        state.closed.store(true, Ordering::SeqCst);
    }

    fn event<T: Serialize>(name: &str, value: &T) -> Vec<u8> {
        encode_message(name, &rinf::serialize(value).unwrap(), None)
    }

    async fn open_binding(
        url: Url,
        root: &TempDir,
        broadcaster: Arc<Signals>,
    ) -> Arc<SubsonicBinding> {
        open_binding_for(url, root, broadcaster, Arc::new(Visualizer::new())).await
    }

    /// A binding whose feed writes `visualizer`, as a node's does.
    async fn open_binding_for(
        url: Url,
        root: &TempDir,
        broadcaster: Arc<Signals>,
        visualizer: Arc<Visualizer>,
    ) -> Arc<SubsonicBinding> {
        let client = SubsonicClient::new(
            url,
            SubsonicCredentials::Password {
                user: "alice".into(),
                password: "secret".into(),
            },
            crate::utils::shared_subsonic_http_client().expect("shared subsonic http client"),
        );
        let probe = client.probe().await.unwrap();
        Arc::new(SubsonicBinding::new(
            client,
            probe,
            root.path().to_path_buf(),
            Uuid::new_v4(),
            false,
            broadcaster,
            visualizer,
        ))
    }

    #[tokio::test]
    async fn cancelled_cover_fetch_does_not_block_the_next_request() {
        let (url, state, server) = server(true, false).await;
        state.delay_cover.store(true, Ordering::SeqCst);
        let root = TempDir::new().unwrap();
        let binding = open_binding(url, &root, Arc::new(Signals::default())).await;
        let first_cache = binding.covers.clone();
        let first_client = binding.client.clone();
        let first =
            tokio::spawn(async move { first_cache.ensure_cached(first_client, "cover-1").await });
        timeout(TEST_DEADLINE, state.cover_started.notified())
            .await
            .unwrap();
        first.abort();
        let _ = first.await;

        let next_cache = binding.covers.clone();
        let next_client = binding.client.clone();
        let next =
            tokio::spawn(async move { next_cache.ensure_cached(next_client, "cover-1").await });
        state.release_cover.notify_one();
        state.release_cover.notify_one();
        let result = timeout(TEST_DEADLINE, next)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(result.is_some());
        assert_eq!(state.cover_calls.load(Ordering::SeqCst), 1);
        server.abort();
    }

    #[tokio::test]
    async fn concurrent_cover_requests_share_one_fetch() {
        let (url, state, server) = server(true, false).await;
        state.delay_cover.store(true, Ordering::SeqCst);
        let root = TempDir::new().unwrap();
        let binding = open_binding(url, &root, Arc::new(Signals::default())).await;
        let first_cache = binding.covers.clone();
        let first_client = binding.client.clone();
        let first =
            tokio::spawn(async move { first_cache.ensure_cached(first_client, "cover-1").await });
        timeout(TEST_DEADLINE, state.cover_started.notified())
            .await
            .unwrap();
        let second_cache = binding.covers.clone();
        let second_client = binding.client.clone();
        let second =
            tokio::spawn(async move { second_cache.ensure_cached(second_client, "cover-1").await });
        state.release_cover.notify_one();
        state.release_cover.notify_one();
        let first_result = timeout(TEST_DEADLINE, first)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let second_result = timeout(TEST_DEADLINE, second)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(first_result.is_some());
        assert_eq!(first_result, second_result);
        assert_eq!(state.cover_calls.load(Ordering::SeqCst), 1);
        server.abort();
    }

    #[tokio::test]
    async fn failed_cover_fetch_is_retried_by_the_next_request() {
        let (url, state, server) = server(true, false).await;
        state.fail_cover_once.store(true, Ordering::SeqCst);
        let root = TempDir::new().unwrap();
        let binding = open_binding(url, &root, Arc::new(Signals::default())).await;
        assert!(
            binding
                .covers
                .ensure_cached(binding.client.clone(), "cover-1")
                .await
                .is_err()
        );
        let result = binding
            .covers
            .ensure_cached(binding.client.clone(), "cover-1")
            .await
            .unwrap();
        assert!(result.is_some());
        assert_eq!(state.cover_calls.load(Ordering::SeqCst), 2);
        server.abort();
    }

    #[tokio::test]
    async fn jukebox_status_carries_the_cover_once_it_is_cached() {
        let (url, state, server) = server(true, false).await;
        *state.song_cover.lock().unwrap() = Some("cover-1".into());
        state.delay_cover.store(true, Ordering::SeqCst);
        let root = TempDir::new().unwrap();
        let signals = Arc::new(Signals::default());
        let binding = open_binding(url, &root, signals.clone()).await;
        binding.start_jukebox_polling();

        // The status goes out while the cover fetch is still held back.
        wait_until("a jukebox status for the song", || async {
            Ok(signals
                .playback_statuses
                .lock()
                .unwrap()
                .iter()
                .any(|status| status.title.as_deref() == Some("song"))
                .then_some(()))
        })
        .await
        .unwrap();
        assert!(
            signals
                .playback_statuses
                .lock()
                .unwrap()
                .iter()
                .all(|status| status.cover_art_path.is_none())
        );

        state.release_cover.notify_one();
        let expected = binding.covers.path_for("cover-1");
        let path = wait_until("a jukebox status with the cover", || async {
            Ok(signals
                .playback_statuses
                .lock()
                .unwrap()
                .iter()
                .find_map(|status| status.cover_art_path.clone()))
        })
        .await
        .unwrap();
        assert_eq!(StdPath::new(&path), expected);
        assert!(fs::metadata(&path).unwrap().len() > 0);
        assert_eq!(state.cover_calls.load(Ordering::SeqCst), 1);

        binding.stop_jukebox_polling();
        binding.covers.cancellation.cancel();
        server.abort();
    }

    #[tokio::test]
    async fn jukebox_visualizer_inputs_follow_the_mock_probe_declaration() {
        for (declares_feed, expected) in [
            (true, VisualizerInputs::Full),
            (false, VisualizerInputs::None),
        ] {
            let (url, _, server) = server(true, declares_feed).await;
            let root = TempDir::new().unwrap();
            let binding = open_binding(url, &root, Arc::new(Signals::default())).await;
            let player = CurrentPlayer::ServicePlayer(binding.clone());
            assert_eq!(player.visualizer_inputs(), expected);
            binding.stop_jukebox_polling();
            server.abort();
        }
    }

    #[tokio::test]
    async fn jukebox_broadcast_state_distinguishes_playing_paused_and_stopped() {
        let (url, state, server) = server(true, false).await;
        let root = TempDir::new().unwrap();
        let signals = Arc::new(Signals::default());
        let binding = open_binding(url, &root, signals.clone()).await;
        binding.start_jukebox_polling();

        async fn wait_for_state(
            signals: &Signals,
            previous_count: usize,
            expected: PlaybackState,
        ) -> anyhow::Result<usize> {
            wait_until("jukebox playback state", || async {
                let (count, actual) = {
                    let states = signals.playback_states.lock().unwrap();
                    (states.len(), states.last().copied())
                };
                if count > previous_count {
                    assert!(actual == Some(expected));
                    Ok(Some(count))
                } else {
                    Ok(None)
                }
            })
            .await
        }

        let count = wait_for_state(&signals, 0, PlaybackState::Paused)
            .await
            .unwrap();
        *state.jukebox.lock().unwrap() = MockJukebox {
            playing: true,
            current_index: Some(0),
            has_song: true,
            song_id: "track-1".into(),
            title: "song".into(),
            duration: 10,
        };
        let count = wait_for_state(&signals, count, PlaybackState::Playing)
            .await
            .unwrap();
        *state.jukebox.lock().unwrap() = MockJukebox {
            playing: false,
            current_index: None,
            has_song: false,
            song_id: "track-1".into(),
            title: "song".into(),
            duration: 10,
        };
        let count = wait_for_state(&signals, count, PlaybackState::Stopped)
            .await
            .unwrap();
        *state.jukebox.lock().unwrap() = MockJukebox {
            playing: false,
            current_index: Some(7),
            has_song: true,
            song_id: "track-1".into(),
            title: "song".into(),
            duration: 10,
        };
        wait_for_state(&signals, count, PlaybackState::Stopped)
            .await
            .unwrap();

        binding.stop_jukebox_polling();
        binding.covers.cancellation.cancel();
        server.abort();
    }

    #[tokio::test]
    async fn subsonic_visualizer_feed_delivers_events_authenticates_and_closes_with_library() {
        let (url, state, server) = server(true, true).await;
        let root = TempDir::new().unwrap();
        let signals = Arc::new(Signals::default());
        let binding = open_binding(url.clone(), &root, signals.clone()).await;
        binding.start_jukebox_polling();
        wait_until("visualizer feed connection", || async {
            Ok((state.connections.load(Ordering::SeqCst) == 1).then_some(()))
        })
        .await
        .unwrap();
        let library_id = binding.library_id.to_string();
        wait_until("initial jukebox status", || async {
            let statuses = signals.playback_statuses.lock().unwrap();
            Ok(statuses
                .iter()
                .any(|status| status.session_id == library_id)
                .then_some(()))
        })
        .await
        .unwrap();
        state.feed_release.notify_one();
        assert_eq!(state.auth.lock().unwrap().as_ref().unwrap()["u"], "alice");
        assert!(
            state
                .auth
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .contains_key("t")
        );
        // Which charts and covers a feed's visualizer keeps is the visualizer crate's to test.
        wait_until("feed events reached the binding's visualizer", || async {
            let names = signals.names.lock().unwrap();
            let fft = names.iter().any(|name| name == "RealtimeFFT");
            Ok((fft && binding.visualizer.is_feed_playback()).then_some(()))
        })
        .await
        .unwrap();
        assert!(
            !signals
                .playback_statuses
                .lock()
                .unwrap()
                .iter()
                .any(|status| status.session_id == "feed")
        );
        {
            let names = signals.names.lock().unwrap();
            assert!(names.iter().any(|name| name == "RealtimeFFT"));
            assert!(!names.iter().any(|name| name == "VisualizerFeedChart"));
            assert!(!names.iter().any(|name| name == "VisualizerFeedCovers"));
        }
        binding.stop_jukebox_polling();
        wait_until("visualizer feed close", || async {
            Ok(state.closed.load(Ordering::SeqCst).then_some(()))
        })
        .await
        .unwrap();
        wait_until("visualizer feed unsubscribe request", || async {
            let requests = state.requests.lock().unwrap();
            Ok(requests
                .iter()
                .any(|name| name == "UnsubscribeVisualizerFeedRequest")
                .then_some(()))
        })
        .await
        .unwrap();
        let requests = state.requests.lock().unwrap();
        assert!(
            requests
                .iter()
                .any(|name| name == "SubscribeVisualizerFeedRequest")
        );
        assert!(
            requests
                .iter()
                .any(|name| name == "SetRealtimeFFTEnabledRequest")
        );
        assert!(
            requests
                .iter()
                .any(|name| name == "UnsubscribeVisualizerFeedRequest")
        );
        drop(requests);
        binding.covers.cancellation.cancel();
        server.abort();
    }

    #[tokio::test]
    async fn feed_playback_status_keeps_the_polled_jukebox_identity() {
        let feed_status = PlaybackStatus {
            session_id: "third-party-session".into(),
            state: PlaybackState::Paused,
            progress_seconds: 8.0,
            progress_percentage: 0.8,
            artist: Some("third-party-artist".into()),
            album: Some("third-party-album".into()),
            title: Some("third-party-title".into()),
            duration: 99.0,
            index: Some(99),
            item: Some("third-party-item".into()),
            item_request: Some(PlayingItemRef::LibraryTrack {
                library_id: "third-party-library".into(),
                track: "song-a".into(),
            }),
            playback_mode: PlaybackMode::Shuffle,
            ready: false,
            buffering: false,
            cover_art_path: Some("/third-party/cover".into()),
            lib_path: "/third-party/library".into(),
        };
        let (state, binding, signals, _root, server) =
            start_active_binding(MockJukebox::song("song-a", "Song A", 20, true), feed_status)
                .await;
        let before = signals.playback_statuses.lock().unwrap().len();
        state.feed_release.notify_one();
        let status = wait_until("binding status updated from matching feed", || async {
            let statuses = signals.playback_statuses.lock().unwrap();
            Ok((statuses.len() > before).then_some(statuses.last().unwrap().clone()))
        })
        .await
        .unwrap();
        assert_eq!(status.session_id, binding.library_id.to_string());
        assert!(status.state == PlaybackState::Paused);
        assert_eq!(status.progress_seconds, 8.0);
        assert_eq!(status.progress_percentage, 0.4);
        assert_eq!(status.artist, None);
        assert_eq!(status.album, None);
        assert_eq!(status.title.as_deref(), Some("Song A"));
        assert_eq!(status.duration, 20.0);
        assert_eq!(status.index, Some(0));
        assert_eq!(status.item.as_deref(), Some("song-a"));
        assert!(
            status.item_request
                == Some(PlayingItemRef::LibraryTrack {
                    library_id: binding.library_id.to_string(),
                    track: "song-a".into(),
                })
        );
        assert_eq!(status.playback_mode, PlaybackMode::Sequential);
        assert!(status.ready);
        assert_eq!(status.cover_art_path, None);
        assert_eq!(status.lib_path, "");
        binding.stop_jukebox_polling();
        binding.covers.cancellation.cancel();
        server.abort();
    }

    #[tokio::test]
    async fn feed_playback_status_for_a_different_track_does_not_change_jukebox_status() {
        let mut feed_status = default_feed_status();
        feed_status.session_id = "third-party-session".into();
        feed_status.item_request = Some(PlayingItemRef::LibraryTrack {
            library_id: "third-party-library".into(),
            track: "song-b".into(),
        });
        let (state, binding, signals, _root, server) =
            start_active_binding(MockJukebox::song("song-a", "Song A", 20, true), feed_status)
                .await;
        let before = signals.playback_statuses.lock().unwrap().len();
        state.feed_release.notify_one();
        wait_until("feed FFT after mismatched track status", || async {
            let names = signals.names.lock().unwrap();
            Ok(names.iter().any(|name| name == "RealtimeFFT").then_some(()))
        })
        .await
        .unwrap();
        assert_eq!(signals.playback_statuses.lock().unwrap().len(), before);
        binding.stop_jukebox_polling();
        binding.covers.cancellation.cancel();
        server.abort();
    }

    async fn feed_fft_count(signals: &Signals) -> usize {
        signals
            .names
            .lock()
            .unwrap()
            .iter()
            .filter(|name| *name == "RealtimeFFT")
            .count()
    }

    #[tokio::test]
    async fn feed_reconnects_after_the_server_closes_it() {
        let (url, state, server) = server(true, true).await;
        let root = TempDir::new().unwrap();
        let signals = Arc::new(Signals::default());
        let binding = open_binding(url, &root, signals.clone()).await;
        binding.start_jukebox_polling();
        wait_until("the first feed connection", || async {
            Ok((state.connections.load(Ordering::SeqCst) == 1).then_some(()))
        })
        .await
        .unwrap();
        state.feed_release.notify_one();
        wait_until("feed data from the first connection", || async {
            Ok((feed_fft_count(&signals).await >= 1).then_some(()))
        })
        .await
        .unwrap();
        let before = feed_fft_count(&signals).await;

        state.feed_drop.notify_one();
        wait_until("the second feed connection", || async {
            Ok((state.connections.load(Ordering::SeqCst) == 2).then_some(()))
        })
        .await
        .unwrap();
        state.feed_release.notify_one();
        wait_until("feed data from the second connection", || async {
            Ok((feed_fft_count(&signals).await > before).then_some(()))
        })
        .await
        .unwrap();

        binding.stop_jukebox_polling();
        binding.covers.cancellation.cancel();
        server.abort();
    }

    #[tokio::test]
    async fn visualizer_inputs_drop_while_the_feed_is_down_and_return_after_it() {
        let (url, state, server) = server(true, true).await;
        let root = TempDir::new().unwrap();
        let binding = open_binding(url, &root, Arc::new(Signals::default())).await;
        let player = CurrentPlayer::ServicePlayer(binding.clone());
        binding.start_jukebox_polling();
        wait_until("the feed connection", || async {
            Ok((state.connections.load(Ordering::SeqCst) == 1).then_some(()))
        })
        .await
        .unwrap();
        assert_eq!(player.visualizer_inputs(), VisualizerInputs::Full);

        state.refuse_feed.store(true, Ordering::SeqCst);
        state.feed_drop.notify_one();
        wait_until("inputs to leave Full while the feed is down", || async {
            Ok((player.visualizer_inputs() == VisualizerInputs::None).then_some(()))
        })
        .await
        .unwrap();

        state.refuse_feed.store(false, Ordering::SeqCst);
        wait_until("inputs to return once the feed is back", || async {
            Ok((player.visualizer_inputs() == VisualizerInputs::Full).then_some(()))
        })
        .await
        .unwrap();
        assert_eq!(state.connections.load(Ordering::SeqCst), 2);

        binding.stop_jukebox_polling();
        binding.covers.cancellation.cancel();
        server.abort();
    }

    /// The node publishes the jukebox's inputs to the visualizer, so a feed that
    /// drops or returns must reach the visualizer through the node.
    #[tokio::test]
    async fn node_publishes_the_jukebox_inputs_as_the_feed_drops_and_returns() {
        use crate::node::NodeContext;
        use crate::server::utils::device::RunMode;

        let (url, state, server) = server(true, true).await;
        let node_dir = TempDir::new().unwrap();
        let path = node_dir.path().to_string_lossy().into_owned();
        crate::test_node::disable_media_server(node_dir.path()).unwrap();
        let node = NodeContext::new(
            &path,
            &path,
            Arc::new(Signals::default()),
            false,
            RunMode::App,
            Arc::new(Visualizer::new()),
        )
        .await
        .unwrap();
        let root = TempDir::new().unwrap();
        let binding = open_binding_for(
            url,
            &root,
            Arc::new(Signals::default()),
            Arc::clone(node.visualizer()),
        )
        .await;
        node.set_open_service_catalog(None, binding.clone())
            .await
            .unwrap();
        assert!(matches!(
            node.current_player().unwrap(),
            CurrentPlayer::ServicePlayer(_)
        ));
        wait_until("the feed connection", || async {
            Ok((state.connections.load(Ordering::SeqCst) == 1).then_some(()))
        })
        .await
        .unwrap();
        wait_until("the visualizer to see the live feed", || async {
            Ok((node.visualizer().status().inputs == VisualizerInputs::Full).then_some(()))
        })
        .await
        .unwrap();

        state.refuse_feed.store(true, Ordering::SeqCst);
        state.feed_drop.notify_one();
        wait_until("the visualizer to lose its inputs", || async {
            Ok((node.visualizer().status().inputs == VisualizerInputs::None).then_some(()))
        })
        .await
        .unwrap();

        state.refuse_feed.store(false, Ordering::SeqCst);
        wait_until("the visualizer to get its inputs back", || async {
            Ok((node.visualizer().status().inputs == VisualizerInputs::Full).then_some(()))
        })
        .await
        .unwrap();

        node.close_ui(&node.token).await;
        node.shutdown().await.unwrap();
        server.abort();
    }

    /// The UI follows what the jukebox's feed gives the visualizer, as the node tells it each
    /// time that changes, also while no visualizer runs to be asked.
    #[tokio::test]
    async fn the_ui_hears_the_jukebox_inputs_as_the_feed_drops_and_returns() {
        use crate::node::NodeContext;
        use crate::server::utils::device::RunMode;

        let (url, state, server) = server(true, true).await;
        let node_dir = TempDir::new().unwrap();
        let path = node_dir.path().to_string_lossy().into_owned();
        crate::test_node::disable_media_server(node_dir.path()).unwrap();
        let signals = Arc::new(Signals::default());
        let node = NodeContext::new(
            &path,
            &path,
            signals.clone(),
            false,
            RunMode::App,
            Arc::new(Visualizer::new()),
        )
        .await
        .unwrap();
        let root = TempDir::new().unwrap();
        let binding = open_binding_for(
            url,
            &root,
            Arc::new(Signals::default()),
            Arc::clone(node.visualizer()),
        )
        .await;
        node.set_open_service_catalog(None, binding.clone())
            .await
            .unwrap();
        let last_pushed = || signals.pushed_inputs.lock().unwrap().last().copied();
        // The feed that drops is one the server took.
        wait_until("the feed connection", || async {
            Ok((state.connections.load(Ordering::SeqCst) == 1).then_some(()))
        })
        .await
        .unwrap();
        wait_until("the UI to hear the live feed", || async {
            Ok((last_pushed() == Some(PushedInputs::Full)).then_some(()))
        })
        .await
        .unwrap();

        state.refuse_feed.store(true, Ordering::SeqCst);
        state.feed_drop.notify_one();
        wait_until("the UI to hear that the feed is gone", || async {
            Ok((last_pushed() == Some(PushedInputs::None)).then_some(()))
        })
        .await
        .unwrap();

        state.refuse_feed.store(false, Ordering::SeqCst);
        wait_until("the UI to hear that the feed is back", || async {
            Ok((last_pushed() == Some(PushedInputs::Full)).then_some(()))
        })
        .await
        .unwrap();
        assert_eq!(state.connections.load(Ordering::SeqCst), 2);
        // Each change is told once, however often the inputs were published again.
        let pushed = signals.pushed_inputs.lock().unwrap().clone();
        assert!(
            pushed.windows(2).all(|pair| pair[0] != pair[1]),
            "{pushed:?}"
        );

        node.close_ui(&node.token).await;
        node.shutdown().await.unwrap();
        server.abort();
    }

    #[tokio::test]
    async fn feed_connect_failure_is_retried() {
        let (url, state, server) = server(true, true).await;
        state.refuse_feed.store(true, Ordering::SeqCst);
        let root = TempDir::new().unwrap();
        let binding = open_binding(url, &root, Arc::new(Signals::default())).await;
        let player = CurrentPlayer::ServicePlayer(binding.clone());
        binding.start_jukebox_polling();
        wait_until("inputs to leave Full after the failed connect", || async {
            Ok((player.visualizer_inputs() == VisualizerInputs::None).then_some(()))
        })
        .await
        .unwrap();
        assert_eq!(state.connections.load(Ordering::SeqCst), 0);

        state.refuse_feed.store(false, Ordering::SeqCst);
        wait_until("the retried feed connection", || async {
            Ok((state.connections.load(Ordering::SeqCst) == 1).then_some(()))
        })
        .await
        .unwrap();
        wait_until("inputs to return", || async {
            Ok((player.visualizer_inputs() == VisualizerInputs::Full).then_some(()))
        })
        .await
        .unwrap();

        binding.stop_jukebox_polling();
        binding.covers.cancellation.cancel();
        server.abort();
    }

    #[tokio::test]
    async fn subsonic_visualizer_feed_is_not_connected_without_open_subsonic_declaration() {
        for (open, declares_feed) in [(false, true), (true, false)] {
            let (url, state, server) = server(open, declares_feed).await;
            let root = TempDir::new().unwrap();
            let binding = open_binding(url, &root, Arc::new(Signals::default())).await;
            binding.start_jukebox_polling();
            tokio_time::sleep(Duration::from_millis(100)).await;
            assert_eq!(state.connections.load(Ordering::SeqCst), 0);
            binding.stop_jukebox_polling();
            binding.covers.cancellation.cancel();
            server.abort();
        }
    }

    /// A rejection of the sign-in the server check found, as the server answers it.
    fn rejected() -> subsonic::SubsonicError {
        subsonic::SubsonicError::Server {
            kind: subsonic::SubsonicServerError::WrongCredentials,
            message: "Wrong username or password".into(),
        }
    }

    fn asked_for_sign_in(signals: &Signals) -> bool {
        signals
            .names
            .lock()
            .unwrap()
            .iter()
            .any(|name| name == "RequestFailedResponse")
    }

    #[tokio::test]
    async fn a_library_closed_before_its_server_check_ends_takes_nothing_from_it() {
        use crate::service::ServiceBinding;

        let (url, _state, server) = server(true, false).await;
        let root = TempDir::new().unwrap();
        let signals = Arc::new(Signals::default());
        let binding = open_binding(url, &root, signals.clone()).await;
        binding.close();
        assert!(!binding.take_check(Err(rejected())));
        assert!(!asked_for_sign_in(&signals));
        server.abort();
    }

    #[tokio::test]
    async fn a_server_check_refused_with_http_401_or_403_asks_for_a_sign_in() {
        use reqwest::StatusCode as HttpStatus;

        for status in [HttpStatus::UNAUTHORIZED, HttpStatus::FORBIDDEN] {
            let (url, _state, server) = server(true, false).await;
            let root = TempDir::new().unwrap();
            let signals = Arc::new(Signals::default());
            let binding = open_binding(url, &root, signals.clone()).await;
            binding.take_check(Err(subsonic::SubsonicError::HttpStatus(status)));
            assert!(asked_for_sign_in(&signals), "{status} asked for no sign-in");
            server.abort();
        }
    }

    #[tokio::test]
    async fn a_feed_the_server_check_finds_declared_starts_for_the_followed_jukebox() {
        use crate::service::ServicePlayer;

        let (url, state, server) = server(true, true).await;
        let root = TempDir::new().unwrap();
        let binding = open_binding(url, &root, Arc::new(Signals::default())).await;
        let declared = binding.client.probe().await.unwrap();
        // The library opens from a probe kept before the server declared the feed.
        binding
            .probe
            .lock()
            .unwrap()
            .extensions
            .retain(|(name, _)| name != "runeVisualizerFeed");
        Arc::clone(&binding).follow();
        tokio_time::sleep(Duration::from_millis(100)).await;
        assert_eq!(state.connections.load(Ordering::SeqCst), 0);

        binding.take_check(Ok(declared));
        wait_until("the feed of the followed jukebox", || async {
            Ok((state.connections.load(Ordering::SeqCst) == 1).then_some(()))
        })
        .await
        .unwrap();
        binding.stop_jukebox_polling();
        server.abort();
    }

    /// #895: a cover whose download ends after its library's record is removed must not bring
    /// the library's folder back.
    #[tokio::test]
    async fn a_cover_download_that_ends_after_its_record_is_removed_leaves_no_folder() {
        use crate::Signal;
        use crate::messages::RemoveLibraryRecordRequest;
        use crate::node::NodeContext;
        use crate::server::utils::device::RunMode;
        use crate::service::folder::service_library_folder;
        use database::credentials::{Credential, Secret};
        use database::library_registry::{
            CatalogPlacement, LibraryRecord, LibraryRecordId, LibraryRegistry, ProtocolAdapter,
            SubsonicOpenMode,
        };

        let (url, state, server) = server(true, false).await;
        let root = TempDir::new().unwrap();
        let config = root.path().to_string_lossy().into_owned();
        crate::test_node::disable_media_server(root.path()).unwrap();
        let node = NodeContext::new(
            &config,
            &config,
            Arc::new(Signals::default()),
            false,
            RunMode::App,
            Arc::new(Visualizer::new()),
        )
        .await
        .unwrap();
        let binding = open_binding(url.clone(), &root, Arc::new(Signals::default())).await;
        let library_id = binding.library_id;
        node.register_cover_cache(library_id, &binding.covers);
        let credential = node
            .credentials
            .put(Credential {
                username: "alice".into(),
                secret: Secret::new(b"secret".to_vec()),
            })
            .await
            .unwrap();
        LibraryRegistry::update(root.path(), |registry| {
            registry.libraries.push(LibraryRecord {
                record_id: LibraryRecordId(library_id),
                alias: "Subsonic".into(),
                library_id: None,
                protocol: ProtocolAdapter::SubsonicTranslate {
                    endpoint: url.to_string(),
                    credential,
                    mode: SubsonicOpenMode::PlayOnThisDevice,
                },
                fs: Vec::new(),
                catalog: CatalogPlacement::None,
            });
            Ok(())
        })
        .await
        .unwrap();

        // The mock holds the cover's response while the record is removed.
        state.delay_cover.store(true, Ordering::SeqCst);
        let download = tokio::spawn({
            let (covers, client) = (Arc::clone(&binding.covers), Arc::clone(&binding.client));
            async move { covers.ensure_cached(client, "cover").await }
        });
        timeout(TEST_DEADLINE, state.cover_started.notified())
            .await
            .expect("the cover request reaches the server");
        let request = RemoveLibraryRecordRequest {
            call_id: None,
            record_id: library_id.to_string(),
            delete_device_data: false,
        };
        let removed = tokio::spawn({
            let node = Arc::clone(&node);
            async move { request.handle(node, None, &request).await }
        });
        // The server answers only now, after the removal began.
        state.release_cover.notify_one();
        timeout(TEST_DEADLINE, removed)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let _ = timeout(TEST_DEADLINE, download).await.unwrap().unwrap();

        assert!(!service_library_folder(root.path(), library_id).exists());
        server.abort();
    }

    #[tokio::test]
    async fn a_jukebox_whose_role_the_server_check_finds_taken_stops_being_followed() {
        use crate::service::ServicePlayer;

        let (url, state, server) = server(true, true).await;
        let root = TempDir::new().unwrap();
        let binding = open_binding(url, &root, Arc::new(Signals::default())).await;
        Arc::clone(&binding).follow();
        wait_until("the feed of the followed jukebox", || async {
            Ok((state.connections.load(Ordering::SeqCst) == 1).then_some(()))
        })
        .await
        .unwrap();
        state.feed_release.notify_one();

        let mut taken = binding.probe();
        taken.roles.jukebox_role = false;
        binding.take_check(Ok(taken));
        wait_until("the feed closed", || async {
            Ok(state.closed.load(Ordering::SeqCst).then_some(()))
        })
        .await
        .unwrap();
        assert!(binding.jukebox_poll.lock().unwrap().is_none());
        server.abort();
    }

    #[tokio::test]
    async fn jukebox_idle_backoff_scales_and_wakes_immediately_on_notify() {
        use super::{apply_poll_jitter, error_poll_backoff, idle_poll_interval};

        assert_eq!(idle_poll_interval(1), Duration::from_secs(15));
        assert_eq!(idle_poll_interval(2), Duration::from_secs(30));
        assert_eq!(idle_poll_interval(3), Duration::from_secs(60));
        assert_eq!(idle_poll_interval(4), Duration::from_secs(120));
        assert_eq!(idle_poll_interval(10), Duration::from_secs(120));

        assert_eq!(error_poll_backoff(1), Duration::from_secs(3));
        assert_eq!(error_poll_backoff(4), Duration::from_secs(30));
        assert_eq!(error_poll_backoff(8), Duration::from_secs(30));

        let base = Duration::from_secs(60);
        for _ in 0..32 {
            let jittered = apply_poll_jitter(base);
            assert!(jittered >= Duration::from_secs(48) && jittered <= Duration::from_secs(72));
        }

        let (url, state, server) = server(true, false).await;
        let root = TempDir::new().unwrap();
        let binding = open_binding(url, &root, Arc::new(Signals::default())).await;
        *state.jukebox.lock().unwrap() = MockJukebox::song("s-1", "Idle Song", 120, false);
        binding.start_jukebox_polling();

        let jukebox_calls = || state.jukebox_calls.load(Ordering::SeqCst);

        // Wait for initial idle poll to complete.
        wait_until("initial idle poll", || async {
            Ok((jukebox_calls() >= 1).then_some(()))
        })
        .await
        .unwrap();
        let calls_after_initial = jukebox_calls();

        // Waking via Notify triggers an immediate poll well before the 15s idle interval.
        binding.wake_jukebox_polling();
        tokio_time::timeout(
            Duration::from_secs(2),
            wait_until("woken poll", || async {
                Ok((jukebox_calls() > calls_after_initial).then_some(()))
            }),
        )
        .await
        .expect("wake_jukebox_polling should wake poll immediately")
        .unwrap();

        binding.stop_jukebox_polling();
        server.abort();
    }

    #[test]
    fn subsonic_offline_slots_follow_play_on_this_device() {
        use crate::macros::RequestSlots;
        use crate::messages::{RemoveDownloadRuleRequest, SetDownloadRuleRequest};
        use crate::rpc::{Slot, TargetRequest};
        use subsonic::{SubsonicProbe, SubsonicRoles};

        let probe = SubsonicProbe {
            api_version: "1.16.1".into(),
            open_subsonic: false,
            server_type: None,
            server_version: None,
            extensions: Vec::new(),
            roles: SubsonicRoles {
                jukebox_role: true,
                ..Default::default()
            },
            roles_known: true,
        };
        let local_slots = RequestSlots::subsonic(&probe, true);
        assert_eq!(SetDownloadRuleRequest::slot(&local_slots), Slot::Native);
        assert_eq!(RemoveDownloadRuleRequest::slot(&local_slots), Slot::Native);

        let jukebox_slots = RequestSlots::subsonic(&probe, false);
        assert!(matches!(
            SetDownloadRuleRequest::slot(&jukebox_slots),
            Slot::Unsupported { .. }
        ));
        assert!(matches!(
            RemoveDownloadRuleRequest::slot(&jukebox_slots),
            Slot::Unsupported { .. }
        ));
    }

    #[tokio::test]
    async fn subsonic_offline_cache_downloads_plays_local_grays_uncached_and_purges_on_account_switch()
     {
        use crate::messages::AudioAvailability;
        use crate::service::ServiceBinding;
        use axum::Json;
        use database::credentials::{Credential, Secret};
        use playback::player::ServiceTarget;
        use serde_json::json;
        use std::collections::HashSet;

        let stream_hits = Arc::new(AtomicUsize::new(0));
        let stream_hits_route = Arc::clone(&stream_hits);
        let app = Router::new()
            .route(
                "/rest/getSong.view",
                get(|| async {
                    Json(json!({
                        "subsonic-response": {
                            "status": "ok",
                            "version": "1.16.1",
                            "song": {
                                "id": "track-1",
                                "title": "Offline Song",
                                "artist": "Artist",
                                "album": "Album",
                                "duration": 180,
                                "suffix": "mp3",
                                "size": 32
                            }
                        }
                    }))
                }),
            )
            .route(
                "/rest/stream.view",
                get(move || {
                    let hits = Arc::clone(&stream_hits_route);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        (
                            StatusCode::OK,
                            [("content-type", "audio/mpeg"), ("content-length", "32")],
                            vec![5u8; 32],
                        )
                    }
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let root = TempDir::new().unwrap();
        let client = SubsonicClient::new(
            Url::parse(&format!("http://{addr}")).unwrap(),
            SubsonicCredentials::Password {
                user: "alice".into(),
                password: "pw".into(),
            },
            Client::new(),
        );
        let probe = subsonic::SubsonicProbe {
            api_version: "1.16.1".into(),
            open_subsonic: false,
            server_type: None,
            server_version: None,
            extensions: Vec::new(),
            roles: subsonic::SubsonicRoles::default(),
            roles_known: true,
        };
        let binding = SubsonicBinding::new(
            client,
            probe.clone(),
            root.path().to_path_buf(),
            Uuid::new_v4(),
            true,
            Arc::new(Signals::default()),
            Arc::new(Visualizer::new()),
        );
        // Jukebox binding refuses download rules.
        let jukebox_binding = SubsonicBinding::new(
            SubsonicClient::new(
                Url::parse(&format!("http://{addr}")).unwrap(),
                SubsonicCredentials::Password {
                    user: "alice".into(),
                    password: "pw".into(),
                },
                Client::new(),
            ),
            probe,
            root.path().to_path_buf(),
            Uuid::new_v4(),
            false,
            Arc::new(Signals::default()),
            Arc::new(Visualizer::new()),
        );
        assert!(
            jukebox_binding
                .set_download_rule(
                    vec![("lib::track".into(), "track-1".into())],
                    None,
                    true,
                    false,
                    Box::new(|| Box::pin(async { Ok(HashSet::new()) })),
                )
                .is_none()
        );

        binding
            .set_download_rule(
                vec![("lib::track".into(), "track-1".into())],
                None,
                true,
                false,
                Box::new(|| Box::pin(async { Ok(HashSet::new()) })),
            )
            .expect("PlayOnThisDevice supports download rules")
            .await
            .unwrap();
        wait_until("subsonic offline track cached", || async {
            Ok(binding.offline.is_cached("track-1").then_some(()))
        })
        .await
        .unwrap();

        assert_eq!(
            binding.availability_for_track("track-1"),
            AudioAvailability::Local
        );
        let hits_before = stream_hits.load(Ordering::SeqCst);
        let source = binding.playback_source("track-1").await.unwrap();
        assert!(matches!(source, ServiceTarget::LocalFile(_)));
        assert_eq!(stream_hits.load(Ordering::SeqCst), hits_before);

        // Offline grays out uncached track while keeping cached track Local.
        binding.reach.mark_offline();
        assert_eq!(
            binding.availability_for_track("track-1"),
            AudioAvailability::Local
        );
        assert_eq!(
            binding.availability_for_track("track-2"),
            AudioAvailability::Unavailable
        );

        // Switching to a different account purges offline downloads.
        binding
            .renew_sign_in(&Credential {
                username: "bob".into(),
                secret: Secret::new(b"pw2".to_vec()),
            })
            .await;
        assert!(!binding.offline.is_cached("track-1"));
        server.abort();
    }

    #[tokio::test]
    async fn subsonic_canonicalizes_interned_rule_ids_and_browses_cached_collections_offline() {
        use crate::messages::{
            FetchAllPlaylistsRequest, FetchMediaFilesRequest, FetchPlaylistOccurrencesRequest,
        };
        use crate::service::ServiceBinding;
        use crate::subsonic_translate::{
            fetch_all_playlists_request, fetch_media_files_request,
            fetch_playlist_occurrences_request,
        };
        use axum::Json;
        use serde_json::json;
        use std::collections::HashSet;

        let app = Router::new()
            .route(
                "/rest/getSong.view",
                get(|| async {
                    Json(json!({
                        "subsonic-response": {
                            "status": "ok",
                            "version": "1.16.1",
                            "song": {
                                "id": "remote-song-9",
                                "title": "Cached Song",
                                "artist": "Artist A",
                                "album": "Album A",
                                "duration": 120,
                                "suffix": "mp3",
                                "size": 16
                            }
                        }
                    }))
                }),
            )
            .route(
                "/rest/getPlaylist.view",
                get(|| async {
                    Json(json!({
                        "subsonic-response": {
                            "status": "ok",
                            "version": "1.16.1",
                            "playlist": {
                                "id": "remote-pl-42",
                                "name": "Offline Mix",
                                "entry": [{
                                    "id": "remote-song-9",
                                    "title": "Cached Song",
                                    "artist": "Artist A",
                                    "album": "Album A",
                                    "duration": 120,
                                    "suffix": "mp3",
                                    "size": 16
                                }]
                            }
                        }
                    }))
                }),
            )
            .route(
                "/rest/stream.view",
                get(|| async {
                    (
                        StatusCode::OK,
                        [("content-type", "audio/mpeg"), ("content-length", "16")],
                        vec![2u8; 16],
                    )
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let root = TempDir::new().unwrap();
        let lib_id = Uuid::new_v4();
        let probe = subsonic::SubsonicProbe {
            api_version: "1.16.1".into(),
            open_subsonic: false,
            server_type: None,
            server_version: None,
            extensions: Vec::new(),
            roles: subsonic::SubsonicRoles::default(),
            roles_known: true,
        };
        let make_binding = || {
            SubsonicBinding::new(
                SubsonicClient::new(
                    Url::parse(&format!("http://{addr}")).unwrap(),
                    SubsonicCredentials::Password {
                        user: "alice".into(),
                        password: "pw".into(),
                    },
                    Client::new(),
                ),
                probe.clone(),
                root.path().to_path_buf(),
                lib_id,
                true,
                Arc::new(Signals::default()),
                Arc::new(Visualizer::new()),
            )
        };

        let binding = make_binding();
        let pl_int = binding
            .catalog
            .lock()
            .unwrap()
            .ids
            .intern(super::SubsonicIdKind::Playlist, "remote-pl-42")
            .unwrap();
        let track_int = binding
            .catalog
            .lock()
            .unwrap()
            .ids
            .intern(super::SubsonicIdKind::Track, "remote-song-9")
            .unwrap();

        // Set rule using session-interned integer IDs; stored rule must carry stable remote ID.
        binding
            .set_download_rule(
                vec![("lib::playlist".into(), pl_int.to_string())],
                None,
                true,
                false,
                Box::new(|| Box::pin(async { Ok(HashSet::new()) })),
            )
            .unwrap()
            .await
            .unwrap();
        wait_until("playlist track cached", || async {
            Ok(binding.offline.is_cached("remote-song-9").then_some(()))
        })
        .await
        .unwrap();
        let _ = binding
            .set_download_rule(
                vec![("lib::track".into(), track_int.to_string())],
                None,
                true,
                false,
                Box::new(|| Box::pin(async { Ok(HashSet::new()) })),
            )
            .unwrap()
            .await
            .unwrap();

        // Offline browse returns cached playlist, occurrences, and media files.
        server.abort();
        binding.reach.mark_offline();
        let pls =
            fetch_all_playlists_request(&binding, &FetchAllPlaylistsRequest { call_id: None })
                .await
                .unwrap()
                .unwrap();
        assert_eq!(pls.playlists.len(), 1);
        assert_eq!(pls.playlists[0].name, "Offline Mix");

        let occ = fetch_playlist_occurrences_request(
            &binding,
            &FetchPlaylistOccurrencesRequest {
                request_id: "r1".into(),
                playlist_id: pls.playlists[0].id,
                after: None,
                page_size: 20,
                bake_cover_arts: false,
                call_id: None,
            },
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(occ.entries.len(), 1);
        assert_eq!(occ.entries[0].track_uuid, "remote-song-9");

        let files = fetch_media_files_request(
            &binding,
            &FetchMediaFilesRequest {
                cursor: 0,
                page_size: 20,
                bake_cover_arts: false,
                call_id: None,
            },
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(files.media_files.len(), 1);
        drop(binding);

        // Simulate restart with different session-interned IDs; disabling rules still matches
        // the persisted remote IDs and deletes the cached file.
        let restarted = make_binding();
        let _dummy = restarted
            .catalog
            .lock()
            .unwrap()
            .ids
            .intern(super::SubsonicIdKind::Playlist, "other-pl")
            .unwrap();
        let new_pl_int = restarted
            .catalog
            .lock()
            .unwrap()
            .ids
            .intern(super::SubsonicIdKind::Playlist, "remote-pl-42")
            .unwrap();
        let _dummy_t = restarted
            .catalog
            .lock()
            .unwrap()
            .ids
            .intern(super::SubsonicIdKind::Track, "other-track")
            .unwrap();
        let new_track_int = restarted
            .catalog
            .lock()
            .unwrap()
            .ids
            .intern(super::SubsonicIdKind::Track, "remote-song-9")
            .unwrap();
        assert_ne!(new_pl_int, pl_int);
        assert_ne!(new_track_int, track_int);

        restarted
            .set_download_rule(
                vec![("lib::playlist".into(), new_pl_int.to_string())],
                None,
                false,
                true,
                Box::new(|| Box::pin(async { Ok(HashSet::new()) })),
            )
            .unwrap()
            .await
            .unwrap();
        // Still kept while track rule is enabled.
        assert!(restarted.offline.is_cached("remote-song-9"));
        restarted
            .set_download_rule(
                vec![("lib::track".into(), new_track_int.to_string())],
                None,
                false,
                true,
                Box::new(|| Box::pin(async { Ok(HashSet::new()) })),
            )
            .unwrap()
            .await
            .unwrap();
        assert!(!restarted.offline.is_cached("remote-song-9"));
    }

    #[tokio::test]
    async fn subsonic_r1_numeric_ids_http_500_401_account_scope_and_no_cycle() {
        use super::is_subsonic_auth_rejection;
        use crate::service::ServiceBinding;
        use axum::{
            Router,
            body::Body,
            extract::Query,
            http::{StatusCode, header as axum_header},
            response::{IntoResponse, Response},
            routing::get,
        };
        use playback::player::ServiceTarget;
        use std::collections::HashSet;
        use std::sync::atomic::AtomicUsize;
        use subsonic::SubsonicError;

        let dir = tempfile::TempDir::new().unwrap();
        let library_id = Uuid::new_v4();
        let config_dir = dir.path();
        let stream_status = Arc::new(std::sync::Mutex::new(StatusCode::OK));
        let stream_status_route = Arc::clone(&stream_status);
        let stream_status_playlists = Arc::clone(&stream_status);
        let stream_status_ctl = Arc::clone(&stream_status);
        let album_calls = Arc::new(Mutex::new(Vec::<String>::new()));
        let album_calls_route = Arc::clone(&album_calls);
        let song_calls = Arc::new(AtomicUsize::new(0));
        let song_calls_route = Arc::clone(&song_calls);

        let app = Router::new()
            .route(
                "/rest/getAlbum.view",
                get(move |Query(q): Query<HashMap<String, String>>| {
                    let calls = Arc::clone(&album_calls_route);
                    async move {
                        let id = q.get("id").cloned().unwrap_or_default();
                        calls.lock().unwrap().push(id.clone());
                        format!(
                            r#"{{"subsonic-response":{{"status":"ok","version":"1.16.1","album":{{"id":"{id}","name":"Album {id}","song":[{{"id":"song-{id}","title":"Song {id}","artist":"Art","album":"Alb","duration":120,"size":16,"suffix":"mp3"}}]}}}}}}"#
                        )
                    }
                }),
            )
            .route(
                "/rest/getSong.view",
                get(move |Query(q): Query<HashMap<String, String>>| {
                    let calls = Arc::clone(&song_calls_route);
                    async move {
                        calls.fetch_add(1, Ordering::AcqRel);
                        let id = q.get("id").cloned().unwrap_or_default();
                        format!(
                            r#"{{"subsonic-response":{{"status":"ok","version":"1.16.1","song":{{"id":"{id}","title":"Song {id}","artist":"Art","album":"Alb","duration":120,"size":16,"suffix":"mp3"}}}}}}"#
                        )
                    }
                }),
            )
            .route(
                "/rest/stream.view",
                get(move || {
                    let status = Arc::clone(&stream_status_route);
                    async move {
                        let code = *status.lock().unwrap();
                        if code == StatusCode::OK {
                            Response::builder()
                                .status(StatusCode::OK)
                                .header(axum_header::CONTENT_TYPE, "audio/mpeg")
                                .header(axum_header::CONTENT_LENGTH, "16")
                                .body(Body::from(vec![2u8; 16]))
                                .unwrap()
                                .into_response()
                        } else {
                            Response::builder()
                                .status(code)
                                .body(Body::from("error"))
                                .unwrap()
                                .into_response()
                        }
                    }
                }),
            )
            .route(
                "/rest/getPlaylists.view",
                get(move || {
                    let status = Arc::clone(&stream_status_playlists);
                    async move {
                        let code = *status.lock().unwrap();
                        if code == StatusCode::UNAUTHORIZED || code == StatusCode::FORBIDDEN {
                            return Response::builder()
                                .status(code)
                                .body(Body::from("denied"))
                                .unwrap()
                                .into_response();
                        }
                        Response::builder()
                            .status(StatusCode::OK)
                            .header(axum_header::CONTENT_TYPE, "application/json")
                            .body(Body::from(
                                r#"{"subsonic-response":{"status":"ok","version":"1.16.1","playlists":{"playlist":[]}}}"#,
                            ))
                            .unwrap()
                            .into_response()
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let make_binding = |user: &str| {
            let client = SubsonicClient::new(
                Url::parse(&format!("http://{addr}")).unwrap(),
                SubsonicCredentials::Password {
                    user: user.into(),
                    password: "secret".into(),
                },
                Client::new(),
            );
            Arc::new(SubsonicBinding::new(
                client,
                subsonic::SubsonicProbe {
                    api_version: "1.16.1".into(),
                    server_type: None,
                    server_version: None,
                    open_subsonic: false,
                    roles: subsonic::SubsonicRoles::default(),
                    roles_known: true,
                    extensions: Vec::new(),
                },
                config_dir.to_path_buf(),
                library_id,
                true,
                Arc::new(Signals::default()),
                Arc::new(Visualizer::new()),
            ))
        };

        let binding = make_binding("alice");
        // (b) Numeric remote IDs: local 1 -> remote "2", local 2 -> remote "99". Must resolve only once.
        let (local_1, local_2) = {
            let mut cat = binding.catalog.lock().unwrap();
            let a = cat.ids.intern(super::SubsonicIdKind::Album, "2").unwrap();
            let b = cat.ids.intern(super::SubsonicIdKind::Album, "99").unwrap();
            (a, b)
        };
        assert_eq!(local_1, 1);
        assert_eq!(local_2, 2);
        binding
            .set_download_rule(
                vec![("lib::album".into(), local_1.to_string())],
                None,
                true,
                false,
                Box::new(|| Box::pin(async { Ok(HashSet::new()) })),
            )
            .unwrap()
            .await
            .unwrap();
        assert_eq!(*album_calls.lock().unwrap(), vec!["2".to_owned()]);
        // Wait for download of song-2 to finish.
        tokio_time::timeout(Duration::from_secs(5), async {
            while !binding.offline.is_cached("song-2") {
                tokio_time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("song-2 must download");

        // Unsupported rule (mix_id) is rejected instead of falling back to search.
        assert!(
            binding
                .set_download_rule(
                    vec![],
                    Some(7),
                    true,
                    false,
                    Box::new(|| Box::pin(async { Ok(HashSet::new()) })),
                )
                .unwrap()
                .await
                .is_err()
        );

        // (c) HTTP 500 stream error does NOT mark the library offline.
        *stream_status_ctl.lock().unwrap() = StatusCode::INTERNAL_SERVER_ERROR;
        let target = binding.playback_source("song-500").await.unwrap();
        let ServiceTarget::Stream(remote_src) = target else {
            panic!("expected stream target");
        };
        assert!(remote_src.request.prepare().await.is_err());
        assert!(
            binding.reach.is_online(),
            "HTTP 500 on one track must not flip the library offline"
        );

        // (d) HTTP 401 triggers is_subsonic_auth_rejection and purges offline cache while keeping
        // same-account `lists.kept` metadata (including `kept_probe`).
        binding.keep_probe();
        wait_until("kept probe written", || async {
            Ok(SubsonicBinding::kept_probe(config_dir, library_id, "alice").map(|_| ()))
        })
        .await
        .unwrap();
        assert!(is_subsonic_auth_rejection(&SubsonicError::HttpStatus(
            StatusCode::UNAUTHORIZED
        )));
        assert!(is_subsonic_auth_rejection(&SubsonicError::HttpStatus(
            StatusCode::FORBIDDEN
        )));
        *stream_status_ctl.lock().unwrap() = StatusCode::UNAUTHORIZED;
        let err = crate::subsonic_translate::fetch_all_playlists_request(
            &binding,
            &crate::messages::FetchAllPlaylistsRequest { call_id: None },
        )
        .await
        .err()
        .expect("expected 401 error");
        assert!(
            matches!(
                err.downcast_ref::<crate::request_error::ExpectedRequestError>(),
                Some(crate::request_error::ExpectedRequestError::ServiceSignInRequired { .. })
            ),
            "unexpected 401 error: {err:?}"
        );
        assert!(binding.offline.is_revoked());
        assert!(!binding.offline.is_cached("song-2"));
        assert!(
            SubsonicBinding::kept_probe(config_dir, library_id, "alice").is_some(),
            "same-account 401 must keep lists.kept metadata intact"
        );

        // (e) Weak<SubsonicBinding> drops cleanly with no strong cycle.
        let weak = Arc::downgrade(&binding);
        binding.close();
        drop(binding);
        assert!(weak.upgrade().is_none(), "SubsonicBinding leaked via cycle");

        // (a) Opening with another account ("bob") purges alice's scope and leaks no old audio.
        *stream_status_ctl.lock().unwrap() = StatusCode::OK;
        let alice = make_binding("alice");
        alice
            .set_download_rule(
                vec![("lib::album".into(), "2".into())],
                None,
                true,
                false,
                Box::new(|| Box::pin(async { Ok(HashSet::new()) })),
            )
            .unwrap()
            .await
            .unwrap();
        tokio_time::timeout(Duration::from_secs(5), async {
            while !alice.offline.is_cached("song-2") {
                tokio_time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("alice song-2 must cache");
        alice.close();
        drop(alice);

        let bob = make_binding("bob");
        assert!(!bob.offline.is_cached("song-2"));
        assert!(bob.offline.audio_path("song-2").is_none());
        bob.close();
        drop(bob);

        srv.abort();
    }

    #[tokio::test]
    async fn repeated_subsonic_auth_rejections_broadcast_content_changed_only_once() {
        use crate::service::ServiceBinding;
        use std::sync::atomic::AtomicUsize;

        #[derive(Default)]
        struct CountBroadcaster(AtomicUsize);

        impl Broadcaster for CountBroadcaster {
            fn broadcast(&self, _message: &dyn crate::utils::RinfRustSignal) {
                self.0.fetch_add(1, Ordering::AcqRel);
            }
        }

        let dir = tempfile::TempDir::new().unwrap();
        let broadcaster = Arc::new(CountBroadcaster::default());
        let client = SubsonicClient::new(
            Url::parse("http://127.0.0.1:9").unwrap(),
            SubsonicCredentials::Password {
                user: "alice".into(),
                password: "pw".into(),
            },
            Client::new(),
        );
        let binding = Arc::new(SubsonicBinding::new(
            client,
            subsonic::SubsonicProbe {
                api_version: "1.16.1".into(),
                server_type: None,
                server_version: None,
                open_subsonic: false,
                roles: subsonic::SubsonicRoles::default(),
                roles_known: true,
                extensions: Vec::new(),
            },
            dir.path().to_path_buf(),
            Uuid::new_v4(),
            true,
            Arc::clone(&broadcaster) as Arc<dyn Broadcaster>,
            Arc::new(Visualizer::new()),
        ));

        binding.handle_auth_rejection();
        wait_until(
            "coalesced LibraryContentChanged after first rejection",
            || async { Ok((broadcaster.0.load(Ordering::Acquire) >= 1).then_some(())) },
        )
        .await
        .expect("first rejection must notify UI");
        let after_first = broadcaster.0.load(Ordering::Acquire);

        binding.handle_auth_rejection();
        binding.handle_auth_rejection();
        tokio_time::sleep(Duration::from_millis(500)).await;
        assert_eq!(
            broadcaster.0.load(Ordering::Acquire),
            after_first,
            "repeated auth rejections must not re-broadcast LibraryContentChanged"
        );

        binding.close();
    }

    #[tokio::test]
    async fn subsonic_offline_source_fetch_cover_revokes_on_403_and_ignores_stale_epoch() {
        use crate::service::ServiceBinding;
        use crate::service::offline::OfflineDownloadSource;
        use crate::subsonic_binding::SubsonicOfflineSource;
        use axum::Router;
        use axum::http::StatusCode;
        use axum::routing::get;

        let app = Router::new().route(
            "/rest/getCoverArt.view",
            get(|| async { (StatusCode::FORBIDDEN, "forbidden") }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let dir = tempfile::TempDir::new().unwrap();
        let client = SubsonicClient::new(
            Url::parse(&format!("http://{addr}")).unwrap(),
            SubsonicCredentials::Password {
                user: "alice".into(),
                password: "pw".into(),
            },
            Client::new(),
        );
        let binding = Arc::new(SubsonicBinding::new(
            client,
            subsonic::SubsonicProbe {
                api_version: "1.16.1".into(),
                server_type: None,
                server_version: None,
                open_subsonic: false,
                roles: subsonic::SubsonicRoles::default(),
                roles_known: true,
                extensions: Vec::new(),
            },
            dir.path().to_path_buf(),
            Uuid::new_v4(),
            true,
            Arc::new(Signals::default()),
            Arc::new(Visualizer::new()),
        ));
        let probe_snapshot = binding.probe();
        let source = SubsonicOfflineSource {
            client: Arc::clone(&binding.client),
            probe: Arc::new(move || probe_snapshot.clone()),
            reach: Arc::clone(&binding.reach),
        };
        assert!(source.fetch_cover("cov-1").await.is_err());
        assert!(binding.offline.is_revoked());
        binding.close();
        server.abort();
    }

    #[tokio::test]
    async fn stale_epoch_auth_rejection_does_not_revoke_after_same_account_renew_sign_in() {
        use crate::service::ServiceBinding;
        use database::credentials::{Credential, Secret};
        use std::sync::atomic::AtomicUsize;

        #[derive(Default)]
        struct CountBroadcaster(AtomicUsize);
        impl Broadcaster for CountBroadcaster {
            fn broadcast(&self, _message: &dyn crate::utils::RinfRustSignal) {
                self.0.fetch_add(1, Ordering::AcqRel);
            }
        }

        let dir = tempfile::TempDir::new().unwrap();
        let library_id = Uuid::new_v4();
        let broadcaster = Arc::new(CountBroadcaster::default());
        let client = SubsonicClient::new(
            Url::parse("http://127.0.0.1:9").unwrap(),
            SubsonicCredentials::Password {
                user: "alice".into(),
                password: "old".into(),
            },
            Client::new(),
        );
        let binding = Arc::new(SubsonicBinding::new(
            client,
            subsonic::SubsonicProbe {
                api_version: "1.16.1".into(),
                server_type: None,
                server_version: None,
                open_subsonic: false,
                roles: subsonic::SubsonicRoles::default(),
                roles_known: true,
                extensions: Vec::new(),
            },
            dir.path().to_path_buf(),
            library_id,
            true,
            Arc::clone(&broadcaster) as Arc<dyn Broadcaster>,
            Arc::new(Visualizer::new()),
        ));
        binding.keep_probe();
        wait_until("kept probe written", || async {
            Ok(SubsonicBinding::kept_probe(dir.path(), library_id, "alice").map(|_| ()))
        })
        .await
        .unwrap();

        let old_epoch = binding.client.credentials_epoch();
        binding
            .renew_sign_in(&Credential {
                username: "alice".into(),
                secret: Secret::new(b"new".to_vec()),
            })
            .await;
        assert_eq!(binding.client.credentials_epoch(), old_epoch + 1);

        // Replaying the old epoch's 401/403 must NOT revoke or clear kept lists.
        let applied = binding.handle_auth_rejection_for_epoch(Some(old_epoch));
        assert!(!applied);
        assert!(!binding.offline.is_revoked());
        assert!(SubsonicBinding::kept_probe(dir.path(), library_id, "alice").is_some());
        binding.close();
    }

    #[tokio::test]
    async fn subsonic_playlist_rule_preserves_duplicate_occurrences_and_dedups_rule_tracks() {
        use crate::service::ServiceBinding;
        use crate::service::offline::ServiceOfflineCache;
        use crate::subsonic_binding::subsonic_account_scope;
        use axum::Router;
        use axum::response::Json;
        use axum::routing::get;
        use std::collections::HashSet;

        let app = Router::new().route(
            "/rest/getPlaylist.view",
            get(|| async {
                Json(serde_json::json!({
                    "subsonic-response": {
                        "status": "ok",
                        "version": "1.16.1",
                        "playlist": {
                            "id": "pl-dup",
                            "name": "Dup List",
                            "entry": [
                                {"id": "A", "title": "A"},
                                {"id": "B", "title": "B"},
                                {"id": "A", "title": "A"}
                            ]
                        }
                    }
                }))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let dir = tempfile::TempDir::new().unwrap();
        let client = SubsonicClient::new(
            Url::parse(&format!("http://{addr}")).unwrap(),
            SubsonicCredentials::Password {
                user: "alice".into(),
                password: "pw".into(),
            },
            Client::new(),
        );
        let binding = SubsonicBinding::new_with_cache(
            client,
            subsonic::SubsonicProbe {
                api_version: "1.16.1".into(),
                server_type: None,
                server_version: None,
                open_subsonic: false,
                roles: subsonic::SubsonicRoles::default(),
                roles_known: true,
                extensions: Vec::new(),
            },
            dir.path().to_path_buf(),
            Uuid::new_v4(),
            true,
            Arc::new(Signals::default()),
            Arc::new(Visualizer::new()),
            ServiceOfflineCache::open_scoped(
                dir.path().join("offline"),
                Uuid::new_v4(),
                subsonic_account_scope(Some("alice")),
                Arc::new(Signals::default()),
            ),
            true,
            false,
        );

        binding
            .set_download_rule(
                vec![("lib::playlist".into(), "pl-dup".into())],
                None,
                true,
                false,
                Box::new(|| Box::pin(async { Ok(HashSet::new()) })),
            )
            .unwrap()
            .await
            .unwrap();
        let snapshot = binding.offline.catalog_snapshot();
        let pl = snapshot
            .playlists
            .iter()
            .find(|p| p.remote_id.as_deref() == Some("pl-dup"))
            .expect("playlist stored");
        assert_eq!(pl.track_keys, vec!["A", "B", "A"]);
        assert_eq!(
            snapshot.matching_track_keys(&[("lib::playlist".into(), "pl-dup".into())]),
            vec!["A", "B"]
        );
        let rules = binding.offline.rules();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].track_keys, vec!["A", "B"]);

        binding.close();
        server.abort();
    }

    #[tokio::test]
    async fn protected_tracks_callback_runs_after_rule_lock_is_acquired() {
        use crate::service::ServiceBinding;
        use crate::service::offline::{OfflineTrackSummary, ServiceOfflineCache};
        use crate::subsonic_binding::subsonic_account_scope;
        use std::collections::HashSet;
        use std::sync::atomic::AtomicBool;
        use tokio_util::sync::CancellationToken;

        let dir = tempfile::TempDir::new().unwrap();
        let client = SubsonicClient::new(
            Url::parse("http://127.0.0.1:9").unwrap(),
            SubsonicCredentials::Password {
                user: "alice".into(),
                password: "pw".into(),
            },
            Client::new(),
        );
        let binding = Arc::new(SubsonicBinding::new_with_cache(
            client,
            subsonic::SubsonicProbe {
                api_version: "1.16.1".into(),
                server_type: None,
                server_version: None,
                open_subsonic: false,
                roles: subsonic::SubsonicRoles::default(),
                roles_known: true,
                extensions: Vec::new(),
            },
            dir.path().to_path_buf(),
            Uuid::new_v4(),
            true,
            Arc::new(Signals::default()),
            Arc::new(Visualizer::new()),
            ServiceOfflineCache::open_scoped(
                dir.path().join("offline"),
                Uuid::new_v4(),
                subsonic_account_scope(Some("alice")),
                Arc::new(Signals::default()),
            ),
            true,
            false,
        ));
        let rule_id = binding
            .offline
            .set_rule(
                vec![("lib::track".into(), "queued-track".into())],
                None,
                true,
                vec!["queued-track".into()],
                false,
                &HashSet::new(),
            )
            .unwrap();
        let audio_app = axum::Router::new().route(
            "/a",
            axum::routing::get(|| async {
                axum::response::Response::builder()
                    .status(axum::http::StatusCode::OK)
                    .header(axum::http::header::CONTENT_TYPE, "audio/mpeg")
                    .header(axum::http::header::CONTENT_LENGTH, "16")
                    .body(axum::body::Body::from(vec![1u8; 16]))
                    .unwrap()
            }),
        );
        let audio_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let audio_addr = audio_listener.local_addr().unwrap();
        let audio_srv = tokio::spawn(async move {
            let _ = axum::serve(audio_listener, audio_app).await;
        });
        let audio_resp = Client::new()
            .get(format!("http://{audio_addr}/a"))
            .send()
            .await
            .unwrap();
        binding
            .offline
            .commit_streamed_track(
                "queued-track",
                audio_resp,
                crate::service::offline::StreamedTrackPayload {
                    summary: OfflineTrackSummary {
                        title: "Q".into(),
                        artist: "A".into(),
                        album: "Al".into(),
                        duration: 10.0,
                        track_number: 1,
                    },
                    preferred_ext: Some("mp3".into()),
                    cover_key: None,
                    cover_bytes: None,
                    lyrics: None,
                },
                binding.offline.generation(),
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        audio_srv.abort();

        let queue = Arc::new(Mutex::new(HashSet::<String>::new()));
        let callback_ran = Arc::new(AtomicBool::new(false));
        let lock = binding.offline.lock_rules().await;
        let binding_for_task = Arc::clone(&binding);
        let queue_for_task = Arc::clone(&queue);
        let ran_for_task = Arc::clone(&callback_ran);
        let task = tokio::spawn(async move {
            binding_for_task
                .remove_download_rule(
                    &rule_id,
                    true,
                    Box::new(move || {
                        Box::pin(async move {
                            ran_for_task.store(true, Ordering::Release);
                            Ok(queue_for_task.lock().unwrap().clone())
                        })
                    }),
                )
                .unwrap()
                .await
        });
        tokio_time::sleep(Duration::from_millis(40)).await;
        assert!(
            !callback_ran.load(Ordering::Acquire),
            "protected_tracks callback must not run before rule lock is acquired"
        );
        // Track is added to the queue while the prior holder still owns lock_rules().
        queue.lock().unwrap().insert("queued-track".into());
        drop(lock);
        task.await.unwrap().unwrap();
        assert!(callback_ran.load(Ordering::Acquire));
        assert!(
            binding.offline.is_cached("queued-track"),
            "track queued while waiting for lock_rules must not be deleted"
        );
        binding.close();
    }

    #[tokio::test]
    async fn subsonic_auth_hook_revokes_only_for_epoch_actually_sent_and_across_kept_list() {
        use crate::service::ServiceBinding;
        use axum::Router;
        use axum::extract::Query;
        use axum::http::StatusCode;
        use axum::response::IntoResponse;
        use axum::routing::get;
        use database::credentials::{Credential, Secret};
        use tokio::sync::Notify;

        let started_old = Arc::new(Notify::new());
        let release_old = Arc::new(Notify::new());
        let started_old_route = Arc::clone(&started_old);
        let release_old_route = Arc::clone(&release_old);
        let app = Router::new()
            .route(
                "/rest/getSong.view",
                get({
                    let started_old = Arc::clone(&started_old_route);
                    let release_old = Arc::clone(&release_old_route);
                    move |Query(q): Query<HashMap<String, String>>| {
                        let started_old = Arc::clone(&started_old);
                        let release_old = Arc::clone(&release_old);
                        async move {
                            if q.get("u").map(String::as_str) == Some("alice-old") {
                                started_old.notify_one();
                                release_old.notified().await;
                                (StatusCode::FORBIDDEN, "old denied").into_response()
                            } else {
                                (StatusCode::FORBIDDEN, "new denied").into_response()
                            }
                        }
                    }
                }),
            )
            .route(
                "/rest/getArtists.view",
                get(move |Query(q): Query<HashMap<String, String>>| {
                    let started_old = Arc::clone(&started_old_route);
                    let release_old = Arc::clone(&release_old_route);
                    async move {
                        if q.get("u").map(String::as_str) == Some("alice-old") {
                            started_old.notify_one();
                            release_old.notified().await;
                        }
                        (StatusCode::UNAUTHORIZED, "denied").into_response()
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let dir = tempfile::TempDir::new().unwrap();
        let probe = subsonic::SubsonicProbe {
            api_version: "1.16.1".into(),
            server_type: None,
            server_version: None,
            open_subsonic: false,
            roles: subsonic::SubsonicRoles::default(),
            roles_known: true,
            extensions: Vec::new(),
        };
        let binding = Arc::new(SubsonicBinding::new(
            SubsonicClient::new(
                Url::parse(&format!("http://{addr}")).unwrap(),
                SubsonicCredentials::Password {
                    user: "alice-old".into(),
                    password: "pw".into(),
                },
                Client::new(),
            ),
            probe,
            dir.path().to_path_buf(),
            Uuid::new_v4(),
            true,
            Arc::new(Signals::default()),
            Arc::new(Visualizer::new()),
        ));

        // (b) Request leaves with epoch 0, renews to epoch 1 while in flight, then returns 403.
        let binding_req = Arc::clone(&binding);
        let task = tokio::spawn(async move { binding_req.client.song("s1").await });
        started_old.notified().await;
        binding
            .renew_sign_in(&Credential {
                username: "alice-old".into(),
                secret: Secret::new(b"pw-new".to_vec()),
            })
            .await;
        release_old.notify_one();
        assert!(task.await.unwrap().is_err());
        assert!(
            !binding.offline.is_revoked(),
            "stale epoch 0 403 must not revoke cache after renew"
        );

        // (a) Caller observed epoch 0 before renew, request actually uses epoch 1 and gets 403.
        let binding_a = Arc::new(SubsonicBinding::new(
            SubsonicClient::new(
                Url::parse(&format!("http://{addr}")).unwrap(),
                SubsonicCredentials::Password {
                    user: "alice-old".into(),
                    password: "pw".into(),
                },
                Client::new(),
            ),
            binding.probe(),
            tempfile::TempDir::new().unwrap().path().to_path_buf(),
            Uuid::new_v4(),
            true,
            Arc::new(Signals::default()),
            Arc::new(Visualizer::new()),
        ));
        let _observed_before_renew = binding_a.client.credentials_epoch();
        binding_a
            .renew_sign_in(&Credential {
                username: "alice-new".into(),
                secret: Secret::new(b"pw-new".to_vec()),
            })
            .await;
        assert!(binding_a.client.song("s1").await.is_err());
        assert!(
            binding_a.offline.is_revoked(),
            "403 for epoch 1 actually sent must revoke cache"
        );
        binding_a.close();

        // (c) KeptList shared read fails under epoch 0 and completes after renew to epoch 1.
        let binding_c = Arc::new(SubsonicBinding::new(
            SubsonicClient::new(
                Url::parse(&format!("http://{addr}")).unwrap(),
                SubsonicCredentials::Password {
                    user: "alice-old".into(),
                    password: "pw".into(),
                },
                Client::new(),
            ),
            binding.probe(),
            tempfile::TempDir::new().unwrap().path().to_path_buf(),
            Uuid::new_v4(),
            true,
            Arc::new(Signals::default()),
            Arc::new(Visualizer::new()),
        ));
        let binding_c_req = Arc::clone(&binding_c);
        let list_task = tokio::spawn(async move {
            binding_c_req
                .lists
                .artists
                .get(std::time::Instant::now())
                .await
        });
        started_old.notified().await;
        binding_c
            .renew_sign_in(&Credential {
                username: "alice-old".into(),
                secret: Secret::new(b"pw-new".to_vec()),
            })
            .await;
        release_old.notify_one();
        assert!(list_task.await.unwrap().is_err());
        assert!(
            !binding_c.offline.is_revoked(),
            "stale KeptList error from epoch 0 must not revoke cache after renew"
        );
        binding_c.close();
        binding.close();
        server.abort();
    }

    #[tokio::test]
    async fn subsonic_all_rule_pages_and_errors_over_limit() {
        use crate::request_error::ExpectedRequestError;
        use axum::Router;
        use axum::extract::Query;
        use axum::response::Json;
        use axum::routing::get;

        let all_songs: Vec<_> = (1..=5)
            .map(|i| serde_json::json!({ "id": format!("t{i}"), "title": format!("Song {i}") }))
            .collect();
        let app = Router::new().route(
            "/rest/search3.view",
            get(move |Query(q): Query<HashMap<String, String>>| {
                let songs = all_songs.clone();
                async move {
                    let offset: usize = q
                        .get("songOffset")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                    let count: usize = q
                        .get("songCount")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(500);
                    let slice: Vec<_> = songs.into_iter().skip(offset).take(count).collect();
                    Json(serde_json::json!({
                        "subsonic-response": {
                            "status": "ok",
                            "version": "1.16.1",
                            "searchResult3": { "song": slice }
                        }
                    }))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = SubsonicClient::new(
            Url::parse(&format!("http://{addr}")).unwrap(),
            SubsonicCredentials::Password {
                user: "alice".into(),
                password: "pw".into(),
            },
            Client::new(),
        );
        let paged = super::read_all_songs_for_rule(&client, 2, 10)
            .await
            .unwrap();
        assert_eq!(
            paged.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            vec!["t1", "t2", "t3", "t4", "t5"]
        );
        let err = super::read_all_songs_for_rule(&client, 2, 4)
            .await
            .unwrap_err();
        assert!(matches!(
            err.downcast_ref::<ExpectedRequestError>(),
            Some(ExpectedRequestError::InvalidInput { .. })
        ));
        server.abort();
    }

    #[tokio::test]
    async fn subsonic_all_rule_rejects_repeated_non_empty_page() {
        use crate::request_error::ExpectedRequestError;
        use axum::Router;
        use axum::response::Json;
        use axum::routing::get;
        use std::sync::atomic::AtomicUsize;

        let calls = Arc::new(AtomicUsize::new(0));
        let route_calls = Arc::clone(&calls);
        let app = Router::new().route(
            "/rest/search3.view",
            get(move || {
                let calls = Arc::clone(&route_calls);
                async move {
                    calls.fetch_add(1, Ordering::AcqRel);
                    Json(serde_json::json!({
                        "subsonic-response": {
                            "status": "ok",
                            "version": "1.16.1",
                            "searchResult3": {
                                "song": [
                                    { "id": "t1", "title": "Song 1" },
                                    { "id": "t2", "title": "Song 2" }
                                ]
                            }
                        }
                    }))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = SubsonicClient::new(
            Url::parse(&format!("http://{addr}")).unwrap(),
            SubsonicCredentials::Password {
                user: "alice".into(),
                password: "pw".into(),
            },
            Client::new(),
        );
        let err = super::read_all_songs_for_rule(&client, 2, 10)
            .await
            .unwrap_err();
        assert!(matches!(
            err.downcast_ref::<ExpectedRequestError>(),
            Some(ExpectedRequestError::UnexpectedResponse { .. })
        ));
        assert_eq!(calls.load(Ordering::Acquire), 2);
        server.abort();
    }

    #[tokio::test]
    async fn subsonic_reconnect_probe_resumes_after_renew_sign_in() {
        use crate::service::ServiceBinding;
        use axum::Router;
        use axum::extract::Query;
        use axum::http::StatusCode;
        use axum::response::{IntoResponse, Json};
        use axum::routing::get;
        use database::credentials::{Credential, Secret};
        use std::sync::atomic::AtomicUsize;

        let probe_calls = Arc::new(AtomicUsize::new(0));
        let calls_route = Arc::clone(&probe_calls);
        let app = Router::new()
            .route(
                "/rest/ping.view",
                get(move |Query(q): Query<HashMap<String, String>>| {
                    let calls = Arc::clone(&calls_route);
                    async move {
                        calls.fetch_add(1, Ordering::AcqRel);
                        if q.get("u").map(String::as_str) == Some("alice-bad") {
                            (StatusCode::UNAUTHORIZED, "denied").into_response()
                        } else {
                            Json(serde_json::json!({
                                "subsonic-response": {
                                    "status": "ok",
                                    "version": "1.16.1"
                                }
                            }))
                            .into_response()
                        }
                    }
                }),
            )
            .route(
                "/rest/getUser.view",
                get(|| async {
                    Json(serde_json::json!({
                        "subsonic-response": {
                            "status": "ok",
                            "version": "1.16.1",
                            "user": { "streamRole": true }
                        }
                    }))
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let dir = tempfile::TempDir::new().unwrap();
        let client = SubsonicClient::new(
            Url::parse(&format!("http://{addr}")).unwrap(),
            SubsonicCredentials::Password {
                user: "alice-bad".into(),
                password: "pw".into(),
            },
            Client::new(),
        );
        let binding = Arc::new(SubsonicBinding::new_with_reach(
            client,
            subsonic::SubsonicProbe {
                api_version: "1.16.1".into(),
                server_type: None,
                server_version: None,
                open_subsonic: false,
                roles: subsonic::SubsonicRoles::default(),
                roles_known: true,
                extensions: Vec::new(),
            },
            dir.path().to_path_buf(),
            Uuid::new_v4(),
            true,
            Arc::new(Signals::default()),
            Arc::new(Visualizer::new()),
            true,
        ));
        // Trigger auth rejection via probe so cache is revoked and probe is stopped.
        assert!(binding.client.probe().await.is_err());
        assert!(binding.offline.is_revoked());
        let calls_after_revoke = probe_calls.load(Ordering::Acquire);
        // Renew sign-in with working credentials; subsequent mark_offline must resume probing.
        binding
            .renew_sign_in(&Credential {
                username: "alice-ok".into(),
                secret: Secret::new(b"pw".to_vec()),
            })
            .await;
        assert!(!binding.offline.is_revoked());
        assert!(binding.reach.is_online());
        binding.reach.mark_offline();
        wait_until("resumed probe marks online", || async {
            if binding.reach.is_online() && probe_calls.load(Ordering::Acquire) > calls_after_revoke
            {
                Ok(Some(()))
            } else {
                Ok(None)
            }
        })
        .await
        .unwrap();
        binding.close();
        server.abort();
    }

    #[tokio::test]
    async fn resolve_rule_tracks_discards_fetched_songs_after_account_switch() {
        use crate::service::ServiceBinding;
        use axum::Router;
        use axum::response::Json;
        use axum::routing::get;
        use database::credentials::{Credential, Secret};
        use tokio::sync::Notify;

        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let started_route = Arc::clone(&started);
        let release_route = Arc::clone(&release);
        let app = Router::new().route(
            "/rest/getAlbum.view",
            get(move || {
                let started = Arc::clone(&started_route);
                let release = Arc::clone(&release_route);
                async move {
                    started.notify_one();
                    release.notified().await;
                    Json(serde_json::json!({
                        "subsonic-response": {
                            "status": "ok",
                            "version": "1.16.1",
                            "album": {
                                "id": "alb-alice",
                                "name": "Alice Album",
                                "song": [
                                    { "id": "alice-song", "title": "Secret", "discNumber": 1, "track": 1 }
                                ]
                            }
                        }
                    }))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let dir = tempfile::TempDir::new().unwrap();
        let binding = Arc::new(SubsonicBinding::new(
            SubsonicClient::new(
                Url::parse(&format!("http://{addr}")).unwrap(),
                SubsonicCredentials::Password {
                    user: "alice".into(),
                    password: "pw".into(),
                },
                Client::new(),
            ),
            subsonic::SubsonicProbe {
                api_version: "1.16.1".into(),
                server_type: None,
                server_version: None,
                open_subsonic: false,
                roles: subsonic::SubsonicRoles::default(),
                roles_known: true,
                extensions: Vec::new(),
            },
            dir.path().to_path_buf(),
            Uuid::new_v4(),
            true,
            Arc::new(Signals::default()),
            Arc::new(Visualizer::new()),
        ));
        let start_gen = binding.offline.generation();
        let binding_task = Arc::clone(&binding);
        let task = tokio::spawn(async move {
            binding_task
                .resolve_rule_tracks(
                    &[("lib::album".into(), "alb-alice".into())],
                    None,
                    start_gen,
                )
                .await
        });
        started.notified().await;
        binding
            .renew_sign_in(&Credential {
                username: "bob".into(),
                secret: Secret::new(b"pw".to_vec()),
            })
            .await;
        release.notify_one();
        assert!(task.await.unwrap().is_err());
        assert!(binding.offline.catalog_snapshot().tracks.is_empty());
        assert!(
            !binding
                .fetched_songs
                .lock()
                .unwrap()
                .contains_key("alice-song")
        );
        binding.close();
        server.abort();
    }

    #[tokio::test]
    async fn subsonic_album_and_artist_offline_snapshots_sort_by_disc_and_track() {
        use crate::service::ServiceBinding;
        use axum::Router;
        use axum::response::Json;
        use axum::routing::get;
        use std::collections::HashSet;

        let app = Router::new()
            .route(
                "/rest/getAlbum.view",
                get(|| async {
                    Json(serde_json::json!({
                        "subsonic-response": {
                            "status": "ok",
                            "version": "1.16.1",
                            "album": {
                                "id": "alb-1",
                                "name": "Multi Disc",
                                "song": [
                                    { "id": "d2t1", "title": "D2T1", "discNumber": 2, "track": 1 },
                                    { "id": "d1t2", "title": "D1T2", "discNumber": 1, "track": 2 },
                                    { "id": "d1t1", "title": "D1T1", "discNumber": 1, "track": 1 }
                                ]
                            }
                        }
                    }))
                }),
            )
            .route(
                "/rest/getArtist.view",
                get(|| async {
                    Json(serde_json::json!({
                        "subsonic-response": {
                            "status": "ok",
                            "version": "1.16.1",
                            "artist": {
                                "id": "art-1",
                                "name": "Artist One",
                                "album": [
                                    { "id": "alb-1", "name": "Multi Disc" }
                                ]
                            }
                        }
                    }))
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let dir = tempfile::TempDir::new().unwrap();
        let binding = Arc::new(SubsonicBinding::new(
            SubsonicClient::new(
                Url::parse(&format!("http://{addr}")).unwrap(),
                SubsonicCredentials::Password {
                    user: "alice".into(),
                    password: "pw".into(),
                },
                Client::new(),
            ),
            subsonic::SubsonicProbe {
                api_version: "1.16.1".into(),
                server_type: None,
                server_version: None,
                open_subsonic: false,
                roles: subsonic::SubsonicRoles::default(),
                roles_known: true,
                extensions: Vec::new(),
            },
            dir.path().to_path_buf(),
            Uuid::new_v4(),
            true,
            Arc::new(Signals::default()),
            Arc::new(Visualizer::new()),
        ));
        binding
            .set_download_rule(
                vec![("lib::album".into(), "alb-1".into())],
                None,
                true,
                false,
                Box::new(|| Box::pin(async { Ok(HashSet::new()) })),
            )
            .unwrap()
            .await
            .unwrap();
        binding
            .set_download_rule(
                vec![("lib::artist".into(), "art-1".into())],
                None,
                true,
                false,
                Box::new(|| Box::pin(async { Ok(HashSet::new()) })),
            )
            .unwrap()
            .await
            .unwrap();
        let snapshot = binding.offline.catalog_snapshot();
        let album = snapshot
            .albums
            .iter()
            .find(|a| a.remote_id.as_deref() == Some("alb-1"))
            .unwrap();
        assert_eq!(album.track_keys, vec!["d1t1", "d1t2", "d2t1"]);
        let artist = snapshot
            .artists
            .iter()
            .find(|a| a.remote_id.as_deref() == Some("art-1"))
            .unwrap();
        assert_eq!(artist.track_keys, vec!["d1t1", "d1t2", "d2t1"]);
        binding.close();
        server.abort();
    }

    #[tokio::test]
    async fn subsonic_fetch_lyrics_without_song_lyrics_extension_does_not_refetch_song() {
        use super::{OfflineDownloadSource, ServiceReach, SubsonicOfflineSource};
        use axum::Router;
        use axum::response::Json;
        use axum::routing::get;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let song_calls = Arc::new(AtomicUsize::new(0));
        let song_calls_route = Arc::clone(&song_calls);
        let app = Router::new()
            .route(
                "/rest/getSong.view",
                get(move || {
                    song_calls_route.fetch_add(1, Ordering::AcqRel);
                    async {
                        Json(serde_json::json!({
                            "subsonic-response": {
                                "status": "ok",
                                "version": "1.16.1",
                                "song": {
                                    "id": "s-1",
                                    "title": "Song Title",
                                    "artist": "Song Artist",
                                    "album": "Song Album",
                                    "duration": 180
                                }
                            }
                        }))
                    }
                }),
            )
            .route(
                "/rest/getLyrics.view",
                get(|| async {
                    Json(serde_json::json!({
                        "subsonic-response": {
                            "status": "ok",
                            "version": "1.16.1",
                            "lyrics": {
                                "artist": "Song Artist",
                                "title": "Song Title",
                                "value": "Hello world"
                            }
                        }
                    }))
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = Arc::new(SubsonicClient::new(
            Url::parse(&format!("http://{addr}")).unwrap(),
            SubsonicCredentials::Password {
                user: "alice".into(),
                password: "pw".into(),
            },
            Client::new(),
        ));
        let probe = subsonic::SubsonicProbe {
            api_version: "1.16.1".into(),
            server_type: None,
            server_version: None,
            open_subsonic: false,
            roles: subsonic::SubsonicRoles::default(),
            roles_known: true,
            extensions: Vec::new(),
        };
        let source = SubsonicOfflineSource {
            client,
            probe: Arc::new(move || probe.clone()),
            reach: ServiceReach::new(Arc::new(Signals::default()), true),
        };
        let meta = source.prepare_track("s-1").await.unwrap();
        let lines = source.fetch_lyrics("s-1", &meta).await.unwrap().unwrap();
        assert!(!lines.is_empty());
        assert_eq!(
            song_calls.load(Ordering::Acquire),
            1,
            "getSong must be called only once across prepare_track and fetch_lyrics"
        );
        server.abort();
    }

    #[tokio::test]
    async fn subsonic_fetch_lyrics_passes_empty_artist_when_song_has_no_artist() {
        use super::{OfflineDownloadSource, ServiceReach, SubsonicOfflineSource};
        use axum::Router;
        use axum::extract::Query;
        use axum::response::Json;
        use axum::routing::get;
        use std::collections::HashMap;

        let seen_artist = Arc::new(Mutex::new(None::<String>));
        let seen_artist_route = Arc::clone(&seen_artist);
        let app = Router::new()
            .route(
                "/rest/getSong.view",
                get(|| async {
                    Json(serde_json::json!({
                        "subsonic-response": {
                            "status": "ok",
                            "version": "1.16.1",
                            "song": {
                                "id": "s-no-artist",
                                "title": "Instrumental",
                                "duration": 120
                            }
                        }
                    }))
                }),
            )
            .route(
                "/rest/getLyrics.view",
                get(move |Query(params): Query<HashMap<String, String>>| {
                    *seen_artist_route.lock().unwrap() = params.get("artist").cloned();
                    async {
                        Json(serde_json::json!({
                            "subsonic-response": {
                                "status": "ok",
                                "version": "1.16.1",
                                "lyrics": {
                                    "title": "Instrumental",
                                    "value": "La la la"
                                }
                            }
                        }))
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = Arc::new(SubsonicClient::new(
            Url::parse(&format!("http://{addr}")).unwrap(),
            SubsonicCredentials::Password {
                user: "alice".into(),
                password: "pw".into(),
            },
            Client::new(),
        ));
        let probe = subsonic::SubsonicProbe {
            api_version: "1.16.1".into(),
            server_type: None,
            server_version: None,
            open_subsonic: false,
            roles: subsonic::SubsonicRoles::default(),
            roles_known: true,
            extensions: Vec::new(),
        };
        let source = SubsonicOfflineSource {
            client,
            probe: Arc::new(move || probe.clone()),
            reach: ServiceReach::new(Arc::new(Signals::default()), true),
        };
        let meta = source.prepare_track("s-no-artist").await.unwrap();
        assert_eq!(meta.summary.artist, "Unknown Artist");
        let lines = source.fetch_lyrics("s-no-artist", &meta).await.unwrap();
        assert!(lines.is_some());
        assert_eq!(seen_artist.lock().unwrap().as_deref(), Some(""));
        server.abort();
    }
}
