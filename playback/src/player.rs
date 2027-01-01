use anyhow::{Context, Result};
use futures::future::BoxFuture;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::RwLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use std::{fmt, thread};
use uuid::Uuid;

use fsio::FsIo;
use log::{debug, error};
use simple_channel::{SimpleChannel, SimpleReceiver, SimpleSender};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::hosted::{HostBridge, HostEvent, HostedCaptureState, HostedTrack};
#[cfg(any(test, target_os = "macos"))]
use crate::hosted_capture;
use crate::internal::{InternalLog, PlaybackMode, PlayerCommand, PlayerEvent, PlayerInternal};
use crate::pcm_tap::PcmTap;
use crate::strategies::AddMode;
use crate::stream_audio::StreamAudios;
use anyhow::Error;
use std::error as std_error;
use std::future;
use std::result;

/// Why a queued item could not be played.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnavailableReason {
    /// The host no longer grants access to this audio.
    AccessRevoked,
    /// The library could not be acquired on this node.
    LibraryUnavailable,
    /// The audio source could not be reached or ended before completion.
    SourceUnreachable,
    /// The reachable source could not be probed or decoded as audio.
    Unreadable,
    /// The remote service rejected the stored credentials during playback.
    CredentialsRejected,
    /// The remote catalog no longer has this track.
    TrackGone,
}

/// Underlying cause kept on [`RemoteAudioError::Unreachable`] for diagnostics.
pub type RemoteAudioCause = Box<dyn std_error::Error + Send + Sync>;

/// Typed failures reported by remote audio requests and stream readers.
#[derive(Debug, thiserror::Error)]
pub enum RemoteAudioError {
    #[error("audio access revoked")]
    AccessRevoked,
    #[error("audio source unreachable")]
    Unreachable(#[source] RemoteAudioCause),
    #[error("audio stream ended before completion")]
    Incomplete,
    #[error("library unavailable")]
    LibraryUnavailable,
    #[error("remote credentials were rejected")]
    CredentialsRejected,
    #[error("remote track is no longer available")]
    TrackGone,
}

impl RemoteAudioError {
    /// The source could not be reached; `cause` says why.
    pub fn unreachable(cause: impl Into<RemoteAudioCause>) -> Self {
        Self::Unreachable(cause.into())
    }
}

/// Validates the answer of a peer's audio endpoint against the range it was asked for. A peer
/// that answers a ranged request with the wrong status, a content range that does not name the
/// asked range, or fewer bytes than its headers promise serves audio playback cannot accept, so
/// the response is rejected before any of it is read.
pub fn validate_audio_response(
    response: &reqwest::Response,
    size: u64,
    range: Option<(u64, Option<u64>)>,
) -> Result<()> {
    use anyhow::ensure;
    let expected_length = if let Some((start, end)) = range {
        ensure!(start < size, "audio range starts beyond content");
        let last = end.unwrap_or(size - 1).min(size - 1);
        ensure!(last >= start, "invalid audio range");
        if response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
            anyhow::bail!(RemoteAudioError::unreachable(format!(
                "unexpected status {}",
                response.status()
            )));
        }
        let expected = format!("bytes {start}-{last}/{size}");
        if response
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|h| h.to_str().ok())
            != Some(expected.as_str())
        {
            anyhow::bail!(RemoteAudioError::unreachable(format!(
                "content range does not match {expected}"
            )));
        }
        last - start + 1
    } else {
        if response.status() != reqwest::StatusCode::OK {
            anyhow::bail!(RemoteAudioError::unreachable(format!(
                "unexpected status {}",
                response.status()
            )));
        }
        size
    };
    if response.content_length() != Some(expected_length) {
        anyhow::bail!(RemoteAudioError::Incomplete);
    }
    Ok(())
}

impl UnavailableReason {
    pub fn classify(error: &anyhow::Error) -> Self {
        for cause in error.chain() {
            if let Some(remote) = cause.downcast_ref::<RemoteAudioError>() {
                return match remote {
                    RemoteAudioError::AccessRevoked => Self::AccessRevoked,
                    RemoteAudioError::Unreachable(_) | RemoteAudioError::Incomplete => {
                        Self::SourceUnreachable
                    }
                    RemoteAudioError::LibraryUnavailable => Self::LibraryUnavailable,
                    RemoteAudioError::CredentialsRejected => Self::CredentialsRejected,
                    RemoteAudioError::TrackGone => Self::TrackGone,
                };
            }
        }
        Self::Unreadable
    }
}

#[derive(Debug, Clone)]
pub struct PlayerStatus {
    pub item: Option<PlayingItem>,
    pub index: Option<usize>,
    pub path: Option<PathBuf>,
    pub position: Duration,
    pub state: PlaybackState,
    pub playlist: Arc<[QueueEntry]>,
    pub unavailable: Arc<[PlayingItem]>,
    pub unavailable_reasons: Arc<HashMap<PlayingItem, UnavailableReason>>,
    pub playback_mode: PlaybackMode,
    pub ready: bool,
    pub volume: f32,
    /// The platform host that plays the current track, when this player does not play it itself.
    /// Not sent over the network.
    pub hosted_by: Option<String>,
    /// Whether the host in `hosted_by` shows itself in the system's media controls, as it said
    /// when it started. A host that said nothing of it does. False when no host plays the track.
    /// Not sent over the network.
    pub host_shows_in_media_controls: bool,
    /// Whether active playback is currently stalled (either on a local buffer underrun or while
    /// the host in `hosted_by` loads the audio) so that `position` stands still. Progress reports
    /// set this flag, and any other state report or host change clears it until the next progress
    /// report. Not sent over the network.
    pub buffering: bool,
}

/// Origin context and optional entity UUID for a queued or played track.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PlaybackOrigin {
    pub context: String,
    pub entity_uuid: Option<String>,
}

impl Default for PlaybackOrigin {
    fn default() -> Self {
        Self {
            context: "unknown".to_string(),
            entity_uuid: None,
        }
    }
}

/// A track whose listen ended, either naturally at EOF or by mid-track abandonment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackEndedEvent {
    pub item: PlayingItem,
    pub origin: Option<PlaybackOrigin>,
    pub listened: Duration,
    pub started_at: Option<SystemTime>,
    pub duration: Duration,
    pub ended_naturally: bool,
}

/// A track that reached its end, with the time it actually played.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayedThrough {
    /// The track that reached its end.
    pub item: PlayingItem,
    /// Time actually spent playing the track, excluding pauses and seeks.
    pub listened: Duration,
    /// When the track began playing, in wall-clock time; `None` if it ended without ever playing.
    pub started_at: Option<SystemTime>,
}

/// One report of the player's playback, in the order the player produced it. A status and the
/// completion of the track it describes answer the same reports to separate subscribers in no
/// order between the two channels, so a completion that precedes the next occurrence's first
/// status can arrive after it. This stream keeps both in the order they happened: a status that
/// follows a completion here was produced after the track ended, and a completion that follows
/// a status was produced after what the status shows.
#[derive(Debug, Clone)]
pub enum PlaybackEvent {
    /// The player's status changed or repeated.
    Status(PlayerStatus),
    /// A track reached its end.
    Played(PlayedThrough),
    /// A track finished playing naturally or was abandoned mid-track.
    TrackEnded(TrackEndedEvent),
    /// The capture of hosted tracks entered another state. In order with the statuses, so that
    /// what became of one track is not taken for the next one's.
    HostedCapture(HostedCaptureState),
}

/// Returns whether `incoming` is a progress-only `Status` update that can safely replace
/// `existing` at the tail of an unbounded `PlaybackEvent` queue without losing state transitions,
/// playlist updates, or `Played`/`TrackEnded` completions.
fn can_coalesce_playback_event(existing: &PlaybackEvent, incoming: &PlaybackEvent) -> bool {
    let (PlaybackEvent::Status(prev), PlaybackEvent::Status(next)) = (existing, incoming) else {
        return false;
    };
    prev.item == next.item
        && prev.index == next.index
        && prev.path == next.path
        && prev.state == next.state
        && prev.playback_mode == next.playback_mode
        && prev.ready == next.ready
        && prev.volume.to_bits() == next.volume.to_bits()
        && prev.hosted_by == next.hosted_by
        && prev.host_shows_in_media_controls == next.host_shows_in_media_controls
        && prev.buffering == next.buffering
        && Arc::ptr_eq(&prev.playlist, &next.playlist)
        && Arc::ptr_eq(&prev.unavailable, &next.unavailable)
        && Arc::ptr_eq(&prev.unavailable_reasons, &next.unavailable_reasons)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PlayerCommandError {
    #[error("player thread is no longer available")]
    ThreadUnavailable,
    #[error("player command was superseded by a newer command")]
    Superseded,
    #[error("audio output could not be opened")]
    OutputUnavailable,
    #[error("audio source could not be loaded")]
    SourceUnavailable,
    #[error("player command cannot be applied in the current state")]
    CannotApply,
    #[error("player command timed out")]
    TimedOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HandoffBlockId(pub Uuid);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueEntry {
    pub item: PlayingItem,
    pub block: Option<HandoffBlockId>,
    pub origin: Option<PlaybackOrigin>,
}

impl QueueEntry {
    pub fn untagged(item: PlayingItem) -> Self {
        Self {
            item,
            block: None,
            origin: None,
        }
    }
}

impl PartialEq<PlayingItem> for QueueEntry {
    fn eq(&self, other: &PlayingItem) -> bool {
        self.item == *other
    }
}

impl PartialEq<QueueEntry> for PlayingItem {
    fn eq(&self, other: &QueueEntry) -> bool {
        *self == other.item
    }
}

impl From<PlayingItem> for QueueEntry {
    fn from(item: PlayingItem) -> Self {
        Self::untagged(item)
    }
}

/// What a handoff interrupted on its target, captured so that taking the block back can
/// restore it. `playback_mode` is the mode the target had before the handoff load replaced it;
/// it is absent only in a record that was written before the mode was captured or that names
/// no record at all, and then nothing is restored. `playing` is whether the interrupted track
/// was playing or loading to play, so a rollback resumes it while an ordinary handback pauses
/// the target where its own track was interrupted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterruptedItem {
    Nothing {
        playback_mode: Option<PlaybackMode>,
    },
    Item {
        index_hint: usize,
        item: PlayingItem,
        position: Duration,
        playback_mode: Option<PlaybackMode>,
        playing: bool,
    },
}

#[derive(Debug, Clone)]
pub struct HandoffLoadResult {
    pub interrupted: InterruptedItem,
    pub items: Vec<QueueEntry>,
    pub replaced_active_block: Option<HandoffBlockId>,
}

#[derive(Debug, Clone)]
pub struct TakeBackBlockResult {
    pub items: Vec<QueueEntry>,
    pub remaining: Vec<QueueEntry>,
    pub index: Option<usize>,
    pub remaining_index: Option<usize>,
    pub remaining_position: Duration,
    pub position: Duration,
    pub playback_mode: PlaybackMode,
    pub playing: bool,
}

#[derive(Debug, Clone)]
pub struct ClearHandoffBlocksResult {
    pub changed: bool,
    pub items: Vec<QueueEntry>,
}

/// What a pause stopped: playback that was playing or about to start, as a track loading to
/// play is, or nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PausedPlayback {
    Playing,
    NotPlaying,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OnlineInLibraryFile {
    pub host: String,
    pub fingerprint: String,
    pub id: i32,
}

/// A track addressed independently of its replica-local database row id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LibraryItem {
    /// Stable identity of the library containing the track.
    pub library_id: Uuid,
    /// Stable identity of the track within the library.
    pub file_uuid: Uuid,
}

/// A track of a streaming service's library, addressed by the id that service gives it, without
/// carrying authorization data.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ServiceItem {
    pub library_id: Uuid,
    pub track: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LibraryTrackKey {
    Rune(Uuid),
    /// A track of a streaming service's library, by its id in that service.
    Service(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PlayingItem {
    LibraryTrack {
        library_id: Uuid,
        track: String,
    },
    /// This is the raw content, on native platform it
    /// is the path, on Android, it is the Content URI
    IndependentFile(String),
    // The second parameter is the media_file id in the
    // library, if the file comes from the library,
    // the cover art resolving module need a different
    // code path
    Online(String, Option<OnlineInLibraryFile>),
    Unknown,
}

impl From<LibraryItem> for PlayingItem {
    fn from(item: LibraryItem) -> Self {
        Self::LibraryTrack {
            library_id: item.library_id,
            track: item.file_uuid.to_string(),
        }
    }
}

impl From<ServiceItem> for PlayingItem {
    fn from(item: ServiceItem) -> Self {
        Self::LibraryTrack {
            library_id: item.library_id,
            track: item.track,
        }
    }
}

impl fmt::Display for PlayingItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlayingItem::LibraryTrack { track, .. } => {
                write!(f, "PlayingItem::LibraryTrack({track})")
            }
            PlayingItem::IndependentFile(path) => {
                write!(f, "PlayingItem::IndependentFile({path})")
            }
            PlayingItem::Online(url, remote_file) => {
                write!(f, "PlayingItem::Online({url}::{remote_file:?})")
            }
            PlayingItem::Unknown => write!(f, "PlayingItem::Unknown()"),
        }
    }
}

impl From<PlayingItem> for String {
    fn from(item: PlayingItem) -> Self {
        item.to_string()
    }
}

#[derive(Debug, Clone)]
pub enum PlaybackSource {
    Local(PathBuf),
    LibraryStream,
}

impl From<&PlayingItem> for PlaybackSource {
    fn from(item: &PlayingItem) -> Self {
        match item {
            PlayingItem::IndependentFile(path) => Self::Local(PathBuf::from(path)),
            _ => Self::LibraryStream,
        }
    }
}

impl PlaybackSource {
    /// Recheck a queued source before opening it, since its track may have changed.
    pub async fn requires_stream_at_load(
        &self,
        id: i32,
        resolver: &dyn PlaybackSourceResolver,
    ) -> Result<bool> {
        resolver.requires_stream(id).await
    }
}

/// Caller-owned capability for a fixed remote resource. Each request may renew
/// authorization; byte-range ends are inclusive.
pub trait AudioRequest: Send + Sync {
    fn prepare(&self) -> BoxFuture<'static, Result<AudioSourceMode>> {
        Box::pin(async { Ok(AudioSourceMode::Ranged) })
    }

    fn get(
        &self,
        range: Option<(u64, Option<u64>)>,
    ) -> BoxFuture<'static, Result<reqwest::Response>>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioPlaybackNote {
    RangeUnsupportedBuffered,
}

pub enum AudioSourceMode {
    Ranged,
    Buffered {
        bytes: Vec<u8>,
        note: AudioPlaybackNote,
    },
}

pub struct RemoteAudioSource {
    pub request: Arc<dyn AudioRequest>,
    pub url: String,
    pub extension: String,
    pub size: u64,
    pub cancellation: CancellationToken,
    pub failure_reason: Arc<Mutex<Option<UnavailableReason>>>,
}
pub struct LibraryPlaybackSource {
    pub fsio: Arc<FsIo>,
    pub resolver: Arc<dyn PlaybackSourceResolver>,
}

/// How a track of a streaming service plays.
pub enum ServiceTarget {
    /// From a file already stored on this device.
    LocalFile(PathBuf),
    /// From audio that this player decodes.
    Stream(RemoteAudioSource),
    /// By a platform host, which never hands over the audio.
    Hosted(HostedTrack),
}

pub type LocalPathWithSize = (PathBuf, Option<u64>);

pub trait PlaybackSourceResolver: Send + Sync {
    fn resolve_track(
        &self,
        _library_id: String,
        track: String,
    ) -> BoxFuture<'static, Result<LibraryTrackKey>> {
        Box::pin(async move {
            Uuid::parse_str(&track)
                .map(LibraryTrackKey::Rune)
                .map_err(Error::from)
        })
    }
    fn for_library(
        &self,
        _library_id: String,
    ) -> BoxFuture<'static, Result<Option<LibraryPlaybackSource>>> {
        Box::pin(async { Ok(None) })
    }

    fn resolve_id(&self, file_uuid: Uuid) -> BoxFuture<'static, Result<Option<i32>>> {
        Box::pin(async move {
            let _ = file_uuid;
            Ok(None)
        })
    }
    fn local_path(&self, _id: i32) -> BoxFuture<'static, Result<Option<PathBuf>>> {
        Box::pin(async { Ok(None) })
    }
    /// Resolve a track's path together with its cached byte length when
    /// available in the database without extra network I/O.
    fn local_path_with_size(
        &self,
        id: i32,
    ) -> BoxFuture<'static, Result<Option<LocalPathWithSize>>> {
        let path = self.local_path(id);
        Box::pin(async move { Ok(path.await?.map(|path| (path, None))) })
    }
    fn requires_stream(&self, _id: i32) -> BoxFuture<'static, Result<bool>> {
        Box::pin(async { Ok(false) })
    }
    fn resolve(&self, id: i32) -> BoxFuture<'static, Result<RemoteAudioSource>>;

    /// Says how a track of a streaming service plays, for a track that [`Self::resolve_track`]
    /// gave a [`LibraryTrackKey::Service`] key.
    fn resolve_service(&self, _item: ServiceItem) -> BoxFuture<'static, Result<ServiceTarget>> {
        Box::pin(async { anyhow::bail!("Service playback resolver unavailable") })
    }

    /// Resolves a streaming service track directly from the remote service, bypassing any
    /// locally cached offline file. Used as a fallback when opening a cached file fails.
    fn resolve_service_remote(
        &self,
        _item: ServiceItem,
    ) -> BoxFuture<'static, Result<ServiceTarget>> {
        Box::pin(async { anyhow::bail!("Remote service playback fallback unavailable") })
    }
}

#[derive(Debug, Clone)]
pub struct PlaylistStatus {
    pub items: Vec<QueueEntry>,
    pub unavailable: HashMap<PlayingItem, UnavailableReason>,
    pub revision: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackState {
    Playing,
    Paused,
    Stopped,
}

impl fmt::Display for PlaybackState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state_str = match self {
            PlaybackState::Playing => "Playing",
            PlaybackState::Paused => "Paused",
            PlaybackState::Stopped => "Stopped",
        };
        write!(f, "{state_str}")
    }
}

pub trait Playable: Send {
    fn command_with_completion(
        &mut self,
        command: PlayerCommand,
    ) -> BoxFuture<'static, result::Result<(), PlayerCommandError>>;
    /// Tags the commands of the queue edit that follows with the revision the edit bumps, so
    /// that the playlist snapshot the player reports for it pairs with the queue as the edit
    /// leaves it. The edit's commands must all go out between this and
    /// [`Self::clear_queue_revision_tag`].
    fn tag_queue_revision(&mut self, _revision: u64) {}
    /// Ends the queue edit [`Self::tag_queue_revision`] opened.
    fn clear_queue_revision_tag(&mut self) {}
    /// Wait until commands already sent to the player have updated its public status.
    fn command_completion(
        &mut self,
    ) -> BoxFuture<'static, Result<PlayerStatus, PlayerCommandError>>;
    fn load(&self, index: usize);
    fn load_at_position(&self, index: usize, position: Duration, play: bool) {
        self.load(index);
        self.seek(position.as_secs_f64());
        if play {
            self.play();
        } else {
            self.pause();
        }
    }
    fn play(&self);
    fn pause(&self);
    fn stop(&self);
    fn next(&self);
    fn previous(&self);
    fn switch(&self, index: usize);
    fn seek(&self, position_seconds: f64);
    fn add_to_playlist(&self, tracks: Vec<(PlayingItem, PathBuf)>, mode: AddMode);
    fn add_to_playlist_with_sources(
        &self,
        tracks: Vec<(PlayingItem, PlaybackSource)>,
        mode: AddMode,
    ) {
        self.add_to_playlist(
            tracks
                .into_iter()
                .filter_map(|(item, source)| match source {
                    PlaybackSource::Local(path) => Some((item, path)),
                    PlaybackSource::LibraryStream => None,
                })
                .collect(),
            mode,
        );
    }
    fn edit_playlist(&mut self, edit: PlaylistEdit) {
        let added_count = edit.tracks.len();
        let add_mode = match edit.placement {
            PlaylistPlacement::Replace | PlaylistPlacement::AppendToEnd => AddMode::AppendToEnd,
            PlaylistPlacement::PlayNext => AddMode::PlayNext,
        };
        if edit.placement == PlaylistPlacement::Replace {
            self.clear_playlist();
        }
        self.add_to_playlist_with_sources(edit.tracks, add_mode);
        if let Some(mode) = edit.playback_mode {
            self.set_playback_mode(mode);
        }
        if let Some(load) = edit.load {
            let insertion = match edit.placement {
                PlaylistPlacement::Replace => 0,
                PlaylistPlacement::AppendToEnd => self.playlist_len() - added_count,
                PlaylistPlacement::PlayNext => self
                    .get_status()
                    .index
                    .map_or(self.playlist_len() - added_count, |index| index + 1),
            };
            self.load_at_position(insertion + load.start_index, load.position, load.play);
        }
    }
    fn handoff_load(
        &self,
        tracks: Vec<(PlayingItem, PlaybackSource)>,
        block: HandoffBlockId,
        start_index: Option<usize>,
        position: Duration,
        play: bool,
        playback_mode: Option<PlaybackMode>,
    ) -> oneshot::Receiver<HandoffLoadResult>;
    #[allow(clippy::too_many_arguments)]
    fn handoff_load_with_origin(
        &self,
        tracks: Vec<(PlayingItem, PlaybackSource)>,
        block: HandoffBlockId,
        start_index: Option<usize>,
        position: Duration,
        play: bool,
        playback_mode: Option<PlaybackMode>,
        _origin: Option<PlaybackOrigin>,
        _replace_blocks: Vec<HandoffBlockId>,
    ) -> oneshot::Receiver<HandoffLoadResult> {
        self.handoff_load(tracks, block, start_index, position, play, playback_mode)
    }
    /// Takes the block back. `resume` says the take-back rolls a failed handoff back: the
    /// interrupted track, the playback mode it replaced and the playing state are restored.
    /// An ordinary handback passes false and pauses the target where its track was interrupted.
    fn take_back_block(
        &self,
        block: HandoffBlockId,
        interrupted: InterruptedItem,
        resume: bool,
    ) -> oneshot::Receiver<Option<TakeBackBlockResult>>;
    fn clear_handoff_blocks(&self) -> oneshot::Receiver<ClearHandoffBlocksResult>;
    /// Pauses, and answers what the pause stopped.
    fn pause_reporting(&self) -> oneshot::Receiver<PausedPlayback>;
    fn restore(
        &self,
        tracks: Vec<(PlayingItem, PlaybackSource)>,
        index: Option<usize>,
        position: Duration,
        mode: PlaybackMode,
    ) {
        self.add_to_playlist_with_sources(tracks, AddMode::AppendToEnd);
        if let Some(index) = index {
            self.load(index);
            self.seek(position.as_secs_f64());
        }
        let _ = mode;
    }
    fn restore_tagged(
        &self,
        entries: Vec<QueueEntry>,
        index: Option<usize>,
        position: Duration,
        mode: PlaybackMode,
        revision: u64,
    );
    fn set_source_resolver(&self, _resolver: Arc<dyn PlaybackSourceResolver>) {}
    /// Where commands for hosted tracks go. Without one, hosted tracks cannot play.
    fn set_host_bridge(&self, _bridge: Arc<dyn HostBridge>) {}
    /// Passes on what a platform host reports about the hosted tracks it plays.
    fn deliver_host_event(&self, _event: HostEvent) {}
    fn remove_from_playlist(&self, index: usize);
    fn clear_playlist(&self);
    fn move_playlist_item(&self, old_index: usize, new_index: usize);
    fn set_playback_mode(&mut self, mode: PlaybackMode);
    fn set_volume(&mut self, volume: f32);
    fn set_realtime_fft_enabled(&mut self, enabled: bool);
    /// The raw PCM tap (disabled by default); see [`PcmTap`].
    fn pcm_tap(&self) -> Arc<PcmTap>;
    /// The audio of the streamed tracks this player plays, for readers other than the player,
    /// such as the visualizer's analysis; see [`StreamAudios`]. A player that streams nothing has
    /// none.
    fn stream_audios(&self) -> Option<Arc<StreamAudios>> {
        None
    }
    fn set_adaptive_switching_enabled(&mut self, enabled: bool);
    /// iOS: lets other apps keep playing while this one does. Other platforms ignore it.
    fn set_mix_with_others(&mut self, enabled: bool);
    /// Relaxes progress reporting from 100ms to 1s when true (used while UI is hidden
    /// and no remote controllers are attached).
    fn set_low_power_progress(&mut self, _enabled: bool) {}
    /// Captures the sound of the tracks that `host` plays (see [`crate::hosted`]) for the
    /// visualizer and the realtime spectrum, or of no host. It is off until this is called, and
    /// does nothing on a system that cannot capture. With `ask_permission` the system asks the
    /// user now for the permission that the capture needs, if they have not answered before, and
    /// otherwise when it first captures. Does not wait for the answer.
    fn set_hosted_capture(&mut self, _host: Option<String>, _ask_permission: bool) {}
    /// Whether this player, on this system, can capture hosted tracks. If so, each state that the
    /// capture enters is a [`PlaybackEvent::HostedCapture`].
    fn can_capture_hosted(&self) -> bool {
        false
    }
    fn terminate(&self);
    fn get_status(&self) -> PlayerStatus;
    /// Return status after the player has applied commands already in its queue.
    fn status_after_pending(&self) -> BoxFuture<'static, PlayerStatus>;
    fn get_playlist(&self) -> Vec<PlayingItem>;
    fn get_playlist_item(&self, index: usize) -> Option<PlayingItem> {
        self.get_playlist().into_iter().nth(index)
    }
    fn playlist_len(&self) -> usize {
        self.get_playlist().len()
    }
    fn subscribe_status(&self) -> SimpleReceiver<PlayerStatus>;
    fn subscribe_played_through(&self) -> SimpleReceiver<PlayedThrough>;
    /// The statuses and completions of the player's playback in the order it produced them.
    /// The default replays the separate subscriptions, whose order between the channels is not
    /// the player's; players that report both override it with their causal stream.
    fn subscribe_playback_events(&self) -> SimpleReceiver<PlaybackEvent> {
        let (sender, receiver) = SimpleChannel::unbounded();
        let status = self.subscribe_status();
        let played = self.subscribe_played_through();
        let status_events = sender.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _ = status_events.closed() => break,
                    event = status.recv() => match event {
                        Ok(value) => status_events.send_or_replace_last(
                            PlaybackEvent::Status(value),
                            can_coalesce_playback_event,
                        ),
                        Err(_) => break,
                    },
                }
            }
        });
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _ = sender.closed() => break,
                    event = played.recv() => match event {
                        Ok(value) => sender.send(PlaybackEvent::Played(value)),
                        Err(_) => break,
                    },
                }
            }
        });
        receiver
    }
    fn subscribe_playlist(&self) -> SimpleReceiver<PlaylistStatus>;
    fn subscribe_realtime_fft(&self) -> SimpleReceiver<Vec<f32>>;
    fn subscribe_crash(&self) -> SimpleReceiver<String>;
    fn subscribe_log(&self) -> SimpleReceiver<InternalLog>;
}

#[derive(Debug)]
pub struct PlaylistEdit {
    pub tracks: Vec<(PlayingItem, PlaybackSource)>,
    pub placement: PlaylistPlacement,
    pub playback_mode: Option<PlaybackMode>,
    pub load: Option<PlaylistLoad>,
    pub block: Option<HandoffBlockId>,
    pub origin: Option<PlaybackOrigin>,
    /// Optional per-entry origins aligned with `tracks`. When non-empty, each
    /// inserted track takes its corresponding entry instead of uniform `origin`.
    pub item_origins: Vec<Option<PlaybackOrigin>>,
    /// When set, the player answers here whether applying the edit started playback — an
    /// explicit load that plays, or a PlayNext insertion it starts on its own. The answer is
    /// the player's own decision where the edit applies, not a reading of its state from
    /// outside, which cannot tell a user-paused track from one loaded paused without output.
    pub started_playback: Option<oneshot::Sender<bool>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaylistPlacement {
    Replace,
    AppendToEnd,
    PlayNext,
}

#[derive(Debug)]
pub struct PlaylistLoad {
    pub start_index: usize,
    pub position: Duration,
    pub play: bool,
}

// Define the Player struct, which includes a channel sender for sending commands
pub struct Player {
    commands: Arc<Mutex<mpsc::UnboundedSender<PlayerCommand>>>,
    source_resolver: Arc<RwLock<Option<Arc<dyn PlaybackSourceResolver>>>>,
    host_bridge: Arc<RwLock<Option<Arc<dyn HostBridge>>>>,
    pub current_status: Arc<Mutex<PlayerStatus>>,
    status_sender: SimpleSender<PlayerStatus>,
    playlist_sender: SimpleSender<PlaylistStatus>,
    played_through_sender: SimpleSender<PlayedThrough>,
    /// The statuses and completions of playback in the order the player produced them.
    playback_events_sender: SimpleSender<PlaybackEvent>,
    log_sender: SimpleSender<InternalLog>,
    realtime_fft_sender: SimpleSender<Vec<f32>>,
    pcm_tap: Arc<PcmTap>,
    stream_audios: Arc<StreamAudios>,
    crash_receiver: SimpleReceiver<String>,
    cancellation_token: CancellationToken,
    /// The revision the session editing the queue bumps, set before the edit's commands go out
    /// and cleared after, so that commands that change the queue carry it with them. Zero means
    /// no edit is tagging commands.
    edit_revision: Arc<AtomicU64>,
    /// Tells the player about calls and headphones while it lives.
    #[cfg(target_os = "ios")]
    _audio_session: crate::ios_session::Observers,
}

impl Default for Player {
    fn default() -> Self {
        Self::new(Arc::new(FsIo::new_noop()), None)
    }
}

impl Player {
    pub fn get_playlist_item(&self, index: usize) -> Option<PlayingItem> {
        self.current_status
            .lock()
            .unwrap()
            .playlist
            .get(index)
            .map(|entry| entry.item.clone())
    }

    // Create a new Player instance and return the Player and the event receiver
    pub fn new(fsio: Arc<FsIo>, cancellation_token: Option<CancellationToken>) -> Self {
        // Create an unbounded channel for sending commands
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        // Create an unbounded channel for receiving events
        let (event_sender, mut event_receiver) = mpsc::unbounded_channel();
        // Create a broadcast channel for status updates
        let (status_sender, _) = SimpleChannel::channel(16);
        // Keep every completed track until the session handles it
        let (played_through_sender, _) = SimpleChannel::unbounded();
        // The one stream that keeps statuses and completions in the order they happened
        let (playback_events_sender, _) = SimpleChannel::unbounded();
        // Create a broadcast channel for playlist updates
        let (playlist_sender, _) = SimpleChannel::channel(16);
        // Create a broadcast channel for realtime FFT updates
        let (realtime_fft_sender, _) = SimpleChannel::channel(32);
        // Keep the receiver alive: startup can fail before the session subscribes.
        let (crash_sender, crash_receiver) = SimpleChannel::channel(16);
        let (log_sender, _) = SimpleChannel::channel(16);

        // Create a child cancellation token so dropping or terminating this Player does not
        // cancel the caller's parent token.
        let cancellation_token = cancellation_token
            .map(|t| t.child_token())
            .unwrap_or_default();

        // Create internal status for the whole player
        let current_status = Arc::new(Mutex::new(PlayerStatus {
            item: None,
            index: None,
            path: None,
            position: Duration::new(0, 0),
            state: PlaybackState::Stopped,
            playback_mode: PlaybackMode::Sequential,
            playlist: Arc::from([]),
            unavailable: Arc::from([]),
            unavailable_reasons: Arc::new(HashMap::new()),
            ready: false,
            volume: 1.0,
            hosted_by: None,
            host_shows_in_media_controls: false,
            buffering: false,
        }));

        let pcm_tap = PcmTap::new();
        let stream_audios = StreamAudios::new();

        let commands = Arc::new(Mutex::new(cmd_tx.clone()));
        // The player owns the audio session on iOS. Its category is set now, so that any audio
        // the app plays has it from the start.
        #[cfg(target_os = "ios")]
        crate::ios_session::configure(false);
        // Create the Player instance and wrap the command sender in Arc<Mutex>
        let source_resolver = Arc::new(RwLock::new(None));
        let host_bridge = Arc::new(RwLock::new(None));
        let player = Player {
            source_resolver: source_resolver.clone(),
            host_bridge: host_bridge.clone(),
            commands: commands.clone(),
            current_status: current_status.clone(),
            status_sender: status_sender.clone(),
            playlist_sender: playlist_sender.clone(),
            played_through_sender: played_through_sender.clone(),
            playback_events_sender: playback_events_sender.clone(),
            realtime_fft_sender: realtime_fft_sender.clone(),
            pcm_tap: pcm_tap.clone(),
            stream_audios: Arc::clone(&stream_audios),
            crash_receiver,
            log_sender: log_sender.clone(),
            cancellation_token: cancellation_token.clone(),
            edit_revision: Arc::new(AtomicU64::new(0)),
            #[cfg(target_os = "ios")]
            _audio_session: crate::ios_session::observe(cmd_tx.clone()),
        };

        // Start a new thread to run the PlayerInternal logic
        let internal_cancellation_token = cancellation_token.clone();
        let fft_subscriber_sender = realtime_fft_sender.clone();
        thread::spawn(move || {
            // Create a PlayerInternal instance, passing in the command receiver and event sender
            let mut internal = PlayerInternal::new(
                cmd_rx,
                event_sender,
                internal_cancellation_token.clone(),
                cmd_tx.clone(),
                fsio,
                pcm_tap,
                source_resolver,
                Arc::new(crate::output_stream::DeviceOutputs),
            )
            .with_host_bridge(host_bridge)
            .with_stream_audios(stream_audios)
            .with_realtime_fft_subscriber_check(Arc::new(move || {
                fft_subscriber_sender.has_receivers()
            }));
            // Report the error before runtime shutdown waits for blocking decoder or file tasks.
            let runtime = player_runtime();
            let result = match runtime {
                Ok(ref runtime) => runtime.block_on(internal.run()),
                Err(error) => Err(error),
            };
            if let Err(e) = result {
                error!("PlayerInternal runtime error: {e:?}");
                crash_sender.send(format!("{e:#?}"));
            }
        });

        // Start a new thread to handle events and update the status
        let status_clone = current_status.clone();
        let status_sender_clone = status_sender.clone();
        let playlist_sender_clone = playlist_sender.clone();
        let realtime_fft_sender_clone = realtime_fft_sender.clone();
        let playback_events_sender_clone = playback_events_sender.clone();
        thread::spawn(move || {
            // The revision of the playlist as the events reported it last, so that the
            // snapshots the Unavailable reports send pair with the queue they describe.
            let mut queue_revision = 0;
            // The hosts that said their platform player does not show itself in the system's
            // media controls.
            let mut hosts_unshown = HashSet::new();
            let host_shows = |hosts_unshown: &HashSet<String>, host: Option<&String>| {
                host.is_some_and(|host| !hosts_unshown.contains(host))
            };
            while let Some(event) = event_receiver.blocking_recv() {
                match event {
                    PlayerEvent::RealtimeFFT(data) => {
                        realtime_fft_sender_clone.send(data);
                        continue;
                    }
                    PlayerEvent::Log(log) => {
                        log_sender.send(log);
                        continue;
                    }
                    #[cfg(any(test, target_os = "macos"))]
                    PlayerEvent::HostedCaptureChanged(state) => {
                        playback_events_sender_clone.send(PlaybackEvent::HostedCapture(state));
                        continue;
                    }
                    PlayerEvent::Error {
                        item,
                        index,
                        path,
                        error,
                    } => {
                        error!("Error at index {index}({item:?}): {path:?} - {error}");
                        continue;
                    }
                    event => {
                        let mut status = status_clone.lock().unwrap();
                        match event {
                            PlayerEvent::Loaded {
                                item,
                                index,
                                path,
                                playback_mode,
                                position,
                            } => {
                                status.item = Some(item);
                                status.index = Some(index);
                                status.path = Some(path);
                                status.playback_mode = playback_mode;
                                status.position = position;
                                status.ready = true;
                                status.state = PlaybackState::Paused;
                                status.buffering = false;
                            }
                            PlayerEvent::Playing {
                                item,
                                index,
                                path,
                                playback_mode,
                                position,
                            } => {
                                status.item = Some(item);
                                status.index = Some(index);
                                status.path = Some(path);
                                status.playback_mode = playback_mode;
                                status.position = position;
                                status.ready = true;
                                status.state = PlaybackState::Playing;
                                status.buffering = false;
                            }
                            PlayerEvent::Paused {
                                item,
                                index,
                                path,
                                playback_mode,
                                position,
                            } => {
                                status.item = Some(item);
                                status.index = Some(index);
                                status.path = Some(path);
                                status.playback_mode = playback_mode;
                                status.position = position;
                                status.ready = true;
                                status.state = PlaybackState::Paused;
                                status.buffering = false;
                            }
                            PlayerEvent::Stopped => {
                                status.item = None;
                                status.index = None;
                                status.path = None;
                                status.position = Duration::new(0, 0);
                                status.state = PlaybackState::Stopped;
                                status.buffering = false;
                            }
                            PlayerEvent::Progress {
                                item,
                                index,
                                path,
                                playback_mode,
                                position,
                                ready,
                                buffering,
                            } => {
                                status.item = item;
                                status.index = index;
                                status.path = path;
                                status.playback_mode = playback_mode;
                                status.position = position;
                                status.ready = ready;
                                status.buffering = buffering;
                            }
                            PlayerEvent::EndOfPlaylist => {
                                status.item = None;
                                status.index = None;
                                status.path = None;
                                status.position = Duration::new(0, 0);
                                status.state = PlaybackState::Stopped;
                                status.buffering = false;
                            }
                            PlayerEvent::EndOfTrack {
                                item,
                                index,
                                path,
                                playback_mode,
                                listened,
                                started_at,
                            } => {
                                status.item = Some(item.clone());
                                status.index = Some(index);
                                status.path = Some(path);
                                status.playback_mode = playback_mode;
                                let played = PlayedThrough {
                                    item,
                                    listened,
                                    started_at,
                                };
                                if played_through_sender.has_receivers() {
                                    played_through_sender.send(played.clone());
                                }
                                if playback_events_sender_clone.has_receivers() {
                                    playback_events_sender_clone
                                        .send(PlaybackEvent::Played(played));
                                }
                            }
                            PlayerEvent::TrackEnded(ended) => {
                                if playback_events_sender_clone.has_receivers() {
                                    playback_events_sender_clone
                                        .send(PlaybackEvent::TrackEnded(ended));
                                }
                                continue;
                            }
                            PlayerEvent::Unavailable(item, reason) => {
                                if !status.unavailable.contains(&item) {
                                    let mut next = status.unavailable.to_vec();
                                    next.push(item.clone());
                                    status.unavailable = Arc::from(next);
                                }
                                Arc::make_mut(&mut status.unavailable_reasons).insert(item, reason);
                                if playlist_sender_clone.has_receivers() {
                                    playlist_sender_clone.send(PlaylistStatus {
                                        items: status.playlist.to_vec(),
                                        unavailable: (*status.unavailable_reasons).clone(),
                                        revision: queue_revision,
                                    });
                                }
                            }
                            PlayerEvent::UnavailableCleared(item) => {
                                if let Some(item) = item {
                                    if status.unavailable.contains(&item) {
                                        let next: Vec<PlayingItem> = status
                                            .unavailable
                                            .iter()
                                            .filter(|unavailable| *unavailable != &item)
                                            .cloned()
                                            .collect();
                                        status.unavailable = Arc::from(next);
                                    }
                                    if status.unavailable_reasons.contains_key(&item) {
                                        Arc::make_mut(&mut status.unavailable_reasons)
                                            .remove(&item);
                                    }
                                } else {
                                    if !status.unavailable.is_empty() {
                                        status.unavailable = Arc::from([]);
                                    }
                                    if !status.unavailable_reasons.is_empty() {
                                        status.unavailable_reasons = Arc::new(HashMap::new());
                                    }
                                }
                                if playlist_sender_clone.has_receivers() {
                                    playlist_sender_clone.send(PlaylistStatus {
                                        items: status.playlist.to_vec(),
                                        unavailable: (*status.unavailable_reasons).clone(),
                                        revision: queue_revision,
                                    });
                                }
                            }
                            PlayerEvent::PlaylistUpdated(playlist, revision) => {
                                queue_revision = revision;
                                if !status.unavailable.is_empty()
                                    || !status.unavailable_reasons.is_empty()
                                {
                                    let items: HashSet<&PlayingItem> =
                                        playlist.iter().map(|entry| &entry.item).collect();
                                    if !status.unavailable.is_empty() {
                                        let retained: Vec<PlayingItem> = status
                                            .unavailable
                                            .iter()
                                            .filter(|item| items.contains(*item))
                                            .cloned()
                                            .collect();
                                        if retained.len() != status.unavailable.len() {
                                            status.unavailable = Arc::from(retained);
                                        }
                                    }
                                    if !status.unavailable_reasons.is_empty() {
                                        Arc::make_mut(&mut status.unavailable_reasons)
                                            .retain(|item, _| items.contains(item));
                                    }
                                }
                                status.playlist = Arc::from(
                                    playlist
                                        .into_iter()
                                        .map(|entry| QueueEntry {
                                            item: entry.item,
                                            block: entry.block,
                                            origin: entry.origin,
                                        })
                                        .collect::<Vec<_>>(),
                                );
                                if playlist_sender_clone.has_receivers() {
                                    debug!("Sending playlist status");
                                    playlist_sender_clone.send(PlaylistStatus {
                                        items: status.playlist.to_vec(),
                                        unavailable: (*status.unavailable_reasons).clone(),
                                        revision: queue_revision,
                                    });
                                }
                            }
                            PlayerEvent::VolumeUpdate(value) => {
                                status.volume = value;
                            }
                            PlayerEvent::HostedChanged(host) => {
                                status.host_shows_in_media_controls =
                                    host_shows(&hosts_unshown, host.as_ref());
                                status.hosted_by = host;
                                status.buffering = false;
                            }
                            PlayerEvent::HostMediaControls {
                                host,
                                shows_in_media_controls,
                            } => {
                                if shows_in_media_controls {
                                    hosts_unshown.remove(&host);
                                } else {
                                    hosts_unshown.insert(host);
                                }
                                status.host_shows_in_media_controls =
                                    host_shows(&hosts_unshown, status.hosted_by.as_ref());
                            }
                            PlayerEvent::StatusAfterPending(response) => {
                                let _ = response.send(status.clone());
                                continue;
                            }
                            PlayerEvent::RealtimeFFT(_)
                            | PlayerEvent::Log(_)
                            | PlayerEvent::Error { .. } => unreachable!(),
                            #[cfg(any(test, target_os = "macos"))]
                            PlayerEvent::HostedCaptureChanged(_) => unreachable!(),
                        }
                        let send_status = status_sender_clone.has_receivers();
                        let send_event = playback_events_sender_clone.has_receivers();
                        let snapshot = (send_status || send_event).then(|| status.clone());
                        drop(status);
                        if let Some(snapshot) = snapshot {
                            if send_status && send_event {
                                status_sender_clone.send(snapshot.clone());
                                playback_events_sender_clone.send_or_replace_last(
                                    PlaybackEvent::Status(snapshot),
                                    can_coalesce_playback_event,
                                );
                            } else if send_status {
                                status_sender_clone.send(snapshot);
                            } else {
                                playback_events_sender_clone.send_or_replace_last(
                                    PlaybackEvent::Status(snapshot),
                                    can_coalesce_playback_event,
                                );
                            }
                        }
                    }
                }
            }
        });

        player
    }

    // Send a command to the internal player
    pub fn command(&self, cmd: PlayerCommand) {
        // Acquire the lock and send the command
        if let Ok(commands) = self.commands.lock() {
            if let Err(e) = commands.send(self.tagged(cmd)) {
                error!("Failed to send command: {e:?}");
            }
        } else {
            error!("Failed to lock commands for sending");
        }
    }

    /// The command as the queue edit in progress tags it, unchanged when none is or when the
    /// command cannot change the queue. The tag travels with the command, so ordering in the
    /// player's queue keeps the stamp where the edit is applied.
    fn tagged(&self, mut cmd: PlayerCommand) -> PlayerCommand {
        let tag = self.edit_revision.load(Ordering::SeqCst);
        if tag != 0 {
            cmd.tag_queue_edit(tag);
        }
        cmd
    }

    fn command_with_discarded_completion(&self, command: PlayerCommand) {
        let (response, _completion) = oneshot::channel();
        self.command(PlayerCommand::WithCompletion {
            command: Box::new(command),
            response,
        });
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.cancellation_token.cancel();
    }
}

impl Playable for Player {
    fn tag_queue_revision(&mut self, revision: u64) {
        self.edit_revision.store(revision, Ordering::SeqCst);
    }

    fn clear_queue_revision_tag(&mut self) {
        self.edit_revision.store(0, Ordering::SeqCst);
    }

    fn command_with_completion(
        &mut self,
        command: PlayerCommand,
    ) -> BoxFuture<'static, result::Result<(), PlayerCommandError>> {
        let (response, result) = oneshot::channel();
        let command = self.tagged(command);
        let sent = self
            .commands
            .lock()
            .map(|commands| {
                commands
                    .send(PlayerCommand::WithCompletion {
                        command: Box::new(command),
                        response,
                    })
                    .is_ok()
            })
            .unwrap_or(false);
        Box::pin(async move {
            if !sent {
                return Err(PlayerCommandError::ThreadUnavailable);
            }
            result
                .await
                .map_err(|_| PlayerCommandError::ThreadUnavailable)?
        })
    }

    fn command_completion(
        &mut self,
    ) -> BoxFuture<'static, Result<PlayerStatus, PlayerCommandError>> {
        let (response, result) = oneshot::channel();
        let sent = self
            .commands
            .lock()
            .map(|commands| {
                commands
                    .send(PlayerCommand::StatusAfterPending(response))
                    .is_ok()
            })
            .unwrap_or(false);
        Box::pin(async move {
            if !sent {
                return Err(PlayerCommandError::ThreadUnavailable);
            }
            result
                .await
                .map_err(|_| PlayerCommandError::ThreadUnavailable)
        })
    }

    fn load(&self, index: usize) {
        self.command(PlayerCommand::Load { index });
    }

    fn load_at_position(&self, index: usize, position: Duration, play: bool) {
        self.command(PlayerCommand::LoadAtPosition {
            index,
            position,
            play,
        });
    }

    fn play(&self) {
        self.command(PlayerCommand::Play);
    }

    fn pause(&self) {
        self.command(PlayerCommand::Pause);
    }

    fn stop(&self) {
        self.command(PlayerCommand::Stop);
    }

    fn next(&self) {
        self.command(PlayerCommand::Next);
    }

    fn previous(&self) {
        self.command(PlayerCommand::Previous);
    }

    fn switch(&self, index: usize) {
        self.command(PlayerCommand::Switch(index));
    }

    fn seek(&self, position_seconds: f64) {
        self.command(PlayerCommand::Seek(position_seconds));
    }

    fn add_to_playlist(&self, tracks: Vec<(PlayingItem, PathBuf)>, mode: AddMode) {
        self.add_to_playlist_with_sources(
            tracks
                .into_iter()
                .map(|(item, path)| (item, PlaybackSource::Local(path)))
                .collect(),
            mode,
        );
    }

    fn add_to_playlist_with_sources(
        &self,
        tracks: Vec<(PlayingItem, PlaybackSource)>,
        mode: AddMode,
    ) {
        self.command(PlayerCommand::AddToPlaylist {
            tracks,
            mode,
            revision: None,
        });
    }
    fn edit_playlist(&mut self, edit: PlaylistEdit) {
        self.command(PlayerCommand::EditPlaylist(edit, None));
    }
    fn handoff_load(
        &self,
        tracks: Vec<(PlayingItem, PlaybackSource)>,
        block: HandoffBlockId,
        start_index: Option<usize>,
        position: Duration,
        play: bool,
        playback_mode: Option<PlaybackMode>,
    ) -> oneshot::Receiver<HandoffLoadResult> {
        self.handoff_load_with_origin(
            tracks,
            block,
            start_index,
            position,
            play,
            playback_mode,
            None,
            Vec::new(),
        )
    }
    fn handoff_load_with_origin(
        &self,
        tracks: Vec<(PlayingItem, PlaybackSource)>,
        block: HandoffBlockId,
        start_index: Option<usize>,
        position: Duration,
        play: bool,
        playback_mode: Option<PlaybackMode>,
        origin: Option<PlaybackOrigin>,
        replace_blocks: Vec<HandoffBlockId>,
    ) -> oneshot::Receiver<HandoffLoadResult> {
        let (response, receiver) = oneshot::channel();
        self.command(PlayerCommand::HandoffLoad {
            tracks,
            block,
            start_index,
            position,
            play,
            playback_mode,
            origin,
            replace_blocks,
            revision: None,
            response,
        });
        receiver
    }
    fn take_back_block(
        &self,
        block: HandoffBlockId,
        interrupted: InterruptedItem,
        resume: bool,
    ) -> oneshot::Receiver<Option<TakeBackBlockResult>> {
        let (response, receiver) = oneshot::channel();
        self.command(PlayerCommand::TakeBackBlock {
            block,
            interrupted,
            revision: None,
            resume,
            response,
        });
        receiver
    }
    fn clear_handoff_blocks(&self) -> oneshot::Receiver<ClearHandoffBlocksResult> {
        let (response, receiver) = oneshot::channel();
        self.command(PlayerCommand::ClearHandoffBlocks {
            revision: None,
            response,
        });
        receiver
    }
    fn pause_reporting(&self) -> oneshot::Receiver<PausedPlayback> {
        let (response, receiver) = oneshot::channel();
        self.command(PlayerCommand::PauseReporting { response });
        receiver
    }
    fn restore(
        &self,
        tracks: Vec<(PlayingItem, PlaybackSource)>,
        index: Option<usize>,
        position: Duration,
        mode: PlaybackMode,
    ) {
        self.command_with_discarded_completion(PlayerCommand::Restore {
            tracks,
            index,
            position,
            mode,
        });
    }
    fn restore_tagged(
        &self,
        entries: Vec<QueueEntry>,
        index: Option<usize>,
        position: Duration,
        mode: PlaybackMode,
        revision: u64,
    ) {
        self.command_with_discarded_completion(PlayerCommand::RestoreTagged {
            entries,
            index,
            position,
            mode,
            revision,
        });
    }
    fn set_source_resolver(&self, resolver: Arc<dyn PlaybackSourceResolver>) {
        let mut slot = self
            .source_resolver
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *slot = Some(resolver);
    }

    fn set_host_bridge(&self, bridge: Arc<dyn HostBridge>) {
        let mut slot = self
            .host_bridge
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *slot = Some(bridge);
    }

    fn deliver_host_event(&self, event: HostEvent) {
        self.command(PlayerCommand::Hosted(event));
    }

    fn remove_from_playlist(&self, index: usize) {
        self.command(PlayerCommand::RemoveFromPlaylist {
            index,
            revision: None,
        });
    }

    fn clear_playlist(&self) {
        self.command(PlayerCommand::ClearPlaylist { revision: None });
    }

    fn move_playlist_item(&self, old_index: usize, new_index: usize) {
        self.command(PlayerCommand::MovePlayListItem {
            old_index,
            new_index,
            revision: None,
        });
    }

    fn set_playback_mode(&mut self, mode: PlaybackMode) {
        self.command(PlayerCommand::SetPlaybackMode(mode));
    }

    fn set_volume(&mut self, volume: f32) {
        self.command(PlayerCommand::SetVolume(volume));
    }

    fn set_realtime_fft_enabled(&mut self, enabled: bool) {
        self.command(PlayerCommand::SetRealtimeFFTEnabled(enabled));
    }

    fn pcm_tap(&self) -> Arc<PcmTap> {
        Arc::clone(&self.pcm_tap)
    }

    fn stream_audios(&self) -> Option<Arc<StreamAudios>> {
        Some(Arc::clone(&self.stream_audios))
    }

    fn set_adaptive_switching_enabled(&mut self, enabled: bool) {
        self.command(PlayerCommand::SetAdaptiveSwitchingEnabled(enabled));
    }

    fn set_mix_with_others(&mut self, enabled: bool) {
        self.command(PlayerCommand::SetMixWithOthers(enabled));
    }

    #[cfg(any(test, target_os = "macos"))]
    fn set_hosted_capture(&mut self, host: Option<String>, ask_permission: bool) {
        self.command(PlayerCommand::SetHostedCapture {
            host,
            ask_permission,
        });
    }

    #[cfg(any(test, target_os = "macos"))]
    fn can_capture_hosted(&self) -> bool {
        hosted_capture::platform().is_some()
    }

    fn set_low_power_progress(&mut self, enabled: bool) {
        self.command(PlayerCommand::SetLowPowerProgress(enabled));
    }

    fn terminate(&self) {
        self.cancellation_token.cancel();
    }

    fn get_status(&self) -> PlayerStatus {
        self.current_status.lock().unwrap().clone()
    }

    fn status_after_pending(&self) -> BoxFuture<'static, PlayerStatus> {
        let (response, result) = oneshot::channel();
        let fallback = Arc::clone(&self.current_status);
        let sent = self
            .commands
            .lock()
            .map(|commands| {
                commands
                    .send(PlayerCommand::StatusAfterPending(response))
                    .is_ok()
            })
            .unwrap_or(false);
        if !sent {
            let status = fallback
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            return Box::pin(future::ready(status));
        }
        Box::pin(async move {
            result.await.unwrap_or_else(|_| {
                fallback
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone()
            })
        })
    }

    fn get_playlist(&self) -> Vec<PlayingItem> {
        self.current_status
            .lock()
            .unwrap()
            .playlist
            .iter()
            .map(|entry| entry.item.clone())
            .collect()
    }

    fn get_playlist_item(&self, index: usize) -> Option<PlayingItem> {
        self.current_status
            .lock()
            .unwrap()
            .playlist
            .get(index)
            .map(|entry| entry.item.clone())
    }

    fn playlist_len(&self) -> usize {
        self.current_status.lock().unwrap().playlist.len()
    }

    fn subscribe_status(&self) -> SimpleReceiver<PlayerStatus> {
        self.status_sender.subscribe()
    }

    fn subscribe_played_through(&self) -> SimpleReceiver<PlayedThrough> {
        self.played_through_sender.subscribe()
    }

    fn subscribe_playback_events(&self) -> SimpleReceiver<PlaybackEvent> {
        self.playback_events_sender.subscribe()
    }

    fn subscribe_playlist(&self) -> SimpleReceiver<PlaylistStatus> {
        self.playlist_sender.subscribe()
    }

    fn subscribe_realtime_fft(&self) -> SimpleReceiver<Vec<f32>> {
        self.realtime_fft_sender.subscribe()
    }

    fn subscribe_crash(&self) -> SimpleReceiver<String> {
        self.crash_receiver.clone()
    }

    fn subscribe_log(&self) -> SimpleReceiver<InternalLog> {
        self.log_sender.subscribe()
    }
}

pub struct MockPlayer;

impl Playable for MockPlayer {
    fn command_with_completion(
        &mut self,
        _command: PlayerCommand,
    ) -> BoxFuture<'static, result::Result<(), PlayerCommandError>> {
        Box::pin(future::ready(Ok(())))
    }

    fn command_completion(
        &mut self,
    ) -> BoxFuture<'static, Result<PlayerStatus, PlayerCommandError>> {
        Box::pin(future::ready(Ok(self.get_status())))
    }
    fn load(&self, _index: usize) {}
    fn play(&self) {}
    fn pause(&self) {}
    fn stop(&self) {}
    fn next(&self) {}
    fn previous(&self) {}
    fn switch(&self, _index: usize) {}
    fn seek(&self, _position_seconds: f64) {}
    fn add_to_playlist(&self, _tracks: Vec<(PlayingItem, PathBuf)>, _mode: AddMode) {}
    fn handoff_load(
        &self,
        _tracks: Vec<(PlayingItem, PlaybackSource)>,
        _block: HandoffBlockId,
        _start_index: Option<usize>,
        _position: Duration,
        _play: bool,
        _playback_mode: Option<PlaybackMode>,
    ) -> oneshot::Receiver<HandoffLoadResult> {
        let (sender, receiver) = oneshot::channel();
        let _ = sender.send(HandoffLoadResult {
            interrupted: InterruptedItem::Nothing {
                playback_mode: None,
            },
            items: Vec::new(),
            replaced_active_block: None,
        });
        receiver
    }
    fn take_back_block(
        &self,
        _block: HandoffBlockId,
        _interrupted: InterruptedItem,
        _resume: bool,
    ) -> oneshot::Receiver<Option<TakeBackBlockResult>> {
        let (sender, receiver) = oneshot::channel();
        let _ = sender.send(Some(TakeBackBlockResult {
            items: Vec::new(),
            remaining: Vec::new(),
            index: None,
            remaining_index: None,
            remaining_position: Duration::ZERO,
            position: Duration::ZERO,
            playback_mode: PlaybackMode::Sequential,
            playing: false,
        }));
        receiver
    }
    fn clear_handoff_blocks(&self) -> oneshot::Receiver<ClearHandoffBlocksResult> {
        let (sender, receiver) = oneshot::channel();
        let _ = sender.send(ClearHandoffBlocksResult {
            changed: false,
            items: Vec::new(),
        });
        receiver
    }
    fn pause_reporting(&self) -> oneshot::Receiver<PausedPlayback> {
        let (sender, receiver) = oneshot::channel();
        let _ = sender.send(PausedPlayback::NotPlaying);
        receiver
    }
    fn remove_from_playlist(&self, _index: usize) {}
    fn restore_tagged(
        &self,
        _entries: Vec<QueueEntry>,
        _index: Option<usize>,
        _position: Duration,
        _mode: PlaybackMode,
        _revision: u64,
    ) {
    }
    fn clear_playlist(&self) {}
    fn move_playlist_item(&self, _old_index: usize, _new_index: usize) {}
    fn set_playback_mode(&mut self, _mode: PlaybackMode) {}
    fn set_volume(&mut self, _volume: f32) {}
    fn set_realtime_fft_enabled(&mut self, _enabled: bool) {}
    fn pcm_tap(&self) -> Arc<PcmTap> {
        PcmTap::with_capacity(1)
    }
    fn set_adaptive_switching_enabled(&mut self, _enabled: bool) {}
    fn set_mix_with_others(&mut self, _enabled: bool) {}
    fn terminate(&self) {}
    fn get_status(&self) -> PlayerStatus {
        PlayerStatus {
            item: None,
            index: None,
            path: None,
            position: Duration::new(0, 0),
            state: PlaybackState::Stopped,
            playlist: Arc::from([]),
            unavailable: Arc::from([]),
            unavailable_reasons: Arc::new(HashMap::new()),
            playback_mode: PlaybackMode::Sequential,
            ready: false,
            volume: 1.0,
            hosted_by: None,
            host_shows_in_media_controls: false,
            buffering: false,
        }
    }
    fn status_after_pending(&self) -> BoxFuture<'static, PlayerStatus> {
        Box::pin(future::ready(self.get_status()))
    }
    fn get_playlist(&self) -> Vec<PlayingItem> {
        Vec::new()
    }
    fn get_playlist_item(&self, _index: usize) -> Option<PlayingItem> {
        None
    }
    fn playlist_len(&self) -> usize {
        0
    }
    fn subscribe_status(&self) -> SimpleReceiver<PlayerStatus> {
        SimpleChannel::channel(1).1
    }
    fn subscribe_played_through(&self) -> SimpleReceiver<PlayedThrough> {
        SimpleChannel::channel(1).1
    }
    fn subscribe_playlist(&self) -> SimpleReceiver<PlaylistStatus> {
        SimpleChannel::channel(1).1
    }
    fn subscribe_realtime_fft(&self) -> SimpleReceiver<Vec<f32>> {
        SimpleChannel::channel(1).1
    }
    fn subscribe_crash(&self) -> SimpleReceiver<String> {
        SimpleChannel::channel(1).1
    }
    fn subscribe_log(&self) -> SimpleReceiver<InternalLog> {
        SimpleChannel::channel(1).1
    }
}

/// The runtime that runs [`PlayerInternal`] on the player's thread.
///
/// The player loop blocks its thread at times: `Sink::try_seek` waits until the output's audio
/// callback has moved the source. A streamed source moves only once its download task has fetched
/// the bytes at the new place, and that task, with the HTTP connection under it, is spawned onto
/// this runtime. On a current-thread runtime those tasks run only on the thread that is blocked,
/// so a seek into a part not yet downloaded (a track restored at its position, a reopened output,
/// a seek by the user) waited forever. A single worker runs them while the loop is blocked.
fn player_runtime() -> Result<tokio::runtime::Runtime> {
    // Tokio can panic instead of returning an I/O error if the OS refuses the worker.
    std::panic::catch_unwind(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .thread_name("rune-player-blocking")
            .max_blocking_threads(4)
            .build()
    })
    .map_err(|panic| {
        let detail = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or("unknown panic");
        anyhow::anyhow!("Player runtime startup panicked: {detail}")
    })?
    .context("Failed to create the player runtime")
}

#[cfg(test)]
mod player_runtime_tests {
    use super::player_runtime;
    use std::sync::mpsc;
    use std::time::Duration;

    /// A task the player loop spawns, such as a stream's download, finishes while the loop
    /// blocks its thread waiting for that task, as `Sink::try_seek` does on a streamed track.
    #[test]
    fn spawned_tasks_run_while_the_player_loop_blocks() {
        let runtime = player_runtime().unwrap();
        let received = runtime.block_on(async {
            let (sender, receiver) = mpsc::channel();
            tokio::spawn(async move {
                tokio::task::yield_now().await;
                let _ = sender.send(());
            });
            receiver.recv_timeout(Duration::from_secs(10))
        });
        assert_eq!(received, Ok(()));
    }
}

#[cfg(test)]
mod unavailable_reason_tests {
    use super::{RemoteAudioError, UnavailableReason};
    use anyhow::Error;

    #[test]
    fn string_only_revocation_is_not_classified_as_access_revoked() {
        let error = anyhow::anyhow!("audio access revoked");
        assert_eq!(
            UnavailableReason::classify(&error),
            UnavailableReason::Unreadable
        );
    }

    #[test]
    fn typed_remote_failures_map_to_queue_reasons() {
        let error = Error::new(RemoteAudioError::AccessRevoked);
        assert_eq!(
            UnavailableReason::classify(&error),
            UnavailableReason::AccessRevoked
        );
    }

    #[test]
    fn dropping_player_cancels_child_token_without_cancelling_parent() {
        use super::Player;
        use fsio::FsIo;
        use std::sync::Arc;
        use tokio_util::sync::CancellationToken;

        let parent = CancellationToken::new();
        let player = Player::new(Arc::new(FsIo::new_noop()), Some(parent.clone()));
        let child = player.cancellation_token.clone();
        assert!(!parent.is_cancelled());
        assert!(!child.is_cancelled());

        drop(player);
        assert!(
            child.is_cancelled(),
            "dropping Player must cancel its internal token"
        );
        assert!(
            !parent.is_cancelled(),
            "dropping Player must not cancel the caller's parent token"
        );
    }

    #[tokio::test]
    async fn subscribe_playback_events_cleans_up_forwarding_tasks_on_drop() {
        use super::{
            ClearHandoffBlocksResult, HandoffBlockId, HandoffLoadResult, InterruptedItem, Playable,
            PlaybackEvent, PlaybackMode, PlaybackSource, PlaybackState, PlayedThrough,
            PlayerCommandError, PlayerStatus, PlayingItem, PlaylistStatus, QueueEntry,
            TakeBackBlockResult,
        };
        use crate::internal::{InternalLog, PlayerCommand};
        use crate::pcm_tap::PcmTap;
        use crate::strategies::AddMode;
        use futures::future::BoxFuture;
        use simple_channel::{SimpleChannel, SimpleReceiver, SimpleSender};
        use std::collections::HashMap;
        use std::future;
        use std::path::PathBuf;
        use std::sync::Arc;
        use std::time::Duration;
        use tokio::sync::oneshot;

        struct StubPlayable {
            status_tx: SimpleSender<PlayerStatus>,
            played_tx: SimpleSender<PlayedThrough>,
            pcm_tap: Arc<PcmTap>,
        }

        impl Playable for StubPlayable {
            fn command_with_completion(
                &mut self,
                _command: PlayerCommand,
            ) -> BoxFuture<'static, std::result::Result<(), PlayerCommandError>> {
                Box::pin(future::ready(Ok(())))
            }
            fn command_completion(
                &mut self,
            ) -> BoxFuture<'static, anyhow::Result<PlayerStatus, PlayerCommandError>> {
                Box::pin(future::ready(Ok(self.get_status())))
            }
            fn load(&self, _index: usize) {}
            fn play(&self) {}
            fn pause(&self) {}
            fn stop(&self) {}
            fn next(&self) {}
            fn previous(&self) {}
            fn switch(&self, _index: usize) {}
            fn seek(&self, _position_seconds: f64) {}
            fn add_to_playlist(&self, _tracks: Vec<(PlayingItem, PathBuf)>, _mode: AddMode) {}
            fn handoff_load(
                &self,
                _tracks: Vec<(PlayingItem, PlaybackSource)>,
                _block: HandoffBlockId,
                _start_index: Option<usize>,
                _position: Duration,
                _play: bool,
                _playback_mode: Option<PlaybackMode>,
            ) -> oneshot::Receiver<HandoffLoadResult> {
                oneshot::channel().1
            }
            fn take_back_block(
                &self,
                _block: HandoffBlockId,
                _interrupted: InterruptedItem,
                _resume: bool,
            ) -> oneshot::Receiver<Option<TakeBackBlockResult>> {
                oneshot::channel().1
            }
            fn clear_handoff_blocks(&self) -> oneshot::Receiver<ClearHandoffBlocksResult> {
                oneshot::channel().1
            }
            fn pause_reporting(&self) -> oneshot::Receiver<super::PausedPlayback> {
                oneshot::channel().1
            }
            fn restore_tagged(
                &self,
                _entries: Vec<QueueEntry>,
                _index: Option<usize>,
                _position: Duration,
                _mode: PlaybackMode,
                _revision: u64,
            ) {
            }
            fn remove_from_playlist(&self, _index: usize) {}
            fn clear_playlist(&self) {}
            fn move_playlist_item(&self, _old_index: usize, _new_index: usize) {}
            fn set_playback_mode(&mut self, _mode: PlaybackMode) {}
            fn set_volume(&mut self, _volume: f32) {}
            fn set_realtime_fft_enabled(&mut self, _enabled: bool) {}
            fn pcm_tap(&self) -> Arc<PcmTap> {
                Arc::clone(&self.pcm_tap)
            }
            fn set_adaptive_switching_enabled(&mut self, _enabled: bool) {}
            fn set_mix_with_others(&mut self, _enabled: bool) {}
            fn terminate(&self) {}
            fn get_status(&self) -> PlayerStatus {
                PlayerStatus {
                    item: None,
                    index: None,
                    path: None,
                    position: Duration::ZERO,
                    state: PlaybackState::Stopped,
                    playlist: Arc::from([]),
                    unavailable: Arc::from([]),
                    unavailable_reasons: Arc::new(HashMap::new()),
                    playback_mode: PlaybackMode::Sequential,
                    ready: false,
                    volume: 1.0,
                    hosted_by: None,
                    host_shows_in_media_controls: false,
                    buffering: false,
                }
            }
            fn status_after_pending(&self) -> BoxFuture<'static, PlayerStatus> {
                Box::pin(future::ready(self.get_status()))
            }
            fn get_playlist(&self) -> Vec<PlayingItem> {
                Vec::new()
            }
            fn subscribe_status(&self) -> SimpleReceiver<PlayerStatus> {
                self.status_tx.subscribe()
            }
            fn subscribe_played_through(&self) -> SimpleReceiver<PlayedThrough> {
                self.played_tx.subscribe()
            }
            fn subscribe_playlist(&self) -> SimpleReceiver<PlaylistStatus> {
                SimpleChannel::channel(1).1
            }
            fn subscribe_realtime_fft(&self) -> SimpleReceiver<Vec<f32>> {
                SimpleChannel::channel(1).1
            }
            fn subscribe_crash(&self) -> SimpleReceiver<String> {
                SimpleChannel::channel(1).1
            }
            fn subscribe_log(&self) -> SimpleReceiver<InternalLog> {
                SimpleChannel::channel(1).1
            }
        }

        let (status_tx, _) = SimpleChannel::channel(16);
        let (played_tx, _) = SimpleChannel::unbounded();
        let stub = StubPlayable {
            status_tx: status_tx.clone(),
            played_tx: played_tx.clone(),
            pcm_tap: PcmTap::new(),
        };

        let events_rx = stub.subscribe_playback_events();
        assert!(status_tx.has_receivers());
        assert!(played_tx.has_receivers());

        // Dropping the returned receiver must promptly terminate both forwarding tasks without
        // waiting for any further status or played_through messages.
        drop(events_rx);
        tokio::time::timeout(Duration::from_secs(2), async {
            while status_tx.has_receivers() || played_tx.has_receivers() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("forwarding tasks leaked after playback_events receiver was dropped");

        // Also verify progress coalescing preserves PlayedThrough events.
        let (tx, rx) = SimpleChannel::unbounded();
        let mut s1 = stub.get_status();
        s1.state = PlaybackState::Playing;
        s1.position = Duration::from_millis(100);
        let mut s2 = s1.clone();
        s2.position = Duration::from_millis(200);
        tx.send_or_replace_last(
            PlaybackEvent::Status(s1),
            super::can_coalesce_playback_event,
        );
        tx.send_or_replace_last(
            PlaybackEvent::Status(s2),
            super::can_coalesce_playback_event,
        );
        tx.send(PlaybackEvent::Played(PlayedThrough {
            item: PlayingItem::Unknown,
            listened: Duration::from_secs(5),
            started_at: None,
        }));

        match rx.recv().await.unwrap() {
            PlaybackEvent::Status(st) => assert_eq!(st.position, Duration::from_millis(200)),
            other => panic!("expected coalesced Status, got {other:?}"),
        }
        match rx.recv().await.unwrap() {
            PlaybackEvent::Played(p) => assert_eq!(p.listened, Duration::from_secs(5)),
            other => panic!("expected Played event, got {other:?}"),
        }
    }
}
