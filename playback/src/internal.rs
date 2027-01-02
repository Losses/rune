use crate::stream_utils::ManagedStream;
use std::{
    collections::{HashMap, HashSet},
    fmt::Debug,
    future::Future,
    io::{BufReader, Cursor, Error, ErrorKind},
    ops::Range,
    path::PathBuf,
    sync::{Arc, Mutex, RwLock},
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result, anyhow, bail};
use fsio::{FileIoError, FileStream, FsIo, OpenMode, StorageLocation};
use log::{debug, error, info, warn};
use rodio::{ChannelCount, PlayError, Player, Sample, SampleRate, Source, cpal, source::SeekError};
use tokio::{
    sync::{mpsc, oneshot},
    time::{Instant, MissedTickBehavior, interval, sleep_until},
};
use tokio_util::sync::CancellationToken;

use crate::decoder::{OggLayoutMode, RuneDecoder};
#[cfg(any(test, target_os = "macos"))]
use crate::hosted::HostedCaptureState;
use crate::hosted::{
    FROZEN_GAP, HostAction, HostBridge, HostCommand, HostEvent, HostedTrack, RUN_LIMIT,
};
#[cfg(any(test, target_os = "macos"))]
use crate::hosted_capture::{self, CapturePlatform, HostedCapture, HostedSound};
use crate::listen::ListenProgress;
use crate::output_stream::{Outputs, RuneOutputStream, RuneOutputStreamHandle, ends_the_output};
use crate::pcm_tap::PcmTap;
use crate::player::{
    AudioPlaybackNote, AudioSourceMode, ClearHandoffBlocksResult, HandoffBlockId,
    HandoffLoadResult, InterruptedItem, LibraryTrackKey, PausedPlayback, PlaybackOrigin,
    PlaybackSource, PlaybackSourceResolver, PlayerCommandError, PlayerStatus, PlayingItem,
    PlaylistEdit, PlaylistPlacement, QueueEntry, RemoteAudioError, RemoteAudioSource, ServiceItem,
    ServiceTarget, TakeBackBlockResult, TrackEndedEvent, UnavailableReason,
};
use crate::realtime_fft::RealTimeFFT;
use crate::strategies::{
    AddMode, PlaybackStrategy, RepeatAllStrategy, RepeatOneStrategy, SequentialStrategy,
    ShuffleStrategy, UpdateReason,
};
use crate::stream_audio::{StreamAudio, StreamAudios};
use crate::stream_utils::{
    AudioStorage, create_stream_from_url_in, create_stream_with_authorizer_in,
};
use bytes::Bytes;
use std::fmt;
use std::io;
use std::mem;
use std::result;
use tokio::task;
use tokio::time as tokio_time;

const SOURCE_START_TIMEOUT: Duration = Duration::from_secs(30);
/// Dedicated deadline for opening/migrating a library before per-track audio source resolution.
/// Separating this from [`SOURCE_START_TIMEOUT`] prevents slow cold library startup from being
/// misclassified as a per-track unreachable source that cascades across the entire queue.
const LIBRARY_INIT_TIMEOUT: Duration = Duration::from_secs(60);
/// How long a host that was told to play a track may take to report on it, before the track counts
/// as unreachable.
const HOST_STATUS_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a host that plays a track may go without reporting, before the track counts as
/// unreachable.
const HOST_SILENCE_TIMEOUT: Duration = Duration::from_secs(15);
/// How long finding out whether a host plays the next track may take. A track that takes longer
/// is not given to the host in advance, and is handed over as usual once it is current.
const HOST_NEXT_TIMEOUT: Duration = Duration::from_secs(5);
/// How often the player reports where the current track stands. Its loop runs at least that
/// often while the process runs, so more than [`FROZEN_GAP`] since the loop last ran means that
/// the process did not run meanwhile.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
/// Relaxed progress reporting cadence used when the local UI is hidden and no
/// remote controllers are attached. Stays well below [`FROZEN_GAP`] (5s).
const LOW_POWER_PROGRESS_INTERVAL: Duration = Duration::from_secs(1);

async fn bound_library_init<T>(
    limit: Duration,
    init: impl Future<Output = Result<T>>,
) -> Result<T> {
    match tokio_time::timeout(limit, init).await {
        Ok(result) => result,
        Err(_) => Err(anyhow!(RemoteAudioError::LibraryUnavailable)
            .context("library did not initialize before the deadline")),
    }
}

async fn bound_source_start<T>(
    limit: Duration,
    source: impl Future<Output = Result<T>>,
) -> Result<T> {
    match tokio_time::timeout(limit, source).await {
        Ok(result) => result,
        Err(_) => Err(anyhow!(RemoteAudioError::unreachable(Error::new(
            ErrorKind::TimedOut,
            "audio source did not start before the deadline",
        )))),
    }
}

async fn probe_decoder<R>(
    reader: R,
    extension: Option<String>,
    known_len: Option<u64>,
    ogg_layout_mode: OggLayoutMode,
) -> Result<RuneDecoder<R>>
where
    R: io::Read + io::Seek + Send + Sync + 'static,
{
    task::spawn_blocking(move || {
        RuneDecoder::new_with_options(reader, extension.as_deref(), known_len, ogg_layout_mode)
    })
    .await
    .context("decoder probe task failed")?
}

async fn open_local_source(
    fsio: Arc<FsIo>,
    path: PathBuf,
    known_size: Option<u64>,
) -> Result<AnySource> {
    let remote = fsio.storage() == StorageLocation::Remote;
    let stream = if remote {
        fsio.open_with_size_async(&path, OpenMode::Read, known_size)
            .await
    } else {
        let open_path = path.clone();
        task::spawn_blocking(move || fsio.open_with_size(&open_path, OpenMode::Read, known_size))
            .await
            .context("audio file open task failed")?
    }
    .map_err(|error| {
        if remote {
            return match error {
                FileIoError::PermissionDenied(_) => anyhow!(RemoteAudioError::AccessRevoked),
                error @ (FileIoError::Remote(_) | FileIoError::PathNotFound(_)) => {
                    anyhow!(RemoteAudioError::unreachable(error))
                }
                other => anyhow::Error::new(other),
            };
        }
        anyhow::Error::new(error)
    })?;
    let known_len = known_size.filter(|&size| size > 0).or_else(|| stream.len());
    let failure = Arc::new(Mutex::new(None));
    let stream = if remote {
        Box::new(FailureTrackingFile {
            inner: stream,
            failure: failure.clone(),
        }) as Box<dyn FileStream>
    } else {
        stream
    };
    let extension = path.extension().and_then(|value| value.to_str());
    let ogg_layout_mode = if remote {
        OggLayoutMode::AssumeChained
    } else {
        OggLayoutMode::LazyProbe
    };
    let mut decoder = match probe_decoder(
        BufReader::with_capacity(64 * 1024, stream),
        extension.map(str::to_owned),
        known_len,
        ogg_layout_mode,
    )
    .await
    {
        Ok(decoder) => decoder,
        Err(error) => {
            if let Some(reason) = failure.lock().ok().and_then(|value| *value) {
                return Err(match reason {
                    UnavailableReason::AccessRevoked => {
                        anyhow!(RemoteAudioError::AccessRevoked)
                    }
                    UnavailableReason::SourceUnreachable => {
                        anyhow!(RemoteAudioError::unreachable(error))
                    }
                    UnavailableReason::LibraryUnavailable => {
                        anyhow!(RemoteAudioError::LibraryUnavailable)
                    }
                    UnavailableReason::Unreadable => error,
                    UnavailableReason::CredentialsRejected => {
                        anyhow!(RemoteAudioError::CredentialsRejected)
                    }
                    UnavailableReason::TrackGone => anyhow!(RemoteAudioError::TrackGone),
                });
            }
            return Err(error);
        }
    };
    decoder.set_failure_sink(failure.clone());
    Ok(AnySource::Local(decoder, Some(failure)))
}

struct FailureTrackingFile {
    inner: Box<dyn FileStream>,
    failure: Arc<Mutex<Option<UnavailableReason>>>,
}

impl FailureTrackingFile {
    fn record(&self, error: &io::Error) {
        let reason = match error.kind() {
            ErrorKind::PermissionDenied => UnavailableReason::AccessRevoked,
            ErrorKind::NotFound => UnavailableReason::SourceUnreachable,
            _ => UnavailableReason::SourceUnreachable,
        };
        if let Ok(mut failure) = self.failure.lock() {
            *failure = Some(reason);
        }
    }
}

impl io::Read for FailureTrackingFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let result = self.inner.read(buf);
        if let Err(error) = &result {
            self.record(error);
        }
        result
    }
}

impl io::Seek for FailureTrackingFile {
    fn seek(&mut self, pos: io::SeekFrom) -> io::Result<u64> {
        let result = self.inner.seek(pos);
        if let Err(error) = &result {
            self.record(error);
        }
        result
    }
}

impl io::Write for FailureTrackingFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl FileStream for FailureTrackingFile {
    fn sync_all(&mut self) -> Result<(), FileIoError> {
        self.inner.sync_all()
    }
}

pub enum AnySource {
    Local(
        RuneDecoder<BufReader<Box<dyn FileStream>>>,
        Option<Arc<Mutex<Option<UnavailableReason>>>>,
    ),
    /// A stream, with the audio its download keeps for readers other than the player, if any.
    Online(
        RuneDecoder<ManagedStream>,
        Arc<Mutex<Option<UnavailableReason>>>,
        Option<StreamAudio>,
    ),
    /// A track buffered whole, with its audio for readers other than the player.
    Buffered(
        RuneDecoder<Cursor<Bytes>>,
        AudioPlaybackNote,
        Arc<Mutex<Option<UnavailableReason>>>,
        StreamAudio,
    ),
}

async fn open_library_stream(
    resolver: &Arc<dyn PlaybackSourceResolver>,
    id: i32,
) -> Result<(AnySource, PathBuf)> {
    debug!("Resolving remote audio source for library track {id}");
    let remote = resolver.resolve(id).await?;
    let size = remote.size;
    let guard = remote.cancellation.clone().drop_guard();
    debug!("Opening initial HTTP range for library track {id}");
    let (storage, provider) = AudioStorage::new();
    let reader = create_stream_with_authorizer_in(remote.request, &remote.url, provider).await?;
    let failed = remote.failure_reason;
    let audio = storage.audio(&reader, failed.clone(), Some(remote.extension.clone()));
    let reader = ManagedStream::new_with_failure(reader, remote.cancellation, failed.clone());
    debug!("Probing decoder for library track {id}");
    // A transport failure boxes its typed cause away, so the failure slot of the source is what
    // keeps why the audio ended; the probe error is retyped from it before it is classified.
    let probed = probe_decoder(
        reader,
        Some(remote.extension),
        Some(size),
        OggLayoutMode::AssumeChained,
    )
    .await;
    let probed = match probed {
        Err(error) => {
            let reason = failed.lock().ok().and_then(|reason| *reason);
            Err(match reason {
                Some(UnavailableReason::AccessRevoked) => {
                    anyhow!(RemoteAudioError::AccessRevoked)
                }
                Some(UnavailableReason::CredentialsRejected) => {
                    anyhow!(RemoteAudioError::CredentialsRejected)
                }
                Some(UnavailableReason::SourceUnreachable) => {
                    anyhow!(RemoteAudioError::unreachable(error))
                }
                Some(UnavailableReason::LibraryUnavailable) => {
                    anyhow!(RemoteAudioError::LibraryUnavailable)
                }
                Some(UnavailableReason::TrackGone) => anyhow!(RemoteAudioError::TrackGone),
                _ => error,
            })
        }
        probed => probed,
    };
    let mut decoder = probed?;
    decoder.set_failure_sink(failed.clone());
    guard.disarm();
    debug!("Decoder ready for library track {id}");
    Ok((AnySource::Online(decoder, failed, audio), PathBuf::new()))
}

async fn open_service_stream(remote: RemoteAudioSource) -> Result<(AnySource, PathBuf)> {
    let size = remote.size;
    let guard = remote.cancellation.clone().drop_guard();
    let failed = remote.failure_reason;
    match remote.request.prepare().await? {
        AudioSourceMode::Buffered { bytes, note } => {
            let size = u64::try_from(bytes.len()).ok();
            // Shared, not copied, with the audio kept for other readers.
            let bytes = Bytes::from(bytes);
            let audio = StreamAudio::buffered(bytes.clone(), Some(remote.extension.clone()));
            let mut decoder = probe_decoder(
                Cursor::new(bytes),
                Some(remote.extension),
                size,
                OggLayoutMode::LazyProbe,
            )
            .await?;
            decoder.set_failure_sink(failed.clone());
            guard.disarm();
            return Ok((
                AnySource::Buffered(decoder, note, failed, audio),
                PathBuf::new(),
            ));
        }
        AudioSourceMode::Ranged => {}
    }
    let (storage, provider) = AudioStorage::new();
    let reader = match create_stream_with_authorizer_in(remote.request, &remote.url, provider).await
    {
        Ok(reader) => reader,
        Err(error) => {
            let reason = failed.lock().ok().and_then(|reason| *reason);
            return Err(match reason {
                Some(UnavailableReason::AccessRevoked) => {
                    anyhow!(RemoteAudioError::AccessRevoked)
                }
                Some(UnavailableReason::CredentialsRejected) => {
                    anyhow!(RemoteAudioError::CredentialsRejected)
                }
                Some(UnavailableReason::Unreadable | UnavailableReason::TrackGone) => {
                    anyhow!(RemoteAudioError::TrackGone)
                }
                _ => error,
            });
        }
    };
    let audio = storage.audio(&reader, failed.clone(), Some(remote.extension.clone()));
    let reader = ManagedStream::new_with_failure(reader, remote.cancellation, failed.clone());
    let mut decoder = probe_decoder(
        reader,
        Some(remote.extension),
        (size != 0).then_some(size),
        OggLayoutMode::AssumeChained,
    )
    .await?;
    decoder.set_failure_sink(failed.clone());
    guard.disarm();
    Ok((AnySource::Online(decoder, failed, audio), PathBuf::new()))
}

/// What a load brings: audio this player decodes, a track that a platform host plays,
/// or a remote track whose open was deferred for a paused startup restore.
#[derive(Debug)]
pub enum LoadedSource {
    Audio(AnySource),
    Hosted(HostedTrack),
    Deferred,
}

impl From<AnySource> for LoadedSource {
    fn from(source: AnySource) -> Self {
        Self::Audio(source)
    }
}

// The id under which `host` plays `item`, if it does. A track the resolver fails on, or takes
// too long with, counts as one that `host` does not play.
async fn hosted_by(
    resolver: &Arc<dyn PlaybackSourceResolver>,
    item: &PlayingItem,
    host: &str,
) -> Option<HostedTrack> {
    let PlayingItem::LibraryTrack { library_id, track } = item else {
        return None;
    };
    let target = async {
        match resolver
            .resolve_track(library_id.to_string(), track.clone())
            .await?
        {
            LibraryTrackKey::Service(track) => resolver
                .resolve_service(ServiceItem {
                    library_id: *library_id,
                    track,
                })
                .await
                .map(Some),
            LibraryTrackKey::Rune(_) => Ok(None),
        }
    };
    match tokio::time::timeout(HOST_NEXT_TIMEOUT, target).await {
        Ok(Ok(Some(ServiceTarget::Hosted(track)))) if track.host == host => Some(track),
        // A stream that is not opened is not watched either.
        Ok(Ok(Some(ServiceTarget::Stream(remote)))) => {
            remote.cancellation.cancel();
            None
        }
        Ok(Ok(Some(ServiceTarget::LocalFile(_)))) => None,
        Ok(Ok(_)) => None,
        Ok(Err(error)) => {
            debug!("Could not tell whether host {host} plays {item}: {error:?}");
            None
        }
        Err(_) => {
            warn!("Finding out whether host {host} plays {item} took too long");
            None
        }
    }
}

impl Debug for AnySource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AnySource::Local(_, _) => f.debug_struct("AnySource::Local").finish(),
            AnySource::Online(..) => f.debug_struct("AnySource::Online").finish(),
            AnySource::Buffered(_, note, ..) => {
                f.debug_tuple("AnySource::Buffered").field(note).finish()
            }
        }
    }
}

impl Iterator for AnySource {
    type Item = Sample;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            AnySource::Local(s, _) => s.next(),
            AnySource::Online(s, ..) => s.next(),
            AnySource::Buffered(s, ..) => s.next(),
        }
    }
}

impl Source for AnySource {
    fn current_span_len(&self) -> Option<usize> {
        match self {
            AnySource::Local(s, _) => s.current_span_len(),
            AnySource::Online(s, ..) => s.current_span_len(),
            AnySource::Buffered(s, ..) => s.current_span_len(),
        }
    }

    fn channels(&self) -> ChannelCount {
        match self {
            AnySource::Local(s, _) => s.channels(),
            AnySource::Online(s, ..) => s.channels(),
            AnySource::Buffered(s, ..) => s.channels(),
        }
    }

    fn sample_rate(&self) -> SampleRate {
        match self {
            AnySource::Local(s, _) => s.sample_rate(),
            AnySource::Online(s, ..) => s.sample_rate(),
            AnySource::Buffered(s, ..) => s.sample_rate(),
        }
    }

    fn total_duration(&self) -> Option<Duration> {
        match self {
            AnySource::Local(s, _) => s.total_duration(),
            AnySource::Online(s, ..) => s.total_duration(),
            AnySource::Buffered(s, ..) => s.total_duration(),
        }
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        match self {
            AnySource::Local(s, _) => s.try_seek(pos),
            AnySource::Online(s, ..) => s.try_seek(pos),
            AnySource::Buffered(s, ..) => s.try_seek(pos),
        }
    }
}

impl AnySource {
    fn stream_failure(&self) -> Option<Arc<Mutex<Option<UnavailableReason>>>> {
        match self {
            AnySource::Local(_, failed) => failed.clone(),
            AnySource::Online(_, failed, _) => Some(failed.clone()),
            AnySource::Buffered(_, _, failed, _) => Some(failed.clone()),
        }
    }

    /// What the source keeps of its audio for readers other than the player: a stream's.
    fn stream_audio(&self) -> Option<&StreamAudio> {
        match self {
            AnySource::Local(..) => None,
            AnySource::Online(_, _, audio) => audio.as_ref(),
            AnySource::Buffered(_, _, _, audio) => Some(audio),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackMode {
    Sequential,
    RepeatOne,
    RepeatAll,
    Shuffle,
}

#[derive(Debug)]
pub enum PlayerCommand {
    WithCompletion {
        command: Box<PlayerCommand>,
        response: oneshot::Sender<result::Result<(), PlayerCommandError>>,
    },
    Restore {
        tracks: Vec<(PlayingItem, PlaybackSource)>,
        index: Option<usize>,
        position: Duration,
        mode: PlaybackMode,
    },
    RestoreTagged {
        entries: Vec<QueueEntry>,
        index: Option<usize>,
        position: Duration,
        mode: PlaybackMode,
        /// The revision the persisted queue carries: restore is no edit, so it does not bump,
        /// but the snapshots of the restored queue must pair with the revision edits continue
        /// from.
        revision: u64,
    },
    Load {
        index: usize,
    },
    LoadAtPosition {
        index: usize,
        position: Duration,
        play: bool,
    },
    LoadComplete {
        generation: u64,
        result: Box<Result<LoadedSource>>,
        item: PlayingItem,
        original_item: PlayingItem,
        path: PathBuf,
    },
    Play,
    Pause,
    /// Pauses, and answers what the pause stopped.
    PauseReporting {
        response: oneshot::Sender<PausedPlayback>,
    },
    Stop,
    Next,
    Previous,
    Switch(usize),
    Seek(f64),
    AddToPlaylist {
        tracks: Vec<(PlayingItem, PlaybackSource)>,
        mode: AddMode,
        revision: Option<u64>,
    },
    EditPlaylist(PlaylistEdit, Option<u64>),
    HandoffLoad {
        tracks: Vec<(PlayingItem, PlaybackSource)>,
        block: HandoffBlockId,
        start_index: Option<usize>,
        position: Duration,
        play: bool,
        playback_mode: Option<PlaybackMode>,
        origin: Option<PlaybackOrigin>,
        replace_blocks: Vec<HandoffBlockId>,
        revision: Option<u64>,
        response: oneshot::Sender<HandoffLoadResult>,
    },
    TakeBackBlock {
        block: HandoffBlockId,
        interrupted: InterruptedItem,
        revision: Option<u64>,
        resume: bool,
        response: oneshot::Sender<Option<TakeBackBlockResult>>,
    },
    ClearHandoffBlocks {
        revision: Option<u64>,
        response: oneshot::Sender<ClearHandoffBlocksResult>,
    },
    RemoveFromPlaylist {
        index: usize,
        revision: Option<u64>,
    },
    ClearPlaylist {
        revision: Option<u64>,
    },
    MovePlayListItem {
        old_index: usize,
        new_index: usize,
        revision: Option<u64>,
    },
    SetPlaybackMode(PlaybackMode),
    SetVolume(f32),
    SetRealtimeFFTEnabled(bool),
    // The host whose tracks are captured for the visualizer and the spectrum, or none.
    #[cfg(any(test, target_os = "macos"))]
    SetHostedCapture {
        host: Option<String>,
        ask_permission: bool,
    },
    SetAdaptiveSwitchingEnabled(bool),
    SetMixWithOthers(bool),
    SetLowPowerProgress(bool),
    StatusAfterPending(oneshot::Sender<PlayerStatus>),
    Output(OutputEvent),
    Hosted(HostEvent),
    // Whether the host of the current track plays the track after the last one it holds, as
    // asked in `request`.
    HostRunResolved {
        request: u64,
        track: Option<HostedTrack>,
    },
}

impl PlayerCommand {
    /// The revision the session editing the queue gave this command, for the commands that can
    /// change the queue. The player stamps it where the command is applied, so that the playlist
    /// snapshot the edit produces carries the revision that edit bumped.
    fn queue_tag(&self) -> Option<u64> {
        match self {
            PlayerCommand::AddToPlaylist { revision, .. }
            | PlayerCommand::EditPlaylist(_, revision)
            | PlayerCommand::HandoffLoad { revision, .. }
            | PlayerCommand::TakeBackBlock { revision, .. }
            | PlayerCommand::ClearHandoffBlocks { revision, .. }
            | PlayerCommand::RemoveFromPlaylist { revision, .. }
            | PlayerCommand::ClearPlaylist { revision }
            | PlayerCommand::MovePlayListItem { revision, .. } => *revision,
            _ => None,
        }
    }

    /// Tags the queue edit this command makes, for the commands that can change the queue.
    pub(crate) fn tag_queue_edit(&mut self, tag: u64) {
        match self {
            PlayerCommand::AddToPlaylist { revision, .. }
            | PlayerCommand::HandoffLoad { revision, .. }
            | PlayerCommand::TakeBackBlock { revision, .. }
            | PlayerCommand::ClearHandoffBlocks { revision, .. }
            | PlayerCommand::RemoveFromPlaylist { revision, .. }
            | PlayerCommand::ClearPlaylist { revision }
            | PlayerCommand::MovePlayListItem { revision, .. } => *revision = Some(tag),
            PlayerCommand::EditPlaylist(_, revision) => *revision = Some(tag),
            _ => {}
        }
    }
}

/// What happened to this device's audio output. The player decides from its own state whether to
/// pause, resume or open the output again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputEvent {
    /// Something else took over the output, such as a call or an alarm, and the current stream
    /// stopped.
    Interrupted,
    /// The output is free again after an interruption. `resume` says whether playback that the
    /// interruption paused should go on.
    InterruptionEnded { resume: bool },
    /// The device that was playing went away, such as headphones that were unplugged or turned
    /// off.
    DeviceLost,
    /// A new device became available and the output moves to it, such as headphones that were
    /// plugged in.
    DeviceAdded,
}

#[derive(Debug)]
pub enum PlayerEvent {
    StatusAfterPending(oneshot::Sender<PlayerStatus>),
    Unavailable(PlayingItem, UnavailableReason),
    UnavailableCleared(Option<PlayingItem>),
    Stopped,
    Loaded {
        item: PlayingItem,
        index: usize,
        path: PathBuf,
        playback_mode: PlaybackMode,
        position: Duration,
    },
    Playing {
        item: PlayingItem,
        index: usize,
        path: PathBuf,
        playback_mode: PlaybackMode,
        position: Duration,
    },
    Paused {
        item: PlayingItem,
        index: usize,
        path: PathBuf,
        playback_mode: PlaybackMode,
        position: Duration,
    },
    EndOfPlaylist,
    EndOfTrack {
        item: PlayingItem,
        index: usize,
        path: PathBuf,
        playback_mode: PlaybackMode,
        listened: Duration,
        started_at: Option<SystemTime>,
    },
    TrackEnded(TrackEndedEvent),
    Error {
        item: PlayingItem,
        index: usize,
        path: PathBuf,
        error: String,
    },
    Progress {
        item: Option<PlayingItem>,
        index: Option<usize>,
        path: Option<PathBuf>,
        position: Duration,
        playback_mode: PlaybackMode,
        ready: bool,
        // The current track is a platform host's, which is to play but does not move on yet,
        // as its host said: `position` stands still.
        buffering: bool,
    },
    VolumeUpdate(f32),
    // The host that plays the current track, from when a hosted track becomes current until no
    // hosted track is.
    HostedChanged(Option<String>),
    // Whether a host's platform player shows itself in the system's media controls, as the host
    // said when it started, each time that changes. A host that says nothing of it does.
    HostMediaControls {
        host: String,
        shows_in_media_controls: bool,
    },
    // What the capture of hosted tracks does, each time that changes.
    #[cfg(any(test, target_os = "macos"))]
    HostedCaptureChanged(HostedCaptureState),
    PlaylistUpdated(Vec<PlaylistItem>, u64),
    RealtimeFFT(Vec<f32>),
    Log(InternalLog),
}

// A progress report as the player sent it.
#[derive(Debug, Clone, PartialEq)]
struct ProgressReport {
    item: Option<PlayingItem>,
    index: Option<usize>,
    path: Option<PathBuf>,
    position: Duration,
    playback_mode: PlaybackMode,
    ready: bool,
    buffering: bool,
}

#[derive(Debug, Clone)]
pub struct PlaylistItem {
    pub item: PlayingItem,
    pub source: PlaybackSource,
    pub block: Option<HandoffBlockId>,
    pub origin: Option<PlaybackOrigin>,
}

fn queue_entry(item: &PlaylistItem) -> QueueEntry {
    QueueEntry {
        item: item.item.clone(),
        block: item.block,
        origin: item.origin.clone(),
    }
}

#[derive(Debug, PartialEq)]
enum InternalPlaybackState {
    Playing,
    Paused,
    Stopped,
    Loading,
}

// The requested occurrence stays in playlist coordinates while a load is
// queued or resolving. Direct selections keep their original cursor semantics.
#[derive(Debug, Clone, Copy)]
struct LoadPosition {
    playlist_index: usize,
    mapped: bool,
}

#[derive(Debug)]
struct PendingLoad {
    position: LoadPosition,
    play: bool,
    restore_position: Option<Duration>,
    is_restore: bool,
    completions: Vec<CommandCompletion>,
}

#[derive(Debug)]
struct CommandCompletion {
    response: oneshot::Sender<result::Result<(), PlayerCommandError>>,
    requires_playing: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SeekOutcome {
    Applied,
    Deferred,
    CannotApply,
}

/// A track that finished loading, as the player keeps it once it is current.
struct LoadedTrack {
    item: PlayingItem,
    // The index the load asked for, and whether the playback mode maps it to a playlist position.
    // Next and Previous go on from it, and a reopen asks for it again.
    index: usize,
    mapped: bool,
    // Where the track stands in the playlist, which the events report.
    playlist_index: usize,
    path: PathBuf,
}

/// The current track once it was handed to a platform host, which plays it. The host contract is
/// in [`crate::hosted`].
///
/// The host's queue follows the player's play order from the current track on, a run of tracks
/// ahead: the tracks that Next goes to one after another, as long as the same host plays them,
/// up to the run limit. The host plays on through them by itself, so playback goes on while the
/// player cannot run, as in an app that the system suspended. A hand-over `set`s the current
/// track at index 0. The tracks of the run follow with an `add` each, in order, once the resolver
/// said that the host plays them; the hand-over itself never waits for that. After every command
/// the player works out the run again. When a queue edit or a change of the playback mode changed
/// it, the host loses the tracks it holds from the first one that no longer follows on, at once
/// and from the tail, and gets the tracks that follow now with an `add` each once they are known.
/// The current track plays on throughout.
///
/// At the end of the current track the host moves on to the next one by itself, without a gap,
/// and reports a status one index higher with that track's id. The player then counts the current
/// track as played through and makes the next one current where Next would have gone, without a
/// new hand-over. A host that could not report for a while reports a status several indexes
/// higher, and the tracks between count as played through too. A report at a higher index with
/// an id that the player does not hold there, or while the player holds nothing there, is about a
/// track the player had taken out of the host's queue as the host moved on to it: the current
/// track counts as played through just the same, and the track that comes next loads and is
/// handed over anew, which replaces the host's queue.
///
/// Entries before the current one stay in the host's queue until the next `set`, and only the
/// last entry is ever removed, so a host index names the same track until then. The current track
/// stands at `index`, and the tracks of the run that the host holds at the indexes after it.
///
/// Next, while the host holds the track that Next goes to, is a `skip` to it. Previous, Switch
/// and any other load hand the track they bring over with a new `set`, as does Next to anything
/// else. A seek is a `skip` within the current track, and leaves the run where it is.
struct HostedPlayback {
    track: HostedTrack,
    // Where the current track stands in the host's queue.
    index: u32,
    // The batch that gave the host the current track: the `set`, or the `add` that queued it as
    // the next one. An end or a failure counts from it on, up to the latest batch.
    since_revision: u64,
    // The latest batch that told the host to play the track it has. One that hands the tracks over
    // again counts as `since_revision`.
    #[cfg(any(test, target_os = "macos"))]
    start_revision: u64,
    // The latest batch that moved the host: one that changed which entry is current, where it
    // stands or whether it plays. A status from before it may undo what it did, so a status
    // counts from it on. Batches that only add or remove the next entry or set the gain move
    // nothing, so that a volume drag or a queue edit does not make the host's reports stale.
    status_revision: u64,
    latest_revision: u64,
    run: HostRun,
    playing: bool,
    // Where the track stood when the host last reported, or when it was last told to move, and
    // when that was.
    position: Duration,
    reported_at: Instant,
    // The host's last status said that the track is told to play but does not move on yet.
    buffering: bool,
    // When the host was last told to play the track, and when it last reported on it since it
    // was handed over.
    started_at: Instant,
    heard_at: Option<Instant>,
    // The host reported on the track since it was last told to start it.
    started: bool,
    // The host lost the track once and was given it again.
    recovered: bool,
    ended: bool,
}

/// The tracks after the current hosted one in play order, as far as its host is concerned: those
/// it holds, in the order it plays them, and what is known of the track after the last of them.
#[derive(Default)]
struct HostRun {
    // The host holds these right after the current track, at the indexes that follow it.
    queued: Vec<QueuedTrack>,
    tail: RunTail,
}

/// A track that the host holds after the current one, given to it in `revision`.
struct QueuedTrack {
    item: PlayingItem,
    track: HostedTrack,
    revision: u64,
}

/// The track after the last one that the host holds in advance.
#[derive(Default)]
enum RunTail {
    /// No more tracks are wanted: none follows that the host could be given, as the playlist
    /// ends, the playback mode is repeat-one, or the next track is of another library or marked
    /// unavailable, or the run is as long as it may be.
    #[default]
    Nothing,
    /// The resolver is asked whether the host plays `item`. `request` tells its answer from the
    /// answers to earlier questions, and the lookup stops when this is dropped.
    Resolving {
        request: u64,
        item: PlayingItem,
        _lookup: Lookup,
    },
    /// `item` follows, but the host does not get it in advance, and the run ends before it:
    /// another player plays it, the resolver could not tell in time, or the host failed it. It is
    /// loaded as usual once it is current.
    Declined { item: PlayingItem },
}

impl HostRun {
    // How many of the tracks at the start of the run the host held as of `revision`: an event the
    // host sent then cannot be about a track given to it in a later batch, as one that replaced
    // a track it had played on into.
    fn held_at(&self, revision: u64) -> usize {
        self.queued
            .iter()
            .take_while(|queued| queued.revision <= revision)
            .count()
    }

    // Takes the tracks from `offset` on out of the run, and returns the batch that takes them out
    // of the host's queue, where the current track stands at `current`. The host only ever loses
    // its last entry, so they go from the tail. What follows the run is no longer known.
    fn cut_from(&mut self, offset: usize, current: u32) -> Vec<HostAction> {
        let stale = (offset..self.queued.len())
            .rev()
            .map(|position| HostAction::Remove {
                index: host_index(current, position + 1),
            })
            .collect();
        self.queued.truncate(offset);
        self.tail = RunTail::Nothing;
        stale
    }
}

impl RunTail {
    fn item(&self) -> Option<&PlayingItem> {
        match self {
            Self::Nothing => None,
            Self::Resolving { item, .. } | Self::Declined { item } => Some(item),
        }
    }
}

// The host index of the entry `offset` places after the one at `index`.
fn host_index(index: u32, offset: usize) -> u32 {
    index.saturating_add(u32::try_from(offset).unwrap_or(u32::MAX))
}

/// A lookup of the next track, which stops once nothing waits for its answer.
struct Lookup(tokio::task::JoinHandle<()>);

impl Drop for Lookup {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl HostedPlayback {
    // Where the track stands now: it moves on from the last report while it plays, unless the
    // host said that it buffers.
    fn position(&self) -> Duration {
        if self.playing && !self.buffering {
            self.position + self.reported_at.elapsed()
        } else {
            self.position
        }
    }

    // The track stands at `position` now. Whether it buffers there is for the host's next status
    // to say.
    fn report(&mut self, position: Duration, playing: bool) {
        self.position = position;
        self.playing = playing;
        self.reported_at = Instant::now();
        self.buffering = false;
    }

    // Whether an end or a failure that the host reported in `revision` for the entry at `index`
    // is about the current track.
    fn is_current(&self, revision: u64, index: u32) -> bool {
        index == self.index && (self.since_revision..=self.latest_revision).contains(&revision)
    }

    // Whether `actions` move the host: change which entry is current, where it stands or
    // whether it plays.
    fn moves(actions: &[HostAction]) -> bool {
        actions.iter().any(|action| {
            !matches!(
                action,
                HostAction::Add { .. } | HostAction::Remove { .. } | HostAction::SetGain { .. }
            )
        })
    }
}

fn offset_ms(position: Duration) -> u64 {
    u64::try_from(position.as_millis()).unwrap_or(u64::MAX)
}

/// The place a seek asks for, in seconds. A place before the start is the start, and a value
/// that names no place, such as NaN or infinity, is none.
fn adjusted_position(
    health: Option<&crate::buffered_source::BufferHealth>,
    read_sink_pos: impl FnOnce() -> Duration,
    last_reported: Option<Duration>,
    monotonic: bool,
) -> Duration {
    let Some(health) = health else {
        return read_sink_pos();
    };
    if health.is_buffering()
        && let Some(frozen) = last_reported
    {
        return frozen;
    }
    // Read underrun duration before sink position so a concurrent audio callback cannot advance
    // the sink ahead of the observed underrun counter and produce backward jitter.
    let underrun = health.underrun_duration();
    let raw = read_sink_pos();
    let adjusted = raw.saturating_sub(underrun);
    match last_reported {
        Some(prev) if monotonic && adjusted < prev => prev,
        _ => adjusted,
    }
}

fn adjusted_sink_position(
    sink: &Player,
    health: Option<&crate::buffered_source::BufferHealth>,
    last_reported: Option<Duration>,
    monotonic: bool,
) -> Duration {
    adjusted_position(health, || sink.get_pos(), last_reported, monotonic)
}

fn seek_position(seconds: f64) -> Option<Duration> {
    if seconds.is_nan() {
        return None;
    }
    Duration::try_from_secs_f64(seconds.max(0.0)).ok()
}

fn try_new_sink(stream: &RuneOutputStreamHandle) -> Result<Player, PlayError> {
    let (sink, queue_rx) = Player::new();
    stream.play_raw(queue_rx)?;
    Ok(sink)
}

/// A failure the player reports to the application log: what failed, why, and whether a request
/// was already answered with this failure. When no request was, the hub tells the user, since
/// nothing else does.
#[derive(Debug, Clone)]
pub struct InternalLog {
    pub domain: String,
    pub error: String,
    /// The track whose playback failed, when the failure names one: after it stops the player,
    /// the player's status no longer names it.
    pub item: Option<PlayingItem>,
    /// The typed reason the queue was given, for the user-facing failure report.
    pub failure: Option<UnavailableReason>,
    /// Whether the answer of a pending request already carried this failure to its requester.
    pub answered: bool,
    /// Whether the failure of one track advances playback to another, continuing the chain that
    /// tells the user once. A chain continuation is already told by the failure that started it:
    /// one user-facing failure report per track skipped would bury the one that matters.
    pub chain_continuation: bool,
}

pub(crate) struct PlayerInternal {
    commands: mpsc::UnboundedReceiver<PlayerCommand>,
    commands_sender: mpsc::UnboundedSender<PlayerCommand>,
    event_sender: mpsc::UnboundedSender<PlayerEvent>,
    fsio: Arc<FsIo>,
    source_resolver: Arc<RwLock<Option<Arc<dyn PlaybackSourceResolver>>>>,
    realtime_fft: RealTimeFFT,
    pcm_tap: Arc<PcmTap>,
    /// The audio of the streamed tracks the player plays, for readers other than the player.
    stream_audios: Arc<StreamAudios>,
    playlist: Vec<PlaylistItem>,
    // Playlist positions of the occurrences interrupted by live handoff blocks.
    interrupted_occurrences: HashMap<HandoffBlockId, usize>,
    current_item: Option<PlayingItem>,
    current_track_index: Option<usize>,
    // Whether `current_track_index` is an index the playback mode maps to a playlist position, as
    // Next, Previous and Load ask for, or a playlist position itself, as Switch and Restore ask
    // for.
    current_track_mapped: bool,
    current_track_path: Option<PathBuf>,
    active_stream_failure: Option<Arc<Mutex<Option<UnavailableReason>>>>,
    active_buffer_health: Option<crate::buffered_source::BufferHealth>,
    last_reported_position: std::cell::Cell<Option<Duration>>,
    sink: Option<Player>,
    _stream: Option<RuneOutputStream>,
    output_handle: Option<RuneOutputStreamHandle>,
    state: InternalPlaybackState,
    pending_load: Option<PendingLoad>,
    active_load_completions: Vec<CommandCompletion>,
    current_completion: Option<CommandCompletion>,
    // The playlist position of the track that is loading.
    loading_position: Option<LoadPosition>,
    load_generation: u64,
    // Whether the load in flight starts playing when it completes. Play and Pause change it
    // while the track is still loading.
    play_when_loaded: bool,
    // Whether the load in flight originated from a startup Restore command.
    // Restore loads defer remote opens when paused and degrade silently on failure.
    active_load_is_restore: bool,
    debounce_timer: Option<Instant>,
    cancellation_token: CancellationToken,
    playback_mode: PlaybackMode,
    playback_strategy: Box<dyn PlaybackStrategy>,
    volume: f32,
    stream_error_sender: mpsc::UnboundedSender<(u64, cpal::Error)>,
    stream_error_receiver: mpsc::UnboundedReceiver<(u64, cpal::Error)>,
    // The number of the output that opened last, which `_stream` holds while it is open. Each
    // output reports its errors with its own number, since a stream that failed can go on
    // reporting long after another output replaced it.
    output_generation: u64,
    adaptive_switching: bool,
    // iOS: other apps keep playing while this one does. The audio session reads it; elsewhere it
    // is only kept.
    mix_with_others: bool,
    // Where the current track starts once its output opens. Set when a load starts and taken
    // when the output opens. It stays while the track has no output that plays, so that the next
    // play opens one there: the track came up paused, no output could be opened, or a stale
    // output cannot seek.
    restore_position: Option<Duration>,
    // Where the sink goes once its stopped output runs again. A stopped output pulls no samples,
    // so the sink would wait for a seek forever, and the next play seeks once the output runs.
    pending_seek: Option<Duration>,
    // The current track has no output that can play: it came up paused and none was opened, none
    // could be opened, its stream failed or its device went away. The next play opens one where
    // the track stands.
    output_stale: bool,
    // The last progress report sent. A paused track does not send the same one again: it would
    // tell no one anything, ten times a second, and each report wakes the app.
    last_progress: Option<ProgressReport>,
    // How much of the current track actually played. Seeks move its baseline and a new track
    // starts it again.
    listen: ListenProgress,
    // The load in flight reopens the output for the current track instead of starting a new
    // listen, so the time heard before the output went away is kept.
    listen_continues: bool,
    // Duration of the currently loaded audio source (Duration::ZERO when unknown).
    current_track_duration: Duration,
    // Origin context of the currently loaded track, snapshotted from its playlist entry.
    current_track_origin: Option<PlaybackOrigin>,
    // Prevents emitting duplicate TrackEnded events when natural EOF is immediately followed
    // by next()/load()/stop().
    listen_ended_emitted: bool,
    // An interruption paused playback, so playback goes on when the interruption ends. A play,
    // or a track that starts playing, settles it first.
    resume_after_interruption: bool,
    // A failure advancing through the queue already told the user once, so the failures that
    // follow it in the same chain are chain continuations. A load that reaches its track ends
    // the chain, as does one that does not advance it.
    failure_chain_signaled: bool,
    // What the last reporting pause answered. A caller that lost the answer pauses again, and
    // a fresh answer would read the pause the first one applied instead of what it stopped, so
    // the retry answers the remembered one as long as the player has not moved since: a play,
    // a plain pause, or a stop settles it.
    last_pause_report: Option<PausedPlayback>,
    unavailable: HashMap<PlayingItem, UnavailableReason>,
    // Where outputs come from, and how they stop and start again.
    outputs: Arc<dyn Outputs>,
    host_bridge: Arc<RwLock<Option<Arc<dyn HostBridge>>>>,
    hosted: Option<HostedPlayback>,
    #[cfg(any(test, target_os = "macos"))]
    hosted_capture: HostedCapture,
    // The revision of the last batch sent to a host.
    host_revision: u64,
    // Hosts that said they cannot play, and why, until they say they can.
    hosts_unable: HashMap<String, UnavailableReason>,
    // Hosts that said their platform player does not show itself in the system's media controls,
    // until they say otherwise.
    hosts_unshown: HashSet<String>,
    // Hosts whose volume the player's volume sets.
    #[cfg(any(test, target_os = "macos"))]
    hosts_own_volume: HashSet<String>,
    // The tracks marked unavailable because their host said it cannot play, with that host, so
    // that they become available again once it can. A track leaves it once its mark goes, or
    // once another cause marks it.
    host_refused: HashMap<PlayingItem, String>,
    // The last question about a track of the host's run.
    host_run_request: u64,
    // How many tracks after the current hosted one its host holds at most: the run limit of the
    // host contract, which the host plays on through while the player cannot run, so that an
    // album goes to it whole.
    host_run_limit: usize,
    // The revision the session gave the last queue edit, set where the edit is applied so that
    // the playlist snapshot it produces carries it. Mutations without one, such as the tracks a
    // session was restored with, leave it.
    queue_revision: u64,
    // When true, progress polling slows from PROGRESS_INTERVAL (100ms) to
    // LOW_POWER_PROGRESS_INTERVAL (1s) while keeping state transitions immediate.
    low_power_progress: bool,
}

impl PlayerInternal {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        commands: mpsc::UnboundedReceiver<PlayerCommand>,
        event_sender: mpsc::UnboundedSender<PlayerEvent>,
        cancellation_token: CancellationToken,
        commands_sender: mpsc::UnboundedSender<PlayerCommand>,
        fsio: Arc<FsIo>,
        pcm_tap: Arc<PcmTap>,
        source_resolver: Arc<RwLock<Option<Arc<dyn PlaybackSourceResolver>>>>,
        outputs: Arc<dyn Outputs>,
    ) -> Self {
        let (stream_error_sender, stream_error_receiver) = mpsc::unbounded_channel();
        let realtime_fft = RealTimeFFT::new();
        realtime_fft.set_playback_active(false);
        #[cfg(any(test, target_os = "macos"))]
        let hosted_capture =
            Self::capture_with(hosted_capture::platform(), &pcm_tap, &event_sender);
        Self {
            commands,
            commands_sender,
            event_sender,
            fsio,
            source_resolver,
            playlist: Vec::new(),
            interrupted_occurrences: HashMap::new(),
            current_item: None,
            current_track_index: None,
            current_track_mapped: false,
            current_track_path: None,
            active_stream_failure: None,
            active_buffer_health: None,
            last_reported_position: std::cell::Cell::new(None),
            sink: None,
            _stream: None,
            output_handle: None,
            realtime_fft,
            state: InternalPlaybackState::Stopped,
            pending_load: None,
            active_load_completions: Vec::new(),
            current_completion: None,
            loading_position: None,
            load_generation: 0,
            play_when_loaded: false,
            active_load_is_restore: false,
            debounce_timer: None,
            cancellation_token,
            playback_mode: PlaybackMode::Sequential,
            playback_strategy: Box::new(SequentialStrategy),
            volume: 1.0,
            pcm_tap,
            stream_audios: StreamAudios::new(),
            stream_error_sender,
            stream_error_receiver,
            output_generation: 0,
            adaptive_switching: false,
            mix_with_others: false,
            restore_position: None,
            pending_seek: None,
            output_stale: false,
            last_progress: None,
            listen: ListenProgress::default(),
            listen_continues: false,
            current_track_duration: Duration::ZERO,
            current_track_origin: None,
            listen_ended_emitted: false,
            resume_after_interruption: false,
            failure_chain_signaled: false,
            last_pause_report: None,
            unavailable: HashMap::new(),
            outputs,
            host_bridge: Arc::new(RwLock::new(None)),
            hosted: None,
            #[cfg(any(test, target_os = "macos"))]
            hosted_capture,
            host_revision: 0,
            hosts_unable: HashMap::new(),
            hosts_unshown: HashSet::new(),
            #[cfg(any(test, target_os = "macos"))]
            hosts_own_volume: HashSet::new(),
            host_refused: HashMap::new(),
            host_run_request: 0,
            host_run_limit: RUN_LIMIT,
            queue_revision: 0,
            low_power_progress: false,
        }
    }

    pub fn with_host_bridge(
        mut self,
        host_bridge: Arc<RwLock<Option<Arc<dyn HostBridge>>>>,
    ) -> Self {
        self.host_bridge = host_bridge;
        self
    }

    /// Notes the audio of the streamed tracks it plays in `stream_audios`.
    pub fn with_stream_audios(mut self, stream_audios: Arc<StreamAudios>) -> Self {
        self.stream_audios = stream_audios;
        self
    }

    /// Configures an external downstream subscriber check for realtime FFT so the worker skips
    /// FFT computation and dispatch when nobody is subscribed to `Player::subscribe_realtime_fft`.
    pub fn with_realtime_fft_subscriber_check(
        mut self,
        check: Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> Self {
        let realtime_fft = RealTimeFFT::new().with_subscriber_check(check);
        realtime_fft.set_playback_active(false);
        self.realtime_fft = realtime_fft;
        self
    }

    #[cfg(any(test, target_os = "macos"))]
    fn capture_with(
        platform: Option<Box<dyn CapturePlatform>>,
        pcm_tap: &Arc<PcmTap>,
        event_sender: &mpsc::UnboundedSender<PlayerEvent>,
    ) -> HostedCapture {
        let event_sender = event_sender.clone();
        HostedCapture::new(
            platform,
            Arc::clone(pcm_tap),
            Arc::new(move |state| {
                // Nobody is left to tell once the player has ended.
                let _ = event_sender.send(PlayerEvent::HostedCaptureChanged(state));
            }),
        )
    }

    // Tells the capture what the current hosted track does. A track counts once its host reported
    // that it plays since it was told to: before that, the platform player may not have started,
    // and another app's may be the only one that plays.
    #[cfg(any(test, target_os = "macos"))]
    fn sync_hosted_capture(&mut self) {
        let sound = self
            .hosted
            .as_ref()
            .filter(|hosted| hosted.playing && !hosted.buffering && !hosted.ended && hosted.started)
            .map(|hosted| HostedSound {
                host: &hosted.track.host,
                key: &hosted.track.key,
                index: hosted.index,
                revision: hosted.since_revision,
                start: hosted.start_revision,
            });
        let wanted = self.pcm_tap.is_enabled() || self.realtime_fft.is_enabled();
        // Without a volume of its own the host plays at the system's, which is not in its sound.
        let gain = if sound.is_some_and(|sound| self.hosts_own_volume.contains(sound.host)) {
            self.volume
        } else {
            1.0
        };
        self.hosted_capture.update(sound, wanted, gain);
    }

    fn should_poll_progress(&self) -> bool {
        self.state == InternalPlaybackState::Playing
            || (self.state == InternalPlaybackState::Loading
                && (self.sink.is_some() || self.hosted.is_some()))
    }

    fn current_progress_interval(&self) -> Duration {
        if self.low_power_progress {
            LOW_POWER_PROGRESS_INTERVAL
        } else {
            PROGRESS_INTERVAL
        }
    }

    pub async fn run(&mut self) -> Result<()> {
        let mut active_progress_interval = self.current_progress_interval();
        let mut progress_interval = interval(active_progress_interval);
        // After a time that the process did not run, one report comes rather than every one that
        // was missed.
        progress_interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut last_run = Instant::now();

        let fft_receiver = self.realtime_fft.subscribe();
        let mut was_polling = self.should_poll_progress();
        let mut buffered_command: Option<PlayerCommand> = None;

        loop {
            let polling = self.should_poll_progress();
            if !was_polling && polling {
                progress_interval.reset();
            }
            was_polling = polling;
            #[cfg(any(test, target_os = "macos"))]
            self.sync_hosted_capture();
            tokio::select! {
                Some(cmd) = async {
                    if let Some(cmd) = buffered_command.take() {
                        Some(cmd)
                    } else {
                        self.commands.recv().await
                    }
                } => {
                    if self.cancellation_token.is_cancelled() {
                        debug!("Cancellation token triggered, exiting run loop");
                        self.stop()?;
                        break;
                    }

                    // After a time that the process did not run, a command can come before the
                    // tick, and must not read the hosted track's place across that time.
                    self.note_run(&mut last_run);
                    debug!("Received command: {cmd:?}");
                    let (cmd, completion) = match cmd {
                        PlayerCommand::WithCompletion { command, response } => {
                            let requires_playing = match command.as_ref() {
                                PlayerCommand::Play
                                | PlayerCommand::Next
                                | PlayerCommand::Previous
                                | PlayerCommand::Switch(_) => true,
                                PlayerCommand::LoadAtPosition { play, .. } => *play,
                                PlayerCommand::EditPlaylist(edit, _) => {
                                    edit.load.as_ref().is_some_and(|load| load.play)
                                        || (edit.load.is_none()
                                            && !edit.tracks.is_empty()
                                            && edit.placement == PlaylistPlacement::PlayNext
                                            && self.current_queue_edit_index().is_none())
                                }
                                _ => false,
                            };
                            (
                                *command,
                                Some(CommandCompletion {
                                    response,
                                    requires_playing,
                                }),
                            )
                        }
                        command => (command, None),
                    };
                    self.current_completion = completion;
                    // The session's revision travels with the command and is stamped where the
                    // command is applied, so a snapshot any emission after this point carries
                    // pairs its items with the revision of the edit that produced them. A tagged
                    // command that leaves the playlist as it is stamps nothing: its edit bumps
                    // no revision either.
                    let queue_tag = cmd.queue_tag();
                    let mut playlist_mutated = false;
                    match cmd {
                        PlayerCommand::WithCompletion { .. } => unreachable!(),
                        PlayerCommand::Restore { tracks, index, position, mode } => {
                            self.last_pause_report = None;
                            self.clear_unavailable(None)?;
                            self.add_to_playlist(tracks, AddMode::AppendToEnd);
                            self.debounce_timer = None;
                            self.send_playlist_updated()?;
                            self.set_playback_mode(mode)?;
                            self.failure_chain_signaled = false;
                            self.load_at_inner(index, false, false, Some(position), false, true)?;
                        },
                        PlayerCommand::RestoreTagged { entries, index, position, mode, revision } => {
                            self.last_pause_report = None;
                            self.queue_revision = revision;
                            self.clear_unavailable(None)?;
                            self.interrupted_occurrences.clear();
                            self.playlist = entries
                                .into_iter()
                                .map(|entry| PlaylistItem {
                                    source: PlaybackSource::from(&entry.item),
                                    item: entry.item,
                                    block: entry.block,
                                    origin: entry.origin,
                                })
                                .collect();
                            self.debounce_timer = None;
                            self.playback_strategy.on_playlist_updated(self.playlist.len(), UpdateReason::ClearPlaylist);
                            self.playback_strategy.on_playlist_updated(self.playlist.len(), UpdateReason::AddToPlaylist { mode: AddMode::AppendToEnd, index: None, count: self.playlist.len() });
                            self.send_playlist_updated()?;
                            self.set_playback_mode(mode)?;
                            self.failure_chain_signaled = false;
                            self.load_at_inner(index, false, false, Some(position), false, true)?;
                        },
                        PlayerCommand::Load { index } => {
                            self.last_pause_report = None;
                            if index < self.playlist.len() {
                                let mapped = self.get_mapped_track_index(index);
                                self.clear_unavailable(Some(self.playlist[mapped].item.clone()))?;
                            }
                            self.load(Some(index), false, true)?;
                        },
                        PlayerCommand::LoadAtPosition { index, position, play } => {
                            self.last_pause_report = None;
                            if index < self.playlist.len() {
                                self.clear_unavailable(Some(self.playlist[index].item.clone()))?;
                            }
                            self.failure_chain_signaled = false;
                            self.load_at(Some(index), play, false, Some(position))?;
                        },
                        PlayerCommand::LoadComplete { generation, result, item, original_item, path } => {
                            if generation != self.load_generation {
                                debug!("Dropping stale load completion generation {generation}; current generation is {}", self.load_generation);
                                continue;
                            }
                            let Some(position) = self.loading_position.take() else { continue };
                            let playlist_index = position.playlist_index;
                            let play = self.play_when_loaded;
                            let is_restore = mem::take(&mut self.active_load_is_restore);
                            self.state = InternalPlaybackState::Stopped;
                            if let Some(pending) = self.pending_load.take() {
                                debug!("Load completed after a newer request; starting index {}", pending.position.playlist_index);
                                self.complete_load_completions(Err(PlayerCommandError::Superseded));
                                self.active_load_completions = pending.completions;
                                let (index, mapped) = self.cursor_for_position(pending.position.playlist_index, pending.position.mapped);
                                // The pending load answers a newer request the user made, so it
                                // starts over rather than continue the chain it interrupts.
                                self.failure_chain_signaled = false;
                                self.load_at_inner(
                                    Some(index),
                                    pending.play,
                                    mapped,
                                    pending.restore_position,
                                    false,
                                    pending.is_restore,
                                )?;
                                continue;
                            }
                            let mut refused_by = None;
                            let result = match *result {
                                Ok(LoadedSource::Hosted(track)) => match self.check_host(&track) {
                                    Ok(()) => Ok(LoadedSource::Hosted(track)),
                                    Err(error) => {
                                        if self.hosts_unable.contains_key(&track.host) {
                                            refused_by = Some(track.host);
                                        }
                                        Err(error)
                                    }
                                },
                                result => result,
                            };
                            match result {
                                Ok(source) => {
                                    self.failure_chain_signaled = false;
                                    if let Some(entry) = self.playlist.get_mut(playlist_index)
                                        && entry.item == original_item && entry.item != item
                                    {
                                        entry.item = item.clone();
                                        self.schedule_playlist_update();
                                    }
                                    let start = self.restore_position.take();
                                    let (index, mapped) = self.cursor_for_position(playlist_index, position.mapped);
                                    let track = LoadedTrack { item, index, mapped, playlist_index, path };
                                    match source {
                                        LoadedSource::Hosted(hosted) if play => {
                                            self.start_hosted(hosted, track, start.unwrap_or_default())?;
                                        }
                                        LoadedSource::Deferred if play => {
                                            self.load_at_inner(
                                                Some(index),
                                                true,
                                                mapped,
                                                start,
                                                false,
                                                false,
                                            )?;
                                        }
                                        // A hosted track that comes up paused waits as a local one
                                        // does, and the first play loads it again for its host.
                                        source => {
                                            self.release_host()?;
                                            match source {
                                                LoadedSource::Audio(source) if play => self.setup_sink(source, track, start)?,
                                                _ => {
                                                    self.loaded_paused(track, start.unwrap_or_default())?;
                                                    self.complete_ready_loads();
                                                }
                                            }
                                        }
                                    }
                                }
                                Err(e) if is_restore && !play => {
                                    warn!("Failed to restore track at startup; keeping it paused without skipping: {e:?}");
                                    let start = self.restore_position.take().unwrap_or_default();
                                    let reason = UnavailableReason::classify(&e);
                                    self.event_sender.send(PlayerEvent::Log(InternalLog {
                                        domain: "playback".into(),
                                        error: format!("failed to restore the track: {e:#}"),
                                        item: Some(item.clone()),
                                        failure: Some(reason),
                                        answered: true,
                                        chain_continuation: false,
                                    }))?;
                                    if playlist_index < self.playlist.len() {
                                        let (index, mapped) = self.cursor_for_position(playlist_index, position.mapped);
                                        let track = LoadedTrack { item, index, mapped, playlist_index, path };
                                        self.release_host()?;
                                        self.loaded_paused(track, start)?;
                                    }
                                    self.complete_ready_loads();
                                }
                                Err(e) => {
                                    error!("Failed to load track: {e:?}");
                                    self.restore_position = None;
                                    let reason = UnavailableReason::classify(&e);
                                    // A library-level failure affects every track from the same
                                    // library; do not cascade across sibling tracks in that
                                    // library and poison the queue with unavailable marks.
                                    let skip_library = match &item {
                                        PlayingItem::LibraryTrack { library_id, .. }
                                            if reason == UnavailableReason::LibraryUnavailable
                                                && refused_by.is_none() =>
                                        {
                                            Some(*library_id)
                                        }
                                        _ => None,
                                    };
                                    // The failed track leaves the scan first, or a wrap of RepeatAll
                                    // or Shuffle can name it as its own successor.
                                    self.mark_unavailable(&item, reason, refused_by);
                                    // The failure of one track of a queue advances playback to
                                    // the next, so the scan answers whether playback still stops.
                                    let next = self.find_available_after_excluding_library(
                                        playlist_index,
                                        skip_library,
                                    );
                                    // Discarded completions (restore at startup) count as
                                    // unanswered: nobody waits on them, so their failure must
                                    // still reach the listeners. One chain of failures tells the
                                    // user once, at its first failure, and the failure the chain
                                    // stops at belongs to it as much as the ones it skips past.
                                    let answered = self
                                        .active_load_completions
                                        .iter()
                                        .any(|completion| !completion.response.is_closed());
                                    let chain_continuation = self.failure_chain_signaled;
                                    // Whether or not a request answer carries this failure, the
                                    // user is told: the chain is told once, by either route.
                                    self.failure_chain_signaled = next.is_some();
                                    self.event_sender.send(PlayerEvent::Log(InternalLog {
                                        domain: "playback".into(),
                                        error: format!("failed to load the track: {e:#}"),
                                        item: Some(item.clone()),
                                        failure: Some(reason),
                                        answered,
                                        chain_continuation,
                                    }))?;
                                    self.flush_playlist_update()?;
                                    self.event_sender.send(PlayerEvent::Unavailable(item, reason))?;
                                    // A chain continuation must not answer a pending request with
                                    // the failure: the chain was already told once, at its first
                                    // failure, and a request answer carrying it again is a second
                                    // user-facing report of the same chain. The request is still
                                    // answered, as playback did advance to the track it names.
                                    if chain_continuation {
                                        self.complete_load_completions(Ok(()));
                                    } else {
                                        self.complete_load_completions(Err(PlayerCommandError::SourceUnavailable));
                                    }
                                    // Advance from the failed load, including when no track has loaded yet.
                                    if let Some(next) = next { self.load_chain(Some(next), play)?; }
                                    else { self.stop()?; self.event_sender.send(PlayerEvent::EndOfPlaylist)?; }
                                }
                            }
                        },
                        PlayerCommand::Play => {
                            // A play asked for during an interruption settles it: a late end of
                            // the interruption must not start playback again on its own.
                            self.resume_after_interruption = false;
                            self.last_pause_report = None;
                            let was_loading = self.state == InternalPlaybackState::Loading;
                            self.play()?;
                            if was_loading {
                                self.attach_current_to_active_load();
                            }
                        },
                        PlayerCommand::Pause => {
                            // A pause asked for during an interruption holds after it ends.
                            self.resume_after_interruption = false;
                            self.last_pause_report = None;
                            self.pause()?;
                        },
                        PlayerCommand::PauseReporting { response } => {
                            // A retry of a reporting pause whose answer was lost finds the
                            // player already paused by the first one, so it answers what the
                            // first reported while nothing has moved since. Any other pause
                            // reads the state fresh.
                            let fresh = if self.plays_or_starts_playing() {
                                PausedPlayback::Playing
                            } else {
                                PausedPlayback::NotPlaying
                            };
                            let paused = match (fresh, self.last_pause_report) {
                                (PausedPlayback::NotPlaying, Some(remembered)) => remembered,
                                _ => fresh,
                            };
                            self.resume_after_interruption = false;
                            self.pause()?;
                            self.last_pause_report = Some(paused);
                            let _ = response.send(paused);
                        },
                        PlayerCommand::Stop => {
                            self.last_pause_report = None;
                            self.stop()?
                        },
                        PlayerCommand::Next => {
                            self.last_pause_report = None;
                            self.next()?
                        },
                        PlayerCommand::Previous => {
                            self.last_pause_report = None;
                            self.previous()?
                        },
                        PlayerCommand::Switch(index) => {
                            self.last_pause_report = None;
                            if index >= self.playlist.len() {
                                self.complete_current(Err(PlayerCommandError::CannotApply));
                            } else {
                                self.switch(index)?;
                            }
                        }
                        PlayerCommand::Seek(mut position) => {
                            let mut extra_completions = Vec::new();
                            while let Ok(next) = self.commands.try_recv() {
                                match next {
                                    PlayerCommand::Seek(next_pos) => position = next_pos,
                                    PlayerCommand::WithCompletion { command, response }
                                        if matches!(command.as_ref(), PlayerCommand::Seek(_)) =>
                                    {
                                        if let PlayerCommand::Seek(next_pos) = *command {
                                            position = next_pos;
                                        }
                                        extra_completions.push(CommandCompletion {
                                            response,
                                            requires_playing: false,
                                        });
                                    }
                                    other => {
                                        buffered_command = Some(other);
                                        break;
                                    }
                                }
                            }
                            match self.seek(position)? {
                                SeekOutcome::Applied => {
                                    Self::complete_completions(extra_completions, Ok(()));
                                }
                                SeekOutcome::Deferred => {
                                    self.attach_current_to_active_load();
                                    self.active_load_completions.extend(extra_completions);
                                }
                                SeekOutcome::CannotApply => {
                                    self.complete_current(Err(PlayerCommandError::CannotApply));
                                    Self::complete_completions(
                                        extra_completions,
                                        Err(PlayerCommandError::CannotApply),
                                    );
                                }
                            }
                        }
                        PlayerCommand::AddToPlaylist { tracks, mode, .. } => {
                            playlist_mutated = !tracks.is_empty();
                            self.add_to_playlist(tracks, mode);
                        },
                        PlayerCommand::EditPlaylist(edit, _) => {
                            let add_mode = match edit.placement {
                                PlaylistPlacement::Replace | PlaylistPlacement::AppendToEnd => {
                                    AddMode::AppendToEnd
                                }
                                PlaylistPlacement::PlayNext => AddMode::PlayNext,
                            };
                            let had_items = !self.playlist.is_empty();
                            let insertion = match edit.placement {
                                PlaylistPlacement::Replace => {
                                    self.clear_playlist()?;
                                    0
                                }
                                PlaylistPlacement::AppendToEnd => self.playlist.len(),
                                PlaylistPlacement::PlayNext => self.current_queue_edit_index()
                                    .map_or(self.playlist.len(), |index| index + 1),
                            };
                            let added = !edit.tracks.is_empty();
                            playlist_mutated =
                                (edit.placement == PlaylistPlacement::Replace && had_items) || added;
                            if added {
                                self.add_to_playlist_tagged_with_origins(
                                    edit.tracks,
                                    add_mode,
                                    edit.block,
                                    edit.origin,
                                    edit.item_origins,
                                );
                            }
                            if let Some(mode) = edit.playback_mode {
                                self.set_playback_mode(mode)?;
                            }
                            let mut started = false;
                            if let Some(load) = edit.load {
                                self.failure_chain_signaled = false;
                                // An edit that loads takes playback over, paused or playing, as
                                // a session handed back does, so the report an older handoff
                                // left must not answer a pause that follows.
                                self.last_pause_report = None;
                                self.load_at(
                                    Some(insertion + load.start_index),
                                    load.play,
                                    false,
                                    Some(load.position),
                                )?;
                                started = load.play;
                            } else if added
                                && edit.placement == PlaylistPlacement::PlayNext
                                && self.current_queue_edit_index().is_none()
                            {
                                self.failure_chain_signaled = false;
                                self.last_pause_report = None;
                                self.load_at(Some(insertion), true, false, Some(Duration::ZERO))?;
                                started = true;
                            }
                            if let Some(report) = edit.started_playback {
                                let _ = report.send(started);
                            }
                        },
                        PlayerCommand::HandoffLoad { tracks, block, start_index, position, play, playback_mode, origin, replace_blocks, response, .. } => {
                            // A session handed back replaces what an older handoff of this
                            // player stopped, paused or playing, so the report it left must
                            // not answer a pause that follows.
                            self.last_pause_report = None;
                            let interrupted = self.interrupted_item();
                            let mut replaced_cursor_block: Option<HandoffBlockId> = None;
                            let mut replaced_active_block: Option<HandoffBlockId> = None;
                            let mut restored_occurrence: Option<usize> = None;
                            let mut had_replaced_blocks = false;
                            if !replace_blocks.is_empty() {
                                let replace_set = replace_blocks.iter().copied().collect::<HashSet<_>>();
                                let indices = self
                                    .playlist
                                    .iter()
                                    .enumerate()
                                    .filter_map(|(index, item)| {
                                        item.block
                                            .filter(|id| replace_set.contains(id))
                                            .map(|_| index)
                                    })
                                    .collect::<Vec<_>>();
                                if !indices.is_empty() {
                                    had_replaced_blocks = true;
                                    let current_position = self.resolved_current_position();
                                    let cursor_block = self
                                        .current_playlist_index()
                                        .or(current_position)
                                        .and_then(|index| self.playlist.get(index))
                                        .and_then(|item| item.block)
                                        .filter(|id| replace_set.contains(id));
                                    replaced_cursor_block = cursor_block;
                                    replaced_active_block = cursor_block.filter(|_| {
                                        (self.state != InternalPlaybackState::Stopped
                                            || self.output_stale)
                                            && self.current_item.is_some()
                                    });
                                    let removed_entries = self
                                        .playlist
                                        .iter()
                                        .filter(|item| {
                                            item.block.is_some_and(|id| replace_set.contains(&id))
                                        })
                                        .map(queue_entry)
                                        .collect::<Vec<_>>();
                                    let mut removed_occurrences = HashMap::new();
                                    for id in &replace_set {
                                        if let Some(pos) = self.interrupted_occurrences.remove(id) {
                                            removed_occurrences.insert(*id, pos);
                                        }
                                    }
                                    let relocate = |position: usize| {
                                        let removed_before =
                                            indices.partition_point(|&removed| removed < position);
                                        (indices.get(removed_before) != Some(&position))
                                            .then_some(position - removed_before)
                                    };
                                    restored_occurrence = cursor_block
                                        .and_then(|id| removed_occurrences.get(&id).copied())
                                        .and_then(relocate);
                                    self.playlist.retain(|item| {
                                        !item.block.is_some_and(|id| replace_set.contains(&id))
                                    });
                                    self.stamp_queue_revision(queue_tag);
                                    for entry in &removed_entries {
                                        self.clear_unavailable(Some(entry.item.clone()))?;
                                    }
                                    self.playback_strategy.on_playlist_updated(
                                        self.playlist.len(),
                                        UpdateReason::RemoveFromPlaylist { index: indices[0] },
                                    );
                                    if self.playlist.is_empty() {
                                        self.current_track_index = None;
                                        self.current_track_mapped = false;
                                    } else if cursor_block.is_some() {
                                        self.relocate_queue_positions(None, true, relocate);
                                        self.current_track_index = restored_occurrence;
                                        self.current_track_mapped = false;
                                    } else {
                                        self.relocate_queue_positions(current_position, true, relocate);
                                    }
                                } else {
                                    for id in &replace_set {
                                        self.interrupted_occurrences.remove(id);
                                    }
                                }
                            }
                            let insertion = if replaced_cursor_block.is_some() {
                                if let Some(pos) = restored_occurrence
                                    && !tracks.is_empty()
                                {
                                    self.interrupted_occurrences.insert(block, pos);
                                }
                                let insert_at = restored_occurrence.map_or(self.playlist.len(), |pos| pos + 1);
                                let count = tracks.len();
                                if count > 0 {
                                    let current_position = restored_occurrence;
                                    let items = tracks.into_iter().map(|track| PlaylistItem {
                                        item: track.0,
                                        source: track.1,
                                        block: Some(block),
                                        origin: origin.clone(),
                                    });
                                    self.playlist.splice(insert_at..insert_at, items);
                                    self.playback_strategy.on_playlist_updated(
                                        self.playlist.len(),
                                        UpdateReason::AddToPlaylist {
                                            mode: AddMode::PlayNext,
                                            index: Some(insert_at),
                                            count,
                                        },
                                    );
                                    self.adjust_positions_after_splice(
                                        current_position,
                                        insert_at..insert_at,
                                        count,
                                    );
                                    self.schedule_playlist_update();
                                    playlist_mutated = true;
                                } else if had_replaced_blocks {
                                    self.schedule_playlist_update();
                                    playlist_mutated = true;
                                }
                                insert_at
                            } else {
                                // Stop can retain a local cursor for Next without a current item.
                                // Track that occurrence through queue edits too.
                                if !tracks.is_empty()
                                    && let Some(index) = self.resolved_current_position()
                                    && self.current_item.as_ref().is_none_or(|item| &self.playlist[index].item == item)
                                {
                                    self.interrupted_occurrences.insert(block, index);
                                }
                                let current_index = self.current_queue_edit_index()
                                    .and_then(|_| self.current_playlist_index());
                                let insertion = current_index.map_or(self.playlist.len(), |index| index + 1);
                                if let Some(index) = current_index {
                                    self.current_track_index = Some(index);
                                    self.current_track_mapped = false;
                                }
                                playlist_mutated = had_replaced_blocks || !tracks.is_empty();
                                self.add_to_playlist_tagged_with_origin(tracks, AddMode::PlayNext, Some(block), origin);
                                if had_replaced_blocks {
                                    self.schedule_playlist_update();
                                }
                                insertion
                            };
                            if let Some(mode) = playback_mode {
                                self.set_playback_mode(mode)?;
                            }
                            if let Some(start_index) = start_index {
                                self.failure_chain_signaled = false;
                                self.load_at(Some(insertion + start_index), play, false, Some(position))?;
                            } else if replaced_cursor_block.is_some() {
                                self.stop()?;
                                if self.playlist.is_empty() {
                                    self.current_track_index = None;
                                } else {
                                    self.current_track_index = restored_occurrence;
                                }
                                self.current_track_mapped = false;
                            }
                            let _ = response.send(HandoffLoadResult {
                                interrupted,
                                items: self.playlist.iter().map(queue_entry).collect(),
                                replaced_active_block,
                            });
                        },
                        PlayerCommand::TakeBackBlock { block, interrupted, resume, response, .. } => {
                            self.last_pause_report = None;
                            if !self.playlist.iter().any(|item| item.block == Some(block)) {
                                let _ = response.send(None);
                                continue;
                            }
                            let current_index = self.current_playlist_index();
                            let was_playing = self.plays_or_starts_playing();
                            let cursor_in_block = current_index
                                .and_then(|index| self.playlist.get(index))
                                .is_some_and(|item| item.block == Some(block));
                            let was_inside = cursor_in_block
                                && self.state != InternalPlaybackState::Stopped
                                && self.current_item.is_some();
                            let block_items = self.playlist.iter()
                                .filter(|item| item.block == Some(block))
                                .map(queue_entry)
                                .collect::<Vec<_>>();
                            let block_index = if was_inside {
                                current_index.map(|index| self.playlist[..index]
                                    .iter().filter(|item| item.block == Some(block)).count())
                            } else {
                                None
                            };
                            let position = if was_inside { self.current_position().unwrap_or_default() } else { Duration::ZERO };
                            let indices = self.playlist.iter().enumerate()
                                .filter_map(|(index, item)| (item.block == Some(block)).then_some(index))
                                .collect::<Vec<_>>();
                            let interrupted_occurrence = self.interrupted_occurrences.remove(&block)
                                .and_then(|index| {
                                    let removed_before = indices.partition_point(|&removed| removed < index);
                                    (indices.get(removed_before) != Some(&index)).then_some(index - removed_before)
                                });
                            let current_position = self.resolved_current_position();
                            self.playlist.retain(|item| item.block != Some(block));
                            self.stamp_queue_revision(queue_tag);
                            for entry in &block_items {
                                self.clear_unavailable(Some(entry.item.clone()))?;
                            }
                            self.playback_strategy.on_playlist_updated(
                                self.playlist.len(),
                                UpdateReason::RemoveFromPlaylist { index: indices[0] },
                            );
                            if self.playlist.is_empty() {
                                self.current_track_index = None;
                                self.stop()?;
                            } else {
                                self.relocate_queue_positions(current_position, true, |position| {
                                    let removed_before =
                                        indices.partition_point(|&removed| removed < position);
                                    (indices.get(removed_before) != Some(&position))
                                        .then_some(position - removed_before)
                                });
                            }
                            self.schedule_playlist_update();
                            playlist_mutated = true;
                            let mut restored_cursor: Option<(usize, Duration)> = None;
                            // A rollback undoes the handoff wherever the failure recovery left
                            // the player: the interrupted state replaces whatever plays now. An
                            // ordinary handback restores it only while the player is still
                            // inside the block, and keeps a track outside it.
                            if resume || was_inside {
                                let (interrupted_item, playback_mode, playing) = match interrupted {
                                    InterruptedItem::Nothing { playback_mode } => (None, playback_mode, false),
                                    InterruptedItem::Item { index_hint, item, position, playback_mode, playing } =>
                                        (Some((index_hint, item, position)), playback_mode, playing),
                                };
                                // The mode the load replaced and the state the interruption
                                // stopped come back with the rollback.
                                if resume && let Some(mode) = playback_mode {
                                    self.set_playback_mode(mode)?;
                                }
                                match interrupted_item {
                                    None => {
                                        self.stop()?;
                                        self.current_track_index = None;
                                        if resume && let Some(position) = interrupted_occurrence {
                                            self.set_current_position(position, true);
                                        }
                                    }
                                    Some((index_hint, item, position)) => {
                                        if self.playlist.is_empty() {
                                            self.stop()?;
                                        } else {
                                            // Restored sessions and removed occurrences still use
                                            // the hint to find the closest surviving copy.
                                            let index = interrupted_occurrence
                                                .filter(|&index| self.playlist.get(index).is_some_and(|entry| entry.item == item))
                                                .or_else(|| self.playlist.iter().enumerate()
                                                    .filter(|(_, entry)| entry.item == item)
                                                    .min_by_key(|(index, _)| index.abs_diff(index_hint))
                                                    .map(|(index, _)| index))
                                                .unwrap_or_else(|| index_hint.min(self.playlist.len() - 1));
                                            // A rollback load is no part of the failure chain that
                                            // led here, so its failure is told on its own.
                                            self.failure_chain_signaled = false;
                                            self.load_at(Some(index), false, false, Some(position))?;
                                            restored_cursor = Some((index, position));
                                            if resume && playing {
                                                self.play()?;
                                            }
                                        }
                                    }
                                }
                            } else if self.current_item.is_some() {
                                let current = self.current_track_request();
                                self.current_track_index = current.map(|(index, _)| index);
                                self.current_track_mapped = current.is_some_and(|(_, mapped)| mapped);
                            } else if cursor_in_block {
                                self.current_track_index = None;
                            }
                            let (remaining_index, remaining_position) =
                                if let Some((index, position)) = restored_cursor {
                                    (Some(index).filter(|&i| i < self.playlist.len()), position)
                                } else if self.state == InternalPlaybackState::Stopped
                                    && !self.output_stale
                                {
                                    (None, Duration::ZERO)
                                } else {
                                    let index = self
                                        .resolved_current_position()
                                        .filter(|&i| i < self.playlist.len());
                                    let position = if index.is_some() {
                                        self.current_position().unwrap_or_default()
                                    } else {
                                        Duration::ZERO
                                    };
                                    (index, position)
                                };
                            let _ = response.send(Some(TakeBackBlockResult {
                                items: block_items,
                                remaining: self.playlist.iter().map(queue_entry).collect(),
                                index: block_index,
                                remaining_index,
                                remaining_position,
                                position,
                                playback_mode: self.playback_mode,
                                playing: was_playing,
                            }));
                        },
                        PlayerCommand::ClearHandoffBlocks { response, .. } => {
                            let mut changed = false;
                            for item in &mut self.playlist {
                                changed |= item.block.take().is_some();
                            }
                            self.interrupted_occurrences.clear();
                            if changed {
                                self.schedule_playlist_update();
                            }
                            playlist_mutated = changed;
                            let _ = response.send(ClearHandoffBlocksResult {
                                changed,
                                items: self.playlist.iter().map(queue_entry).collect(),
                            });
                        },
                        PlayerCommand::RemoveFromPlaylist { index, .. } => {
                            playlist_mutated = self.remove_from_playlist_tagged(index, queue_tag)?;
                        },
                        PlayerCommand::ClearPlaylist { .. } => {
                            playlist_mutated = !self.playlist.is_empty();
                            self.clear_playlist()?;
                        },
                        PlayerCommand::MovePlayListItem { old_index, new_index, .. } => {
                            playlist_mutated = old_index < self.playlist.len()
                                && new_index < self.playlist.len()
                                && old_index != new_index;
                            self.move_playlist_item(old_index, new_index);
                        },
                        PlayerCommand::SetPlaybackMode(mode) => self.set_playback_mode(mode)?,
                        PlayerCommand::SetVolume(mut volume) => {
                            let mut extra_completions = Vec::new();
                            if self.hosted.is_none() {
                                while let Ok(next) = self.commands.try_recv() {
                                    match next {
                                        PlayerCommand::SetVolume(next_vol) => volume = next_vol,
                                        PlayerCommand::WithCompletion { command, response }
                                            if matches!(
                                                command.as_ref(),
                                                PlayerCommand::SetVolume(_)
                                            ) =>
                                        {
                                            if let PlayerCommand::SetVolume(next_vol) = *command {
                                                volume = next_vol;
                                            }
                                            extra_completions.push(CommandCompletion {
                                                response,
                                                requires_playing: false,
                                            });
                                        }
                                        other => {
                                            buffered_command = Some(other);
                                            break;
                                        }
                                    }
                                }
                            }
                            self.set_volume(volume)?;
                            Self::complete_completions(extra_completions, Ok(()));
                        },
                        PlayerCommand::SetRealtimeFFTEnabled(enabled) => self.set_realtime_fft_enabled(enabled)?,
                        #[cfg(any(test, target_os = "macos"))]
                        PlayerCommand::SetHostedCapture { host, ask_permission } => {
                            self.hosted_capture.set_host(host, || self.realtime_fft.feed());
                            // Before the capture hears of a track that plays already, whose
                            // sound it would otherwise ask for itself.
                            if ask_permission {
                                self.hosted_capture.ask_permission();
                            }
                        }
                        PlayerCommand::SetAdaptiveSwitchingEnabled(enabled) => self.set_adaptive_switching(enabled)?,
                        PlayerCommand::SetMixWithOthers(enabled) => self.set_mix_with_others(enabled)?,
                        PlayerCommand::SetLowPowerProgress(enabled) => {
                            self.low_power_progress = enabled;
                            let next_interval = self.current_progress_interval();
                            if next_interval != active_progress_interval {
                                active_progress_interval = next_interval;
                                let start = if enabled {
                                    // Avoid an extra burst tick when entering background mode.
                                    Instant::now() + active_progress_interval
                                } else {
                                    // Tick immediately on foreground resume so progress snaps.
                                    Instant::now()
                                };
                                progress_interval =
                                    tokio_time::interval_at(start, active_progress_interval);
                                progress_interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
                            }
                        }
                        PlayerCommand::StatusAfterPending(response) => {
                            if self.debounce_timer.take().is_some() {
                                self.send_playlist_updated()?;
                            }
                            self.event_sender
                                .send(PlayerEvent::StatusAfterPending(response))
                                .context("Failed to send player status barrier")?;
                        },
                        PlayerCommand::Output(event) => self.output_event(event)?,
                        PlayerCommand::Hosted(event) => self.host_event(event)?,
                        PlayerCommand::HostRunResolved { request, track } => {
                            self.host_run_resolved(request, track);
                        }
                    };
                    if let Some(revision) = queue_tag
                        && playlist_mutated
                    {
                        self.queue_revision = revision;
                    }
                    // Whatever the command changed, the host holds the tracks that follow.
                    self.sync_host_run();
                    if self.state == InternalPlaybackState::Paused {
                        self.send_progress()?;
                    }
                    self.complete_current(Ok(()));
                },
                Ok(fft_frame) = fft_receiver.recv() => {
                    if self.realtime_fft.is_current_epoch(fft_frame.epoch) {
                        if let Err(e) = self.event_sender.send(PlayerEvent::RealtimeFFT(fft_frame.values)) {
                            error!("Failed to send FFT data: {e:?}");
                        }
                    } else {
                        self.realtime_fft.recycle_buffer(fft_frame.values);
                    }
                },
                _ = progress_interval.tick(), if polling => {
                    self.note_run(&mut last_run);
                    // Only the tick judges a host's deadline, once it left out a time the process
                    // did not run: a command taken before it may report progress too.
                    if !self.fail_overdue_host()? {
                        self.send_progress()?;
                    }
                },
                _ = async {
                    if let Some(timer) = self.debounce_timer {
                        sleep_until(timer).await;
                        true
                    } else {
                        false
                    }
                }, if self.debounce_timer.is_some() => {
                    self.debounce_timer = None;
                    self.send_playlist_updated()?;
                },
                Some((generation, error)) = self.stream_error_receiver.recv() => {
                    self.stream_failed(generation, &error)?;
                },
                _ = self.cancellation_token.cancelled() => {
                    debug!("Cancellation token triggered, exiting run loop");
                    self.stop()?;
                    break;
                }
            }
        }

        Ok(())
    }

    fn load(&mut self, index: Option<usize>, play: bool, mapped: bool) -> Result<()> {
        // A load that does not continue a failure chain starts over: the chain is told once, so
        // it ends wherever playback leaves it.
        self.failure_chain_signaled = false;
        self.load_at(index, play, mapped, None)
    }

    // A load that advances the chain of failures playback already told the user once. Only the
    // first failure of the chain is told again when no request answers carry it: each track the
    // chain skips would tell the user otherwise, one report per skipped track.
    fn load_chain(&mut self, index: Option<usize>, play: bool) -> Result<()> {
        self.load_chained(index, play)
    }

    fn load_chained(&mut self, index: Option<usize>, play: bool) -> Result<()> {
        // `load_at` ends the failure chain for every load that does not continue it, so this
        // raises the chain again around the one call that does.
        let chain = self.failure_chain_signaled;
        let result = self.load_at(index, play, true, None);
        self.failure_chain_signaled = chain;
        result
    }

    // Whether playback plays, or starts once the track that is loading is ready. A load
    // queued behind the one in flight takes over once that completes, so its answer stands
    // over the one of the active load.
    fn plays_or_starts_playing(&self) -> bool {
        self.state == InternalPlaybackState::Playing
            || (self.state == InternalPlaybackState::Loading
                && self
                    .pending_load
                    .as_ref()
                    .map_or(self.play_when_loaded, |pending| pending.play))
    }

    // Loads a track that seeks to `restore_position` once it is ready. The position belongs to
    // this request only: a newer request replaces it, whether it starts now or is queued.
    fn load_at(
        &mut self,
        index: Option<usize>,
        play: bool,
        mapped: bool,
        restore_position: Option<Duration>,
    ) -> Result<()> {
        self.load_at_inner(index, play, mapped, restore_position, false, false)
    }

    fn load_at_inner(
        &mut self,
        index: Option<usize>,
        play: bool,
        mapped: bool,
        restore_position: Option<Duration>,
        continuing: bool,
        is_restore: bool,
    ) -> Result<()> {
        if self.state == InternalPlaybackState::Loading {
            if let Some(index) = index {
                if !continuing {
                    self.flush_abandoned_listen();
                }
                self.listen_continues = continuing;
                debug!("Load {index} queued while another track is loading; newest request wins");
                self.complete_load_completions(Err(PlayerCommandError::Superseded));
                if let Some(previous) = self.pending_load.take() {
                    Self::complete_completions(
                        previous.completions,
                        Err(PlayerCommandError::Superseded),
                    );
                }
                self.pending_load = Some(PendingLoad {
                    position: LoadPosition {
                        playlist_index: self.resolve_index(index, mapped).unwrap_or(index),
                        mapped,
                    },
                    play,
                    restore_position,
                    is_restore,
                    completions: self.current_completion.take().into_iter().collect(),
                });
            }
            return Ok(());
        }

        if let Some(index) = index {
            let mapped_index = if mapped {
                self.get_mapped_track_index(index)
            } else {
                index
            };

            if mapped_index >= self.playlist.len() {
                warn!("Index {mapped_index} exceed the boundary");
                self.complete_current(Err(PlayerCommandError::CannotApply));
                self.complete_load_completions(Err(PlayerCommandError::CannotApply));
                return Ok(());
            }

            if !continuing {
                self.flush_abandoned_listen();
            }
            // A load starts a new listen unless its caller reopens the output for the current
            // track and marks the load as a continuation.
            self.listen_continues = continuing;
            self.state = InternalPlaybackState::Loading;

            self.cut_host_run();
            self.load_generation = self.load_generation.wrapping_add(1);
            let generation = self.load_generation;
            self.play_when_loaded = play;
            self.active_load_is_restore = is_restore;
            let defer_remote_open = is_restore && !play;
            self.restore_position = restore_position;
            self.loading_position = Some(LoadPosition {
                playlist_index: mapped_index,
                mapped,
            });
            if let Some(completion) = self.current_completion.take() {
                self.active_load_completions.push(completion);
            }

            let item = self.playlist[mapped_index].clone();
            debug!("Starting track load at playlist index {mapped_index} (request index {index})");
            let commands_sender = self.commands_sender.clone();
            let fsio = Arc::clone(&self.fsio);
            let resolver = match self.source_resolver.read() {
                Ok(slot) => slot.clone(),
                Err(poisoned) => poisoned.into_inner().clone(),
            };
            let load_cancel = self.cancellation_token.clone();

            tokio::spawn(async move {
                let original_item = item.item.clone();
                let source_future = async {
                    let mut fsio = fsio;
                    let mut resolver = resolver;
                    let (library_track_key, acquired_library) =
                        bound_library_init(LIBRARY_INIT_TIMEOUT, async {
                            let library_track_key = if let (
                                PlayingItem::LibraryTrack { library_id, track },
                                Some(resolver),
                            ) = (&item.item, resolver.as_ref())
                            {
                                Some(
                                    resolver
                                        .resolve_track(library_id.to_string(), track.clone())
                                        .await?,
                                )
                            } else {
                                None
                            };
                            let acquired_library =
                                if matches!(library_track_key, Some(LibraryTrackKey::Rune(_)))
                                    && let (
                                        PlayingItem::LibraryTrack { library_id, .. },
                                        Some(root),
                                    ) = (&item.item, resolver.as_ref())
                                {
                                    root.for_library(library_id.to_string()).await?
                                } else {
                                    None
                                };
                            Ok::<_, anyhow::Error>((library_track_key, acquired_library))
                        })
                        .await?;
                    if let Some(library) = acquired_library {
                        fsio = library.fsio;
                        resolver = Some(library.resolver);
                    }
                    let track_source_future = async {
                        let local_file_id =
                            if let (Some(LibraryTrackKey::Rune(file_uuid)), Some(resolver)) =
                                (&library_track_key, resolver.as_ref())
                            {
                                debug!("Resolving source identity for track load {index}");
                                Some(
                                    resolver
                                        .resolve_id(*file_uuid)
                                        .await?
                                        .context("library track no longer exists")?,
                                )
                            } else {
                                None
                            };
                        let resolved_item = item.item.clone();
                        let remote_storage = fsio.storage() == StorageLocation::Remote;
                        match &resolved_item {
                            PlayingItem::IndependentFile(_) => {
                                let path = match &item.source {
                                    PlaybackSource::Local(path) => path.clone(),
                                    PlaybackSource::LibraryStream => {
                                        bail!("library stream resolver unavailable")
                                    }
                                };
                                if defer_remote_open && remote_storage {
                                    debug!("Deferring remote open for paused restore: {path:?}");
                                    return Ok((
                                        LoadedSource::Deferred,
                                        path,
                                        resolved_item.clone(),
                                    ));
                                }
                                let source = open_local_source(fsio, path.clone(), None)
                                    .await
                                    .with_context(|| format!("Failed to open file: {path:?}"))?;
                                Ok((source.into(), path, resolved_item.clone()))
                            }
                            PlayingItem::LibraryTrack { .. }
                                if matches!(library_track_key, Some(LibraryTrackKey::Rune(_))) =>
                            {
                                let (path, known_size) = if let (Some(id), Some(resolver)) =
                                    (local_file_id, resolver.as_ref())
                                {
                                    let requires_stream = item
                                        .source
                                        .requires_stream_at_load(id, resolver.as_ref())
                                        .await?;
                                    debug!(
                                        "Track load {index} requires remote streaming: {requires_stream}"
                                    );
                                    if requires_stream {
                                        if defer_remote_open {
                                            debug!(
                                                "Deferring remote stream open for paused restore (track {id})"
                                            );
                                            return Ok((
                                                LoadedSource::Deferred,
                                                PathBuf::new(),
                                                resolved_item.clone(),
                                            ));
                                        }
                                        let (source, path) =
                                            open_library_stream(resolver, id).await?;
                                        return Ok((source.into(), path, resolved_item.clone()));
                                    }
                                    resolver
                                        .local_path_with_size(id)
                                        .await?
                                        .context("current local audio is unavailable")?
                                } else {
                                    let path = match &item.source {
                                        PlaybackSource::Local(path) => path.clone(),
                                        PlaybackSource::LibraryStream => {
                                            bail!("library stream resolver unavailable")
                                        }
                                    };
                                    (path, None)
                                };
                                if defer_remote_open && remote_storage {
                                    debug!("Deferring remote open for paused restore: {path:?}");
                                    return Ok((
                                        LoadedSource::Deferred,
                                        path,
                                        resolved_item.clone(),
                                    ));
                                }
                                let source = open_local_source(fsio, path.clone(), known_size)
                                    .await
                                    .with_context(|| format!("Failed to open file: {path:?}"))?;
                                Ok((source.into(), path, resolved_item.clone()))
                            }
                            PlayingItem::LibraryTrack { library_id, .. }
                                if matches!(
                                    library_track_key,
                                    Some(LibraryTrackKey::Service(_))
                                ) =>
                            {
                                let resolver = resolver
                                    .as_ref()
                                    .context("Service playback resolver unavailable")?;
                                let item = ServiceItem {
                                    library_id: *library_id,
                                    track: match library_track_key.as_ref() {
                                        Some(LibraryTrackKey::Service(track)) => track.clone(),
                                        _ => bail!("Service track key unavailable"),
                                    },
                                };
                                match resolver.resolve_service(item.clone()).await? {
                                    ServiceTarget::LocalFile(path) => {
                                        match open_local_source(
                                            Arc::clone(&fsio),
                                            path.clone(),
                                            None,
                                        )
                                        .await
                                        {
                                            Ok(source) => {
                                                Ok((source.into(), path, resolved_item.clone()))
                                            }
                                            Err(local_error) => {
                                                warn!(
                                                    "Failed to open cached offline service file {path:?}: {local_error:#}; falling back to remote stream"
                                                );
                                                match resolver.resolve_service_remote(item).await {
                                                Ok(ServiceTarget::Stream(remote)) => {
                                                    let (source, remote_path) =
                                                        open_service_stream(remote)
                                                            .await
                                                            .with_context(|| {
                                                                format!(
                                                                    "Failed to open cached service file {path:?} ({local_error:#}) and remote playback fallback failed"
                                                                )
                                                            })?;
                                                    Ok((
                                                        source.into(),
                                                        remote_path,
                                                        resolved_item.clone(),
                                                    ))
                                                }
                                                Ok(ServiceTarget::Hosted(track)) => {
                                                    let host_path = track.path();
                                                    Ok((
                                                        LoadedSource::Hosted(track),
                                                        host_path,
                                                        resolved_item.clone(),
                                                    ))
                                                }
                                                Ok(ServiceTarget::LocalFile(fallback_path)) => {
                                                    let source = open_local_source(
                                                        fsio,
                                                        fallback_path.clone(),
                                                        None,
                                                    )
                                                    .await
                                                    .with_context(|| {
                                                        format!(
                                                            "Failed to open cached service file {path:?} ({local_error:#}) and remote playback fallback failed ({fallback_path:?})"
                                                        )
                                                    })?;
                                                    Ok((
                                                        source.into(),
                                                        fallback_path,
                                                        resolved_item.clone(),
                                                    ))
                                                }
                                                Err(remote_error) => {
                                                    Err(remote_error).with_context(|| {
                                                        format!(
                                                            "Failed to open cached service file {path:?} ({local_error:#}) and remote playback fallback failed"
                                                        )
                                                    })
                                                }
                                            }
                                            }
                                        }
                                    }
                                    ServiceTarget::Stream(remote) => {
                                        let (source, path) = open_service_stream(remote).await?;
                                        Ok((source.into(), path, resolved_item.clone()))
                                    }
                                    ServiceTarget::Hosted(track) => {
                                        let path = track.path();
                                        Ok((
                                            LoadedSource::Hosted(track),
                                            path,
                                            resolved_item.clone(),
                                        ))
                                    }
                                }
                            }
                            PlayingItem::LibraryTrack { .. } => {
                                bail!("library track resolver unavailable")
                            }
                            PlayingItem::Online(url, _) => {
                                info!("Downloading from url: {url}");
                                let ext = url.split('?').next().and_then(|u| u.rsplit('.').next());
                                let (storage, provider) = AudioStorage::new();
                                let reader = create_stream_from_url_in(url, provider).await?;
                                let failed = Arc::new(Mutex::new(None));
                                let audio =
                                    storage.audio(&reader, failed.clone(), ext.map(str::to_owned));
                                let reader = ManagedStream::new_with_failure(
                                    reader,
                                    CancellationToken::new(),
                                    failed.clone(),
                                );
                                let mut decoder = probe_decoder(
                                    reader,
                                    ext.map(str::to_owned),
                                    None,
                                    OggLayoutMode::AssumeChained,
                                )
                                .await?;
                                decoder.set_failure_sink(failed.clone());
                                Ok((
                                    AnySource::Online(decoder, failed, audio).into(),
                                    PathBuf::new(),
                                    resolved_item.clone(),
                                ))
                            }
                            PlayingItem::Unknown => {
                                bail!("Cannot load unknown item");
                            }
                        }
                    };
                    bound_source_start(SOURCE_START_TIMEOUT, track_source_future).await
                };
                let source_result = tokio::select! {
                    _ = load_cancel.cancelled() => Err(anyhow!("library closed")),
                    result = source_future => result,
                };

                debug!(
                    "Track load {index} source resolution finished: {}",
                    if source_result.is_ok() {
                        "ready"
                    } else {
                        "failed"
                    }
                );

                let (source_result, path, resolved_item) = match source_result {
                    Ok((source, path, resolved_item)) => (Ok(source), path, resolved_item),
                    Err(error) => (Err(error), PathBuf::new(), item.item),
                };
                let cmd = PlayerCommand::LoadComplete {
                    generation,
                    result: Box::new(source_result),
                    item: resolved_item,
                    original_item,
                    path,
                };
                if commands_sender.send(cmd).is_err() {
                    error!("Failed to send LoadComplete command");
                }
            });
        }
        Ok(())
    }

    fn complete_current(&mut self, result: result::Result<(), PlayerCommandError>) {
        if let Some(completion) = self.current_completion.take() {
            let _ = completion.response.send(result);
        }
    }

    fn complete_load_completions(&mut self, result: result::Result<(), PlayerCommandError>) {
        Self::complete_completions(mem::take(&mut self.active_load_completions), result);
    }

    fn complete_ready_loads(&mut self) {
        let completions = mem::take(&mut self.active_load_completions);
        for completion in completions {
            let result = if completion.requires_playing {
                Err(PlayerCommandError::Superseded)
            } else {
                Ok(())
            };
            let _ = completion.response.send(result);
        }
    }

    fn complete_output_failure(&mut self) {
        let completions = mem::take(&mut self.active_load_completions);
        for completion in completions {
            let result = if completion.requires_playing {
                Err(PlayerCommandError::OutputUnavailable)
            } else {
                Ok(())
            };
            let _ = completion.response.send(result);
        }
    }

    fn complete_completions(
        completions: Vec<CommandCompletion>,
        result: result::Result<(), PlayerCommandError>,
    ) {
        for completion in completions {
            let _ = completion.response.send(result);
        }
    }

    fn attach_current_to_active_load(&mut self) {
        if let Some(completion) = self.current_completion.take() {
            self.active_load_completions.push(completion);
        }
    }

    fn open_output(&mut self) -> Result<(RuneOutputStream, RuneOutputStreamHandle)> {
        // Whatever asked to play, the session is set up and active again before a stream starts:
        // an interruption or a reset of the media services leaves it inactive. A session that
        // cannot be activated, as during a call, fails the open, and the track waits paused for
        // the next play.
        #[cfg(target_os = "ios")]
        if !crate::ios_session::activate(self.mix_with_others) {
            bail!("the audio session could not be activated");
        }
        self.output_generation = self.output_generation.wrapping_add(1);
        let generation = self.output_generation;
        let error_sender = self.stream_error_sender.clone();
        self.outputs
            .open(Arc::new(move |error| {
                let _ = error_sender.send((generation, error));
            }))
            .context("Failed to create output stream")
    }

    // Opens an output for a loaded track and plays it from `start`. Only playback opens an
    // output; a track that comes up paused waits without one, as does one whose output cannot
    // open.
    fn setup_sink(
        &mut self,
        source: AnySource,
        track: LoadedTrack,
        start: Option<Duration>,
    ) -> Result<()> {
        // Reuse the existing healthy output stream across track transitions to avoid tearing down
        // and reopening the OS audio device on every track load.
        let reused_sink = if !self.output_stale
            && self._stream.is_some()
            && let Some(handle) = self.output_handle.as_ref()
        {
            let resumed = if self
                ._stream
                .as_ref()
                .is_some_and(RuneOutputStream::is_suspended)
            {
                self.resume_output().is_ok()
            } else {
                true
            };
            if resumed {
                try_new_sink(handle).ok()
            } else {
                None
            }
        } else {
            None
        };

        let (new_output, sink) = if let Some(sink) = reused_sink {
            (None, sink)
        } else {
            let output = self.open_output().and_then(|(stream, stream_handle)| {
                let sink = try_new_sink(&stream_handle).context("Failed to create sink")?;
                Ok((stream, stream_handle, sink))
            });
            match output {
                Ok((stream, stream_handle, sink)) => (Some((stream, stream_handle)), sink),
                Err(e) => {
                    self.output_failed(e, track, start.unwrap_or_default())?;
                    self.complete_output_failure();
                    return Ok(());
                }
            }
        };
        self.output_stale = false;
        // The new output is the end of any interruption, so a late end must not start playback
        // again on its own.
        self.resume_after_interruption = false;
        self.pending_seek = None;

        let duration = source.total_duration().unwrap_or_default();
        self.active_stream_failure = source.stream_failure();
        if let Some(audio) = source.stream_audio() {
            self.stream_audios.note(&track.item, audio);
        }
        sink.set_volume(self.volume);
        // Hold the track until it stands where it starts, so that nothing before that is heard.
        sink.pause();
        let target_format = new_output
            .as_ref()
            .map(|(_, handle)| handle.output_format())
            .or_else(|| self.output_handle.as_ref().map(|h| h.output_format()));
        let buffered = if let Some((out_ch, out_sr)) = target_format
            && (source.channels() != out_ch || source.sample_rate() != out_sr)
        {
            crate::buffered_source::BufferedDecoderSource::new(
                rodio::source::UniformSourceIterator::new(source, out_ch, out_sr),
            )
        } else {
            crate::buffered_source::BufferedDecoderSource::new(source)
        };
        let buffer_health = buffered.health();
        // The visualizer's ring takes one source at a time.
        #[cfg(any(test, target_os = "macos"))]
        self.hosted_capture.close();
        sink.append(self.pcm_tap.wrap(self.realtime_fft.wrap_source(buffered)));
        if let Some(start) = start
            && let Err(e) = sink.try_seek(start)
        {
            error!("Failed to seek to the start position {start:?}: {e:#?}");
        }
        // Drop the previous track's sink before starting the new one so both never overlap when
        // sharing the reused output mixer.
        self.sink = None;
        self.active_buffer_health = None;
        self.last_reported_position.set(None);
        sink.play();
        self.realtime_fft.set_playback_active(true);
        let position = adjusted_sink_position(&sink, Some(&buffer_health), None, false);
        self.last_reported_position.set(Some(position));

        self.sink = Some(sink);
        self.active_buffer_health = Some(buffer_health);
        if let Some((stream, stream_handle)) = new_output {
            self._stream = Some(stream);
            self.output_handle = Some(stream_handle);
        }
        let LoadedTrack {
            item,
            index,
            mapped,
            playlist_index,
            path,
        } = track;
        self.current_track_index = Some(index);
        self.current_track_mapped = mapped;
        self.current_item = Some(item.clone());
        self.current_track_path = Some(path.clone());
        self.current_track_duration = duration;
        self.current_track_origin = self
            .playlist
            .get(playlist_index)
            .and_then(|entry| entry.origin.clone());
        info!("Track loaded: {path:?}");

        self.event_sender
            .send(PlayerEvent::Playing {
                item,
                index: playlist_index,
                path,
                playback_mode: self.playback_mode,
                position,
            })
            .context("Failed to send Playing event")?;
        self.state = InternalPlaybackState::Playing;
        self.start_listen(position, true, Instant::now());
        self.complete_load_completions(Ok(()));

        Ok(())
    }

    // Emits an abandoned TrackEnded event for the current active listen if one has not already
    // been emitted (e.g. on natural EOF). Only emits if the track actually began playing.
    fn flush_abandoned_listen(&mut self) {
        if self.listen_ended_emitted {
            return;
        }
        let Some(item) = self.current_item.clone() else {
            return;
        };
        let position = self.current_position().unwrap_or_default();
        self.listen.update(
            position,
            self.state == InternalPlaybackState::Playing,
            Instant::now(),
        );
        let listened = self.listen.heard();
        let started_at = self.listen.started_at();
        if started_at.is_none() && listened.is_zero() {
            return;
        }
        self.listen_ended_emitted = true;
        let _ = self
            .event_sender
            .send(PlayerEvent::TrackEnded(TrackEndedEvent {
                item,
                origin: self.current_track_origin.clone(),
                listened,
                started_at,
                duration: self.current_track_duration,
                ended_naturally: false,
            }));
    }

    // Starts a new listen, or keeps the one that an output reopen carries on. A seek that moved
    // the baseline has already counted the segment before it.
    fn start_listen(&mut self, position: Duration, playing: bool, observed_at: Instant) {
        if std::mem::take(&mut self.listen_continues) {
            self.listen.rebase(position, playing, observed_at);
        } else {
            self.listen.reset(position, playing, observed_at);
            self.listen_ended_emitted = false;
        }
    }

    // A track that came up paused stays current without an output, as `Loaded` at `position`.
    // Opening one now would take the audio from other apps on iOS and keep an idle stream open
    // elsewhere. The first play loads the track again and opens an output there. `Loaded` also
    // tells the UI that the track is ready to play.
    fn loaded_paused(&mut self, track: LoadedTrack, position: Duration) -> Result<()> {
        info!("Track loaded paused: {:?}", track.path);
        let LoadedTrack {
            item,
            index,
            mapped,
            playlist_index,
            path,
        } = track;
        self.keep_without_output(item.clone(), index, mapped, path.clone(), position);
        self.current_track_duration = Duration::ZERO;
        self.current_track_origin = self
            .playlist
            .get(playlist_index)
            .and_then(|entry| entry.origin.clone());
        self.event_sender
            .send(PlayerEvent::Loaded {
                item,
                index: playlist_index,
                path,
                playback_mode: self.playback_mode,
                position,
            })
            .context("Failed to send Loaded event")?;
        self.start_listen(position, false, Instant::now());
        Ok(())
    }

    // Keeps a track current with no output, paused where it stands, and the next play opens one
    // there. Stopped inside, so that no progress is reported without a sink.
    fn keep_without_output(
        &mut self,
        item: PlayingItem,
        index: usize,
        mapped: bool,
        path: PathBuf,
        position: Duration,
    ) {
        self.sink = None;
        self._stream = None;
        self.output_handle = None;
        self.active_stream_failure = None;
        self.active_buffer_health = None;
        self.last_reported_position.set(None);
        self.output_stale = true;
        self.restore_position = Some(position);
        self.pending_seek = None;
        self.current_track_index = Some(index);
        self.current_track_mapped = mapped;
        self.current_item = Some(item);
        self.current_track_path = Some(path);
        self.state = InternalPlaybackState::Stopped;
        self.realtime_fft.set_playback_active(false);
    }

    fn play(&mut self) -> Result<()> {
        // While a track loads, the previous track keeps the sink. It follows Play and Pause, but
        // the state stays Loading so that newer requests still queue behind the load.
        let loading = self.state == InternalPlaybackState::Loading;
        if loading {
            self.set_play_when_loaded(true);
        }
        if self.hosted.is_some() {
            return self.set_hosted_playing(true, loading);
        }

        if !loading && self.output_stale && self.current_track_index.is_some() {
            return self.reopen_output();
        }

        // The output stopped while paused, and starts again before the sink plays. One that cannot
        // start is of no more use: a loaded track opens a new one where it stands, and a track that
        // is loading opens its own.
        if self.output_suspended()
            && let Err(e) = self.resume_output()
        {
            error!("Failed to start the audio output again: {e:?}");
            self.mark_output_stale();
            return if loading {
                Ok(())
            } else {
                self.reopen_output()
            };
        }

        let Some(sink) = &self.sink else {
            if !loading {
                info!("Loading the first track");
                self.load(Some(0), true, true)?;
            }
            return Ok(());
        };
        // A seek that came while the output was stopped goes through now that the output runs. A
        // stale output never runs again, and the track that replaces it starts at the place.
        if !self.output_stale
            && let Some(position) = self.pending_seek.take()
            && let Err(e) = sink.try_seek(position)
        {
            error!("Failed to seek to {position:?}: {e:#?}");
        }
        sink.play();
        self.realtime_fft.set_playback_active(true);
        info!("Playback started");

        if self.current_track_index.is_some() {
            let position = self.current_position().unwrap_or_default();
            // Count the segment that ended here before moving the baseline. A repeated Play at
            // the same position keeps the interval it already has; a paused track adds nothing.
            let was_playing = self.state == InternalPlaybackState::Playing;
            let observed_at = Instant::now();
            self.listen.update(position, was_playing, observed_at);
            if !was_playing {
                self.listen.rebase(position, !loading, observed_at);
            }
            self.send_track_state(true, position)?;
            if !loading {
                self.state = InternalPlaybackState::Playing;
            }
        }

        Ok(())
    }

    fn pause(&mut self) -> Result<()> {
        let loading = self.state == InternalPlaybackState::Loading;
        if loading {
            self.set_play_when_loaded(false);
        }
        if self.hosted.is_some() {
            return self.set_hosted_playing(false, loading);
        }

        if let Some(sink) = &self.sink {
            sink.pause();
            self.realtime_fft.set_playback_active(false);
            self.suspend_output();
            info!("Playback paused");

            if self.current_track_index.is_some() {
                let position = self.current_position().unwrap_or_default();
                self.listen.update(position, false, Instant::now());
                self.send_track_state(false, position)?;
                self.record_paused_progress(position);
                if !loading {
                    self.state = InternalPlaybackState::Paused;
                }
            }
        }

        Ok(())
    }

    // Records the paused position so the post-command `send_progress()` deduplicates instead of
    // broadcasting a redundant Progress event right after Paused.
    fn record_paused_progress(&mut self, position: Duration) {
        if let (Some(item), Some(index), Some(path)) = (
            self.current_item.clone(),
            self.current_playlist_index(),
            self.current_track_path.clone(),
        ) {
            self.last_progress = Some(ProgressReport {
                item: Some(item),
                index: Some(index),
                path: Some(path),
                position,
                playback_mode: self.playback_mode,
                ready: true,
                buffering: false,
            });
        }
    }

    // Reports the current track as playing or paused at `position`. Without a current track
    // nothing is reported.
    fn send_track_state(&self, playing: bool, position: Duration) -> Result<()> {
        let (Some(item), Some(index), Some(path)) = (
            self.current_item.clone(),
            self.current_playlist_index(),
            self.current_track_path.clone(),
        ) else {
            return Ok(());
        };
        let playback_mode = self.playback_mode;
        let event = if playing {
            PlayerEvent::Playing {
                item,
                index,
                path,
                playback_mode,
                position,
            }
        } else {
            PlayerEvent::Paused {
                item,
                index,
                path,
                playback_mode,
                position,
            }
        };
        self.event_sender
            .send(event)
            .context("Failed to send the state of the track")?;
        Ok(())
    }

    // Decides whether the track that is loading, and a newer one queued behind it, comes up
    // playing or paused.
    fn set_play_when_loaded(&mut self, play: bool) {
        self.play_when_loaded = play;
        if let Some(pending) = &mut self.pending_load {
            pending.play = play;
        }
    }

    fn output_event(&mut self, event: OutputEvent) -> Result<()> {
        info!("Audio output event: {event:?}");
        // The host of a hosted track owns its audio session, unless a track that loads takes over.
        if self.hosted.is_some() && self.state != InternalPlaybackState::Loading {
            return Ok(());
        }
        match event {
            OutputEvent::Interrupted => {
                // The system stopped the output, and pausing stops it on this side too. The same
                // output starts again on the next play, so an interruption does not make it stale.
                // Playback goes on after the interruption only if it was wanted; anything else
                // that was heard, such as the track before one that loads paused, only pauses.
                let wanted = match self.state {
                    InternalPlaybackState::Playing => true,
                    InternalPlaybackState::Loading => self.play_when_loaded,
                    _ => false,
                };
                let heard = self.sink.as_ref().is_some_and(|sink| !sink.is_paused());
                if wanted || heard {
                    self.pause()?;
                }
                // Only a stream that stopped with the pause can start again: one that runs on
                // after the system stopped its unit plays nothing, so it gives way to a new one.
                if self
                    ._stream
                    .as_ref()
                    .is_some_and(|stream| !stream.is_suspended())
                {
                    self.mark_output_stale();
                }
                if wanted {
                    self.resume_after_interruption = true;
                }
            }
            OutputEvent::InterruptionEnded { resume } => {
                if mem::take(&mut self.resume_after_interruption) && resume {
                    self.play()?;
                }
            }
            OutputEvent::DeviceLost => self.output_lost()?,
            OutputEvent::DeviceAdded => {
                self.mark_output_stale();
                // Move what is playing to the new device now. A track that is loading opens its
                // stream there anyway, and a paused one does on the next play.
                if self.state == InternalPlaybackState::Playing {
                    self.reopen_output()?;
                }
            }
        }
        Ok(())
    }

    // The output can play no more, as when its device went away. Playback pauses where it was,
    // nothing resumes on its own, and the next play opens a new stream there.
    fn output_lost(&mut self) -> Result<()> {
        self.pause()?;
        self.resume_after_interruption = false;
        self.mark_output_stale();
        Ok(())
    }

    // The output stream reported an error, such as headphones that were disconnected. The track
    // pauses in place rather than playing on through another device. The stream plays nothing
    // more, so it is closed at once: as long as it is open, a failed stream goes on reporting, on
    // Linux as fast as it can. A stale stream is done with already, and a stream that was
    // replaced, whose reports can come long after it, says nothing about the output that plays.
    // An error that does not end the output, such as an underrun, changes nothing: the stream plays
    // on.
    fn stream_failed(&mut self, generation: u64, error: &cpal::Error) -> Result<()> {
        if !ends_the_output(error) {
            debug!("The audio output plays on after an error: {error}");
            return Ok(());
        }
        error!("The audio output failed: {error}");
        if generation != self.output_generation {
            return Ok(());
        }
        if self.sink.is_some() && !self.output_stale {
            self.output_lost()?;
        }
        self._stream = None;
        self.output_handle = None;
        Ok(())
    }

    fn mark_output_stale(&mut self) {
        if self.sink.is_some() {
            self.output_stale = true;
        }
    }

    // Stops the output while nothing plays from it, which only iOS needs: it shows the player as
    // playing for as long as its output runs. See `RuneOutputStream::suspend`.
    fn suspend_output(&self) {
        let Some(stream) = &self._stream else {
            return;
        };
        if stream.is_suspended() {
            return;
        }
        if let Err(e) = self.outputs.suspend(stream) {
            warn!("Failed to stop the audio output while nothing plays: {e:?}");
        }
    }

    // Whether the sink's output is stopped and can start again. A stale output is not started:
    // the next play opens a new one.
    fn output_suspended(&self) -> bool {
        self.sink.is_some()
            && !self.output_stale
            && self
                ._stream
                .as_ref()
                .is_some_and(RuneOutputStream::is_suspended)
    }

    // Starts a stopped output again, after a pause or an interruption. The session is made active
    // first, as before any output starts: an interruption leaves it inactive, and a suspended app
    // may wake to a remote command before the end of the interruption reaches it.
    fn resume_output(&self) -> Result<()> {
        let Some(stream) = &self._stream else {
            return Ok(());
        };
        #[cfg(target_os = "ios")]
        if !crate::ios_session::activate(self.mix_with_others) {
            bail!("The audio session could not be made active");
        }
        self.outputs
            .resume(stream)
            .context("Failed to start the output stream again")
    }

    // Opens a new output stream for the current track and plays on from where it stands. It loads
    // the track again, so the old stream is never used for a seek, which would wait for a stream
    // that no longer runs.
    fn reopen_output(&mut self) -> Result<()> {
        if self.current_track_index.is_none() {
            return Ok(());
        }
        let position = self.current_position().unwrap_or_default();
        // Count what played up to here, then keep the total across the load that opens the new
        // output. The old sink plays nothing more.
        self.listen.update(position, false, Instant::now());
        // The load starts at the place, so the old sink no longer keeps a seek of its own.
        self.pending_seek = None;
        if let Some(sink) = &self.sink {
            sink.pause();
        }
        let Some((index, mapped)) = self.current_track_request() else {
            // Nothing is left to load, and a track shown as paused would never play.
            warn!("The current track is no longer in the playlist, so playback stops");
            return self.stop();
        };
        info!("Opening the audio output again at {position:?}");
        self.failure_chain_signaled = false;
        self.load_at_inner(Some(index), true, mapped, Some(position), true, false)
    }

    // How to load the current track again: the way it was loaded, while that still leads to it,
    // or else by where it is in the playlist now. Removing tracks before it moves it, and the
    // shuffled order is drawn again. None once it left the playlist.
    fn current_track_request(&self) -> Option<(usize, bool)> {
        let item = self.current_item.as_ref()?;
        let holds_item = |position: Option<usize>| {
            position
                .and_then(|position| self.playlist.get(position))
                .is_some_and(|entry| &entry.item == item)
        };
        if let Some(index) = self.current_track_index
            && holds_item(self.resolve_index(index, self.current_track_mapped))
        {
            return Some((index, self.current_track_mapped));
        }
        self.playlist
            .iter()
            .position(|entry| &entry.item == item)
            .map(|position| (position, false))
    }

    // The playlist position that a load of `index` leads to: the playback mode maps an index
    // asked for as `mapped`, and any other index is a position already. None past the end of
    // the playlist.
    fn resolve_index(&self, index: usize, mapped: bool) -> Option<usize> {
        if index >= self.playlist.len() {
            return None;
        }
        let position = if mapped {
            self.get_mapped_track_index(index)
        } else {
            index
        };
        (position < self.playlist.len()).then_some(position)
    }

    // Where the current track stands in the playlist, which the events report. An index left out
    // of range by removed tracks is reported as it is.
    fn current_playlist_index(&self) -> Option<usize> {
        self.resolved_current_position()
            .or(self.current_track_index)
    }

    // Keeps the player running when no output stream could be opened, for example while another
    // app holds the audio. The track stays current and paused where it was, ready to play, and
    // the next play tries again from there.
    fn output_failed(
        &mut self,
        error: anyhow::Error,
        track: LoadedTrack,
        position: Duration,
    ) -> Result<()> {
        error!("Failed to open the audio output: {error:?}");
        self.loaded_paused(track, position)
    }

    fn stop(&mut self) -> Result<()> {
        self.flush_abandoned_listen();
        self.load_generation = self.load_generation.wrapping_add(1);
        self.loading_position = None;
        self.active_load_is_restore = false;
        if let Some(pending) = self.pending_load.take() {
            Self::complete_completions(pending.completions, Err(PlayerCommandError::Superseded));
        }
        self.complete_load_completions(Err(PlayerCommandError::Superseded));
        self.state = InternalPlaybackState::Stopped;
        // The output plays nothing more: the next track opens one of its own.
        self.suspend_output();
        let hosted = self.release_host()?;
        if let Some(sink) = self.sink.take() {
            sink.stop();
            info!("Playback stopped");
            self.event_sender
                .send(PlayerEvent::Stopped)
                .with_context(|| "Failed to send Stopped event")?;
            self.state = InternalPlaybackState::Stopped;
        } else if self.output_stale || hosted {
            // A track whose output failed to open still shows as paused, and a hosted track has
            // no sink.
            self.event_sender
                .send(PlayerEvent::Stopped)
                .with_context(|| "Failed to send Stopped event")?;
        } else {
            warn!("Stop command received but no track is loaded");
        }
        self._stream = None;
        self.output_handle = None;
        self.current_item = None;
        self.current_track_path = None;
        self.current_track_duration = Duration::ZERO;
        self.current_track_origin = None;
        self.active_stream_failure = None;
        self.active_buffer_health = None;
        self.last_reported_position.set(None);
        self.output_stale = false;
        self.resume_after_interruption = false;
        self.restore_position = None;
        self.pending_seek = None;
        self.last_progress = None;
        self.listen_continues = false;
        self.listen.reset(Duration::ZERO, false, Instant::now());
        self.listen_ended_emitted = false;
        self.realtime_fft.set_playback_active(false);
        self.realtime_fft.reset();
        Ok(())
    }

    fn next(&mut self) -> Result<()> {
        if self.skip_to_host_next()? {
            return Ok(());
        }
        self.next_with(true)
    }

    // Loads the next track, playing or paused.
    fn next_with(&mut self, play: bool) -> Result<()> {
        if let Some(index) = self.current_track_index {
            if let Some(next_index) = self.playback_strategy.next(index, self.playlist.len()) {
                self.load(Some(next_index), play, true)?;
            } else {
                info!("End of playlist reached");
                self.event_sender
                    .send(PlayerEvent::EndOfPlaylist)
                    .with_context(|| "Failed to send EndOfPlaylist event")?;

                if let Some(start_index) =
                    self.playback_strategy.on_playlist_end(self.playlist.len())
                {
                    self.load(Some(start_index), false, true)?;
                } else {
                    self.stop()?;
                }
            }
        }

        Ok(())
    }

    fn do_switch_back(&mut self, index: usize) -> Result<()> {
        if let Some(prev_index) = self.playback_strategy.previous(index, self.playlist.len()) {
            self.load(Some(prev_index), true, true)?;
        } else {
            info!("Beginning of playlist reached");
        }

        Ok(())
    }

    fn previous(&mut self) -> Result<()> {
        if let Some(index) = self.current_track_index {
            match self.current_position() {
                Some(position) => {
                    let need_adaptive = position > Duration::from_secs(3);

                    if self.adaptive_switching && need_adaptive {
                        let can_restart_in_place = self.state != InternalPlaybackState::Loading
                            && !self.output_stale
                            && (self.sink.is_some() || self.hosted.is_some());
                        if can_restart_in_place {
                            self.flush_abandoned_listen();
                            let emit_seek_state = self.state == InternalPlaybackState::Playing;
                            if !matches!(
                                self.seek_inner(0.0, emit_seek_state)?,
                                SeekOutcome::CannotApply
                            ) {
                                if self.state != InternalPlaybackState::Playing {
                                    self.play()?;
                                }
                                let now = Instant::now();
                                self.listen.reset(Duration::ZERO, true, now);
                                self.listen_ended_emitted = false;
                                return Ok(());
                            }
                        }
                        self.load(Some(index), true, true)?;
                    } else {
                        return self.do_switch_back(index);
                    }
                    return Ok(());
                }
                None => return self.do_switch_back(index),
            }
        }

        Ok(())
    }

    fn sink_position(&self, sink: &Player) -> Duration {
        let pos = adjusted_sink_position(
            sink,
            self.active_buffer_health.as_ref(),
            self.last_reported_position.get(),
            self.state == InternalPlaybackState::Playing,
        );
        self.last_reported_position.set(Some(pos));
        pos
    }

    // Where the current track stands: where a seek put it while its output was stopped, where it
    // starts once an output opens while it has none that plays, or else where its sink is.
    fn current_position(&self) -> Option<Duration> {
        if let Some(hosted) = &self.hosted {
            return Some(hosted.position());
        }
        if let Some(position) = self.pending_seek {
            return Some(position);
        }
        if self.output_stale
            && let Some(position) = self.restore_position
        {
            return Some(position);
        }
        match &self.sink {
            Some(sink) => Some(self.sink_position(sink)),
            None if self.output_stale => Some(Duration::ZERO),
            None => None,
        }
    }

    fn switch(&mut self, index: usize) -> Result<()> {
        if index < self.playlist.len() {
            debug!("Switching to track at index: {}", { index });
            self.clear_unavailable(Some(self.playlist[index].item.clone()))?;
            self.load(Some(index), true, false)?;
        } else {
            warn!("Switch command received but index {index} is out of bounds");
        }

        Ok(())
    }

    fn seek(&mut self, seconds: f64) -> Result<SeekOutcome> {
        self.seek_inner(seconds, true)
    }

    fn seek_inner(&mut self, seconds: f64, emit_state: bool) -> Result<SeekOutcome> {
        let Some(position) = seek_position(seconds) else {
            warn!("Seek to {seconds} s ignored: it is no place in a track");
            return Ok(SeekOutcome::CannotApply);
        };
        if self.hosted.is_some() {
            return self.seek_hosted_inner(position, emit_state);
        }

        if self.output_stale {
            // A stale stream never takes the seek, and waiting for it would stall the player.
            if self.state == InternalPlaybackState::Loading {
                // The load in flight brings a new output. If it brings the current track back, as
                // a reopen does, it starts at the new place.
                if !self.move_reload_to(position) {
                    warn!("Seek ignored while another track loads to replace the audio output");
                    return Ok(SeekOutcome::CannotApply);
                }
                return Ok(SeekOutcome::Deferred);
            }
            // Keep the place instead, and the next play opens a new stream there.
            let current = self.current_position().unwrap_or_default();
            self.pending_seek = None;
            if self.current_track_index.is_some() {
                let observed_at = Instant::now();
                self.listen.update(
                    current,
                    self.state == InternalPlaybackState::Playing,
                    observed_at,
                );
                self.restore_position = Some(position);
                self.listen.rebase(position, false, observed_at);
                if emit_state {
                    self.send_track_state(false, position)?;
                }
                return Ok(SeekOutcome::Applied);
            }
            return Ok(SeekOutcome::CannotApply);
        }

        if self.output_suspended() {
            // Seeking on a stopped output would wait forever. The track keeps the place, and the
            // next play seeks there once the output runs again.
            let current = self.current_position().unwrap_or_default();
            let observed_at = Instant::now();
            self.listen.update(
                current,
                self.state == InternalPlaybackState::Playing,
                observed_at,
            );
            self.pending_seek = Some(position);
            self.listen.rebase(position, false, observed_at);
            if emit_state {
                self.send_track_state(false, position)?;
            }
            return Ok(SeekOutcome::Applied);
        }

        let Some(sink) = &self.sink else {
            warn!("Seek command received but no track is loaded");
            return Ok(SeekOutcome::CannotApply);
        };
        let before = self.sink_position(sink);
        let playing = self.state == InternalPlaybackState::Playing;
        let observed_at = Instant::now();
        self.listen.update(before, playing, observed_at);
        if let Err(e) = sink.try_seek(position) {
            error!("Failed to seek: {e:#?}");
            // The failed seek leaves the track where it was; start the interval again from
            // there so the time spent trying is not counted as listening.
            self.listen.rebase(before, playing, Instant::now());
            return Ok(SeekOutcome::CannotApply);
        }
        info!("Seeking to position: {seconds} s");
        // Guard against a sub-5ms underrun after try_seek before rodio's periodic_access
        // advances controls.position past the seek target.
        let position = adjusted_sink_position(
            sink,
            self.active_buffer_health.as_ref(),
            Some(position),
            true,
        );
        self.last_reported_position.set(Some(position));
        self.listen.rebase(position, playing, Instant::now());
        if emit_state {
            self.send_track_state(playing, position)?;
        }
        Ok(SeekOutcome::Applied)
    }

    // Makes a load in flight that brings the current track back, such as a reopen, start at
    // `position`. A newer load queued behind it takes over once it completes, so that one moves
    // instead. Returns whether the load is of the current track.
    fn move_reload_to(&mut self, position: Duration) -> bool {
        let target = match self.pending_load {
            Some(ref pending) => Some(pending.position.playlist_index),
            None => self
                .loading_position
                .map(|position| position.playlist_index),
        };
        let reloads_current = target
            .and_then(|target| self.playlist.get(target))
            .is_some_and(|entry| Some(&entry.item) == self.current_item.as_ref());
        if !reloads_current {
            return false;
        }
        match &mut self.pending_load {
            Some(pending) => pending.restore_position = Some(position),
            None => self.restore_position = Some(position),
        }
        true
    }

    fn add_to_playlist(&mut self, tracks: Vec<(PlayingItem, PlaybackSource)>, mode: AddMode) {
        self.add_to_playlist_tagged(tracks, mode, None);
    }

    fn add_to_playlist_tagged(
        &mut self,
        tracks: Vec<(PlayingItem, PlaybackSource)>,
        mode: AddMode,
        requested_block: Option<HandoffBlockId>,
    ) {
        self.add_to_playlist_tagged_with_origin(tracks, mode, requested_block, None);
    }

    fn add_to_playlist_tagged_with_origin(
        &mut self,
        tracks: Vec<(PlayingItem, PlaybackSource)>,
        mode: AddMode,
        requested_block: Option<HandoffBlockId>,
        origin: Option<PlaybackOrigin>,
    ) {
        self.add_to_playlist_tagged_with_origins(tracks, mode, requested_block, origin, Vec::new());
    }

    fn add_to_playlist_tagged_with_origins(
        &mut self,
        tracks: Vec<(PlayingItem, PlaybackSource)>,
        mode: AddMode,
        requested_block: Option<HandoffBlockId>,
        origin: Option<PlaybackOrigin>,
        item_origins: Vec<Option<PlaybackOrigin>>,
    ) {
        debug!("Adding tracks to playlist with mode: {:?}", { mode });
        let count = tracks.len();
        let current_position = self.resolved_current_position();
        let insert_index = match mode {
            AddMode::PlayNext => {
                if let Some(current_index) = self.current_queue_edit_index() {
                    Some(current_index + 1)
                } else {
                    Some(self.playlist.len())
                }
            }
            AddMode::AppendToEnd => None,
        };

        let inherited_index = insert_index.unwrap_or(self.playlist.len());
        let current_item = (self.state != InternalPlaybackState::Stopped)
            .then_some(self.current_item.as_ref())
            .flatten();
        let inherited_block =
            inherited_block_for_insert(&self.playlist, inherited_index, current_item);
        let block = requested_block.or(inherited_block);
        let use_per_item = !item_origins.is_empty();
        let mut per_item_origins = item_origins.into_iter();
        let items = tracks.into_iter().map(|track| {
            let entry_origin = if use_per_item {
                per_item_origins.next().flatten()
            } else {
                origin.clone()
            };
            PlaylistItem {
                item: track.0,
                source: track.1,
                block,
                origin: entry_origin,
            }
        });

        if let Some(index) = insert_index {
            self.playlist.splice(index..index, items);
        } else {
            self.playlist.extend(items);
        }

        self.playback_strategy.on_playlist_updated(
            self.playlist.len(),
            UpdateReason::AddToPlaylist {
                mode,
                index: insert_index,
                count,
            },
        );
        if let Some(index) = insert_index {
            self.adjust_positions_after_splice(current_position, index..index, count);
        }
        self.schedule_playlist_update();
    }

    fn interrupted_item(&self) -> InterruptedItem {
        let playback_mode = Some(self.playback_mode);
        // A track that shows as paused without output keeps its selection inside as Stopped;
        // it is interrupted the same as any paused track. A genuinely stopped target, whose
        // stop cleared the stale output, interrupts nothing.
        let interrupted = self.state != InternalPlaybackState::Stopped || self.output_stale;
        match (self.current_track_index, self.current_item.as_ref()) {
            (Some(index_hint), Some(item)) if interrupted => InterruptedItem::Item {
                index_hint: self.current_playlist_index().unwrap_or(index_hint),
                item: item.clone(),
                position: self.current_position().unwrap_or_default(),
                playback_mode,
                playing: self.plays_or_starts_playing(),
            },
            _ => InterruptedItem::Nothing { playback_mode },
        }
    }

    fn current_queue_edit_index(&self) -> Option<usize> {
        (self.state != InternalPlaybackState::Stopped)
            .then(|| self.current_playlist_index())
            .flatten()
    }

    fn stamp_queue_revision(&mut self, queue_tag: Option<u64>) {
        if let Some(revision) = queue_tag {
            self.queue_revision = revision;
        }
    }

    #[cfg(test)]
    fn remove_from_playlist(&mut self, index: usize) -> Result<bool> {
        self.remove_from_playlist_tagged(index, None)
    }

    fn remove_from_playlist_tagged(
        &mut self,
        index: usize,
        queue_tag: Option<u64>,
    ) -> Result<bool> {
        if index < self.playlist.len() {
            debug!("Removing from playlist at index: {}", { index });
            // Shuffle redraws its map after an edit. Keep the queue position of
            // the surviving occurrence before the old map is replaced.
            let current_position = self.resolved_current_position();
            let removed = self.playlist.remove(index);
            self.stamp_queue_revision(queue_tag);
            if let Some(block) = removed.block
                && self.interrupted_occurrences.contains_key(&block)
                && !self.playlist.iter().any(|entry| entry.block == Some(block))
            {
                self.interrupted_occurrences.remove(&block);
            }
            self.clear_unavailable(Some(removed.item))?;
            self.playback_strategy.on_playlist_updated(
                self.playlist.len(),
                UpdateReason::RemoveFromPlaylist { index },
            );
            if self.playlist.is_empty() {
                // Nothing is left to continue with, and a cursor into the empty queue would
                // make Next take a remainder by zero. Stop as clearing the queue does.
                self.current_track_index = None;
                self.stop()?;
            } else {
                self.adjust_positions_after_splice(current_position, index..index + 1, 0);
            }
            self.schedule_playlist_update();
            Ok(true)
        } else {
            warn!("Remove command received but index {index} is out of bounds");
            self.complete_current(Err(PlayerCommandError::CannotApply));
            Ok(false)
        }
    }

    fn adjust_positions_after_splice(
        &mut self,
        current_position: Option<usize>,
        removed: Range<usize>,
        inserted: usize,
    ) {
        self.relocate_queue_positions(current_position, !removed.is_empty(), |position| {
            if position < removed.start {
                Some(position)
            } else if position >= removed.end {
                Some(position - removed.len() + inserted)
            } else {
                None
            }
        });
    }

    // A removal or move redraws the shuffle order. Resolve even a directly selected
    // occurrence in that order before the player uses its cursor for Next.
    fn relocate_queue_positions(
        &mut self,
        current_position: Option<usize>,
        shuffle_order_changed: bool,
        relocate: impl Fn(usize) -> Option<usize>,
    ) {
        self.interrupted_occurrences.retain(|_, position| {
            let Some(relocated) = relocate(*position) else {
                return false;
            };
            *position = relocated;
            true
        });
        if let Some(position) = current_position.and_then(&relocate) {
            self.set_current_position(position, self.current_track_mapped || shuffle_order_changed);
        }
        for target in self
            .loading_position
            .iter_mut()
            .chain(self.pending_load.iter_mut().map(|load| &mut load.position))
        {
            if let Some(position) = relocate(target.playlist_index) {
                target.playlist_index = position;
                target.mapped |= shuffle_order_changed;
            }
        }
    }

    fn clear_playlist(&mut self) -> Result<()> {
        self.flush_abandoned_listen();
        self.load_generation = self.load_generation.wrapping_add(1);
        self.loading_position = None;
        self.complete_load_completions(Err(PlayerCommandError::Superseded));
        if let Some(pending) = self.pending_load.take() {
            Self::complete_completions(pending.completions, Err(PlayerCommandError::Superseded));
        }
        self.clear_unavailable(None)?;
        self.playlist.clear();
        self.interrupted_occurrences.clear();
        self.playback_strategy
            .on_playlist_updated(0, UpdateReason::ClearPlaylist);
        self.current_track_index = None;
        self.current_item = None;
        self.current_track_path = None;
        self.current_track_duration = Duration::ZERO;
        self.current_track_origin = None;
        self.active_stream_failure = None;
        self.active_buffer_health = None;
        self.last_reported_position.set(None);
        self.pending_load = None;
        self.restore_position = None;
        self.pending_seek = None;
        self.output_stale = false;
        self.resume_after_interruption = false;
        self.suspend_output();
        if let Some(sink) = self.sink.take() {
            sink.stop();
        }
        self._stream = None;
        self.output_handle = None;
        self.last_progress = None;
        self.release_host()?;
        info!("Playlist cleared");
        self.event_sender
            .send(PlayerEvent::Stopped)
            .with_context(|| "Failed to send Stopped event")?;
        self.schedule_playlist_update();
        self.state = InternalPlaybackState::Stopped;
        self.listen.reset(Duration::ZERO, false, Instant::now());
        self.listen_ended_emitted = false;
        self.realtime_fft.set_playback_active(false);
        self.realtime_fft.reset();

        Ok(())
    }

    fn set_playback_mode(&mut self, mode: PlaybackMode) -> Result<()> {
        let current_position = self.resolved_current_position();
        self.playback_mode = mode;
        self.playback_strategy = match mode {
            PlaybackMode::Sequential => Box::new(SequentialStrategy),
            PlaybackMode::RepeatOne => Box::new(RepeatOneStrategy),
            PlaybackMode::RepeatAll => Box::new(RepeatAllStrategy),
            PlaybackMode::Shuffle => Box::new(ShuffleStrategy::new(self.playlist.len())),
        };
        if let Some(position) = current_position {
            self.set_current_position(position, self.current_track_mapped);
        }
        self.send_progress()?;
        info!("Playback mode set to {:?}", { mode });

        Ok(())
    }

    fn resolved_current_position(&self) -> Option<usize> {
        self.resolve_index(self.current_track_index?, self.current_track_mapped)
    }

    // Next and Previous use a strategy cursor, while a queue edit and a track
    // that is loading refer to the occurrence's physical playlist position.
    fn cursor_for_position(&self, position: usize, mapped: bool) -> (usize, bool) {
        if self.playback_mode != PlaybackMode::Shuffle {
            return (position, mapped);
        }
        if let Some(cursor) = self
            .playback_strategy
            .get_cursor_for_position(position, self.playlist.len())
        {
            (cursor, true)
        } else {
            (position, mapped)
        }
    }

    fn set_current_position(&mut self, position: usize, mapped: bool) {
        let (cursor, mapped) = self.cursor_for_position(position, mapped);
        self.current_track_index = Some(cursor);
        self.current_track_mapped = mapped;
    }

    fn get_mapped_track_index(&self, index: usize) -> usize {
        self.playback_strategy
            .get_mapped_track_index(index, self.playlist.len())
    }

    fn find_available_after(&self, failed_playlist_index: usize) -> Option<usize> {
        self.find_available_after_excluding_library(failed_playlist_index, None)
    }

    fn find_available_after_excluding_library(
        &self,
        failed_playlist_index: usize,
        excluded_library: Option<uuid::Uuid>,
    ) -> Option<usize> {
        let playlist_len = self.playlist.len();
        if playlist_len == 0 {
            return None;
        }
        let strategy_index = self
            .playback_strategy
            .get_cursor_for_position(failed_playlist_index, playlist_len)?;
        let repeat = matches!(
            self.playback_mode,
            PlaybackMode::RepeatAll | PlaybackMode::Shuffle
        );
        for offset in 1..=playlist_len {
            if !repeat && strategy_index + offset >= playlist_len {
                break;
            }
            let candidate = (strategy_index + offset) % playlist_len;
            let mapped = self.get_mapped_track_index(candidate);
            let candidate_item = &self.playlist[mapped].item;
            if let Some(excluded) = excluded_library
                && matches!(
                    candidate_item,
                    PlayingItem::LibraryTrack { library_id, .. } if *library_id == excluded
                )
            {
                continue;
            }
            if !self.unavailable.contains_key(candidate_item) {
                return Some(candidate);
            }
        }
        None
    }

    // The Unavailable reports make listeners resend their playlist snapshot, and a pending
    // debounced update still describes the queue from before the edit that raised them. That
    // stale snapshot must not arrive after the resend, or a listener that tracks edits — such
    // as the session store's handoff records — applies them in the wrong order.
    fn flush_playlist_update(&mut self) -> Result<()> {
        if self.debounce_timer.take().is_some() {
            self.send_playlist_updated()?;
        }
        Ok(())
    }

    // Marks `item` unavailable. `refused_by` names the host whose saying that it cannot play is
    // the cause, so that the mark goes once that host can play. A mark of any other cause stays
    // then, even where it replaces such a mark.
    fn mark_unavailable(
        &mut self,
        item: &PlayingItem,
        reason: UnavailableReason,
        refused_by: Option<String>,
    ) {
        self.unavailable.insert(item.clone(), reason);
        match refused_by {
            Some(host) => self.host_refused.insert(item.clone(), host),
            None => self.host_refused.remove(item),
        };
    }

    fn clear_unavailable(&mut self, item: Option<PlayingItem>) -> Result<()> {
        let changed = match &item {
            Some(item) => {
                self.host_refused.remove(item);
                self.unavailable.remove(item).is_some()
            }
            None => {
                self.host_refused.clear();
                let changed = !self.unavailable.is_empty();
                self.unavailable.clear();
                changed
            }
        };
        if changed {
            self.flush_playlist_update()?;
            self.event_sender
                .send(PlayerEvent::UnavailableCleared(item))
                .context("Failed to clear unavailable status")?;
        }
        Ok(())
    }

    fn send_progress(&mut self) -> Result<()> {
        let index = self
            .current_item
            .as_ref()
            .and_then(|_| self.current_playlist_index());
        let playback_mode = self.playback_mode;
        // A track reports where a seek put it even while its output does not run, so the
        // reports do not take the slider back.
        let position = self.current_position().unwrap_or_default();
        self.listen.update(
            position,
            self.state == InternalPlaybackState::Playing,
            Instant::now(),
        );

        if let Some(hosted) = &self.hosted {
            // The host reports the end of the track, so its position stands for the sink's.
            let buffering = hosted.playing && hosted.buffering;
            return self.report_current_progress(index, position, playback_mode, true, buffering);
        }

        if let Some(sink) = &self.sink {
            // While a track loads, the previous one keeps the sink and may still run out. Its end
            // either started this load or was skipped by the listener, so it must not move the
            // queue again.
            if sink.empty() && self.state != InternalPlaybackState::Loading {
                let id = self.current_item.clone();
                let path = self.current_track_path.clone();
                if self
                    .active_stream_failure
                    .as_ref()
                    .is_some_and(|failed| failed.lock().is_ok_and(|reason| reason.is_some()))
                {
                    let reason = self
                        .active_stream_failure
                        .as_ref()
                        .and_then(|failed| failed.lock().ok().and_then(|reason| *reason))
                        .unwrap_or(UnavailableReason::SourceUnreachable);
                    let item = id.context("failed stream has no current item")?;
                    let failed_index = index.context("failed stream has no current index")?;
                    // No pending request carries this failure: playback was already underway, so
                    // the log is what keeps it visible. It must precede the stop, after which the
                    // player no longer names the track.
                    // The failure of one track of a queue advances playback to the next, so the
                    // scan answers whether playback still stops.
                    // The failed track leaves the scan first, or a wrap of RepeatAll or Shuffle
                    // can name it as its own successor.
                    self.mark_unavailable(&item, reason, None);
                    let next = self.find_available_after(failed_index);
                    let chain_continuation = self.failure_chain_signaled;
                    self.failure_chain_signaled = next.is_some();
                    self.event_sender.send(PlayerEvent::Log(InternalLog {
                        domain: "playback".into(),
                        error: "the audio stream failed during playback".into(),
                        item: Some(item.clone()),
                        failure: Some(reason),
                        answered: false,
                        chain_continuation,
                    }))?;
                    self.stop()?;
                    self.flush_playlist_update()?;
                    self.event_sender
                        .send(PlayerEvent::Unavailable(item, reason))?;
                    if let Some(next) = next {
                        self.load_chain(Some(next), true)?;
                    } else {
                        self.event_sender.send(PlayerEvent::EndOfPlaylist)?;
                    }
                    return Ok(());
                }
                let listened = self.listen.heard();
                let started_at = self.listen.started_at();
                if !self.listen_ended_emitted {
                    self.listen_ended_emitted = true;
                    if let (Some(item), Some(index), Some(path)) = (id, index, path) {
                        let _ = self
                            .event_sender
                            .send(PlayerEvent::TrackEnded(TrackEndedEvent {
                                item: item.clone(),
                                origin: self.current_track_origin.clone(),
                                listened,
                                started_at,
                                duration: self.current_track_duration,
                                ended_naturally: true,
                            }));
                        self.event_sender
                            .send(PlayerEvent::EndOfTrack {
                                item,
                                index,
                                path,
                                playback_mode,
                                listened,
                                started_at,
                            })
                            .with_context(|| "Failed to send EndOfTrack event")?;
                    } else {
                        warn!("Sink finished without complete current track metadata");
                    }
                }

                if self.state != InternalPlaybackState::Stopped {
                    self.next()?;
                }
            } else {
                let buffering = self.state == InternalPlaybackState::Playing
                    && self
                        .active_buffer_health
                        .as_ref()
                        .is_some_and(crate::buffered_source::BufferHealth::is_buffering);
                self.report_current_progress(index, position, playback_mode, true, buffering)?;
            }
        } else {
            // A track without an output that plays is still ready, where it starts.
            let ready = self.output_stale && self.current_track_index.is_some();
            self.report_current_progress(index, position, playback_mode, ready, false)?;
        }

        Ok(())
    }

    fn report_current_progress(
        &mut self,
        index: Option<usize>,
        position: Duration,
        playback_mode: PlaybackMode,
        ready: bool,
        buffering: bool,
    ) -> Result<()> {
        if matches!(
            self.state,
            InternalPlaybackState::Paused | InternalPlaybackState::Loading
        ) && self.last_progress.as_ref().is_some_and(|prev| {
            prev.item == self.current_item
                && prev.index == index
                && prev.path == self.current_track_path
                && prev.position == position
                && prev.playback_mode == playback_mode
                && prev.ready == ready
                && prev.buffering == buffering
        }) {
            return Ok(());
        }
        let report = ProgressReport {
            item: self.current_item.clone(),
            index,
            path: self.current_track_path.clone(),
            position,
            playback_mode,
            ready,
            buffering,
        };
        if self.state == InternalPlaybackState::Playing {
            self.last_progress = None;
            self.event_sender
                .send(PlayerEvent::Progress {
                    item: report.item,
                    index: report.index,
                    path: report.path,
                    playback_mode: report.playback_mode,
                    position: report.position,
                    ready: report.ready,
                    buffering: report.buffering,
                })
                .with_context(|| "Failed to send Progress event")?;
            return Ok(());
        }
        self.event_sender
            .send(PlayerEvent::Progress {
                item: report.item.clone(),
                index: report.index,
                path: report.path.clone(),
                playback_mode: report.playback_mode,
                position: report.position,
                ready: report.ready,
                buffering: report.buffering,
            })
            .with_context(|| "Failed to send Progress event")?;
        self.last_progress = Some(report);
        Ok(())
    }

    fn move_playlist_item(&mut self, old_index: usize, new_index: usize) {
        if old_index >= self.playlist.len() || new_index >= self.playlist.len() {
            error!("Move command received but index is out of bounds");
            return;
        }

        if old_index == new_index {
            debug!("Move command received but old_index is the same as new_index");
            return;
        }

        debug!("Moving playlist item from index {old_index} to index {new_index}");

        let current_position = self.resolved_current_position();
        let item = self.playlist.remove(old_index);
        self.playlist.insert(new_index, item);

        // Update the playback strategy to reflect changes in the playlist
        self.playback_strategy.on_playlist_updated(
            self.playlist.len(),
            UpdateReason::MovePlaylistItem {
                old_index,
                new_index,
            },
        );

        self.relocate_queue_positions(current_position, true, |position| {
            Some(if position == old_index {
                new_index
            } else if old_index < position && position <= new_index {
                position - 1
            } else if new_index <= position && position < old_index {
                position + 1
            } else {
                position
            })
        });

        self.schedule_playlist_update();
    }

    fn schedule_playlist_update(&mut self) {
        self.debounce_timer = Some(Instant::now() + Duration::from_millis(100));
    }

    fn send_playlist_updated(&self) -> Result<()> {
        let playlist_items: Vec<PlaylistItem> = self.playlist.clone();
        self.event_sender
            .send(PlayerEvent::PlaylistUpdated(
                playlist_items,
                self.queue_revision,
            ))
            .with_context(|| "Failed to send PlaylistUpdated event")?;

        Ok(())
    }

    fn set_volume(&mut self, volume: f32) -> Result<()> {
        if !volume.is_finite() {
            warn!("Ignoring non-finite volume: {volume}");
            return Ok(());
        }
        let volume = volume.max(0.0);
        self.volume = volume;
        if let Some(sink) = &self.sink {
            sink.set_volume(volume);
        }
        self.command_host(vec![HostAction::SetGain { gain: volume }]);
        self.event_sender
            .send(PlayerEvent::VolumeUpdate(volume))
            .with_context(|| "Failed to send VolumeUpdate event")?;

        Ok(())
    }

    fn set_realtime_fft_enabled(&mut self, x: bool) -> Result<()> {
        if let Err(error) = self.realtime_fft.set_enabled(x) {
            error!("Failed to toggle realtime FFT: {error:#}");
            self.complete_current(Err(PlayerCommandError::CannotApply));
        }

        Ok(())
    }

    // Applies at once. iOS settles whether the app may be the Now Playing app, the one the lock
    // screen and Control Center control, when its session becomes active, and a session only
    // goes inactive while no output runs. So any output that runs stops, including the one an
    // older track keeps while a newer one loads, the session goes down and comes up again with
    // the new category, and the output of a track that plays starts again.
    fn set_mix_with_others(&mut self, x: bool) -> Result<()> {
        if self.mix_with_others == x {
            return Ok(());
        }
        self.mix_with_others = x;
        info!("Mix with other apps status changed: {x}");

        let running = self
            ._stream
            .as_ref()
            .is_some_and(|stream| !stream.is_suspended());
        if running {
            self.suspend_output();
        }
        #[cfg(target_os = "ios")]
        {
            crate::ios_session::deactivate();
            crate::ios_session::configure(x);
        }
        let playing = running && self.sink.as_ref().is_some_and(|sink| !sink.is_paused());
        if playing
            && self.output_suspended()
            && let Err(e) = self.resume_output()
        {
            error!("Failed to start the audio output again: {e:?}");
            self.mark_output_stale();
            // A track that is loading opens an output of its own.
            if self.state == InternalPlaybackState::Playing {
                self.reopen_output()?;
            }
        }
        Ok(())
    }

    fn set_adaptive_switching(&mut self, x: bool) -> Result<()> {
        self.adaptive_switching = x;

        info!("Adaptive switching status changed: {:#?}", { x });

        Ok(())
    }

    fn host_bridge(&self) -> Option<Arc<dyn HostBridge>> {
        match self.host_bridge.read() {
            Ok(slot) => slot.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    // Sends a batch to a host under a new revision, and returns that revision.
    fn send_to_host(&mut self, host: &str, actions: Vec<HostAction>) -> u64 {
        self.host_revision += 1;
        let revision = self.host_revision;
        #[cfg(any(test, target_os = "macos"))]
        if actions.contains(&HostAction::Start) {
            self.hosted_capture.host_starts(host);
        }
        match self.host_bridge() {
            Some(bridge) => bridge.send(HostCommand {
                host: host.to_owned(),
                revision,
                actions,
            }),
            None => warn!("No host bridge, so {actions:?} for host {host} is dropped"),
        }
        revision
    }

    // Sends a batch to the host of the current track, if a host plays it, and returns its
    // revision.
    fn command_host(&mut self, actions: Vec<HostAction>) -> Option<u64> {
        let host = self.hosted.as_ref()?.track.host.clone();
        let moves = HostedPlayback::moves(&actions);
        let starts = actions.contains(&HostAction::Start);
        let revision = self.send_to_host(&host, actions);
        if let Some(hosted) = &mut self.hosted {
            hosted.latest_revision = revision;
            if moves {
                hosted.status_revision = revision;
            }
            if starts {
                hosted.started = false;
                #[cfg(any(test, target_os = "macos"))]
                {
                    hosted.start_revision = revision;
                }
            }
        }
        Some(revision)
    }

    // The batch that hands tracks over: the host's queue becomes `ids`, and the first of them
    // plays from `position`, or waits paused there.
    fn hand_over_actions(
        &self,
        ids: Vec<String>,
        position: Duration,
        play: bool,
    ) -> Vec<HostAction> {
        vec![
            HostAction::Set { ids },
            HostAction::Skip {
                index: 0,
                offset_ms: offset_ms(position),
            },
            HostAction::SetGain { gain: self.volume },
            if play {
                HostAction::Start
            } else {
                HostAction::Stop
            },
        ]
    }

    // Whether a hosted track can be handed to its host. Without a bridge, or with a host that
    // said it cannot play, it fails as a load does.
    fn check_host(&self, track: &HostedTrack) -> Result<()> {
        let (error, problem) = if self.host_bridge().is_none() {
            (
                RemoteAudioError::LibraryUnavailable,
                "no host bridge is set",
            )
        } else {
            match self.hosts_unable.get(&track.host) {
                None => return Ok(()),
                Some(UnavailableReason::AccessRevoked) => (
                    RemoteAudioError::AccessRevoked,
                    "the host is not authorized",
                ),
                Some(_) => (RemoteAudioError::LibraryUnavailable, "the host cannot play"),
            }
        };
        Err(anyhow::Error::new(error).context(format!(
            "Hosted track {} of {}: {problem}",
            track.key, track.host
        )))
    }

    // The track that Next goes to from the track at `index`, and the index it goes to, when the
    // host that plays `current` may get it in advance. Only a track of the same library is asked
    // about, so that telling costs no request to another library's service, and not one marked
    // unavailable. Under repeat-one the same track plays again, which its host is given anew at
    // its end.
    fn host_next_after(&self, index: usize, current: &PlayingItem) -> Option<(usize, PlayingItem)> {
        if self.playback_mode == PlaybackMode::RepeatOne || self.playlist.is_empty() {
            return None;
        }
        let PlayingItem::LibraryTrack { library_id, .. } = current else {
            return None;
        };
        let next = self.playback_strategy.next(index, self.playlist.len())?;
        let entry = self.playlist.get(self.resolve_index(next, true)?)?;
        match &entry.item {
            PlayingItem::LibraryTrack {
                library_id: next_library,
                ..
            } if next_library == library_id && !self.unavailable.contains_key(&entry.item) => {
                Some((next, entry.item.clone()))
            }
            _ => None,
        }
    }

    // The tracks that the host of the current track holds after it, as the play order stands:
    // those that Next goes to one after another, up to the first that the host may not get in
    // advance, and no more than the run limit. A play order that comes back to the current track
    // ends the run there.
    fn wanted_host_run(&self) -> Vec<PlayingItem> {
        let (Some(start), Some(current)) = (self.current_track_index, self.current_item.as_ref())
        else {
            return Vec::new();
        };
        let mut run = Vec::new();
        let mut index = start;
        while run.len() < self.host_run_limit {
            let Some((next, item)) = self.host_next_after(index, current) else {
                break;
            };
            if next == start {
                break;
            }
            run.push(item);
            index = next;
        }
        run
    }

    // Hands a hosted track to its host, which plays it from `position` in place of any output
    // here. The new `set` replaces whatever the host held. The track after it follows with an
    // `add`, once the resolver says that the same host plays it.
    fn start_hosted(
        &mut self,
        track: HostedTrack,
        loaded: LoadedTrack,
        position: Duration,
    ) -> Result<()> {
        self.suspend_output();
        if let Some(sink) = self.sink.take() {
            sink.stop();
        }
        self._stream = None;
        self.output_handle = None;
        self.active_stream_failure = None;
        self.active_buffer_health = None;
        self.last_reported_position.set(None);
        self.output_stale = false;
        self.restore_position = None;
        self.pending_seek = None;
        self.resume_after_interruption = false;
        let previous_host = match self.hosted.take() {
            // Another host takes over, so the one that played stops and forgets its tracks.
            Some(previous) if previous.track.host != track.host => {
                self.send_to_host(
                    &previous.track.host,
                    vec![HostAction::Stop, HostAction::Clear],
                );
                Some(previous.track.host)
            }
            previous => previous.map(|previous| previous.track.host),
        };

        let host = track.host.clone();
        let actions = self.hand_over_actions(vec![track.key.clone()], position, true);
        let revision = self.send_to_host(&host, actions);
        info!("Track handed to host {host}: {}", track.key);
        let now = Instant::now();
        self.hosted = Some(HostedPlayback {
            track,
            index: 0,
            since_revision: revision,
            #[cfg(any(test, target_os = "macos"))]
            start_revision: revision,
            status_revision: revision,
            latest_revision: revision,
            run: HostRun::default(),
            playing: true,
            position,
            reported_at: now,
            buffering: false,
            started_at: now,
            heard_at: None,
            started: false,
            recovered: false,
            ended: false,
        });
        if previous_host.as_ref() != Some(&host) {
            self.event_sender
                .send(PlayerEvent::HostedChanged(Some(host)))
                .context("Failed to send HostedChanged event")?;
        }

        let LoadedTrack {
            item,
            index,
            mapped,
            playlist_index,
            path,
        } = loaded;
        self.current_track_index = Some(index);
        self.current_track_mapped = mapped;
        self.current_item = Some(item.clone());
        self.current_track_path = Some(path.clone());
        self.current_track_duration = Duration::ZERO;
        self.current_track_origin = self
            .playlist
            .get(playlist_index)
            .and_then(|entry| entry.origin.clone());
        self.realtime_fft.set_playback_active(false);
        self.state = InternalPlaybackState::Playing;
        self.event_sender
            .send(PlayerEvent::Playing {
                item,
                index: playlist_index,
                path,
                playback_mode: self.playback_mode,
                position,
            })
            .context("Failed to send the state of the hosted track")?;
        self.start_listen(position, true, Instant::now());
        self.complete_load_completions(Ok(()));
        Ok(())
    }

    // Hands the current track to its host again where it stands, playing or paused as it was,
    // after the host lost it, together with the tracks of the run that the host held. Not once
    // the track ended or while another track loads.
    fn hand_over_again(&mut self) {
        if self.state == InternalPlaybackState::Loading {
            return;
        }
        let Some(hosted) = &self.hosted else {
            return;
        };
        if hosted.ended {
            return;
        }
        let mut ids = vec![hosted.track.key.clone()];
        ids.extend(
            hosted
                .run
                .queued
                .iter()
                .map(|queued| queued.track.key.clone()),
        );
        let (host, position, playing) =
            (hosted.track.host.clone(), hosted.position(), hosted.playing);
        info!("Handing the track to host {host} again at {position:?}");
        let actions = self.hand_over_actions(ids, position, playing);
        let revision = self.send_to_host(&host, actions);
        if let Some(hosted) = &mut self.hosted {
            hosted.index = 0;
            hosted.since_revision = revision;
            hosted.status_revision = revision;
            hosted.latest_revision = revision;
            for queued in &mut hosted.run.queued {
                queued.revision = revision;
            }
            hosted.report(position, playing);
            hosted.started_at = Instant::now();
            hosted.heard_at = None;
            hosted.started = false;
        }
    }

    // The host no longer holds the current track where the player put it: it reported no current
    // entry, as after a restart, or another track at the current track's index. The track goes
    // to the host again once, and fails if the host loses it again.
    fn host_lost_track(&mut self) -> Result<()> {
        let Some(hosted) = &mut self.hosted else {
            return Ok(());
        };
        if hosted.ended || self.state == InternalPlaybackState::Loading {
            return Ok(());
        }
        if hosted.recovered {
            warn!("Host {} lost its track again", hosted.track.host);
            return self.hosted_failed(UnavailableReason::SourceUnreachable, None);
        }
        hosted.recovered = true;
        self.hand_over_again();
        Ok(())
    }

    // The current track stops being hosted, so its host stops and forgets what it held. Returns
    // whether a hosted track was current.
    fn release_host(&mut self) -> Result<bool> {
        let Some(hosted) = self.hosted.take() else {
            return Ok(false);
        };
        self.send_to_host(
            &hosted.track.host,
            vec![HostAction::Stop, HostAction::Clear],
        );
        self.event_sender
            .send(PlayerEvent::HostedChanged(None))
            .context("Failed to send HostedChanged event")?;
        Ok(true)
    }

    // A track starts to load while the host plays the current one. The host loses the tracks it
    // holds after the current one, from the tail, so that it stops at the end of the current
    // track rather than play on into its run until the new track takes over. A load that fails
    // leaves the run to the next command, which fills it again.
    fn cut_host_run(&mut self) {
        let Some(hosted) = &mut self.hosted else {
            return;
        };
        if hosted.ended {
            return;
        }
        let stale = hosted.run.cut_from(0, hosted.index);
        if !stale.is_empty() {
            self.command_host(stale);
        }
    }

    // Keeps the tracks that the host holds after the current one in step with the play order. It
    // runs after every command and acts only where the run that follows changed: the host loses
    // the tracks it holds from the first one that no longer follows on, at once and from the
    // tail, so that it does not move on to them, and gets the tracks that follow now one after
    // another, each once the resolver says that it plays that one too. A lookup still running for
    // a track that no longer follows stops.
    fn sync_host_run(&mut self) {
        let Some(hosted) = &self.hosted else {
            return;
        };
        // A track that loads replaces what the host holds.
        if hosted.ended || self.state == InternalPlaybackState::Loading {
            return;
        }
        let wanted = self.wanted_host_run();
        let Some(hosted) = &mut self.hosted else {
            return;
        };
        let run = &mut hosted.run;
        let kept = run
            .queued
            .iter()
            .zip(&wanted)
            .take_while(|(queued, item)| queued.item == **item)
            .count();
        let settled = kept == run.queued.len()
            && match run.tail.item() {
                Some(item) => wanted.get(kept) == Some(item),
                None => wanted.len() == kept,
            };
        if settled {
            return;
        }
        let stale = run.cut_from(kept, hosted.index);
        let host = hosted.track.host.clone();
        if !stale.is_empty() {
            self.command_host(stale);
        }
        let Some(item) = wanted.into_iter().nth(kept) else {
            return;
        };
        self.host_run_request += 1;
        let request = self.host_run_request;
        let resolver = match self.source_resolver.read() {
            Ok(slot) => slot.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        };
        let commands = self.commands_sender.clone();
        let asked = item.clone();
        let lookup = tokio::spawn(async move {
            let track = match resolver {
                Some(resolver) => hosted_by(&resolver, &asked, &host).await,
                None => None,
            };
            if commands
                .send(PlayerCommand::HostRunResolved { request, track })
                .is_err()
            {
                debug!("The player stopped before it heard whether host {host} plays {asked}");
            }
        });
        if let Some(hosted) = &mut self.hosted {
            hosted.run.tail = RunTail::Resolving {
                request,
                item,
                _lookup: Lookup(lookup),
            };
        }
    }

    // The resolver said whether the host of the current track plays the track after the last
    // one it holds. A track it plays joins the tail of the host's queue, and the next command
    // goes on with the track after it. An answer to an older question, or one that comes while
    // another track loads, is dropped.
    fn host_run_resolved(&mut self, request: u64, track: Option<HostedTrack>) {
        let loading = self.state == InternalPlaybackState::Loading;
        let Some(hosted) = &mut self.hosted else {
            return;
        };
        let RunTail::Resolving {
            request: asked,
            item,
            ..
        } = &hosted.run.tail
        else {
            return;
        };
        if *asked != request {
            return;
        }
        let item = item.clone();
        if loading || hosted.ended {
            hosted.run.tail = RunTail::Nothing;
            return;
        }
        let Some(track) = track else {
            hosted.run.tail = RunTail::Declined { item };
            return;
        };
        hosted.run.tail = RunTail::Nothing;
        let add = HostAction::Add {
            ids: vec![track.key.clone()],
        };
        let Some(revision) = self.command_host(vec![add]) else {
            return;
        };
        info!("Host {} holds a track ahead: {}", track.host, track.key);
        if let Some(hosted) = &mut self.hosted {
            hosted.run.queued.push(QueuedTrack {
                item,
                track,
                revision,
            });
        }
    }

    // Makes the track that the host holds `steps` entries after the current one current, without
    // handing it over again, as long as Next goes from the current track through the tracks that
    // the host holds before it to it. Those between count as played through, as the host played
    // them; the current one is the caller's to count. Returns whether it moved.
    fn move_along_run(&mut self, steps: usize, playing: bool, position: Duration) -> Result<bool> {
        let (Some(hosted), Some(mut index)) = (&self.hosted, self.current_track_index) else {
            return Ok(false);
        };
        if steps == 0 || steps > hosted.run.queued.len() || self.playlist.is_empty() {
            return Ok(false);
        }
        // Where Next goes, step by step, as long as it brings the tracks that the host holds.
        let mut passed = Vec::with_capacity(steps);
        for queued in &hosted.run.queued[..steps] {
            let Some(next) = self.playback_strategy.next(index, self.playlist.len()) else {
                return Ok(false);
            };
            let Some(at) = self.resolve_index(next, true).filter(|at| {
                self.playlist
                    .get(*at)
                    .is_some_and(|entry| entry.item == queued.item)
            }) else {
                return Ok(false);
            };
            passed.push((next, at));
            index = next;
        }
        let Some(hosted) = &mut self.hosted else {
            return Ok(false);
        };
        let mut moved = hosted.run.queued.drain(..steps).collect::<Vec<_>>();
        let Some(arrived) = moved.pop() else {
            return Ok(false);
        };
        let path = arrived.track.path();
        hosted.track = arrived.track;
        hosted.index = host_index(hosted.index, steps);
        hosted.since_revision = arrived.revision;
        hosted.report(position, playing);
        hosted.started_at = Instant::now();
        hosted.heard_at = None;
        hosted.recovered = false;
        // The host played the tracks between while the player did not hear it, so none of their
        // time counts as listened here.
        for (between, (_, at)) in moved.into_iter().zip(&passed) {
            let origin = self
                .playlist
                .get(*at)
                .and_then(|entry| entry.origin.clone());
            self.end_of_track(
                between.item.clone(),
                *at,
                between.track.path(),
                Duration::ZERO,
                None,
            )?;
            let _ = self
                .event_sender
                .send(PlayerEvent::TrackEnded(TrackEndedEvent {
                    item: between.item,
                    origin,
                    listened: Duration::ZERO,
                    started_at: None,
                    duration: Duration::ZERO,
                    ended_naturally: true,
                }));
        }
        self.current_track_index = Some(index);
        self.current_track_mapped = true;
        self.current_item = Some(arrived.item);
        self.current_track_path = Some(path);
        self.state = if playing {
            InternalPlaybackState::Playing
        } else {
            InternalPlaybackState::Paused
        };
        self.listen_continues = false;
        self.listen.reset(position, playing, Instant::now());
        self.listen_ended_emitted = false;
        self.current_track_duration = Duration::ZERO;
        self.current_track_origin = self
            .current_playlist_index()
            .and_then(|idx| self.playlist.get(idx))
            .and_then(|entry| entry.origin.clone());
        self.send_track_state(playing, position)?;
        Ok(true)
    }

    // Counts the track `item` at playlist position `index` as played through, with the time
    // that was heard of it and when that began.
    fn end_of_track(
        &self,
        item: PlayingItem,
        index: usize,
        path: PathBuf,
        listened: Duration,
        started_at: Option<SystemTime>,
    ) -> Result<()> {
        self.event_sender
            .send(PlayerEvent::EndOfTrack {
                item,
                index,
                path,
                playback_mode: self.playback_mode,
                listened,
                started_at,
            })
            .with_context(|| "Failed to send EndOfTrack event")
    }

    // Counts the current track as played through, with the time heard of it up to now: a host
    // reports where its track stands only now and then. Returns whether there was a track.
    fn end_current_track(&mut self) -> Result<bool> {
        let (Some(item), Some(index), Some(path)) = (
            self.current_item.clone(),
            self.current_playlist_index(),
            self.current_track_path.clone(),
        ) else {
            return Ok(false);
        };
        if let Some(hosted) = &self.hosted {
            self.listen
                .update(hosted.position(), hosted.playing, Instant::now());
        }
        if !self.listen_ended_emitted {
            let listened = self.listen.heard();
            let started_at = self.listen.started_at();
            self.listen_ended_emitted = true;
            let _ = self
                .event_sender
                .send(PlayerEvent::TrackEnded(TrackEndedEvent {
                    item: item.clone(),
                    origin: self.current_track_origin.clone(),
                    listened,
                    started_at,
                    duration: self.current_track_duration,
                    ended_naturally: true,
                }));
            self.end_of_track(item, index, path, listened, started_at)?;
        }
        Ok(true)
    }

    // The host moved past the tracks it holds up to the entry `steps` after the current one, but
    // the player does not hold that entry, or its run no longer follows on to it, as when an edit
    // took tracks out as the host played on. The tracks it holds where the host passed them, the
    // longest stretch from the start of the run that still follows on, count as played through,
    // as the host played them, and the track after them loads and is handed over anew, which
    // replaces the host's queue. None that the host played plays again.
    fn host_moved_past_run(&mut self, steps: usize, playing: bool, revision: u64) -> Result<()> {
        let held = self
            .hosted
            .as_ref()
            .map_or(0, |hosted| hosted.run.held_at(revision));
        for passed in (1..steps.min(held + 1)).rev() {
            if self.move_along_run(passed, playing, Duration::ZERO)? {
                if !self.end_current_track()? {
                    return Ok(());
                }
                break;
            }
        }
        if let Some(hosted) = &mut self.hosted {
            hosted.ended = true;
        }
        self.next_with(playing)
    }

    // The host moved on by itself to the entry `steps` after the current one, playing the track
    // `id`, which counts the current track as played through, and those between. When that is the
    // track the player queued there, and Next still goes to it, it becomes current without a new
    // hand-over. Otherwise the host moved on to a track that the player had taken out of its
    // queue as it did: the current track ends once, and the track that comes next loads and is
    // handed over anew, which replaces the host's queue.
    fn host_moved_on(
        &mut self,
        steps: usize,
        id: Option<&str>,
        playing: bool,
        position: Duration,
        buffering: bool,
        revision: u64,
    ) -> Result<()> {
        if !self.end_current_track()? {
            return Ok(());
        }
        let queued = self.hosted.as_ref().is_some_and(|hosted| {
            steps <= hosted.run.held_at(revision)
                && steps
                    .checked_sub(1)
                    .and_then(|last| hosted.run.queued.get(last))
                    .is_some_and(|queued| Some(queued.track.key.as_str()) == id)
        });
        if queued && self.move_along_run(steps, playing, position)? {
            if let Some(hosted) = &mut self.hosted {
                hosted.buffering = buffering;
                hosted.heard_at = Some(Instant::now());
                hosted.started = true;
            }
            return Ok(());
        }
        warn!("The host moved on to a track that does not come next: {id:?}");
        self.host_moved_past_run(steps, playing, revision)
    }

    // Next while the host holds the track that Next goes to: the host skips to it, as it would
    // move on by itself at the end of the current track, and nothing is handed over again.
    // Returns whether it did.
    fn skip_to_host_next(&mut self) -> Result<bool> {
        let Some(hosted) = &self.hosted else {
            return Ok(false);
        };
        if hosted.ended || self.state == InternalPlaybackState::Loading {
            return Ok(false);
        }
        let Some(queued_next) = hosted.run.queued.first() else {
            return Ok(false);
        };
        let Some(current_index) = self.current_track_index else {
            return Ok(false);
        };
        if self.playlist.is_empty() {
            return Ok(false);
        }
        let can_advance = self
            .playback_strategy
            .next(current_index, self.playlist.len())
            .and_then(|next| self.resolve_index(next, true))
            .and_then(|at| self.playlist.get(at))
            .is_some_and(|entry| entry.item == queued_next.item);
        if !can_advance {
            return Ok(false);
        }
        let skip = HostAction::Skip {
            index: host_index(hosted.index, 1),
            offset_ms: 0,
        };
        self.flush_abandoned_listen();
        if !self.move_along_run(1, true, Duration::ZERO)? {
            return Ok(false);
        }
        self.command_host(vec![skip, HostAction::Start]);
        info!("Skipped to the track that the host holds next");
        Ok(true)
    }

    // Notes that the loop runs now, after it last ran at `last_run`. A time that the process did
    // not run meanwhile is left out of the hosted track's place and its host's deadlines, by
    // whichever of a command and the tick comes first after it.
    fn note_run(&mut self, last_run: &mut Instant) {
        let now = Instant::now();
        let gap = now.saturating_duration_since(*last_run);
        *last_run = now;
        if gap > FROZEN_GAP {
            self.resume_after_freeze(gap.saturating_sub(self.current_progress_interval()));
        }
    }

    // The process did not run for `gap`, as in an app that the system suspended, and no report
    // of the host could reach the player meanwhile. That time does not count against the host of
    // the current track, which may well have played on: it has as long to report as it had when
    // the player stopped. Nor does the track's place run on through it, as the player cannot tell
    // what the host did meanwhile until it reports.
    fn resume_after_freeze(&mut self, gap: Duration) {
        let Some(hosted) = &mut self.hosted else {
            return;
        };
        info!("The player did not run for {gap:?}, so the host's deadlines leave that out");
        let now = Instant::now();
        hosted.started_at = (hosted.started_at + gap).min(now);
        hosted.reported_at = (hosted.reported_at + gap).min(now);
        if let Some(heard) = &mut hosted.heard_at {
            *heard = (*heard + gap).min(now);
        }
    }

    // Whether the host of a track that is to play went quiet for too long: it did not report in
    // time after it was told to play, or it stopped reporting. A track that loads takes over
    // anyway.
    fn host_overdue(&self, hosted: &HostedPlayback) -> bool {
        if !hosted.playing || hosted.ended || self.state == InternalPlaybackState::Loading {
            return false;
        }
        let (since, limit) = match hosted.heard_at {
            None => (hosted.started_at, HOST_STATUS_TIMEOUT),
            Some(heard) => (heard.max(hosted.started_at), HOST_SILENCE_TIMEOUT),
        };
        since.elapsed() >= limit
    }

    // The host can play again, so the tracks it refused are no longer unavailable for that.
    fn clear_host_refusals(&mut self, host: &str) -> Result<()> {
        let refused = self
            .host_refused
            .iter()
            .filter(|(_, by)| by.as_str() == host)
            .map(|(item, _)| item.clone())
            .collect::<Vec<_>>();
        for item in refused {
            self.clear_unavailable(Some(item))?;
        }
        Ok(())
    }

    // Fails the current hosted track when its host went quiet for too long. Returns whether it did.
    fn fail_overdue_host(&mut self) -> Result<bool> {
        let Some(hosted) = self
            .hosted
            .as_ref()
            .filter(|hosted| self.host_overdue(hosted))
        else {
            return Ok(false);
        };
        warn!(
            "Host {} did not report on its track in time",
            hosted.track.host
        );
        self.hosted_failed(UnavailableReason::SourceUnreachable, None)?;
        Ok(true)
    }

    // Play and Pause of a hosted track go to its host. While another track loads, the hosted one
    // follows them as an older track's sink does.
    fn set_hosted_playing(&mut self, playing: bool, loading: bool) -> Result<()> {
        let Some(hosted) = &mut self.hosted else {
            return Ok(());
        };
        let position = hosted.position();
        hosted.report(position, playing);
        if playing {
            hosted.started_at = Instant::now();
        }
        // Counts the segment that ended here, as play and pause of a track this player plays do.
        let observed_at = Instant::now();
        if playing {
            let was_playing = self.state == InternalPlaybackState::Playing;
            self.listen.update(position, was_playing, observed_at);
            if !was_playing {
                self.listen.rebase(position, !loading, observed_at);
            }
        } else {
            self.listen.update(position, false, observed_at);
        }
        self.command_host(vec![if playing {
            HostAction::Start
        } else {
            HostAction::Stop
        }]);
        self.send_track_state(playing, position)?;
        if !playing {
            self.record_paused_progress(position);
        }
        if !loading {
            self.state = if playing {
                InternalPlaybackState::Playing
            } else {
                InternalPlaybackState::Paused
            };
        }
        Ok(())
    }

    // A seek moves the current track only: the track the host holds next stays.
    fn seek_hosted_inner(&mut self, position: Duration, emit_state: bool) -> Result<SeekOutcome> {
        let Some(hosted) = &mut self.hosted else {
            return Ok(SeekOutcome::CannotApply);
        };
        let playing = hosted.playing;
        let before = hosted.position();
        hosted.report(position, playing);
        // The move itself is not listening.
        let observed_at = Instant::now();
        self.listen.update(before, playing, observed_at);
        self.listen.rebase(position, playing, observed_at);
        let skip = HostAction::Skip {
            index: hosted.index,
            offset_ms: offset_ms(position),
        };
        self.command_host(vec![skip]);
        info!("Seeking the hosted track to {position:?}");
        if emit_state {
            self.send_track_state(playing, position)?;
        }
        Ok(SeekOutcome::Applied)
    }

    fn host_event(&mut self, event: HostEvent) -> Result<()> {
        let loading = self.state == InternalPlaybackState::Loading;
        match event {
            HostEvent::HostReady {
                host,
                authorized,
                can_play,
                shows_in_media_controls,
                #[cfg(any(test, target_os = "macos"))]
                own_volume,
                ..
            } => {
                #[cfg(any(test, target_os = "macos"))]
                if own_volume {
                    self.hosts_own_volume.insert(host.clone());
                } else {
                    self.hosts_own_volume.remove(&host);
                }
                let changed = if shows_in_media_controls {
                    self.hosts_unshown.remove(&host)
                } else {
                    self.hosts_unshown.insert(host.clone())
                };
                if changed {
                    self.event_sender
                        .send(PlayerEvent::HostMediaControls {
                            host: host.clone(),
                            shows_in_media_controls,
                        })
                        .context("Failed to send HostMediaControls event")?;
                }
                let current = self
                    .hosted
                    .as_ref()
                    .is_some_and(|hosted| hosted.track.host == host);
                let refusal = if !authorized {
                    Some(UnavailableReason::AccessRevoked)
                } else if !can_play {
                    Some(UnavailableReason::LibraryUnavailable)
                } else {
                    None
                };
                match refusal {
                    Some(reason) => {
                        warn!("Host {host} cannot play: {reason:?}");
                        self.hosts_unable.insert(host.clone(), reason);
                        if current {
                            return self.hosted_failed(reason, Some(host));
                        }
                    }
                    None => {
                        self.hosts_unable.remove(&host);
                        self.clear_host_refusals(&host)?;
                        // A host that comes up again lost what it held.
                        if current {
                            self.hand_over_again();
                        }
                    }
                }
            }
            HostEvent::JukeboxStatus {
                host,
                revision,
                current_index,
                current_id,
                playing,
                position_ms,
                buffering,
            } => {
                let Some(hosted) = self.hosted.as_mut().filter(|hosted| {
                    hosted.track.host == host
                        && (hosted.status_revision..=hosted.latest_revision).contains(&revision)
                }) else {
                    return Ok(());
                };
                let position = Duration::from_millis(position_ms);
                match current_index {
                    Some(index)
                        if index == hosted.index
                            && current_id.as_deref() == Some(hosted.track.key.as_str()) =>
                    {
                        let changed = hosted.playing != playing;
                        hosted.report(position, playing);
                        hosted.buffering = buffering;
                        hosted.heard_at = Some(Instant::now());
                        hosted.started = true;
                        if changed {
                            self.send_track_state(playing, position)?;
                            if !loading {
                                self.state = if playing {
                                    InternalPlaybackState::Playing
                                } else {
                                    InternalPlaybackState::Paused
                                };
                            }
                        }
                    }
                    // The host holds no track, as after a restart, or another one where the
                    // current track should be.
                    None => return self.host_lost_track(),
                    Some(index) if index == hosted.index => {
                        warn!("Host {host} holds {current_id:?} where the current track should be");
                        return self.host_lost_track();
                    }
                    Some(index) if index > hosted.index => {
                        // As with a track that ends while another loads, the load takes over.
                        if hosted.ended || loading {
                            return Ok(());
                        }
                        let steps = usize::try_from(index - hosted.index).unwrap_or(usize::MAX);
                        return self.host_moved_on(
                            steps,
                            current_id.as_deref(),
                            playing,
                            position,
                            buffering,
                            revision,
                        );
                    }
                    Some(index) => {
                        debug!("Ignoring a status of host {host} about entry {index}");
                    }
                }
            }
            HostEvent::JukeboxItemFailed {
                host,
                revision,
                index,
                reason,
            } => {
                let Some(hosted) = self
                    .hosted
                    .as_mut()
                    .filter(|hosted| hosted.track.host == host)
                else {
                    return Ok(());
                };
                if hosted.is_current(revision, index) {
                    warn!("Host {host} failed to play its track: {reason:?}");
                    return self.hosted_failed(reason.into(), None);
                }
                // The host failed a track it holds after the current one, and does not move on
                // to it. That track and those after it leave the host's queue, from the tail, and
                // the run ends before it. It is handed over as usual once it is current, failing
                // then if it still does.
                let failed = index
                    .checked_sub(hosted.index + 1)
                    .and_then(|offset| usize::try_from(offset).ok())
                    .filter(|offset| {
                        hosted.run.queued.get(*offset).is_some_and(|queued| {
                            (queued.revision..=hosted.latest_revision).contains(&revision)
                        })
                    });
                if let Some(offset) = failed {
                    warn!("Host {host} cannot play the track it holds at {index}: {reason:?}");
                    let item = hosted.run.queued[offset].item.clone();
                    let stale = hosted.run.cut_from(offset, hosted.index);
                    hosted.run.tail = RunTail::Declined { item };
                    self.command_host(stale);
                }
            }
            HostEvent::JukeboxEnded {
                host,
                revision,
                index,
            } => {
                let Some(hosted) = self.hosted.as_ref().filter(|hosted| {
                    hosted.track.host == host
                        && (hosted.since_revision..=hosted.latest_revision).contains(&revision)
                        && !hosted.ended
                }) else {
                    return Ok(());
                };
                // An entry before the current one ended before the host moved on to the current
                // one, which plays on.
                if index.is_some_and(|index| index < hosted.index) {
                    debug!("Ignoring an end of host {host} about entry {index:?}");
                    return Ok(());
                }
                // A track the user paused just as it ended leaves the next one paused.
                let play = hosted.playing;
                // The host played on through the tracks it held after the current one while it
                // could not report, and the last of them ended. They all played through.
                let ahead = index
                    .and_then(|index| index.checked_sub(hosted.index))
                    .filter(|steps| *steps > 0);
                if let Some(steps) = ahead
                    && !loading
                {
                    let held = hosted.run.held_at(revision);
                    if !self.end_current_track()? {
                        return Ok(());
                    }
                    let steps = usize::try_from(steps).unwrap_or(usize::MAX);
                    if steps > held || !self.move_along_run(steps, play, Duration::ZERO)? {
                        warn!("Host {host} ended an entry that the player does not hold there");
                        return self.host_moved_past_run(steps, play, revision);
                    }
                }
                let Some(hosted) = &mut self.hosted else {
                    return Ok(());
                };
                let position = hosted.position();
                hosted.report(position, false);
                hosted.ended = true;
                // As with an older track's sink that runs out while a track loads, the end
                // either started this load or was skipped by the listener.
                if loading {
                    return Ok(());
                }
                if !self.end_current_track()? {
                    return Ok(());
                }
                if self.state != InternalPlaybackState::Stopped {
                    self.next_with(play)?;
                }
            }
            HostEvent::Unknown => {}
        }
        Ok(())
    }

    // The host cannot play the current track. It is marked unavailable and playback moves on, as
    // after a stream that fails. While another track loads, that track takes over instead.
    // `refused_by` is the host, when the cause is that it said it cannot play.
    fn hosted_failed(
        &mut self,
        reason: UnavailableReason,
        refused_by: Option<String>,
    ) -> Result<()> {
        let (Some(item), Some(failed_index)) =
            (self.current_item.clone(), self.current_playlist_index())
        else {
            return Ok(());
        };
        let Some(play) = self.hosted.as_ref().map(|hosted| hosted.playing) else {
            return Ok(());
        };
        let loading = self.state == InternalPlaybackState::Loading;
        if loading {
            // The host lets go of the track it failed, so that Play and Pause meanwhile wait for
            // the track that loads rather than go to it.
            self.release_host()?;
        } else {
            self.stop()?;
        }
        self.mark_unavailable(&item, reason, refused_by);
        self.flush_playlist_update()?;
        self.event_sender
            .send(PlayerEvent::Unavailable(item, reason))?;
        if loading {
            return Ok(());
        }
        if let Some(next) = self.find_available_after(failed_index) {
            self.load_chain(Some(next), play)?;
        } else {
            self.event_sender.send(PlayerEvent::EndOfPlaylist)?;
        }
        Ok(())
    }
}

fn inherited_block_for_insert(
    playlist: &[PlaylistItem],
    index: usize,
    current_item: Option<&PlayingItem>,
) -> Option<HandoffBlockId> {
    let left = index.checked_sub(1).and_then(|left| playlist.get(left));
    let right = playlist.get(index);
    let between_same_block = left
        .and_then(|item| item.block)
        .filter(|block| right.is_some_and(|item| item.block == Some(*block)));
    between_same_block.or_else(|| {
        left.and_then(|item| item.block).filter(|block| {
            !playlist[index..]
                .iter()
                .any(|item| item.block == Some(*block))
                && current_item.is_some_and(|current| {
                    playlist
                        .iter()
                        .any(|entry| entry.block == Some(*block) && &entry.item == current)
                })
        })
    })
}

#[cfg(test)]
mod stream_open_tests {
    use super::*;
    use crate::player::{AudioRequest, LibraryPlaybackSource, RemoteAudioSource};
    use futures::future::BoxFuture;
    use std::collections::{HashMap, HashSet};
    use std::env;
    use std::fs;
    use std::future;
    use std::io;
    use std::io::{Read, Seek, SeekFrom};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{Receiver, channel};
    use tokio::task;
    use tokio::time as tokio_time;
    const TEST_DEADLINE: Duration = Duration::from_secs(60);
    use tokio::runtime::Handle;

    fn opendal_fsio(config: fsio::OpenDalConfig) -> Result<Arc<FsIo>> {
        Ok(Arc::new(FsIo::new_opendal(config, Handle::current())?))
    }

    async fn decode_opendal_asset(fsio: Arc<FsIo>) -> Result<()> {
        let source = open_local_source(fsio, PathBuf::from("startup_0.ogg"), None).await?;
        let duration = source
            .total_duration()
            .context("decoded duration missing")?;
        anyhow::ensure!(duration > Duration::from_secs(1));
        let samples = task::spawn_blocking(move || -> Result<usize> {
            let mut source = source;
            source
                .try_seek(duration.saturating_sub(Duration::from_millis(500)))
                .map_err(|error| anyhow!("seek failed: {error}"))?;
            let mut samples = 0usize;
            while source.next().is_some() {
                samples += 1;
            }
            Ok(samples)
        })
        .await??;
        anyhow::ensure!(samples > 0, "seek near the end produced no samples");
        Ok(())
    }

    #[tokio::test]
    async fn opendal_track_decodes_seeks_and_finishes_on_current_thread() -> Result<()> {
        use fsio::{OpenDalConfig, test_fixtures::WebDavFixture};

        tokio_time::timeout(TEST_DEADLINE, async {
            let asset = include_bytes!("../../assets/startup_0.ogg").to_vec();
            let fixture = WebDavFixture::start(vec![("startup_0.ogg".into(), asset)]).await?;
            let fsio = opendal_fsio(OpenDalConfig::WebDav {
                endpoint: fixture.endpoint.clone(),
                root: "/dav/library/".into(),
                username: "user".into(),
                password: "pass".into(),
            })?;
            decode_opendal_asset(fsio).await?;
            anyhow::ensure!(fixture.write_requests().is_empty());
            Ok::<_, anyhow::Error>(())
        })
        .await
        .context("current-thread OpenDAL decode timed out")??;
        Ok(())
    }

    #[tokio::test]
    async fn opendal_s3_track_decodes_seeks_and_finishes_on_current_thread() -> Result<()> {
        use fsio::{OpenDalConfig, test_fixtures::S3Fixture};

        tokio_time::timeout(TEST_DEADLINE, async {
            let fixture = S3Fixture::start(vec![(
                "startup_0.ogg".into(),
                include_bytes!("../../assets/startup_0.ogg").to_vec(),
            )])
            .await?;
            let fsio = opendal_fsio(OpenDalConfig::S3 {
                endpoint: fixture.endpoint.clone(),
                bucket: "bucket".into(),
                region: "us-east-1".into(),
                root: "/library/".into(),
                access_key_id: "access".into(),
                secret_access_key: "secret".into(),
            })?;
            decode_opendal_asset(fsio).await
        })
        .await
        .context("current-thread OpenDAL S3 decode timed out")??;
        Ok(())
    }

    #[tokio::test]
    async fn a_local_open_failure_is_not_a_remote_source_failure() -> Result<()> {
        let fsio = Arc::new(FsIo::new());
        assert_eq!(fsio.storage(), StorageLocation::Local);
        let error = open_local_source(fsio, PathBuf::from("/no/such/dir/missing.ogg"), None)
            .await
            .expect_err("a missing local file must fail the source");
        anyhow::ensure!(
            error.downcast_ref::<RemoteAudioError>().is_none(),
            "a local failure was mapped to a remote one: {error:#}"
        );
        anyhow::ensure!(error.downcast_ref::<FileIoError>().is_some());
        Ok(())
    }

    #[tokio::test]
    async fn rejected_opendal_credentials_are_a_typed_source_failure() -> Result<()> {
        use fsio::{OpenDalConfig, test_fixtures::WebDavFixture};

        tokio_time::timeout(TEST_DEADLINE, async {
            let fixture = WebDavFixture::start(vec![(
                "startup_0.ogg".into(),
                include_bytes!("../../assets/startup_0.ogg").to_vec(),
            )])
            .await?;
            let fsio = opendal_fsio(OpenDalConfig::WebDav {
                endpoint: fixture.endpoint.clone(),
                root: "/dav/library/".into(),
                username: "user".into(),
                password: "wrong".into(),
            })?;
            let error = open_local_source(fsio, PathBuf::from("startup_0.ogg"), None)
                .await
                .expect_err("rejected credentials must fail the source");
            anyhow::ensure!(
                UnavailableReason::classify(&error) == UnavailableReason::AccessRevoked,
                "OpenDAL error was not classified as a typed access failure: {error:#}"
            );
            Ok::<_, anyhow::Error>(())
        })
        .await
        .context("current-thread credential failure timed out")??;
        Ok(())
    }
    use tokio::sync::Notify;
    use tokio::task::LocalSet;
    use uuid::Uuid;

    struct FailingRequest;
    impl AudioRequest for FailingRequest {
        fn get(
            &self,
            _: Option<(u64, Option<u64>)>,
        ) -> BoxFuture<'static, Result<reqwest::Response>> {
            Box::pin(async { anyhow::bail!("request failed") })
        }
    }
    struct Resolver(CancellationToken);
    impl PlaybackSourceResolver for Resolver {
        fn resolve(&self, _: i32) -> BoxFuture<'static, Result<RemoteAudioSource>> {
            let cancellation = self.0.clone();
            Box::pin(async move {
                Ok(RemoteAudioSource {
                    request: Arc::new(FailingRequest),
                    url: "http://localhost/audio".into(),
                    extension: "mp3".into(),
                    size: 1,
                    cancellation,
                    failure_reason: Arc::new(Mutex::new(None)),
                })
            })
        }
    }
    #[tokio::test]
    async fn failed_stream_creation_cancels_watcher() {
        let token = CancellationToken::new();
        let resolver: Arc<dyn PlaybackSourceResolver> = Arc::new(Resolver(token.clone()));
        assert!(open_library_stream(&resolver, 1).await.is_err());
        assert!(token.is_cancelled());
    }

    #[tokio::test]
    async fn source_start_timeout_uses_unavailable_network_reason() {
        let error = bound_source_start(Duration::from_millis(1), async {
            future::pending::<Result<()>>().await
        })
        .await
        .expect_err("a source that never starts must time out");
        assert_eq!(
            UnavailableReason::classify(&error),
            UnavailableReason::SourceUnreachable
        );
    }

    #[tokio::test]
    async fn library_init_timeout_uses_library_unavailable_reason() {
        let error = bound_library_init(Duration::from_millis(1), async {
            future::pending::<Result<()>>().await
        })
        .await
        .expect_err("a library that never initializes must time out");
        assert_eq!(
            UnavailableReason::classify(&error),
            UnavailableReason::LibraryUnavailable
        );
    }

    struct StalledReader {
        release: Arc<Mutex<Receiver<()>>>,
        released: Arc<AtomicBool>,
        probe_finished: Arc<Notify>,
    }

    impl Read for StalledReader {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            if !self.released.swap(true, Ordering::SeqCst) {
                self.release.lock().unwrap().recv().unwrap();
            }
            self.probe_finished.notify_one();
            Ok(0)
        }
    }

    impl Seek for StalledReader {
        fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
            Ok(0)
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn blocking_decoder_probe_respects_source_start_timeout() -> Result<()> {
        let (release_sender, release_receiver) = channel();
        let probe_finished = Arc::new(Notify::new());

        let reader = StalledReader {
            release: Arc::new(Mutex::new(release_receiver)),
            released: Arc::new(AtomicBool::new(false)),
            probe_finished: probe_finished.clone(),
        };
        let result = tokio_time::timeout(
            TEST_DEADLINE,
            bound_source_start(
                Duration::from_millis(25),
                probe_decoder(
                    reader,
                    Some("ogg".to_owned()),
                    None,
                    OggLayoutMode::AssumeChained,
                ),
            ),
        )
        .await?;
        let error = match result {
            Ok(_) => panic!("blocking decoder probe must be bounded"),
            Err(error) => error,
        };
        assert_eq!(
            UnavailableReason::classify(&error),
            UnavailableReason::SourceUnreachable
        );
        release_sender.send(()).unwrap();
        tokio_time::timeout(TEST_DEADLINE, probe_finished.notified()).await?;
        Ok(())
    }

    pub(super) struct DelayedResolver {
        ids: Arc<Mutex<Vec<i32>>>,
        started: Arc<Notify>,
        release: Arc<Notify>,
        file_ids: Arc<HashMap<Uuid, i32>>,
        file_path: PathBuf,
        blocked_ids: Arc<HashSet<i32>>,
    }

    impl PlaybackSourceResolver for DelayedResolver {
        fn for_library(
            &self,
            _: String,
        ) -> BoxFuture<'static, Result<Option<LibraryPlaybackSource>>> {
            let ids = self.ids.clone();
            let started = self.started.clone();
            let release = self.release.clone();
            let file_ids = self.file_ids.clone();
            let file_path = self.file_path.clone();
            let blocked_ids = self.blocked_ids.clone();
            Box::pin(async move {
                Ok(Some(LibraryPlaybackSource {
                    fsio: Arc::new(FsIo::new()),
                    resolver: Arc::new(DelayedLibraryResolver {
                        ids,
                        started,
                        release,
                        file_ids,
                        file_path,
                        blocked_ids,
                    }),
                }))
            })
        }

        fn resolve(&self, _: i32) -> BoxFuture<'static, Result<RemoteAudioSource>> {
            Box::pin(async { anyhow::bail!("unexpected remote source resolution") })
        }
    }

    struct DelayedLibraryResolver {
        ids: Arc<Mutex<Vec<i32>>>,
        started: Arc<Notify>,
        release: Arc<Notify>,
        file_ids: Arc<HashMap<Uuid, i32>>,
        file_path: PathBuf,
        blocked_ids: Arc<HashSet<i32>>,
    }

    impl PlaybackSourceResolver for DelayedLibraryResolver {
        fn resolve_id(&self, file_uuid: Uuid) -> BoxFuture<'static, Result<Option<i32>>> {
            let id = self.file_ids.get(&file_uuid).copied();
            Box::pin(async move { Ok(id) })
        }

        fn requires_stream(&self, id: i32) -> BoxFuture<'static, Result<bool>> {
            let ids = self.ids.clone();
            let started = self.started.clone();
            let release = self.release.clone();
            let blocked_ids = self.blocked_ids.clone();
            Box::pin(async move {
                ids.lock().unwrap().push(id);
                if blocked_ids.contains(&id) {
                    started.notify_one();
                    release.notified().await;
                }
                Ok(false)
            })
        }

        fn local_path(&self, _: i32) -> BoxFuture<'static, Result<Option<PathBuf>>> {
            let path = self.file_path.clone();
            Box::pin(async move { Ok(Some(path)) })
        }

        fn resolve(&self, _: i32) -> BoxFuture<'static, Result<RemoteAudioSource>> {
            Box::pin(async { anyhow::bail!("unexpected remote source resolution") })
        }
    }

    pub(super) fn delayed_resolver_fixture(
        file_uuids: &[Uuid],
        ids: Arc<Mutex<Vec<i32>>>,
        started: Arc<Notify>,
        release: Arc<Notify>,
        blocked_ids: &[i32],
    ) -> (Arc<DelayedResolver>, PathBuf) {
        delayed_resolver_fixture_with_samples(file_uuids, ids, started, release, blocked_ids, 2)
    }

    // Every track is the same silent 8 kHz mono WAV file with `samples` samples.
    pub(super) fn delayed_resolver_fixture_with_samples(
        file_uuids: &[Uuid],
        ids: Arc<Mutex<Vec<i32>>>,
        started: Arc<Notify>,
        release: Arc<Notify>,
        blocked_ids: &[i32],
        samples: u32,
    ) -> (Arc<DelayedResolver>, PathBuf) {
        let wav_path = env::temp_dir().join(format!("playback-{}.wav", Uuid::new_v4()));
        let data_len = samples * 2;
        let mut wav = Vec::with_capacity(44 + data_len as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_len).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&8_000_u32.to_le_bytes());
        wav.extend_from_slice(&16_000_u32.to_le_bytes());
        wav.extend_from_slice(&2_u16.to_le_bytes());
        wav.extend_from_slice(&16_u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        wav.resize(wav.len() + data_len as usize, 0);
        fs::write(&wav_path, wav).unwrap();
        let resolver = Arc::new(DelayedResolver {
            ids,
            started,
            release,
            file_ids: Arc::new(
                file_uuids
                    .iter()
                    .enumerate()
                    .map(|(index, file_uuid)| (*file_uuid, index as i32 + 1))
                    .collect(),
            ),
            file_path: wav_path.clone(),
            blocked_ids: Arc::new(blocked_ids.iter().copied().collect()),
        });
        (resolver, wav_path)
    }

    #[tokio::test]
    async fn newest_switch_during_load_replaces_the_pending_track() -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
        let ids = Arc::new(Mutex::new(Vec::new()));
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (resolver, wav_path) = delayed_resolver_fixture(
            &file_uuids,
            ids.clone(),
            started.clone(),
            release.clone(),
            &[1],
        );
        let (commands_sender, commands) = mpsc::unbounded_channel();
        let (event_sender, _events) = mpsc::unbounded_channel();
        let mut internal = PlayerInternal::new(
            commands,
            event_sender,
            CancellationToken::new(),
            commands_sender.clone(),
            Arc::new(FsIo::new_noop()),
            PcmTap::new(),
            Arc::new(RwLock::new(Some(resolver))),
            Arc::new(crate::output_stream::DeviceOutputs),
        );
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    commands_sender.send(PlayerCommand::AddToPlaylist {
                        tracks: file_uuids
                            .iter()
                            .map(|file_uuid| {
                                (
                                    PlayingItem::LibraryTrack {
                                        library_id,
                                        track: file_uuid.to_string(),
                                    },
                                    PlaybackSource::LibraryStream,
                                )
                            })
                            .collect(),
                        mode: AddMode::AppendToEnd,
                        revision: None,
                    })?;
                    commands_sender.send(PlayerCommand::Switch(0))?;
                    tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                    commands_sender.send(PlayerCommand::Switch(2))?;
                    release.notify_one();

                    tokio_time::timeout(TEST_DEADLINE, async {
                        loop {
                            if ids.lock().unwrap().len() >= 2 {
                                break;
                            }
                            task::yield_now().await;
                        }
                    })
                    .await?;
                    assert_eq!(&*ids.lock().unwrap(), &[1, 3]);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn clear_replace_during_load_finishes_on_the_new_first_track() -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
        let ids = Arc::new(Mutex::new(Vec::new()));
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (resolver, wav_path) = delayed_resolver_fixture(
            &file_uuids,
            ids.clone(),
            started.clone(),
            release.clone(),
            &[1, 2],
        );
        let (commands_sender, commands) = mpsc::unbounded_channel();
        let (event_sender, mut events) = mpsc::unbounded_channel();
        let mut internal = PlayerInternal::new(
            commands,
            event_sender,
            CancellationToken::new(),
            commands_sender.clone(),
            Arc::new(FsIo::new_noop()),
            PcmTap::new(),
            Arc::new(RwLock::new(Some(resolver))),
            Arc::new(crate::output_stream::DeviceOutputs),
        );
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let track = |file_uuid: Uuid| {
                        (
                            PlayingItem::LibraryTrack {
                                library_id,
                                track: file_uuid.to_string(),
                            },
                            PlaybackSource::LibraryStream,
                        )
                    };
                    commands_sender.send(PlayerCommand::AddToPlaylist {
                        tracks: vec![track(file_uuids[0])],
                        mode: AddMode::AppendToEnd,
                        revision: None,
                    })?;
                    commands_sender.send(PlayerCommand::Switch(0))?;
                    tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                    commands_sender.send(PlayerCommand::ClearPlaylist { revision: None })?;
                    commands_sender.send(PlayerCommand::AddToPlaylist {
                        tracks: vec![track(file_uuids[1]), track(file_uuids[2])],
                        mode: AddMode::AppendToEnd,
                        revision: None,
                    })?;
                    commands_sender.send(PlayerCommand::Switch(0))?;
                    commands_sender.send(PlayerCommand::Play)?;
                    tokio_time::timeout(TEST_DEADLINE, async {
                        loop {
                            if ids.lock().unwrap().len() >= 2 {
                                break;
                            }
                            task::yield_now().await;
                        }
                    })
                    .await?;
                    release.notify_one();
                    release.notify_one();

                    let expected = PlayingItem::LibraryTrack {
                        library_id,
                        track: file_uuids[1].to_string(),
                    };
                    tokio_time::timeout(TEST_DEADLINE, async {
                        loop {
                            if let Some(PlayerEvent::Playing { item, .. }) = events.recv().await
                                && item == expected
                            {
                                break;
                            }
                        }
                    })
                    .await?;
                    assert_eq!(&*ids.lock().unwrap(), &[1, 2]);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn stop_during_load_drops_the_late_completion() -> Result<()> {
        let file_uuids = [Uuid::new_v4()];
        let ids = Arc::new(Mutex::new(Vec::new()));
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (resolver, wav_path) =
            delayed_resolver_fixture(&file_uuids, ids, started.clone(), release.clone(), &[1]);
        let (commands_sender, commands) = mpsc::unbounded_channel();
        let (event_sender, mut events) = mpsc::unbounded_channel();
        let mut internal = PlayerInternal::new(
            commands,
            event_sender,
            CancellationToken::new(),
            commands_sender.clone(),
            Arc::new(FsIo::new_noop()),
            PcmTap::new(),
            Arc::new(RwLock::new(Some(resolver))),
            Arc::new(crate::output_stream::DeviceOutputs),
        );
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let expected = PlayingItem::LibraryTrack {
                        library_id,
                        track: file_uuids[0].to_string(),
                    };
                    commands_sender.send(PlayerCommand::AddToPlaylist {
                        tracks: vec![(expected.clone(), PlaybackSource::LibraryStream)],
                        mode: AddMode::AppendToEnd,
                        revision: None,
                    })?;
                    commands_sender.send(PlayerCommand::Switch(0))?;
                    tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                    commands_sender.send(PlayerCommand::Stop)?;
                    release.notify_one();
                    commands_sender.send(PlayerCommand::SetVolume(0.5))?;
                    tokio_time::timeout(TEST_DEADLINE, async {
                        loop {
                            match events.recv().await {
                                Some(PlayerEvent::VolumeUpdate(_)) => break,
                                Some(_) => {}
                                None => panic!("player events closed"),
                            }
                        }
                    })
                    .await?;
                    tokio_time::sleep(Duration::from_millis(250)).await;
                    while let Ok(event) = events.try_recv() {
                        assert!(!matches!(
                            event,
                            PlayerEvent::Loaded { item, .. } | PlayerEvent::Playing { item, .. }
                                if item == expected
                        ));
                    }

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }
}

// The player's state machine: loads, play and pause, seeks, and what happens to the output.
#[cfg(test)]
mod playback_state_tests {
    use super::stream_open_tests::{
        DelayedResolver, delayed_resolver_fixture, delayed_resolver_fixture_with_samples,
    };
    use super::*;
    use crate::output_stream::FakeSuspend;
    use crate::player::PlaylistLoad;
    use rodio::DeviceSinkError;
    use std::any;
    use std::fs;
    use std::result;
    use std::thread;
    use tokio::task;
    use tokio::time as tokio_time;

    /// The outputs of these tests: fake ones that stop when suspended, as on iOS. They count how
    /// often the player opens, stops and starts an output again, and fail as many of the next
    /// opens and restarts as they are told to. They keep every output they open, so that a test
    /// can make one of them report a failure and see whether it is still open.
    #[derive(Default)]
    struct TestOutputs {
        failing_opens: Arc<AtomicUsize>,
        opens: Arc<AtomicUsize>,
        suspends: Arc<AtomicUsize>,
        resumes: Arc<AtomicUsize>,
        failing_resumes: Arc<AtomicUsize>,
        opened: OpenedOutputs,
    }

    /// The outputs a [`TestOutputs`] opened, in the order they opened.
    #[derive(Clone, Default)]
    struct OpenedOutputs(Arc<Mutex<Vec<OpenedOutput>>>);

    struct OpenedOutput {
        on_error: Arc<dyn Fn(cpal::Error) + Send + Sync>,
        handle: RuneOutputStreamHandle,
    }

    impl OpenedOutputs {
        /// Makes the output that opened `nth`, from 0, report that its device went away, as a
        /// device stream does whether or not the player still uses it.
        fn fail(&self, nth: usize) {
            self.report(nth, cpal::ErrorKind::DeviceNotAvailable);
        }

        /// Makes the output that opened `nth`, from 0, report an error of `kind`.
        fn report(&self, nth: usize, kind: cpal::ErrorKind) {
            let on_error = self.0.lock().unwrap()[nth].on_error.clone();
            on_error(kind.into());
        }

        /// Whether the output that opened `nth`, from 0, is still open, that is, still takes
        /// something to play.
        fn is_open(&self, nth: usize) -> bool {
            self.0.lock().unwrap()[nth]
                .handle
                .play_raw(rodio::source::Empty::new())
                .is_ok()
        }
    }

    impl Outputs for TestOutputs {
        fn open(
            &self,
            on_error: Arc<dyn Fn(cpal::Error) + Send + Sync>,
        ) -> result::Result<(RuneOutputStream, RuneOutputStreamHandle), DeviceSinkError> {
            self.opens.fetch_add(1, Ordering::SeqCst);
            if self
                .failing_opens
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok()
            {
                return Err(DeviceSinkError::NoDevice);
            }
            let (stream, handle) = RuneOutputStream::fake(FakeSuspend::Stops)?;
            self.opened.0.lock().unwrap().push(OpenedOutput {
                on_error,
                handle: handle.clone(),
            });
            Ok((stream, handle))
        }

        fn suspend(&self, stream: &RuneOutputStream) -> result::Result<(), cpal::Error> {
            let stopped = stream.suspend();
            if stream.is_suspended() {
                self.suspends.fetch_add(1, Ordering::SeqCst);
            }
            stopped
        }

        fn resume(&self, stream: &RuneOutputStream) -> Result<()> {
            self.resumes.fetch_add(1, Ordering::SeqCst);
            if self
                .failing_resumes
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok()
            {
                bail!("the test output refused to start again");
            }
            Ok(stream.resume()?)
        }
    }

    impl PlayerInternal {
        /// The outputs this player was made with.
        fn test_outputs(&self) -> &TestOutputs {
            (&*self.outputs as &dyn any::Any)
                .downcast_ref()
                .expect("the player of these tests has test outputs")
        }

        /// Lets the host hold at most `limit` tracks after the current hosted one.
        fn with_host_run_limit(mut self, limit: usize) -> Self {
            self.host_run_limit = limit;
            self
        }
    }

    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::channel;
    use tokio::runtime::Builder;
    use tokio::sync::Notify;
    use tokio::task::LocalSet;
    use uuid::Uuid;

    const TEST_DEADLINE: Duration = Duration::from_secs(60);

    fn library_engine(
        resolver: Arc<DelayedResolver>,
    ) -> (
        PlayerInternal,
        mpsc::UnboundedSender<PlayerCommand>,
        mpsc::UnboundedReceiver<PlayerEvent>,
    ) {
        let (commands_sender, commands) = mpsc::unbounded_channel();
        let (event_sender, events) = mpsc::unbounded_channel();
        let internal = PlayerInternal::new(
            commands,
            event_sender,
            CancellationToken::new(),
            commands_sender.clone(),
            Arc::new(FsIo::new_noop()),
            PcmTap::new(),
            Arc::new(RwLock::new(Some(resolver))),
            Arc::new(TestOutputs::default()),
        );
        (internal, commands_sender, events)
    }

    fn library_item(library_id: Uuid, file_uuid: Uuid) -> PlayingItem {
        PlayingItem::LibraryTrack {
            library_id,
            track: file_uuid.to_string(),
        }
    }

    fn library_tracks(library_id: Uuid, file_uuids: &[Uuid]) -> Vec<(PlayingItem, PlaybackSource)> {
        file_uuids
            .iter()
            .map(|file_uuid| {
                (
                    library_item(library_id, *file_uuid),
                    PlaybackSource::LibraryStream,
                )
            })
            .collect()
    }

    fn add_library_tracks(library_id: Uuid, file_uuids: &[Uuid]) -> PlayerCommand {
        PlayerCommand::AddToPlaylist {
            tracks: library_tracks(library_id, file_uuids),
            mode: AddMode::AppendToEnd,
            revision: None,
        }
    }

    fn completed_command(
        commands_sender: &mpsc::UnboundedSender<PlayerCommand>,
        command: PlayerCommand,
    ) -> oneshot::Receiver<result::Result<(), PlayerCommandError>> {
        let (response, receiver) = oneshot::channel();
        commands_sender
            .send(PlayerCommand::WithCompletion {
                command: Box::new(command),
                response,
            })
            .expect("player command receiver is alive");
        receiver
    }

    #[test]
    fn handoff_tags_propagate_only_inside_the_block_and_follow_queue_edits() -> Result<()> {
        let (commands_sender, commands) = mpsc::unbounded_channel();
        let (event_sender, _events) = mpsc::unbounded_channel();
        let mut internal = PlayerInternal::new(
            commands,
            event_sender,
            CancellationToken::new(),
            commands_sender,
            Arc::new(FsIo::new_noop()),
            PcmTap::new(),
            Arc::new(RwLock::new(None)),
            Arc::new(TestOutputs::default()),
        );
        let library_id = Uuid::new_v4();
        let block = HandoffBlockId(Uuid::new_v4());
        let ids = (0..6).map(|_| Uuid::new_v4()).collect::<Vec<_>>();
        internal.playlist = ids[..4]
            .iter()
            .enumerate()
            .map(|(index, id)| PlaylistItem {
                item: library_item(library_id, *id),
                source: PlaybackSource::LibraryStream,
                block: (index < 3).then_some(block),
                origin: None,
            })
            .collect();
        internal.current_item = Some(library_item(library_id, ids[1]));
        internal.current_track_index = Some(1);
        internal.state = InternalPlaybackState::Paused;

        internal.add_to_playlist_tagged(
            library_tracks(library_id, &[ids[4]]),
            AddMode::PlayNext,
            None,
        );
        assert_eq!(internal.playlist[2].block, Some(block));
        assert_eq!(internal.playlist[4].block, None);

        internal.current_item = Some(library_item(library_id, ids[2]));
        internal.current_track_index = Some(3);
        internal.add_to_playlist_tagged(
            library_tracks(library_id, &[ids[5]]),
            AddMode::PlayNext,
            None,
        );
        assert_eq!(internal.playlist[4].block, Some(block));
        assert_eq!(
            inherited_block_for_insert(&internal.playlist[..5], 5, internal.current_item.as_ref(),),
            Some(block)
        );

        let moved = internal.playlist[0].clone();
        internal.move_playlist_item(0, 5);
        assert_eq!(internal.playlist[5].item, moved.item);
        assert_eq!(internal.playlist[5].block, moved.block);
        internal.remove_from_playlist(5)?;

        internal.clear_playlist()?;
        internal.add_to_playlist_tagged(
            library_tracks(library_id, &[ids[0], ids[1]]),
            AddMode::AppendToEnd,
            None,
        );
        assert!(internal.playlist.iter().all(|item| item.block.is_none()));
        Ok(())
    }

    #[test]
    fn an_unsupported_stream_failure_is_reported_once_without_end_of_track() -> Result<()> {
        let (commands_sender, commands) = mpsc::unbounded_channel();
        let (event_sender, mut events) = mpsc::unbounded_channel();
        let outputs = Arc::new(TestOutputs::default());
        let mut internal = PlayerInternal::new(
            commands,
            event_sender,
            CancellationToken::new(),
            commands_sender,
            Arc::new(FsIo::new_noop()),
            PcmTap::new(),
            Arc::new(RwLock::new(None)),
            outputs.clone(),
        );
        let (stream, handle) = outputs.open(Arc::new(|_| {})).expect("fake output");
        internal.sink = Some(try_new_sink(&handle)?);
        internal._stream = Some(stream);
        internal.state = InternalPlaybackState::Playing;
        let item = library_item(Uuid::new_v4(), Uuid::new_v4());
        internal.current_item = Some(item.clone());
        internal.current_track_index = Some(0);
        internal.current_track_path = Some(PathBuf::from("chained.ogg"));
        internal.active_stream_failure =
            Some(Arc::new(Mutex::new(Some(UnavailableReason::Unreadable))));

        internal.send_progress()?;

        let mut received = Vec::new();
        while let Ok(event) = events.try_recv() {
            received.push(event);
        }
        assert!(
            received.iter().any(|event| matches!(
                event,
                PlayerEvent::Unavailable(found, UnavailableReason::Unreadable) if found == &item
            )),
            "the decoder failure was not reported as unavailable: {received:?}"
        );
        assert!(
            !received
                .iter()
                .any(|event| matches!(event, PlayerEvent::EndOfTrack { .. })),
            "an unsupported stream must not advance as an ordinary end of track: {received:?}"
        );
        Ok(())
    }

    // Waits for the next event that brings a track up, plays it or pauses it.
    async fn next_track_state(
        events: &mut mpsc::UnboundedReceiver<PlayerEvent>,
    ) -> Result<PlayerEvent> {
        tokio_time::timeout(TEST_DEADLINE, async {
            loop {
                match events.recv().await {
                    Some(
                        event @ (PlayerEvent::Loaded { .. }
                        | PlayerEvent::Playing { .. }
                        | PlayerEvent::Paused { .. }),
                    ) => return Ok(event),
                    Some(_) => {}
                    None => bail!("player events closed"),
                }
            }
        })
        .await?
    }

    // Samples in a five-second track, long enough for positions to mean something.
    const LONG_TRACK_SAMPLES: u32 = 5 * 8_000;

    fn position_of(event: &PlayerEvent) -> Duration {
        match event {
            PlayerEvent::Loaded { position, .. }
            | PlayerEvent::Playing { position, .. }
            | PlayerEvent::Paused { position, .. } => *position,
            _ => panic!("{event:?} has no position"),
        }
    }

    // The output thread may have moved on by a few milliseconds when a position is read.
    fn assert_about(position: Duration, expected: Duration) {
        assert!(
            position + Duration::from_millis(50) >= expected
                && position <= expected + Duration::from_millis(300),
            "{position:?} is not about {expected:?}"
        );
    }

    async fn expect_playing(
        events: &mut mpsc::UnboundedReceiver<PlayerEvent>,
        track: &PlayingItem,
    ) -> Result<Duration> {
        let event = next_track_state(events).await?;
        assert!(
            matches!(&event, PlayerEvent::Playing { item, .. } if item == track),
            "{event:?}"
        );
        Ok(position_of(&event))
    }

    async fn expect_paused(
        events: &mut mpsc::UnboundedReceiver<PlayerEvent>,
        track: &PlayingItem,
    ) -> Result<Duration> {
        let event = next_track_state(events).await?;
        assert!(
            matches!(&event, PlayerEvent::Paused { item, .. } if item == track),
            "{event:?}"
        );
        Ok(position_of(&event))
    }

    // Waits for the next progress report of a loaded track and returns its position.
    async fn next_progress(events: &mut mpsc::UnboundedReceiver<PlayerEvent>) -> Result<Duration> {
        tokio_time::timeout(TEST_DEADLINE, async {
            loop {
                match events.recv().await {
                    Some(PlayerEvent::Progress {
                        position,
                        ready: true,
                        ..
                    }) => return Ok(position),
                    Some(_) => {}
                    None => bail!("player events closed"),
                }
            }
        })
        .await?
    }

    async fn progress_at_or_after(
        events: &mut mpsc::UnboundedReceiver<PlayerEvent>,
        target: Duration,
    ) -> Result<Duration> {
        loop {
            let position = next_progress(events).await?;
            if position >= target {
                return Ok(position);
            }
        }
    }

    async fn wait_for_output_reopen(suspends: &AtomicUsize, resumes: &AtomicUsize) -> Result<()> {
        tokio_time::timeout(TEST_DEADLINE, async {
            while suspends.load(Ordering::SeqCst) == 0 || resumes.load(Ordering::SeqCst) == 0 {
                task::yield_now().await;
            }
        })
        .await?;
        Ok(())
    }

    // An engine whose tracks are five seconds long and load at once.
    fn long_track_engine(
        file_uuids: &[Uuid],
    ) -> (
        PlayerInternal,
        mpsc::UnboundedSender<PlayerCommand>,
        mpsc::UnboundedReceiver<PlayerEvent>,
        PathBuf,
    ) {
        let (resolver, wav_path) = delayed_resolver_fixture_with_samples(
            file_uuids,
            Arc::new(Mutex::new(Vec::new())),
            Arc::new(Notify::new()),
            Arc::new(Notify::new()),
            &[],
            LONG_TRACK_SAMPLES,
        );
        let (internal, commands_sender, events) = library_engine(resolver);
        (internal, commands_sender, events, wav_path)
    }

    // Queues one track and waits until playback has made measurable progress.
    async fn start_playing(
        commands_sender: &mpsc::UnboundedSender<PlayerCommand>,
        events: &mut mpsc::UnboundedReceiver<PlayerEvent>,
        file_uuid: Uuid,
    ) -> Result<PlayingItem> {
        let library_id = Uuid::new_v4();
        let track = library_item(library_id, file_uuid);
        commands_sender.send(add_library_tracks(library_id, &[file_uuid]))?;
        commands_sender.send(PlayerCommand::Switch(0))?;
        expect_playing(events, &track).await?;
        progress_at_or_after(events, Duration::from_millis(300)).await?;
        Ok(track)
    }

    #[tokio::test]
    async fn playlist_edit_uses_current_index_when_the_command_runs() -> Result<()> {
        let file_uuids = (0..8).map(|_| Uuid::new_v4()).collect::<Vec<_>>();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&file_uuids);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let original = library_tracks(library_id, &file_uuids[..5]);
                    commands_sender.send(PlayerCommand::AddToPlaylist {
                        tracks: original,
                        mode: AddMode::AppendToEnd,
                        revision: None,
                    })?;
                    commands_sender.send(PlayerCommand::Switch(2))?;
                    let target_c = library_item(library_id, file_uuids[2]);
                    expect_playing(&mut events, &target_c).await?;
                    let snapshot_index = 2;

                    commands_sender.send(PlayerCommand::Switch(3))?;
                    let target_d = library_item(library_id, file_uuids[3]);
                    expect_playing(&mut events, &target_d).await?;
                    assert_ne!(snapshot_index, 3);

                    commands_sender.send(PlayerCommand::EditPlaylist(
                        PlaylistEdit {
                            tracks: library_tracks(library_id, &file_uuids[5..8]),
                            placement: PlaylistPlacement::PlayNext,
                            playback_mode: None,
                            block: None,
                            origin: None,
                            item_origins: Vec::new(),
                            load: Some(PlaylistLoad {
                                start_index: 1,
                                position: Duration::from_secs(1),
                                play: false,
                            }),
                            started_playback: None,
                        },
                        None,
                    ))?;
                    let loaded = next_track_state(&mut events).await?;
                    assert!(
                        matches!(
                            loaded,
                        PlayerEvent::Loaded { ref item, index: 5, .. }
                            if *item == library_item(library_id, file_uuids[6])
                        ),
                        "{loaded:?}"
                    );

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn play_next_edit_appends_and_starts_when_stopped_with_a_stale_index() -> Result<()> {
        let file_uuids = (0..4).map(|_| Uuid::new_v4()).collect::<Vec<_>>();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&file_uuids);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    commands_sender.send(PlayerCommand::AddToPlaylist {
                        tracks: library_tracks(library_id, &file_uuids[..3]),
                        mode: AddMode::AppendToEnd,
                        revision: None,
                    })?;
                    commands_sender.send(PlayerCommand::Switch(1))?;
                    expect_playing(&mut events, &library_item(library_id, file_uuids[1])).await?;
                    commands_sender.send(PlayerCommand::Stop)?;

                    commands_sender.send(PlayerCommand::EditPlaylist(
                        PlaylistEdit {
                            tracks: library_tracks(library_id, &file_uuids[3..]),
                            placement: PlaylistPlacement::PlayNext,
                            playback_mode: None,
                            block: None,
                            origin: None,
                            item_origins: Vec::new(),
                            load: None,
                            started_playback: None,
                        },
                        None,
                    ))?;
                    let started = next_track_state(&mut events).await?;
                    assert!(
                        matches!(started, PlayerEvent::Playing { ref item, index: 3, .. }
                            if *item == library_item(library_id, file_uuids[3])),
                        "{started:?}"
                    );

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    // Play Next puts the whole selection directly after the track that plays, in its own order,
    // and leaves the rest of the queue behind it.
    #[tokio::test]
    async fn play_next_places_the_selection_after_the_playing_track() -> Result<()> {
        let file_uuids = (0..5).map(|_| Uuid::new_v4()).collect::<Vec<_>>();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&file_uuids);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let mut runner = Some(task::spawn_local(async move { internal.run().await }));
                async {
                    let library_id = Uuid::new_v4();
                    commands_sender.send(add_library_tracks(library_id, &file_uuids[..3]))?;
                    commands_sender.send(PlayerCommand::Switch(1))?;
                    expect_playing(&mut events, &library_item(library_id, file_uuids[1])).await?;

                    commands_sender.send(PlayerCommand::EditPlaylist(PlaylistEdit {
                        tracks: library_tracks(library_id, &file_uuids[3..]),
                        placement: PlaylistPlacement::PlayNext,
                        playback_mode: None,
                        block: None,
                        origin: None,
                        item_origins: Vec::new(),
                        load: None,
                        started_playback: None,
                    }, None))?;
                    let updated = tokio_time::timeout(TEST_DEADLINE, async {
                        loop {
                            match events.recv().await {
                                Some(PlayerEvent::PlaylistUpdated(items, _))
                                    if items.len() == file_uuids.len() =>
                                {
                                    return Ok(items);
                                }
                                Some(_) => {}
                                None => {
                                    let failure = runner
                                        .take()
                                        .expect("the player task is still running")
                                        .await;
                                    bail!(
                                        "player events closed before the playlist update: {failure:?}"
                                    );
                                }
                            }
                        }
                    })
                    .await??;
                    assert_eq!(
                        updated
                            .iter()
                            .map(|entry| entry.item.clone())
                            .collect::<Vec<_>>(),
                        [0, 1, 3, 4, 2].map(|index| library_item(library_id, file_uuids[index]))
                    );

                    for (index, file_uuid) in
                        [(2, file_uuids[3]), (3, file_uuids[4]), (4, file_uuids[2])]
                    {
                        commands_sender.send(PlayerCommand::Next)?;
                        let event = next_track_state(&mut events).await?;
                        assert!(
                            matches!(event, PlayerEvent::Playing { index: actual, ref item, .. }
                                if actual == index && *item == library_item(library_id, file_uuid)),
                            "{event:?}"
                        );
                    }

                    if let Some(runner) = runner.take() {
                        runner.abort();
                    }
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    async fn assert_nothing_plays(
        commands_sender: &mpsc::UnboundedSender<PlayerCommand>,
        events: &mut mpsc::UnboundedReceiver<PlayerEvent>,
    ) -> Result<()> {
        commands_sender.send(PlayerCommand::SetVolume(0.5))?;
        tokio_time::timeout(TEST_DEADLINE, async {
            loop {
                match events.recv().await {
                    Some(PlayerEvent::VolumeUpdate(_)) => break,
                    Some(PlayerEvent::Playing { .. }) => panic!("unexpected playback event"),
                    Some(_) => {}
                    None => panic!("player events closed"),
                }
            }
        })
        .await?;
        tokio_time::sleep(Duration::from_millis(150)).await;
        while let Ok(event) = events.try_recv() {
            assert!(!matches!(event, PlayerEvent::Playing { .. }), "{event:?}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn pause_during_load_brings_the_track_up_paused() -> Result<()> {
        let file_uuids = [Uuid::new_v4()];
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (resolver, wav_path) = delayed_resolver_fixture(
            &file_uuids,
            Arc::new(Mutex::new(Vec::new())),
            started.clone(),
            release.clone(),
            &[1],
        );
        let (mut internal, commands_sender, mut events) = library_engine(resolver);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let expected = library_item(library_id, file_uuids[0]);
                    commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                    commands_sender.send(PlayerCommand::Switch(0))?;
                    tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                    commands_sender.send(PlayerCommand::Pause)?;
                    release.notify_one();

                    let event = next_track_state(&mut events).await?;
                    assert!(
                        matches!(&event, PlayerEvent::Loaded { item, .. } if *item == expected),
                        "{event:?}"
                    );
                    assert_nothing_plays(&commands_sender, &mut events).await?;

                    // Play loads the track again to open its output, and the resolver holds it.
                    commands_sender.send(PlayerCommand::Play)?;
                    release.notify_one();
                    let event = next_track_state(&mut events).await?;
                    assert!(
                        matches!(&event, PlayerEvent::Playing { item, .. } if *item == expected),
                        "{event:?}"
                    );

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn pause_during_load_also_pauses_the_queued_track() -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4()];
        let ids = Arc::new(Mutex::new(Vec::new()));
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (resolver, wav_path) = delayed_resolver_fixture(
            &file_uuids,
            ids.clone(),
            started.clone(),
            release.clone(),
            &[1],
        );
        let (mut internal, commands_sender, mut events) = library_engine(resolver);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let expected = library_item(library_id, file_uuids[1]);
                    commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                    commands_sender.send(PlayerCommand::Switch(0))?;
                    tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                    commands_sender.send(PlayerCommand::Switch(1))?;
                    commands_sender.send(PlayerCommand::Pause)?;
                    release.notify_one();

                    let event = next_track_state(&mut events).await?;
                    assert!(
                        matches!(&event, PlayerEvent::Loaded { item, .. } if *item == expected),
                        "{event:?}"
                    );
                    assert_nothing_plays(&commands_sender, &mut events).await?;
                    assert_eq!(&*ids.lock().unwrap(), &[1, 2]);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn pause_while_switching_tracks_brings_the_new_track_up_paused() -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4()];
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (resolver, wav_path) = delayed_resolver_fixture_with_samples(
            &file_uuids,
            Arc::new(Mutex::new(Vec::new())),
            started.clone(),
            release.clone(),
            &[2],
            LONG_TRACK_SAMPLES,
        );
        let (mut internal, commands_sender, mut events) = library_engine(resolver);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let current = library_item(library_id, file_uuids[0]);
                    let expected = library_item(library_id, file_uuids[1]);
                    commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                    commands_sender.send(PlayerCommand::Switch(0))?;
                    expect_playing(&mut events, &current).await?;

                    commands_sender.send(PlayerCommand::Switch(1))?;
                    tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                    commands_sender.send(PlayerCommand::Pause)?;
                    let event = next_track_state(&mut events).await?;
                    assert!(
                        matches!(&event, PlayerEvent::Paused { item, .. } if *item == current),
                        "{event:?}"
                    );
                    release.notify_one();

                    let event = next_track_state(&mut events).await?;
                    assert!(
                        matches!(&event, PlayerEvent::Loaded { item, .. } if *item == expected),
                        "{event:?}"
                    );
                    assert_nothing_plays(&commands_sender, &mut events).await?;

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn play_after_pause_during_load_plays_the_loading_track() -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4()];
        let ids = Arc::new(Mutex::new(Vec::new()));
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (resolver, wav_path) = delayed_resolver_fixture(
            &file_uuids,
            ids.clone(),
            started.clone(),
            release.clone(),
            &[2],
        );
        let (mut internal, commands_sender, mut events) = library_engine(resolver);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let expected = library_item(library_id, file_uuids[1]);
                    commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                    commands_sender.send(PlayerCommand::Switch(1))?;
                    tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                    commands_sender.send(PlayerCommand::Pause)?;
                    commands_sender.send(PlayerCommand::Play)?;
                    release.notify_one();

                    let event = next_track_state(&mut events).await?;
                    assert!(
                        matches!(&event, PlayerEvent::Playing { item, .. } if *item == expected),
                        "{event:?}"
                    );
                    assert_eq!(&*ids.lock().unwrap(), &[2]);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn play_during_load_keeps_the_requested_track() -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4()];
        let ids = Arc::new(Mutex::new(Vec::new()));
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (resolver, wav_path) = delayed_resolver_fixture(
            &file_uuids,
            ids.clone(),
            started.clone(),
            release.clone(),
            &[2],
        );
        let (mut internal, commands_sender, mut events) = library_engine(resolver);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let expected = library_item(library_id, file_uuids[1]);
                    commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                    commands_sender.send(PlayerCommand::Switch(1))?;
                    commands_sender.send(PlayerCommand::Play)?;
                    tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                    release.notify_one();

                    let event = next_track_state(&mut events).await?;
                    assert!(
                        matches!(&event, PlayerEvent::Playing { item, .. } if *item == expected),
                        "{event:?}"
                    );
                    assert_eq!(&*ids.lock().unwrap(), &[2]);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn load_without_pause_still_plays() -> Result<()> {
        let file_uuids = [Uuid::new_v4()];
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (resolver, wav_path) = delayed_resolver_fixture(
            &file_uuids,
            Arc::new(Mutex::new(Vec::new())),
            started.clone(),
            release.clone(),
            &[1],
        );
        let (mut internal, commands_sender, mut events) = library_engine(resolver);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let expected = library_item(library_id, file_uuids[0]);
                    commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                    commands_sender.send(PlayerCommand::Switch(0))?;
                    tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                    release.notify_one();

                    let event = next_track_state(&mut events).await?;
                    assert!(
                        matches!(&event, PlayerEvent::Playing { item, .. } if *item == expected),
                        "{event:?}"
                    );

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn old_track_ending_during_a_load_keeps_the_chosen_track() -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
        let ids = Arc::new(Mutex::new(Vec::new()));
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (resolver, wav_path) = delayed_resolver_fixture_with_samples(
            &file_uuids,
            ids.clone(),
            started.clone(),
            release.clone(),
            &[3],
            LONG_TRACK_SAMPLES,
        );
        let (mut internal, commands_sender, mut events) = library_engine(resolver);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let library_id = Uuid::new_v4();
                let current = library_item(library_id, file_uuids[0]);
                let expected = library_item(library_id, file_uuids[2]);
                commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                commands_sender.send(PlayerCommand::Switch(0))?;
                let first = run_until_track_state(&mut internal, &mut events).await?;
                assert!(
                    matches!(&first, PlayerEvent::Playing { item, .. } if *item == current),
                    "{first:?}"
                );

                // Start loading the chosen track and pause the runner once it enters Loading.
                commands_sender.send(PlayerCommand::Switch(2))?;
                tokio_time::timeout(TEST_DEADLINE, async {
                    let runner = internal.run();
                    tokio::pin!(runner);
                    tokio::select! {
                        result = &mut runner => result,
                        _ = started.notified() => Ok(()),
                    }
                })
                .await??;
                assert_eq!(internal.state, InternalPlaybackState::Loading);

                // Replace the old track's sink with an empty one while the chosen track is still
                // loading, then run the production progress check directly (no wall-clock or 5.0s
                // boundary wait).
                let output_handle = internal
                    .output_handle
                    .as_ref()
                    .context("output handle missing")?;
                internal.sink = Some(try_new_sink(output_handle)?);
                assert!(internal.sink.as_ref().is_some_and(Player::empty));
                while events.try_recv().is_ok() {}
                internal.send_progress()?;
                assert_eq!(internal.state, InternalPlaybackState::Loading);

                let mut saw_end = false;
                while let Ok(event) = events.try_recv() {
                    if matches!(
                        event,
                        PlayerEvent::EndOfTrack { .. } | PlayerEvent::TrackEnded(_)
                    ) {
                        saw_end = true;
                    }
                }
                assert!(!saw_end, "old track end must be suppressed while loading");
                assert_eq!(&*ids.lock().unwrap(), &[1, 3]);

                // Once the chosen load finishes, it plays normally.
                release.notify_one();
                let event = run_until_track_state(&mut internal, &mut events).await?;
                assert!(
                    matches!(&event, PlayerEvent::Playing { item, .. } if *item == expected),
                    "{event:?}"
                );
                assert_eq!(&*ids.lock().unwrap(), &[1, 3]);

                let _ = fs::remove_file(wav_path);
                Ok::<(), anyhow::Error>(())
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn track_end_advances_once_while_the_next_track_loads() -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4()];
        let ids = Arc::new(Mutex::new(Vec::new()));
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (resolver, wav_path) = delayed_resolver_fixture(
            &file_uuids,
            ids.clone(),
            started.clone(),
            release.clone(),
            &[2],
        );
        let (mut internal, commands_sender, mut events) = library_engine(resolver);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let first = library_item(library_id, file_uuids[0]);
                    let second = library_item(library_id, file_uuids[1]);
                    commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                    commands_sender.send(PlayerCommand::Switch(0))?;
                    tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                    release.notify_one();

                    let mut ends = 0;
                    tokio_time::timeout(TEST_DEADLINE, async {
                        loop {
                            match events.recv().await {
                                Some(PlayerEvent::EndOfTrack { item, .. }) if item == first => {
                                    ends += 1
                                }
                                Some(PlayerEvent::Playing { item, .. }) if item == second => break,
                                Some(_) => {}
                                None => panic!("player events closed"),
                            }
                        }
                        Ok::<(), anyhow::Error>(())
                    })
                    .await??;
                    assert_eq!(ends, 1);
                    assert_eq!(&*ids.lock().unwrap(), &[1, 2]);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn end_of_track_reports_only_time_played_across_a_seek() -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4()];
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&file_uuids);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = tokio::task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let first = library_item(library_id, file_uuids[0]);
                    commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                    commands_sender.send(PlayerCommand::Switch(0))?;
                    expect_playing(&mut events, &first).await?;
                    progress_at_or_after(&mut events, Duration::from_secs(1)).await?;

                    commands_sender.send(PlayerCommand::Seek(4.0))?;
                    let listened = tokio::time::timeout(TEST_DEADLINE, async {
                        loop {
                            match events.recv().await {
                                Some(PlayerEvent::EndOfTrack { item, listened, .. })
                                    if item == first =>
                                {
                                    return Ok(listened);
                                }
                                Some(_) => {}
                                None => bail!("player events closed"),
                            }
                        }
                    })
                    .await??;

                    assert!(
                        listened >= Duration::from_secs(1),
                        "the played second before the seek was lost: {listened:?}"
                    );
                    assert!(
                        listened < Duration::from_secs(3),
                        "the seek was counted as listening: {listened:?}"
                    );

                    runner.abort();
                    let _ = std::fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn end_of_track_reports_when_the_track_started_playing() -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4()];
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&file_uuids);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = tokio::task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let first = library_item(library_id, file_uuids[0]);
                    commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                    let before = SystemTime::now();
                    commands_sender.send(PlayerCommand::Switch(0))?;
                    expect_playing(&mut events, &first).await?;
                    let playing_by = SystemTime::now();
                    progress_at_or_after(&mut events, Duration::from_secs(1)).await?;

                    commands_sender.send(PlayerCommand::Seek(4.0))?;
                    let started_at = tokio::time::timeout(TEST_DEADLINE, async {
                        loop {
                            match events.recv().await {
                                Some(PlayerEvent::EndOfTrack {
                                    item, started_at, ..
                                }) if item == first => {
                                    return Ok(started_at);
                                }
                                Some(_) => {}
                                None => bail!("player events closed"),
                            }
                        }
                    })
                    .await??;
                    let ended = SystemTime::now();

                    let started_at = started_at.context("the track ended without a start time")?;
                    assert!(
                        before <= started_at,
                        "the start {started_at:?} precedes the switch at {before:?}"
                    );
                    assert!(
                        started_at <= playing_by,
                        "the start {started_at:?} follows the playing report at {playing_by:?}"
                    );
                    let elapsed = ended.duration_since(started_at)?;
                    assert!(
                        elapsed >= Duration::from_secs(1),
                        "the end was reported as the start: {elapsed:?} before the end"
                    );

                    runner.abort();
                    let _ = std::fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn restore_position_is_not_applied_to_a_newer_track() -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4()];
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (resolver, wav_path) = delayed_resolver_fixture_with_samples(
            &file_uuids,
            Arc::new(Mutex::new(Vec::new())),
            started.clone(),
            release.clone(),
            &[1],
            LONG_TRACK_SAMPLES,
        );
        let (mut internal, commands_sender, mut events) = library_engine(resolver);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let expected = library_item(library_id, file_uuids[1]);
                    commands_sender.send(PlayerCommand::Restore {
                        tracks: library_tracks(library_id, &file_uuids),
                        index: Some(0),
                        position: Duration::from_secs(1),
                        mode: PlaybackMode::Sequential,
                    })?;
                    tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                    commands_sender.send(PlayerCommand::Load { index: 1 })?;
                    release.notify_one();

                    let event = next_track_state(&mut events).await?;
                    assert!(
                        matches!(&event, PlayerEvent::Loaded { item, position, .. }
                            if *item == expected && position.is_zero()),
                        "{event:?}"
                    );

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn restore_during_load_keeps_its_position_after_the_hand_off() -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4()];
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (resolver, wav_path) = delayed_resolver_fixture_with_samples(
            &file_uuids,
            Arc::new(Mutex::new(Vec::new())),
            started.clone(),
            release.clone(),
            &[1],
            LONG_TRACK_SAMPLES,
        );
        let (mut internal, commands_sender, mut events) = library_engine(resolver);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let expected = library_item(library_id, file_uuids[1]);
                    commands_sender.send(add_library_tracks(library_id, &file_uuids[..1]))?;
                    commands_sender.send(PlayerCommand::Switch(0))?;
                    tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                    commands_sender.send(PlayerCommand::Restore {
                        tracks: library_tracks(library_id, &file_uuids[1..]),
                        index: Some(1),
                        position: Duration::from_secs(1),
                        mode: PlaybackMode::Sequential,
                    })?;
                    release.notify_one();

                    let event = next_track_state(&mut events).await?;
                    assert!(
                        matches!(&event, PlayerEvent::Loaded { item, .. } if *item == expected),
                        "{event:?}"
                    );
                    assert_about(position_of(&event), Duration::from_secs(1));

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn interruption_that_ends_with_resume_plays_on_from_the_same_place() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let opens = internal.test_outputs().opens.clone();
        let resumes = internal.test_outputs().resumes.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let track = start_playing(&commands_sender, &mut events, file_uuid).await?;
                    commands_sender.send(PlayerCommand::Output(OutputEvent::Interrupted))?;
                    let paused_at = expect_paused(&mut events, &track).await?;
                    assert!(paused_at >= Duration::from_millis(300), "{paused_at:?}");

                    // The same output starts again, so the track is not loaded again.
                    commands_sender.send(PlayerCommand::Output(
                        OutputEvent::InterruptionEnded { resume: true },
                    ))?;
                    assert_about(expect_playing(&mut events, &track).await?, paused_at);
                    assert_eq!(opens.load(Ordering::SeqCst), 1);
                    assert_eq!(resumes.load(Ordering::SeqCst), 1);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn interruption_that_ends_without_resume_stays_paused_until_play() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let opens = internal.test_outputs().opens.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let track = start_playing(&commands_sender, &mut events, file_uuid).await?;
                    commands_sender.send(PlayerCommand::Output(OutputEvent::Interrupted))?;
                    let paused_at = expect_paused(&mut events, &track).await?;
                    commands_sender.send(PlayerCommand::Output(
                        OutputEvent::InterruptionEnded { resume: false },
                    ))?;
                    assert_nothing_plays(&commands_sender, &mut events).await?;
                    assert_eq!(opens.load(Ordering::SeqCst), 1);

                    commands_sender.send(PlayerCommand::Play)?;
                    assert_about(expect_playing(&mut events, &track).await?, paused_at);
                    assert_eq!(opens.load(Ordering::SeqCst), 1);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn paused_track_starts_its_output_again_on_play_after_an_interruption() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let opens = internal.test_outputs().opens.clone();
        let resumes = internal.test_outputs().resumes.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let track = start_playing(&commands_sender, &mut events, file_uuid).await?;
                    commands_sender.send(PlayerCommand::Pause)?;
                    let paused_at = expect_paused(&mut events, &track).await?;
                    commands_sender.send(PlayerCommand::Output(OutputEvent::Interrupted))?;
                    commands_sender.send(PlayerCommand::Output(
                        OutputEvent::InterruptionEnded { resume: true },
                    ))?;
                    assert_nothing_plays(&commands_sender, &mut events).await?;
                    assert_eq!(opens.load(Ordering::SeqCst), 1);

                    commands_sender.send(PlayerCommand::Play)?;
                    assert_about(expect_playing(&mut events, &track).await?, paused_at);
                    assert_eq!(opens.load(Ordering::SeqCst), 1);
                    assert_eq!(resumes.load(Ordering::SeqCst), 1);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn device_lost_pauses_and_cancels_the_resume_after_an_interruption() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let opens = internal.test_outputs().opens.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let track = start_playing(&commands_sender, &mut events, file_uuid).await?;
                    commands_sender.send(PlayerCommand::Output(OutputEvent::DeviceLost))?;
                    let paused_at = expect_paused(&mut events, &track).await?;
                    commands_sender.send(PlayerCommand::Play)?;
                    assert_about(expect_playing(&mut events, &track).await?, paused_at);

                    commands_sender.send(PlayerCommand::Output(OutputEvent::Interrupted))?;
                    expect_paused(&mut events, &track).await?;
                    commands_sender.send(PlayerCommand::Output(OutputEvent::DeviceLost))?;
                    commands_sender.send(PlayerCommand::Output(
                        OutputEvent::InterruptionEnded { resume: true },
                    ))?;
                    assert_nothing_plays(&commands_sender, &mut events).await?;
                    assert_eq!(opens.load(Ordering::SeqCst), 2);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn device_lost_during_a_load_brings_the_track_up_paused() -> Result<()> {
        let file_uuids = [Uuid::new_v4()];
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (resolver, wav_path) = delayed_resolver_fixture_with_samples(
            &file_uuids,
            Arc::new(Mutex::new(Vec::new())),
            started.clone(),
            release.clone(),
            &[1],
            LONG_TRACK_SAMPLES,
        );
        let (mut internal, commands_sender, mut events) = library_engine(resolver);
        let opens = internal.test_outputs().opens.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let track = library_item(library_id, file_uuids[0]);
                    commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                    commands_sender.send(PlayerCommand::Switch(0))?;
                    tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                    commands_sender.send(PlayerCommand::Output(OutputEvent::DeviceLost))?;
                    release.notify_one();

                    let event = next_track_state(&mut events).await?;
                    assert!(
                        matches!(&event, PlayerEvent::Loaded { item, .. } if *item == track),
                        "{event:?}"
                    );
                    assert_nothing_plays(&commands_sender, &mut events).await?;

                    // Play loads the track again, which the resolver holds, and opens the only
                    // output.
                    assert_eq!(opens.load(Ordering::SeqCst), 0);
                    commands_sender.send(PlayerCommand::Play)?;
                    release.notify_one();
                    expect_playing(&mut events, &track).await?;
                    assert_eq!(opens.load(Ordering::SeqCst), 1);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn device_added_while_playing_moves_playback_in_place() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let opens = internal.test_outputs().opens.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let track = start_playing(&commands_sender, &mut events, file_uuid).await?;
                    let playing_at = next_progress(&mut events).await?;
                    commands_sender.send(PlayerCommand::Output(OutputEvent::DeviceAdded))?;
                    assert_about(expect_playing(&mut events, &track).await?, playing_at);
                    assert_eq!(opens.load(Ordering::SeqCst), 2);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn device_added_while_playing_keeps_the_listened_time() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = tokio::task::spawn_local(async move { internal.run().await });
                async {
                    let track = start_playing(&commands_sender, &mut events, file_uuid).await?;
                    progress_at_or_after(&mut events, Duration::from_secs(1)).await?;
                    commands_sender.send(PlayerCommand::Output(OutputEvent::DeviceAdded))?;
                    expect_playing(&mut events, &track).await?;

                    // The reopen kept the second heard before it; this seek leaves only the
                    // short tail after the reopen to add to that total.
                    commands_sender.send(PlayerCommand::Seek(4.0))?;
                    let listened = tokio::time::timeout(TEST_DEADLINE, async {
                        loop {
                            match events.recv().await {
                                Some(PlayerEvent::EndOfTrack { item, listened, .. })
                                    if item == track =>
                                {
                                    return Ok(listened);
                                }
                                Some(_) => {}
                                None => bail!("player events closed"),
                            }
                        }
                    })
                    .await??;

                    assert!(
                        listened >= Duration::from_millis(1_500),
                        "the time heard before the reopen was lost: {listened:?}"
                    );

                    runner.abort();
                    let _ = std::fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn device_added_while_paused_waits_for_play() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let opens = internal.test_outputs().opens.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let track = start_playing(&commands_sender, &mut events, file_uuid).await?;
                    commands_sender.send(PlayerCommand::Pause)?;
                    let paused_at = expect_paused(&mut events, &track).await?;
                    commands_sender.send(PlayerCommand::Output(OutputEvent::DeviceAdded))?;
                    assert_nothing_plays(&commands_sender, &mut events).await?;
                    assert_eq!(opens.load(Ordering::SeqCst), 1);

                    commands_sender.send(PlayerCommand::Play)?;
                    assert_about(expect_playing(&mut events, &track).await?, paused_at);
                    assert_eq!(opens.load(Ordering::SeqCst), 2);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn a_paused_track_reports_its_place_once() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let track = start_playing(&commands_sender, &mut events, file_uuid).await?;
                    commands_sender.send(PlayerCommand::Pause)?;
                    expect_paused(&mut events, &track).await?;

                    // Ten progress ticks pass while nothing moves.
                    tokio_time::sleep(Duration::from_secs(1)).await;
                    let mut reports = 0;
                    while let Ok(event) = events.try_recv() {
                        if matches!(event, PlayerEvent::Progress { .. }) {
                            reports += 1;
                        }
                    }
                    assert!(reports <= 1, "{reports} progress reports while paused");

                    // A seek moves the paused track, and its place is reported again.
                    commands_sender.send(PlayerCommand::Seek(2.0))?;
                    assert_about(
                        expect_paused(&mut events, &track).await?,
                        Duration::from_secs(2),
                    );
                    assert_about(next_progress(&mut events).await?, Duration::from_secs(2));

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn failed_open_keeps_the_track_paused_in_place() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let opens = internal.test_outputs().opens.clone();
        let failing_opens = internal.test_outputs().failing_opens.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let track = start_playing(&commands_sender, &mut events, file_uuid).await?;
                    let playing_at = next_progress(&mut events).await?;
                    failing_opens.store(1, Ordering::SeqCst);
                    commands_sender.send(PlayerCommand::Output(OutputEvent::DeviceAdded))?;
                    let paused_at = expect_loaded(&mut events, &track).await?;
                    assert_about(paused_at, playing_at);

                    // The player still answers, and reports no progress without an output.
                    commands_sender.send(PlayerCommand::SetVolume(0.5))?;
                    tokio_time::timeout(TEST_DEADLINE, async {
                        loop {
                            match events.recv().await {
                                Some(PlayerEvent::VolumeUpdate(_)) => break,
                                Some(_) => {}
                                None => panic!("player events closed"),
                            }
                        }
                    })
                    .await?;
                    tokio_time::sleep(Duration::from_millis(250)).await;
                    while let Ok(event) = events.try_recv() {
                        assert!(!matches!(event, PlayerEvent::Progress { .. }), "{event:?}");
                    }

                    commands_sender.send(PlayerCommand::Play)?;
                    assert_about(expect_playing(&mut events, &track).await?, paused_at);
                    assert_eq!(opens.load(Ordering::SeqCst), 3);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn failed_reopen_keeps_the_listened_time() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let failing_opens = internal.test_outputs().failing_opens.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = tokio::task::spawn_local(async move { internal.run().await });
                async {
                    let track = start_playing(&commands_sender, &mut events, file_uuid).await?;
                    progress_at_or_after(&mut events, Duration::from_secs(1)).await?;
                    failing_opens.store(1, Ordering::SeqCst);
                    commands_sender.send(PlayerCommand::Output(OutputEvent::DeviceAdded))?;
                    expect_loaded(&mut events, &track).await?;

                    commands_sender.send(PlayerCommand::Play)?;
                    expect_playing(&mut events, &track).await?;
                    commands_sender.send(PlayerCommand::Seek(4.0))?;
                    let listened = tokio::time::timeout(TEST_DEADLINE, async {
                        loop {
                            match events.recv().await {
                                Some(PlayerEvent::EndOfTrack { item, listened, .. })
                                    if item == track =>
                                {
                                    return Ok(listened);
                                }
                                Some(_) => {}
                                None => bail!("player events closed"),
                            }
                        }
                    })
                    .await??;

                    assert!(
                        listened >= Duration::from_millis(1_500),
                        "the time heard before the failed reopen was lost: {listened:?}"
                    );

                    runner.abort();
                    let _ = std::fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn stream_error_while_playing_pauses_in_place() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let opens = internal.test_outputs().opens.clone();
        let outputs = internal.test_outputs().opened.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let track = start_playing(&commands_sender, &mut events, file_uuid).await?;
                    let playing_at = next_progress(&mut events).await?;
                    // A failing stream tends to say so more than once.
                    outputs.fail(0);
                    outputs.fail(0);
                    let paused_at = expect_paused(&mut events, &track).await?;
                    assert_about(paused_at, playing_at);
                    tokio_time::sleep(Duration::from_millis(150)).await;
                    while let Ok(event) = events.try_recv() {
                        assert!(
                            !matches!(
                                event,
                                PlayerEvent::Playing { .. } | PlayerEvent::Paused { .. }
                            ),
                            "{event:?}"
                        );
                    }
                    assert_eq!(opens.load(Ordering::SeqCst), 1);

                    commands_sender.send(PlayerCommand::Play)?;
                    assert_about(expect_playing(&mut events, &track).await?, paused_at);
                    assert_eq!(opens.load(Ordering::SeqCst), 2);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn an_underrun_while_playing_leaves_the_track_playing() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let opens = internal.test_outputs().opens.clone();
        let outputs = internal.test_outputs().opened.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let track = start_playing(&commands_sender, &mut events, file_uuid).await?;
                    let playing_at = next_progress(&mut events).await?;
                    // A stream that underran has recovered by itself: only a gap was heard, and
                    // the track plays on through the same output.
                    outputs.report(0, cpal::ErrorKind::Xrun);
                    outputs.report(0, cpal::ErrorKind::Xrun);
                    plays_on_to(&mut events, playing_at + Duration::from_millis(500)).await?;
                    assert!(outputs.is_open(0), "the output that underran was closed");
                    assert_eq!(opens.load(Ordering::SeqCst), 1);

                    // A failure of the same output still pauses the track there.
                    outputs.fail(0);
                    expect_paused(&mut events, &track).await?;
                    output_closes(&outputs, 0).await?;

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    // Waits until the track that plays has played to `target`, and fails as soon as it stops
    // playing before that: it pauses, comes up paused or stops.
    async fn plays_on_to(
        events: &mut mpsc::UnboundedReceiver<PlayerEvent>,
        target: Duration,
    ) -> Result<Duration> {
        tokio_time::timeout(TEST_DEADLINE, async {
            loop {
                match events.recv().await {
                    Some(PlayerEvent::Progress {
                        position,
                        ready: true,
                        ..
                    }) if position >= target => return Ok(position),
                    Some(
                        event @ (PlayerEvent::Paused { .. }
                        | PlayerEvent::Loaded { .. }
                        | PlayerEvent::Stopped),
                    ) => panic!("the track stopped playing before {target:?}: {event:?}"),
                    Some(_) => {}
                    None => bail!("player events closed"),
                }
            }
        })
        .await?
    }

    #[tokio::test]
    async fn late_errors_of_a_failed_output_stop_neither_its_replacement_nor_the_next_track()
    -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4()];
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&file_uuids);
        let opens = internal.test_outputs().opens.clone();
        let outputs = internal.test_outputs().opened.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let tracks = file_uuids.map(|file_uuid| library_item(library_id, file_uuid));
                    commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                    commands_sender.send(PlayerCommand::Switch(0))?;
                    expect_playing(&mut events, &tracks[0]).await?;
                    let playing_at =
                        progress_at_or_after(&mut events, Duration::from_millis(300)).await?;

                    // The device goes away while the track plays, and the track pauses there.
                    outputs.fail(0);
                    let paused_at = expect_paused(&mut events, &tracks[0]).await?;
                    assert_about(paused_at, playing_at);

                    // Once the device is back, play opens a new output where the track stood. The
                    // failed stream reported its failure over and over, and those reports still
                    // arrive after the new output plays. They stop neither it nor the output of
                    // the next track.
                    commands_sender.send(PlayerCommand::Play)?;
                    assert_about(expect_playing(&mut events, &tracks[0]).await?, paused_at);
                    assert_eq!(opens.load(Ordering::SeqCst), 2);
                    outputs.fail(0);
                    plays_on_to(&mut events, paused_at + Duration::from_millis(500)).await?;

                    commands_sender.send(PlayerCommand::Switch(1))?;
                    expect_playing(&mut events, &tracks[1]).await?;
                    // Track 1 reuses output 1; late errors from failed output 0 still must not
                    // interrupt playback.
                    assert_eq!(opens.load(Ordering::SeqCst), 2);
                    outputs.fail(0);
                    plays_on_to(&mut events, Duration::from_millis(500)).await?;

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn play_without_an_output_fails_and_a_later_play_plays_where_the_track_was_paused()
    -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4()];
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&file_uuids);
        let opens = internal.test_outputs().opens.clone();
        let failing_opens = internal.test_outputs().failing_opens.clone();
        let outputs = internal.test_outputs().opened.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let tracks = file_uuids.map(|file_uuid| library_item(library_id, file_uuid));
                    commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                    commands_sender.send(PlayerCommand::Switch(0))?;
                    expect_playing(&mut events, &tracks[0]).await?;
                    progress_at_or_after(&mut events, Duration::from_millis(300)).await?;
                    commands_sender.send(PlayerCommand::Pause)?;
                    let paused_at = expect_paused(&mut events, &tracks[0]).await?;

                    // The device goes away while the track is paused, and the track stays there.
                    outputs.fail(0);
                    assert_about(expect_paused(&mut events, &tracks[0]).await?, paused_at);

                    // Play while there is no device fails with the reason, and the track waits
                    // where it was.
                    failing_opens.store(1, Ordering::SeqCst);
                    let play = completed_command(&commands_sender, PlayerCommand::Play);
                    assert_about(expect_loaded(&mut events, &tracks[0]).await?, paused_at);
                    assert_eq!(
                        tokio_time::timeout(TEST_DEADLINE, play).await??,
                        Err(PlayerCommandError::OutputUnavailable)
                    );

                    // Once the device is back, play opens an output there. The late reports of
                    // the failed stream stop neither it nor the output of the next track.
                    let play = completed_command(&commands_sender, PlayerCommand::Play);
                    assert_about(expect_playing(&mut events, &tracks[0]).await?, paused_at);
                    assert_eq!(tokio_time::timeout(TEST_DEADLINE, play).await??, Ok(()));
                    outputs.fail(0);
                    plays_on_to(&mut events, paused_at + Duration::from_millis(500)).await?;

                    commands_sender.send(PlayerCommand::Switch(1))?;
                    expect_playing(&mut events, &tracks[1]).await?;
                    // Track 1 reuses the healthy output (open #3); late errors from failed output 0
                    // still must not interrupt playback.
                    assert_eq!(opens.load(Ordering::SeqCst), 3);
                    outputs.fail(0);
                    plays_on_to(&mut events, Duration::from_millis(500)).await?;

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    // Waits until the output that opened `nth`, from 0, has closed. A fake output closes on a
    // thread of its own, which this polls.
    async fn output_closes(outputs: &OpenedOutputs, nth: usize) -> Result<()> {
        tokio_time::timeout(TEST_DEADLINE, async {
            while outputs.is_open(nth) {
                tokio_time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .with_context(|| format!("the output that opened {nth} failed and is still open"))
    }

    #[tokio::test]
    async fn an_output_that_failed_is_closed_at_once() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let outputs = internal.test_outputs().opened.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    // A device stream that failed plays nothing more, and goes on reporting its
                    // failure for as long as it is open, on Linux a million times a second. So
                    // it is not kept while its track waits paused for the next play...
                    let track = start_playing(&commands_sender, &mut events, file_uuid).await?;
                    outputs.fail(0);
                    expect_paused(&mut events, &track).await?;
                    output_closes(&outputs, 0).await?;

                    // ...nor once playback stopped, until a track plays again.
                    commands_sender.send(PlayerCommand::Play)?;
                    expect_playing(&mut events, &track).await?;
                    commands_sender.send(PlayerCommand::Stop)?;
                    tokio_time::timeout(TEST_DEADLINE, async {
                        while !matches!(events.recv().await, Some(PlayerEvent::Stopped) | None) {}
                    })
                    .await?;
                    outputs.fail(1);
                    output_closes(&outputs, 1).await?;

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn seek_while_the_output_is_stale_resumes_there() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let opens = internal.test_outputs().opens.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let track = start_playing(&commands_sender, &mut events, file_uuid).await?;
                    commands_sender.send(PlayerCommand::Output(OutputEvent::DeviceLost))?;
                    expect_paused(&mut events, &track).await?;
                    commands_sender.send(PlayerCommand::Seek(2.0))?;
                    assert_about(
                        expect_paused(&mut events, &track).await?,
                        Duration::from_secs(2),
                    );

                    commands_sender.send(PlayerCommand::Play)?;
                    assert_about(
                        expect_playing(&mut events, &track).await?,
                        Duration::from_secs(2),
                    );
                    assert_eq!(opens.load(Ordering::SeqCst), 2);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn seek_during_an_interruption_resumes_there() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let opens = internal.test_outputs().opens.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let track = start_playing(&commands_sender, &mut events, file_uuid).await?;
                    commands_sender.send(PlayerCommand::Output(OutputEvent::Interrupted))?;
                    expect_paused(&mut events, &track).await?;
                    commands_sender.send(PlayerCommand::Seek(2.0))?;
                    assert_about(
                        expect_paused(&mut events, &track).await?,
                        Duration::from_secs(2),
                    );

                    commands_sender.send(PlayerCommand::Output(
                        OutputEvent::InterruptionEnded { resume: true },
                    ))?;
                    assert_about(
                        expect_playing(&mut events, &track).await?,
                        Duration::from_secs(2),
                    );
                    assert_eq!(opens.load(Ordering::SeqCst), 1);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn failed_resume_after_an_interruption_opens_a_new_output_in_place() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let opens = internal.test_outputs().opens.clone();
        let resumes = internal.test_outputs().resumes.clone();
        let failing_resumes = internal.test_outputs().failing_resumes.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let track = start_playing(&commands_sender, &mut events, file_uuid).await?;
                    commands_sender.send(PlayerCommand::Output(OutputEvent::Interrupted))?;
                    let paused_at = expect_paused(&mut events, &track).await?;
                    failing_resumes.store(1, Ordering::SeqCst);

                    commands_sender.send(PlayerCommand::Output(
                        OutputEvent::InterruptionEnded { resume: true },
                    ))?;
                    assert_about(expect_playing(&mut events, &track).await?, paused_at);
                    assert_eq!(resumes.load(Ordering::SeqCst), 1);
                    assert_eq!(opens.load(Ordering::SeqCst), 2);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn interruption_during_a_paused_load_pauses_the_old_track_for_good() -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4()];
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (resolver, wav_path) = delayed_resolver_fixture_with_samples(
            &file_uuids,
            Arc::new(Mutex::new(Vec::new())),
            started.clone(),
            release.clone(),
            &[2],
            LONG_TRACK_SAMPLES,
        );
        let (mut internal, commands_sender, mut events) = library_engine(resolver);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let current = library_item(library_id, file_uuids[0]);
                    let expected = library_item(library_id, file_uuids[1]);
                    commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                    commands_sender.send(PlayerCommand::Switch(0))?;
                    expect_playing(&mut events, &current).await?;

                    // The old track plays on while the next one loads paused.
                    commands_sender.send(PlayerCommand::Load { index: 1 })?;
                    tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                    commands_sender.send(PlayerCommand::Output(OutputEvent::Interrupted))?;
                    expect_paused(&mut events, &current).await?;

                    // Nobody wanted playback, so nothing plays after the interruption.
                    commands_sender.send(PlayerCommand::Output(
                        OutputEvent::InterruptionEnded { resume: true },
                    ))?;
                    assert_nothing_plays(&commands_sender, &mut events).await?;
                    release.notify_one();
                    expect_loaded(&mut events, &expected).await?;
                    assert_nothing_plays(&commands_sender, &mut events).await?;

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn load_during_an_interruption_opens_no_output_until_play() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let opens = internal.test_outputs().opens.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let track = library_item(library_id, file_uuid);
                    commands_sender.send(PlayerCommand::Output(OutputEvent::Interrupted))?;
                    commands_sender.send(add_library_tracks(library_id, &[file_uuid]))?;
                    commands_sender.send(PlayerCommand::Load { index: 0 })?;
                    let event = next_track_state(&mut events).await?;
                    assert!(
                        matches!(&event, PlayerEvent::Loaded { item, .. } if *item == track),
                        "{event:?}"
                    );
                    assert_eq!(opens.load(Ordering::SeqCst), 0);

                    commands_sender.send(PlayerCommand::Output(
                        OutputEvent::InterruptionEnded { resume: false },
                    ))?;
                    assert_nothing_plays(&commands_sender, &mut events).await?;
                    commands_sender.send(PlayerCommand::Play)?;
                    expect_playing(&mut events, &track).await?;
                    assert_eq!(opens.load(Ordering::SeqCst), 1);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn play_during_an_interruption_cancels_its_resume() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let opens = internal.test_outputs().opens.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let track = start_playing(&commands_sender, &mut events, file_uuid).await?;
                    commands_sender.send(PlayerCommand::Output(OutputEvent::Interrupted))?;
                    let paused_at = expect_paused(&mut events, &track).await?;

                    // Play before the end of the interruption came.
                    commands_sender.send(PlayerCommand::Play)?;
                    assert_about(expect_playing(&mut events, &track).await?, paused_at);
                    assert_eq!(opens.load(Ordering::SeqCst), 1);

                    // The track comes up paused again without a Pause, and a late end of the
                    // interruption must not start it.
                    commands_sender.send(PlayerCommand::Load { index: 0 })?;
                    expect_loaded(&mut events, &track).await?;
                    commands_sender.send(PlayerCommand::Output(
                        OutputEvent::InterruptionEnded { resume: true },
                    ))?;
                    assert_nothing_plays(&commands_sender, &mut events).await?;

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn a_track_that_starts_playing_cancels_the_resume_after_an_interruption() -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4()];
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&file_uuids);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let first = library_item(library_id, file_uuids[0]);
                    let second = library_item(library_id, file_uuids[1]);
                    commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                    commands_sender.send(PlayerCommand::Switch(0))?;
                    expect_playing(&mut events, &first).await?;
                    commands_sender.send(PlayerCommand::Output(OutputEvent::Interrupted))?;
                    expect_paused(&mut events, &first).await?;

                    // Another track starts playing before the end of the interruption came.
                    commands_sender.send(PlayerCommand::Switch(1))?;
                    expect_playing(&mut events, &second).await?;
                    commands_sender.send(PlayerCommand::Load { index: 0 })?;
                    expect_loaded(&mut events, &first).await?;
                    commands_sender.send(PlayerCommand::Output(
                        OutputEvent::InterruptionEnded { resume: true },
                    ))?;
                    assert_nothing_plays(&commands_sender, &mut events).await?;

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    fn restore(
        library_id: Uuid,
        file_uuids: &[Uuid],
        index: usize,
        seconds: f64,
        mode: PlaybackMode,
    ) -> PlayerCommand {
        PlayerCommand::Restore {
            tracks: library_tracks(library_id, file_uuids),
            index: Some(index),
            position: Duration::from_secs_f64(seconds),
            mode,
        }
    }

    async fn expect_loaded(
        events: &mut mpsc::UnboundedReceiver<PlayerEvent>,
        track: &PlayingItem,
    ) -> Result<Duration> {
        let event = next_track_state(events).await?;
        assert!(
            matches!(&event, PlayerEvent::Loaded { item, .. } if item == track),
            "{event:?}"
        );
        Ok(position_of(&event))
    }

    #[tokio::test]
    async fn paused_load_opens_no_output_until_play() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let opens = internal.test_outputs().opens.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let track = library_item(library_id, file_uuid);
                    commands_sender.send(restore(
                        library_id,
                        &[file_uuid],
                        0,
                        1.5,
                        PlaybackMode::Sequential,
                    ))?;
                    assert_about(
                        expect_loaded(&mut events, &track).await?,
                        Duration::from_millis(1500),
                    );
                    assert_nothing_plays(&commands_sender, &mut events).await?;
                    assert_eq!(opens.load(Ordering::SeqCst), 0);

                    commands_sender.send(PlayerCommand::Play)?;
                    assert_about(
                        expect_playing(&mut events, &track).await?,
                        Duration::from_millis(1500),
                    );
                    assert_eq!(opens.load(Ordering::SeqCst), 1);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn pause_reporting_counts_a_track_that_reopens_to_play_as_playing() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let track = library_item(library_id, file_uuid);
                    let pause_reporting = || {
                        let (response, paused) = oneshot::channel();
                        commands_sender.send(PlayerCommand::PauseReporting { response })?;
                        Ok::<_, anyhow::Error>(paused)
                    };
                    commands_sender.send(restore(
                        library_id,
                        &[file_uuid],
                        0,
                        1.5,
                        PlaybackMode::Sequential,
                    ))?;
                    expect_loaded(&mut events, &track).await?;
                    assert_eq!(pause_reporting()?.await?, PausedPlayback::NotPlaying);

                    // The track came up paused without an output, so Play loads it again before
                    // it plays. A pause meanwhile stops playback that was about to start, and the
                    // track comes up paused where it stood.
                    commands_sender.send(PlayerCommand::Play)?;
                    assert_eq!(pause_reporting()?.await?, PausedPlayback::Playing);
                    assert_about(
                        expect_loaded(&mut events, &track).await?,
                        Duration::from_millis(1500),
                    );

                    commands_sender.send(PlayerCommand::Play)?;
                    expect_playing(&mut events, &track).await?;
                    assert_eq!(pause_reporting()?.await?, PausedPlayback::Playing);
                    expect_paused(&mut events, &track).await?;
                    // A plain pause settles what the reporting pause remembered, so the next
                    // one reads the player as it stands.
                    commands_sender.send(PlayerCommand::Pause)?;
                    assert_eq!(pause_reporting()?.await?, PausedPlayback::NotPlaying);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn pause_reporting_retries_after_a_lost_answer_replay_it() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let track = library_item(library_id, file_uuid);
                    let pause_reporting = || {
                        let (response, paused) = oneshot::channel();
                        commands_sender.send(PlayerCommand::PauseReporting { response })?;
                        Ok::<_, anyhow::Error>(paused)
                    };
                    commands_sender.send(restore(
                        library_id,
                        &[file_uuid],
                        0,
                        1.5,
                        PlaybackMode::Sequential,
                    ))?;
                    expect_loaded(&mut events, &track).await?;
                    commands_sender.send(PlayerCommand::Play)?;
                    expect_playing(&mut events, &track).await?;

                    // The first reporting pause applies, but its answer is lost: the pause is
                    // sent, and nothing listens. A retry finds the player already paused, yet
                    // must answer what the first pause stopped, not the pause it applied.
                    {
                        let (response, _lost) = oneshot::channel();
                        commands_sender.send(PlayerCommand::PauseReporting { response })?;
                    }
                    expect_paused(&mut events, &track).await?;
                    assert_eq!(pause_reporting()?.await?, PausedPlayback::Playing);

                    // A pause the user asked for settles the memory: what follows reads the
                    // player as it stands, not the handoff pause before it.
                    commands_sender.send(PlayerCommand::Pause)?;
                    assert_eq!(pause_reporting()?.await?, PausedPlayback::NotPlaying);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn pause_reporting_does_not_survive_a_session_handed_back_paused() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let track = library_item(library_id, file_uuid);
                    let pause_reporting = || {
                        let (response, paused) = oneshot::channel();
                        commands_sender.send(PlayerCommand::PauseReporting { response })?;
                        Ok::<_, anyhow::Error>(paused)
                    };
                    commands_sender.send(restore(
                        library_id,
                        &[file_uuid],
                        0,
                        1.5,
                        PlaybackMode::Sequential,
                    ))?;
                    expect_loaded(&mut events, &track).await?;
                    commands_sender.send(PlayerCommand::Play)?;
                    expect_playing(&mut events, &track).await?;

                    // A handoff pauses the player playing, and the answer is lost: the report
                    // it remembers is Playing.
                    {
                        let (response, _lost) = oneshot::channel();
                        commands_sender.send(PlayerCommand::PauseReporting { response })?;
                    }
                    expect_paused(&mut events, &track).await?;

                    // The session comes back paused, as a handback of audio paused on the
                    // device it went to loads it. What a pause answers starts there: it must
                    // not replay what the older handoff stopped.
                    let (response, loaded) = oneshot::channel();
                    commands_sender.send(PlayerCommand::HandoffLoad {
                        tracks: vec![(track.clone(), PlaybackSource::LibraryStream)],
                        block: HandoffBlockId(Uuid::new_v4()),
                        start_index: Some(0),
                        position: Duration::from_millis(1500),
                        play: false,
                        playback_mode: None,
                        origin: None,
                        replace_blocks: Vec::new(),
                        revision: None,
                        response,
                    })?;
                    loaded.await?;
                    assert_eq!(pause_reporting()?.await?, PausedPlayback::NotPlaying);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn pause_reporting_does_not_survive_a_local_session_handed_back_paused() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let track = library_item(library_id, file_uuid);
                    let pause_reporting = || {
                        let (response, paused) = oneshot::channel();
                        commands_sender.send(PlayerCommand::PauseReporting { response })?;
                        Ok::<_, anyhow::Error>(paused)
                    };
                    commands_sender.send(restore(
                        library_id,
                        &[file_uuid],
                        0,
                        1.5,
                        PlaybackMode::Sequential,
                    ))?;
                    expect_loaded(&mut events, &track).await?;
                    commands_sender.send(PlayerCommand::Play)?;
                    expect_playing(&mut events, &track).await?;

                    // A handoff pauses the player playing, and the answer is lost: the report
                    // it remembers is Playing.
                    {
                        let (response, _lost) = oneshot::channel();
                        commands_sender.send(PlayerCommand::PauseReporting { response })?;
                    }
                    expect_paused(&mut events, &track).await?;

                    // The session comes back to this player paused, the way a handoff back to
                    // the local player loads it: an edit replacing the queue with a paused
                    // load. What a pause answers starts there, not at the older handoff.
                    commands_sender.send(PlayerCommand::EditPlaylist(
                        PlaylistEdit {
                            placement: PlaylistPlacement::Replace,
                            tracks: vec![(track.clone(), PlaybackSource::LibraryStream)],
                            block: None,
                            origin: None,
                            item_origins: Vec::new(),
                            started_playback: None,
                            playback_mode: None,
                            load: Some(PlaylistLoad {
                                start_index: 0,
                                position: Duration::from_millis(1500),
                                play: false,
                            }),
                        },
                        None,
                    ))?;
                    assert_eq!(pause_reporting()?.await?, PausedPlayback::NotPlaying);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn pause_reporting_answers_the_intent_of_a_queued_load() -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4()];
        let ids = Arc::new(Mutex::new(Vec::new()));
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (resolver, wav_path) = delayed_resolver_fixture_with_samples(
            &file_uuids,
            ids.clone(),
            started.clone(),
            release.clone(),
            &[1],
            LONG_TRACK_SAMPLES,
        );
        let (mut internal, commands_sender, mut events) = library_engine(resolver);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let track = library_item(library_id, file_uuids[1]);
                    let pause_reporting = || {
                        let (response, paused) = oneshot::channel();
                        commands_sender.send(PlayerCommand::PauseReporting { response })?;
                        Ok::<_, anyhow::Error>(paused)
                    };

                    // The restore loads the first track paused, and the resolver stalls it, so
                    // the play of the second track queues behind it. Player commands run in
                    // order, so the reporting pause is answered after the queue is set: the
                    // queued load would start playing once the stalled one finishes, and that
                    // is its answer.
                    commands_sender.send(restore(
                        library_id,
                        &file_uuids,
                        0,
                        1.5,
                        PlaybackMode::Sequential,
                    ))?;
                    tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                    commands_sender.send(PlayerCommand::Switch(1))?;
                    assert_eq!(pause_reporting()?.await?, PausedPlayback::Playing);

                    // The queue settles on the switched track once the stalled load is
                    // released, and the pause that reported it holds there.
                    release.notify_one();
                    assert_eq!(
                        expect_loaded(&mut events, &track).await?.as_secs(),
                        0,
                        "the queued load starts the track it asked for"
                    );

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn seek_before_the_first_play_is_where_playback_starts() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let opens = internal.test_outputs().opens.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let track = library_item(library_id, file_uuid);
                    commands_sender.send(restore(
                        library_id,
                        &[file_uuid],
                        0,
                        1.0,
                        PlaybackMode::Sequential,
                    ))?;
                    expect_loaded(&mut events, &track).await?;
                    commands_sender.send(PlayerCommand::Seek(3.0))?;
                    assert_about(
                        expect_paused(&mut events, &track).await?,
                        Duration::from_secs(3),
                    );
                    assert_eq!(opens.load(Ordering::SeqCst), 0);

                    commands_sender.send(PlayerCommand::Play)?;
                    assert_about(
                        expect_playing(&mut events, &track).await?,
                        Duration::from_secs(3),
                    );
                    assert_eq!(opens.load(Ordering::SeqCst), 1);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn paused_track_reports_that_it_is_ready_where_it_stands() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let track = library_item(library_id, file_uuid);
                    commands_sender.send(restore(
                        library_id,
                        &[file_uuid],
                        0,
                        2.0,
                        PlaybackMode::Sequential,
                    ))?;
                    expect_loaded(&mut events, &track).await?;
                    // Changing the mode reports progress, which must keep the controls usable.
                    commands_sender
                        .send(PlayerCommand::SetPlaybackMode(PlaybackMode::RepeatAll))?;
                    assert_about(next_progress(&mut events).await?, Duration::from_secs(2));

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn another_paused_load_opens_nothing_and_next_opens_one_output() -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&file_uuids);
        let opens = internal.test_outputs().opens.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    commands_sender.send(restore(
                        library_id,
                        &file_uuids,
                        0,
                        1.0,
                        PlaybackMode::Sequential,
                    ))?;
                    expect_loaded(&mut events, &library_item(library_id, file_uuids[0])).await?;
                    commands_sender.send(PlayerCommand::Load { index: 1 })?;
                    expect_loaded(&mut events, &library_item(library_id, file_uuids[1])).await?;
                    assert_eq!(opens.load(Ordering::SeqCst), 0);

                    commands_sender.send(PlayerCommand::Next)?;
                    expect_playing(&mut events, &library_item(library_id, file_uuids[2])).await?;
                    assert_eq!(opens.load(Ordering::SeqCst), 1);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn previous_restarts_a_paused_track_that_stands_past_three_seconds() -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4()];
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&file_uuids);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let track = library_item(library_id, file_uuids[1]);
                    commands_sender.send(PlayerCommand::SetAdaptiveSwitchingEnabled(true))?;
                    commands_sender.send(restore(
                        library_id,
                        &file_uuids,
                        1,
                        4.0,
                        PlaybackMode::Sequential,
                    ))?;
                    expect_loaded(&mut events, &track).await?;
                    commands_sender.send(PlayerCommand::Previous)?;
                    assert_about(expect_playing(&mut events, &track).await?, Duration::ZERO);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn mixing_with_other_apps_is_off_until_asked_and_follows_the_command() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        assert!(!internal.mix_with_others);

        let cancellation = internal.cancellation_token.clone();
        commands_sender.send(PlayerCommand::SetMixWithOthers(true))?;
        commands_sender.send(PlayerCommand::SetVolume(0.5))?;
        let local = LocalSet::new();
        let internal = local
            .run_until(async move {
                let runner = task::spawn_local(async move {
                    internal.run().await?;
                    Ok::<_, anyhow::Error>(internal)
                });
                tokio_time::timeout(TEST_DEADLINE, async {
                    loop {
                        match events.recv().await {
                            Some(PlayerEvent::VolumeUpdate(_)) => break,
                            Some(_) => {}
                            None => panic!("player events closed"),
                        }
                    }
                })
                .await?;
                cancellation.cancel();
                runner.await?
            })
            .await?;
        assert!(internal.mix_with_others);

        let mut internal = internal;
        internal.set_mix_with_others(false)?;
        assert!(!internal.mix_with_others);
        let _ = fs::remove_file(wav_path);
        Ok(())
    }

    #[tokio::test]
    async fn changing_mixing_while_playing_restarts_the_output_where_it_plays() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let opens = internal.test_outputs().opens.clone();
        let suspends = internal.test_outputs().suspends.clone();
        let resumes = internal.test_outputs().resumes.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    start_playing(&commands_sender, &mut events, file_uuid).await?;
                    commands_sender.send(PlayerCommand::SetMixWithOthers(true))?;
                    wait_for_output_reopen(&suspends, &resumes).await?;
                    let before = next_progress(&mut events).await?;
                    assert_eq!(suspends.load(Ordering::SeqCst), 1);
                    assert_eq!(resumes.load(Ordering::SeqCst), 1);

                    // The same output plays on.
                    let later =
                        progress_at_or_after(&mut events, before + Duration::from_millis(300))
                            .await?;
                    assert!(later >= before + Duration::from_millis(300), "{later:?}");
                    assert_eq!(opens.load(Ordering::SeqCst), 1);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn volume_set_before_the_first_play_applies() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let script = async {
            let library_id = Uuid::new_v4();
            let track = library_item(library_id, file_uuid);
            commands_sender.send(add_library_tracks(library_id, &[file_uuid]))?;
            commands_sender.send(PlayerCommand::Load { index: 0 })?;
            expect_loaded(&mut events, &track).await?;
            commands_sender.send(PlayerCommand::SetVolume(0.25))?;
            commands_sender.send(PlayerCommand::Play)?;
            expect_playing(&mut events, &track).await?;
            Ok::<(), anyhow::Error>(())
        };
        // The test runs the player itself, so that it can look at the sink afterwards.
        tokio::select! {
            result = internal.run() => bail!("the player stopped: {result:?}"),
            result = script => result?,
        }
        assert_eq!(internal.sink.as_ref().map(Player::volume), Some(0.25));
        let _ = fs::remove_file(wav_path);
        Ok(())
    }

    #[tokio::test]
    async fn pause_stops_the_output_and_play_starts_it_again() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let opens = internal.test_outputs().opens.clone();
        let suspends = internal.test_outputs().suspends.clone();
        let resumes = internal.test_outputs().resumes.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let track = start_playing(&commands_sender, &mut events, file_uuid).await?;
                    assert_eq!(suspends.load(Ordering::SeqCst), 0);
                    commands_sender.send(PlayerCommand::Pause)?;
                    let paused_at = expect_paused(&mut events, &track).await?;
                    assert_eq!(suspends.load(Ordering::SeqCst), 1);
                    assert_eq!(resumes.load(Ordering::SeqCst), 0);

                    // The same output plays on from where the track was paused, and says so.
                    commands_sender.send(PlayerCommand::Play)?;
                    assert_about(expect_playing(&mut events, &track).await?, paused_at);
                    assert_eq!(resumes.load(Ordering::SeqCst), 1);
                    assert_eq!(opens.load(Ordering::SeqCst), 1);
                    assert_about(next_progress(&mut events).await?, paused_at);
                    let later =
                        progress_at_or_after(&mut events, paused_at + Duration::from_millis(300))
                            .await?;
                    assert!(later >= paused_at + Duration::from_millis(300), "{later:?}");

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn seek_while_paused_waits_for_play_to_run_the_output() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        // The player runs on a thread of its own, so that a seek that waits on a stopped output
        // fails the test on a timeout instead of hanging it.
        let (setup_sender, setup) = channel();
        thread::spawn(move || {
            let (mut internal, commands_sender, events, wav_path) = long_track_engine(&[file_uuid]);
            let hooks = (
                internal.cancellation_token.clone(),
                internal.test_outputs().opens.clone(),
                internal.test_outputs().suspends.clone(),
                internal.test_outputs().resumes.clone(),
            );
            setup_sender
                .send((commands_sender, events, wav_path, hooks))
                .unwrap();
            let runtime = Builder::new_current_thread().enable_all().build().unwrap();
            let _ = runtime.block_on(internal.run());
        });
        let (commands_sender, mut events, wav_path, (cancel, opens, suspends, resumes)) =
            setup.recv()?;

        let track = start_playing(&commands_sender, &mut events, file_uuid).await?;
        commands_sender.send(PlayerCommand::Pause)?;
        expect_paused(&mut events, &track).await?;
        commands_sender.send(PlayerCommand::Seek(3.0))?;
        assert_about(
            expect_paused(&mut events, &track).await?,
            Duration::from_secs(3),
        );
        // The stopped output stays stopped, and the track reports the place it will play from.
        assert_about(next_progress(&mut events).await?, Duration::from_secs(3));
        assert_eq!(resumes.load(Ordering::SeqCst), 0);
        assert_eq!(suspends.load(Ordering::SeqCst), 1);
        assert_nothing_plays(&commands_sender, &mut events).await?;

        commands_sender.send(PlayerCommand::Play)?;
        assert_about(
            expect_playing(&mut events, &track).await?,
            Duration::from_secs(3),
        );
        assert_about(next_progress(&mut events).await?, Duration::from_secs(3));
        assert_eq!(resumes.load(Ordering::SeqCst), 1);
        assert_eq!(opens.load(Ordering::SeqCst), 1);

        cancel.cancel();
        let _ = fs::remove_file(wav_path);
        Ok(())
    }

    #[tokio::test]
    async fn failed_resume_opens_a_new_output_where_the_track_was_paused() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let opens = internal.test_outputs().opens.clone();
        let resumes = internal.test_outputs().resumes.clone();
        let failing_resumes = internal.test_outputs().failing_resumes.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let track = start_playing(&commands_sender, &mut events, file_uuid).await?;
                    commands_sender.send(PlayerCommand::Pause)?;
                    let paused_at = expect_paused(&mut events, &track).await?;
                    failing_resumes.store(1, Ordering::SeqCst);

                    commands_sender.send(PlayerCommand::Play)?;
                    assert_about(expect_playing(&mut events, &track).await?, paused_at);
                    assert_eq!(resumes.load(Ordering::SeqCst), 1);
                    assert_eq!(opens.load(Ordering::SeqCst), 2);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn pause_and_play_during_a_switch_stop_and_start_the_old_output() -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4()];
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (resolver, wav_path) = delayed_resolver_fixture_with_samples(
            &file_uuids,
            Arc::new(Mutex::new(Vec::new())),
            started.clone(),
            release.clone(),
            &[2],
            LONG_TRACK_SAMPLES,
        );
        let (mut internal, commands_sender, mut events) = library_engine(resolver);
        let opens = internal.test_outputs().opens.clone();
        let suspends = internal.test_outputs().suspends.clone();
        let resumes = internal.test_outputs().resumes.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let current = library_item(library_id, file_uuids[0]);
                    let expected = library_item(library_id, file_uuids[1]);
                    commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                    commands_sender.send(PlayerCommand::Switch(0))?;
                    expect_playing(&mut events, &current).await?;

                    // The old track keeps its output while the new one loads.
                    commands_sender.send(PlayerCommand::Switch(1))?;
                    tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                    commands_sender.send(PlayerCommand::Pause)?;
                    expect_paused(&mut events, &current).await?;
                    assert_eq!(suspends.load(Ordering::SeqCst), 1);
                    commands_sender.send(PlayerCommand::Play)?;
                    expect_playing(&mut events, &current).await?;
                    assert_eq!(resumes.load(Ordering::SeqCst), 1);

                    release.notify_one();
                    expect_playing(&mut events, &expected).await?;
                    assert_eq!(opens.load(Ordering::SeqCst), 1);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn failed_resume_during_a_switch_leaves_playing_to_the_new_track() -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4()];
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (resolver, wav_path) = delayed_resolver_fixture_with_samples(
            &file_uuids,
            Arc::new(Mutex::new(Vec::new())),
            started.clone(),
            release.clone(),
            &[2],
            LONG_TRACK_SAMPLES,
        );
        let (mut internal, commands_sender, mut events) = library_engine(resolver);
        let opens = internal.test_outputs().opens.clone();
        let failing_resumes = internal.test_outputs().failing_resumes.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let current = library_item(library_id, file_uuids[0]);
                    let expected = library_item(library_id, file_uuids[1]);
                    commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                    commands_sender.send(PlayerCommand::Switch(0))?;
                    expect_playing(&mut events, &current).await?;

                    commands_sender.send(PlayerCommand::Switch(1))?;
                    tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                    commands_sender.send(PlayerCommand::Pause)?;
                    expect_paused(&mut events, &current).await?;
                    failing_resumes.store(1, Ordering::SeqCst);
                    commands_sender.send(PlayerCommand::Play)?;
                    assert_nothing_plays(&commands_sender, &mut events).await?;

                    release.notify_one();
                    expect_playing(&mut events, &expected).await?;
                    assert_eq!(opens.load(Ordering::SeqCst), 2);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn stop_stops_the_output() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let suspends = internal.test_outputs().suspends.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    start_playing(&commands_sender, &mut events, file_uuid).await?;
                    commands_sender.send(PlayerCommand::Stop)?;
                    tokio_time::timeout(TEST_DEADLINE, async {
                        while !matches!(events.recv().await, Some(PlayerEvent::Stopped) | None) {}
                    })
                    .await?;
                    assert_eq!(suspends.load(Ordering::SeqCst), 1);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    // A shuffled order in which every track moves one place on, so that no index maps to
    // itself and an index mapped once too often leads to another track.
    struct TestShuffleOrder(fn(usize, usize) -> usize);
    const SHIFTED_ORDER: TestShuffleOrder = TestShuffleOrder(|index, len| (index + 1) % len);

    // These are possible ShuffleStrategy orders after deletion. Each next
    // length inserts one new track at both physical position 2 and shuffle rank 2.
    const PLAY_NEXT_ORDER: TestShuffleOrder = TestShuffleOrder(|index, len| match len {
        3 => [0, 2, 1][index],
        4 => [0, 3, 2, 1][index],
        5 => [0, 4, 2, 3, 1][index],
        _ => unreachable!("unexpected queue length {len}"),
    });

    impl PlaybackStrategy for TestShuffleOrder {
        fn next(&self, current_index: usize, playlist_len: usize) -> Option<usize> {
            (current_index + 1 < playlist_len).then_some(current_index + 1)
        }

        fn previous(&self, current_index: usize, _playlist_len: usize) -> Option<usize> {
            current_index.checked_sub(1)
        }

        fn on_playlist_end(&self, _playlist_len: usize) -> Option<usize> {
            Some(0)
        }

        fn get_mapped_track_index(&self, index: usize, playlist_len: usize) -> usize {
            (self.0)(index, playlist_len)
        }

        fn on_playlist_updated(&mut self, _playlist_len: usize, _reason: UpdateReason) {}
    }

    // Runs the player until its next track event, and returns that event. The player keeps its
    // state, so a test can change it before running it again.
    async fn run_until_track_state(
        internal: &mut PlayerInternal,
        events: &mut mpsc::UnboundedReceiver<PlayerEvent>,
    ) -> Result<PlayerEvent> {
        tokio::select! {
            result = internal.run() => bail!("the player stopped: {result:?}"),
            event = next_track_state(events) => event,
        }
    }

    #[tokio::test]
    async fn play_output_open_failure_is_typed_and_pause_completes() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, _events, wav_path) = long_track_engine(&[file_uuid]);
        internal
            .test_outputs()
            .failing_opens
            .store(1, Ordering::SeqCst);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                let library_id = Uuid::new_v4();
                commands_sender.send(add_library_tracks(library_id, &[file_uuid]))?;
                let play = completed_command(&commands_sender, PlayerCommand::Play);
                assert_eq!(
                    tokio_time::timeout(TEST_DEADLINE, play).await??,
                    Err(PlayerCommandError::OutputUnavailable)
                );
                let pause = completed_command(&commands_sender, PlayerCommand::Pause);
                assert_eq!(tokio_time::timeout(TEST_DEADLINE, pause).await??, Ok(()));
                runner.abort();
                let _ = fs::remove_file(wav_path);
                Ok::<(), anyhow::Error>(())
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn play_next_edit_to_idle_queue_reports_output_failure() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, _events, wav_path) = long_track_engine(&[file_uuid]);
        internal
            .test_outputs()
            .failing_opens
            .store(1, Ordering::SeqCst);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                let library_id = Uuid::new_v4();
                let edit = PlaylistEdit {
                    tracks: library_tracks(library_id, &[file_uuid]),
                    placement: PlaylistPlacement::PlayNext,
                    playback_mode: None,
                    load: None,
                    block: None,
                    origin: None,
                    item_origins: Vec::new(),
                    started_playback: None,
                };
                let completion =
                    completed_command(&commands_sender, PlayerCommand::EditPlaylist(edit, None));
                assert_eq!(
                    tokio_time::timeout(TEST_DEADLINE, completion).await??,
                    Err(PlayerCommandError::OutputUnavailable)
                );
                runner.abort();
                let _ = fs::remove_file(wav_path);
                Ok::<(), anyhow::Error>(())
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn pause_completes_while_play_waits_for_stalled_source() -> Result<()> {
        let file_uuids = [Uuid::new_v4()];
        let ids = Arc::new(Mutex::new(Vec::new()));
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (resolver, wav_path) =
            delayed_resolver_fixture(&file_uuids, ids, started.clone(), release, &[1]);
        let (mut internal, commands_sender, _events) = library_engine(resolver);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                let library_id = Uuid::new_v4();
                commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                let play = completed_command(&commands_sender, PlayerCommand::Play);
                tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                let pause = completed_command(&commands_sender, PlayerCommand::Pause);
                assert_eq!(tokio_time::timeout(TEST_DEADLINE, pause).await??, Ok(()));
                assert_eq!(
                    tokio_time::timeout(TEST_DEADLINE, play).await??,
                    Err(PlayerCommandError::SourceUnavailable)
                );
                runner.abort();
                let _ = fs::remove_file(wav_path);
                Ok::<(), anyhow::Error>(())
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn seek_during_load_waits_for_application_or_returns_typed_failure() -> Result<()> {
        let file_uuids = [Uuid::new_v4()];
        let ids = Arc::new(Mutex::new(Vec::new()));
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (resolver, wav_path) =
            delayed_resolver_fixture(&file_uuids, ids, started.clone(), release.clone(), &[1]);
        let (mut internal, commands_sender, _events) = library_engine(resolver);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                let library_id = Uuid::new_v4();
                commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                let play = completed_command(&commands_sender, PlayerCommand::Play);
                tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                let seek = completed_command(&commands_sender, PlayerCommand::Seek(3.0));
                assert_eq!(
                    tokio_time::timeout(TEST_DEADLINE, seek).await??,
                    Err(PlayerCommandError::CannotApply)
                );
                release.notify_one();
                assert_eq!(tokio_time::timeout(TEST_DEADLINE, play).await??, Ok(()));
                runner.abort();
                let _ = fs::remove_file(wav_path);
                Ok::<(), anyhow::Error>(())
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn replaced_load_completes_as_superseded() -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4()];
        let ids = Arc::new(Mutex::new(Vec::new()));
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (resolver, wav_path) =
            delayed_resolver_fixture(&file_uuids, ids, started.clone(), release.clone(), &[1]);
        let (mut internal, commands_sender, mut events) = library_engine(resolver);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                let library_id = Uuid::new_v4();
                commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                let old_load =
                    completed_command(&commands_sender, PlayerCommand::Load { index: 0 });
                tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                let new_load =
                    completed_command(&commands_sender, PlayerCommand::Load { index: 1 });
                assert_eq!(
                    tokio_time::timeout(TEST_DEADLINE, old_load).await??,
                    Err(PlayerCommandError::Superseded)
                );
                release.notify_one();
                assert_eq!(tokio_time::timeout(TEST_DEADLINE, new_load).await??, Ok(()));
                tokio_time::timeout(TEST_DEADLINE, async {
                    while !matches!(
                        events.recv().await,
                        Some(PlayerEvent::Loaded { index: 1, .. })
                    ) {}
                })
                .await?;
                runner.abort();
                let _ = fs::remove_file(wav_path);
                Ok::<(), anyhow::Error>(())
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn play_after_a_shuffled_restore_plays_the_restored_track() -> Result<()> {
        let file_uuids: Vec<Uuid> = (0..4).map(|_| Uuid::new_v4()).collect();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&file_uuids);
        let library_id = Uuid::new_v4();
        let track = library_item(library_id, file_uuids[2]);
        commands_sender.send(restore(
            library_id,
            &file_uuids,
            2,
            1.0,
            PlaybackMode::Shuffle,
        ))?;
        let event = run_until_track_state(&mut internal, &mut events).await?;
        assert!(
            matches!(&event, PlayerEvent::Loaded { item, index: 2, .. } if *item == track),
            "{event:?}"
        );

        // Restore asks for a playlist position, which must not be mapped by the shuffled order.
        internal.playback_strategy = Box::new(SHIFTED_ORDER);
        commands_sender.send(PlayerCommand::Play)?;
        let event = run_until_track_state(&mut internal, &mut events).await?;
        assert!(
            matches!(&event, PlayerEvent::Playing { item, index: 2, .. } if *item == track),
            "{event:?}"
        );
        assert_about(position_of(&event), Duration::from_secs(1));
        let _ = fs::remove_file(wav_path);
        Ok(())
    }

    #[tokio::test]
    async fn load_at_position_uses_the_playlist_index_in_shuffle_mode() -> Result<()> {
        let file_uuids: Vec<Uuid> = (0..4).map(|_| Uuid::new_v4()).collect();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&file_uuids);
        let library_id = Uuid::new_v4();
        let expected = library_item(library_id, file_uuids[2]);
        internal.playback_mode = PlaybackMode::Shuffle;
        internal.playback_strategy = Box::new(SHIFTED_ORDER);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                tokio_time::timeout(TEST_DEADLINE, async {
                    while !matches!(events.recv().await, Some(PlayerEvent::PlaylistUpdated(..))) {}
                })
                .await?;

                commands_sender.send(PlayerCommand::LoadAtPosition {
                    index: 2,
                    position: Duration::from_secs(1),
                    play: false,
                })?;
                let event = next_track_state(&mut events).await?;
                assert!(
                    matches!(&event, PlayerEvent::Loaded { item, index: 2, .. } if *item == expected),
                    "{event:?}"
                );

                runner.abort();
                let _ = fs::remove_file(wav_path);
                Ok::<(), anyhow::Error>(())
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn removing_before_the_playing_occurrence_preserves_its_successor() -> Result<()> {
        let library = Uuid::new_v4();
        let [a, b, c] = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
        for (mode, next_index, next_track) in [
            (PlaybackMode::Sequential, 2, c),
            (PlaybackMode::RepeatAll, 2, c),
            (PlaybackMode::RepeatOne, 1, a),
        ] {
            let (mut player, commands, mut events, wav_path) = long_track_engine(&[a, b, c]);
            commands.send(add_library_tracks(library, &[a, b, a, c]))?;
            commands.send(PlayerCommand::SetPlaybackMode(mode))?;
            commands.send(PlayerCommand::Switch(2))?;
            let started = run_until_track_state(&mut player, &mut events).await?;
            assert!(
                matches!(started, PlayerEvent::Playing { index: 2, ref item, .. }
                if *item == library_item(library, a))
            );

            player.remove_from_playlist(0)?;
            let cursor = player.current_playlist_index();
            assert_eq!(player.current_item, Some(library_item(library, a)));
            assert_eq!(player.state, InternalPlaybackState::Playing);
            player.next()?;
            let successor = if player.state == InternalPlaybackState::Loading {
                match run_until_track_state(&mut player, &mut events).await? {
                    PlayerEvent::Playing { index, item, .. } => Some((index, item)),
                    event => bail!("unexpected successor event: {event:?}"),
                }
            } else {
                None
            };
            let _ = fs::remove_file(wav_path);
            assert_eq!(
                (cursor, successor),
                (
                    Some(1),
                    Some((next_index, library_item(library, next_track)))
                ),
                "{mode:?}"
            );
        }
        Ok(())
    }

    // Removing the last queued track leaves nothing to continue with. Next and Previous must
    // keep the player running on the empty queue, as clearing the queue does.
    #[tokio::test]
    async fn removing_the_last_track_leaves_the_player_running() -> Result<()> {
        for clear in [false, true] {
            for paused in [false, true] {
                let [id, next_id] = [Uuid::new_v4(), Uuid::new_v4()];
                let (mut internal, sender, mut events, path) = long_track_engine(&[id, next_id]);
                let library = Uuid::new_v4();
                sender.send(add_library_tracks(library, &[id]))?;
                sender.send(PlayerCommand::SetPlaybackMode(PlaybackMode::RepeatAll))?;
                sender.send(PlayerCommand::Switch(0))?;
                let event = run_until_track_state(&mut internal, &mut events).await?;
                assert!(
                    matches!(&event, PlayerEvent::Playing { item, index: 0, .. }
                        if *item == library_item(library, id)),
                    "{event:?}"
                );
                if paused {
                    sender.send(PlayerCommand::Pause)?;
                    let event = run_until_track_state(&mut internal, &mut events).await?;
                    assert!(
                        matches!(event, PlayerEvent::Paused { index: 0, .. }),
                        "{event:?}"
                    );
                }
                sender.send(if clear {
                    PlayerCommand::ClearPlaylist { revision: None }
                } else {
                    PlayerCommand::RemoveFromPlaylist {
                        index: 0,
                        revision: None,
                    }
                })?;
                tokio::select! {
                    result = internal.run() => bail!("the player stopped before the edit: {result:?}"),
                    result = tokio_time::timeout(TEST_DEADLINE, async {
                        while !matches!(events.recv().await, Some(PlayerEvent::PlaylistUpdated(ref items, _)) if items.is_empty()) {}
                    }) => { result?; }
                }
                assert!(
                    internal.playlist.is_empty(),
                    "clear={clear} paused={paused}"
                );

                let local = LocalSet::new();
                local
                    .run_until(async move {
                        let runner = task::spawn_local(async move { internal.run().await });
                        for command in [PlayerCommand::Next, PlayerCommand::Previous] {
                            let completion = completed_command(&sender, command);
                            assert_eq!(
                                tokio_time::timeout(TEST_DEADLINE, completion).await??,
                                Ok(())
                            );
                            assert!(!runner.is_finished(), "clear={clear} paused={paused}");
                        }
                        // The emptied queue still plays a new track.
                        sender.send(add_library_tracks(library, &[next_id]))?;
                        sender.send(PlayerCommand::Play)?;
                        let event = next_track_state(&mut events).await?;
                        assert!(
                            matches!(&event, PlayerEvent::Playing { item, index: 0, .. }
                                if *item == library_item(library, next_id)),
                            "{event:?}"
                        );
                        runner.abort();
                        Ok::<(), anyhow::Error>(())
                    })
                    .await?;
                let _ = fs::remove_file(path);
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn removing_before_a_track_that_is_still_loading_preserves_its_occurrence() -> Result<()>
    {
        for queued in [false, true] {
            let library = Uuid::new_v4();
            let [a, b, c] = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
            let (mut player, commands, mut events, wav_path) = long_track_engine(&[a, b, c]);
            commands.send(add_library_tracks(library, &[a, b, a, c]))?;
            if queued {
                commands.send(PlayerCommand::Load { index: 0 })?;
            }
            let position = Duration::from_secs(1);
            let completion = completed_command(
                &commands,
                PlayerCommand::LoadAtPosition {
                    index: 2,
                    position,
                    play: true,
                },
            );
            // Both commands are already in the player's FIFO before a resolver can answer.
            commands.send(PlayerCommand::RemoveFromPlaylist {
                index: 0,
                revision: None,
            })?;
            let event = run_until_track_state(&mut player, &mut events).await?;
            assert!(
                matches!(&event, PlayerEvent::Playing { index: 1, item, .. }
                if *item == library_item(library, a)),
                "{event:?}"
            );
            assert_about(position_of(&event), position);
            assert_eq!(completion.await?, Ok(()));
            player.next()?;
            let successor = run_until_track_state(&mut player, &mut events).await?;
            let _ = fs::remove_file(wav_path);
            assert!(
                matches!(successor, PlayerEvent::Playing { index: 2, ref item, .. }
                if *item == library_item(library, c)),
                "{successor:?}"
            );
        }
        Ok(())
    }

    async fn check_removal_after_a_shuffle_selection(change_mode: bool) -> Result<()> {
        let library = Uuid::new_v4();
        let [a, b, c] = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
        let (mut player, _, mut events, wav_path) = long_track_engine(&[a, b, c]);
        player.add_to_playlist(library_tracks(library, &[a, b, a, c]), AddMode::AppendToEnd);
        player.playback_mode = PlaybackMode::Shuffle;
        player.playback_strategy = Box::new(SHIFTED_ORDER);
        if change_mode {
            player.load(Some(1), true, true)?;
        } else {
            player.load(Some(2), true, false)?;
        }
        let started = run_until_track_state(&mut player, &mut events).await?;
        assert!(
            matches!(started, PlayerEvent::Playing { index: 2, ref item, .. }
            if *item == library_item(library, a))
        );
        if change_mode {
            player.set_playback_mode(PlaybackMode::Sequential)?;
        }
        player.remove_from_playlist(0)?;
        let cursor = player.current_playlist_index();
        player.next()?;
        let event = run_until_track_state(&mut player, &mut events).await?;
        let _ = fs::remove_file(wav_path);
        assert_eq!(cursor, Some(1));
        assert!(
            matches!(event, PlayerEvent::Playing { index: 2, ref item, .. }
            if *item == library_item(library, c)),
            "{event:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn play_next_after_removal_keeps_the_loading_occurrence() -> Result<()> {
        let mut outcomes = Vec::new();
        for queued in [false, true] {
            let library = Uuid::new_v4();
            let ids = [(); 6].map(|_| Uuid::new_v4());
            let (mut player, _, mut events, wav_path) = long_track_engine(&ids);
            player.add_to_playlist(library_tracks(library, &ids[..5]), AddMode::AppendToEnd);
            player.playback_mode = PlaybackMode::Shuffle;
            player.playback_strategy = Box::new(PLAY_NEXT_ORDER);
            player.load(Some(2), true, false)?;
            run_until_track_state(&mut player, &mut events).await?;
            player.remove_from_playlist(0)?;

            if queued {
                player.load(Some(0), true, false)?;
            }
            // Rank 1 selects the last of four tracks. Play Next inserts before it.
            player.load(Some(1), true, true)?;
            player.add_to_playlist(library_tracks(library, &ids[5..]), AddMode::PlayNext);
            let event = run_until_track_state(&mut player, &mut events).await?;
            let _ = fs::remove_file(wav_path);
            let PlayerEvent::Playing { index, item, .. } = event else {
                bail!("unexpected event for queued={queued}: {event:?}");
            };
            outcomes.push((index, item == library_item(library, ids[4])));
        }
        assert_eq!(outcomes, [(4, true), (4, true)]);
        Ok(())
    }

    #[tokio::test]
    async fn play_next_after_removal_keeps_the_playing_shuffle_occurrence() -> Result<()> {
        let library = Uuid::new_v4();
        let ids = [(); 5].map(|_| Uuid::new_v4());
        let (mut player, _, mut events, wav_path) = long_track_engine(&ids);
        player.add_to_playlist(library_tracks(library, &ids[..4]), AddMode::AppendToEnd);
        player.playback_mode = PlaybackMode::Shuffle;
        player.playback_strategy = Box::new(PLAY_NEXT_ORDER);
        player.load(Some(2), true, false)?;
        run_until_track_state(&mut player, &mut events).await?;
        player.remove_from_playlist(0)?;
        player.add_to_playlist(library_tracks(library, &ids[4..]), AddMode::PlayNext);

        let current_position = player.current_playlist_index();
        player.next()?;
        let event = run_until_track_state(&mut player, &mut events).await?;
        let _ = fs::remove_file(wav_path);
        assert_eq!(current_position, Some(1), "{event:?}");
        assert!(
            matches!(&event, PlayerEvent::Loaded { index: 0, item, .. }
                if *item == library_item(library, ids[1])),
            "{event:?}"
        );
        Ok(())
    }

    // The move of the track that is loading, or of the same track loaded at another
    // occurrence: the published index and the successor of `next` follow the moved
    // occurrence, so Next never selects it again. `paused` decides whether the track
    // comes up paused, `move_duplicate` whether the move carries the loading occurrence
    // itself or a duplicate of it.
    async fn check_move_during_delayed_load(paused: bool, move_duplicate: bool) -> Result<()> {
        let file_uuids = [
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        ];
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let resolved_ids = Arc::new(Mutex::new(Vec::new()));
        let (resolver, wav_path) = delayed_resolver_fixture_with_samples(
            &file_uuids,
            resolved_ids.clone(),
            started.clone(),
            release.clone(),
            &[2],
            LONG_TRACK_SAMPLES,
        );
        let (mut internal, commands_sender, mut events) = library_engine(resolver);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    // The second occurrence of track B loads: [A, B, B, D], and the move
                    // carries that occurrence across its twin to the head of the queue.
                    // Without a duplicate the queue is [A, B, C, D] and the loading track
                    // moves from 1 to 2.
                    let order = if move_duplicate {
                        [file_uuids[0], file_uuids[1], file_uuids[1], file_uuids[3]]
                    } else {
                        file_uuids
                    };
                    let moved = library_item(library_id, order[1]);
                    // Without a duplicate the move lands B at index 2 and D follows at 3.
                    // With a duplicate the move lands the loading occurrence at index 0,
                    // where A follows at 1; the twin stays at index 2, and its track is
                    // the one the resolver blocks, so it must never become the successor.
                    let successor =
                        library_item(library_id, if move_duplicate { order[0] } else { order[3] });
                    let successor_index = if move_duplicate { 1 } else { 3 };
                    commands_sender.send(add_library_tracks(library_id, &order))?;
                    commands_sender.send(PlayerCommand::Switch(if move_duplicate {
                        2
                    } else {
                        1
                    }))?;
                    tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                    if paused {
                        commands_sender.send(PlayerCommand::Pause)?;
                    }
                    commands_sender.send(PlayerCommand::MovePlayListItem {
                        old_index: if move_duplicate { 2 } else { 1 },
                        new_index: if move_duplicate { 0 } else { 2 },
                        revision: None,
                    })?;
                    release.notify_one();

                    let event = next_track_state(&mut events).await?;
                    let expected_index = if move_duplicate { 0 } else { 2 };
                    if paused {
                        assert!(
                            matches!(&event, PlayerEvent::Loaded { index, item, .. }
                                if *index == expected_index && *item == moved),
                            "{event:?}"
                        );
                    } else {
                        assert!(
                            matches!(&event, PlayerEvent::Playing { index, item, .. }
                                if *index == expected_index && *item == moved),
                            "{event:?}"
                        );
                    }

                    commands_sender.send(PlayerCommand::Next)?;
                    // Wait for the successor's state directly instead of next_track_state:
                    // failure events mean Next did not go straight to the successor and the
                    // state arrived through failure recovery, which is exactly the regression
                    // this test guards against. The resolver id log confirms no re-resolution.
                    let event = tokio_time::timeout(TEST_DEADLINE, async {
                        loop {
                            match events.recv().await {
                                Some(
                                    event @ (PlayerEvent::Loaded { .. }
                                    | PlayerEvent::Playing { .. }
                                    | PlayerEvent::Paused { .. }),
                                ) => break Ok::<PlayerEvent, anyhow::Error>(event),
                                Some(
                                    event @ (PlayerEvent::Error { .. }
                                    | PlayerEvent::Unavailable(..)),
                                ) => {
                                    bail!(
                                        "the successor must load without failure events: {event:?}"
                                    )
                                }
                                Some(_) => {}
                                None => bail!("player events closed"),
                            }
                        }
                    })
                    .await??;
                    assert!(
                        matches!(&event, PlayerEvent::Playing { index, item, .. }
                            if *index == successor_index && *item == successor),
                        "Next after the move must select the successor: {event:?}"
                    );
                    // Resolver ids are track positions in `file_uuids` plus one: the loading
                    // B is 2, and the successor must be the only other resolution. A replay
                    // of the moved track would resolve 2 again.
                    let successor_id = if move_duplicate { 1 } else { 4 };
                    assert_eq!(
                        &*resolved_ids.lock().unwrap(),
                        &[2, successor_id],
                        "Next must resolve the successor, not the moved track again"
                    );

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn moving_the_loading_track_publishes_it_at_the_new_index() -> Result<()> {
        check_move_during_delayed_load(false, false).await
    }

    #[tokio::test]
    async fn moving_a_loading_paused_track_publishes_it_at_the_new_index() -> Result<()> {
        check_move_during_delayed_load(true, false).await
    }

    #[tokio::test]
    async fn moving_a_duplicate_of_the_loading_track_keeps_its_occurrence() -> Result<()> {
        check_move_during_delayed_load(false, true).await
    }

    async fn check_move_during_load(queued: bool) -> Result<()> {
        let library = Uuid::new_v4();
        let ids = [(); 4].map(|_| Uuid::new_v4());
        let (mut player, commands, mut events, wav_path) = long_track_engine(&ids);
        player.playback_mode = PlaybackMode::Shuffle;
        player.playback_strategy = Box::new(SHIFTED_ORDER);
        commands.send(add_library_tracks(library, &ids))?;
        if queued {
            commands.send(PlayerCommand::Load { index: 0 })?;
        }
        let restore = Duration::from_secs(1);
        let completion = completed_command(
            &commands,
            PlayerCommand::LoadAtPosition {
                index: 3,
                position: restore,
                play: !queued,
            },
        );
        commands.send(PlayerCommand::MovePlayListItem {
            old_index: 3,
            new_index: 1,
            revision: None,
        })?;

        let event = run_until_track_state(&mut player, &mut events).await?;
        let position = position_of(&event);
        let (index, item) = match &event {
            PlayerEvent::Playing { index, item, .. } if !queued => (index, item),
            PlayerEvent::Loaded { index, item, .. } if queued => (index, item),
            _ => bail!("unexpected queued={queued} event: {event:?}"),
        };
        assert_eq!(
            tokio_time::timeout(TEST_DEADLINE, completion).await??,
            Ok(())
        );
        assert_about(position, restore);
        assert_eq!(
            (*index, item),
            (1, &library_item(library, ids[3])),
            "{event:?}"
        );

        player.next()?;
        let next = run_until_track_state(&mut player, &mut events).await?;
        let _ = fs::remove_file(wav_path);
        assert!(
            matches!(&next, PlayerEvent::Playing { index: 2, item, .. }
                if *item == library_item(library, ids[1])),
            "{next:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn move_during_active_load_keeps_the_playing_occurrence() -> Result<()> {
        check_move_during_load(false).await
    }

    #[tokio::test]
    async fn move_during_pending_load_keeps_the_paused_occurrence() -> Result<()> {
        check_move_during_load(true).await
    }

    #[tokio::test]
    async fn moving_a_direct_shuffle_selection_after_a_removal_keeps_its_successor() -> Result<()> {
        let library = Uuid::new_v4();
        let ids = [(); 4].map(|_| Uuid::new_v4());
        let (mut player, _commands, mut events, wav_path) = long_track_engine(&ids);
        player.add_to_playlist(library_tracks(library, &ids), AddMode::AppendToEnd);
        player.playback_mode = PlaybackMode::Shuffle;
        player.playback_strategy = Box::new(SHIFTED_ORDER);
        player.load(Some(2), true, false)?;
        let playing = run_until_track_state(&mut player, &mut events).await?;
        assert!(
            matches!(&playing, PlayerEvent::Playing { index: 2, item, .. }
                if *item == library_item(library, ids[2])),
            "{playing:?}"
        );

        player.remove_from_playlist(3)?;
        player.move_playlist_item(2, 1);
        let position = player.current_playlist_index();
        player.next()?;
        let next = run_until_track_state(&mut player, &mut events).await?;
        let _ = fs::remove_file(wav_path);

        assert_eq!(position, Some(1), "{next:?}");
        assert!(
            matches!(&next, PlayerEvent::Playing { index: 2, item, .. }
                if *item == library_item(library, ids[1])),
            "{next:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn removing_before_a_direct_shuffle_selection() -> Result<()> {
        check_removal_after_a_shuffle_selection(false).await
    }

    #[tokio::test]
    async fn removing_after_changing_from_shuffle_to_sequential() -> Result<()> {
        check_removal_after_a_shuffle_selection(true).await
    }
    #[tokio::test]
    async fn removing_a_later_track_preserves_the_mapped_shuffle_cursor() -> Result<()> {
        let library = Uuid::new_v4();
        let ids = [
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        ];
        let (mut player, _, mut events, wav_path) = long_track_engine(&ids);
        player.add_to_playlist(library_tracks(library, &ids), AddMode::AppendToEnd);
        player.playback_mode = PlaybackMode::Shuffle;
        player.playback_strategy = Box::new(SHIFTED_ORDER);
        player.load(Some(3), true, true)?;
        let started = run_until_track_state(&mut player, &mut events).await?;
        assert!(
            matches!(started, PlayerEvent::Playing { index: 0, ref item, .. }
            if *item == library_item(library, ids[0]))
        );

        player.remove_from_playlist(2)?;
        let _ = fs::remove_file(wav_path);
        assert_eq!(player.current_playlist_index(), Some(0));
        assert_eq!(player.current_track_index, Some(2));
        Ok(())
    }

    #[tokio::test]
    async fn play_after_an_earlier_track_was_removed_plays_the_same_track() -> Result<()> {
        let file_uuids = [
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        ];
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&file_uuids);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let track = library_item(library_id, file_uuids[2]);
                    commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                    commands_sender.send(PlayerCommand::Switch(2))?;
                    expect_playing(&mut events, &track).await?;
                    progress_at_or_after(&mut events, Duration::from_millis(400)).await?;
                    commands_sender.send(PlayerCommand::Output(OutputEvent::DeviceLost))?;
                    let paused_at = expect_paused(&mut events, &track).await?;

                    // The track moves up one place, and the next play opens a new output for it.
                    commands_sender.send(PlayerCommand::RemoveFromPlaylist { index: 0, revision: None })?;
                    commands_sender.send(PlayerCommand::Play)?;
                    let event = next_track_state(&mut events).await?;
                    assert!(
                        matches!(&event, PlayerEvent::Playing { item, index: 1, .. } if *item == track),
                        "{event:?}"
                    );
                    assert_about(position_of(&event), paused_at);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn play_after_the_track_was_removed_stops() -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&file_uuids);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let track = library_item(library_id, file_uuids[1]);
                    commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                    commands_sender.send(PlayerCommand::Switch(1))?;
                    expect_playing(&mut events, &track).await?;
                    commands_sender.send(PlayerCommand::Output(OutputEvent::DeviceLost))?;
                    expect_paused(&mut events, &track).await?;

                    commands_sender.send(PlayerCommand::RemoveFromPlaylist {
                        index: 1,
                        revision: None,
                    })?;
                    commands_sender.send(PlayerCommand::Play)?;
                    tokio_time::timeout(TEST_DEADLINE, async {
                        loop {
                            match events.recv().await {
                                Some(PlayerEvent::Stopped) => return Ok(()),
                                Some(
                                    event @ (PlayerEvent::Playing { .. }
                                    | PlayerEvent::Loaded { .. }),
                                ) => bail!("{event:?}"),
                                Some(_) => {}
                                None => bail!("player events closed"),
                            }
                        }
                    })
                    .await??;
                    assert_nothing_plays(&commands_sender, &mut events).await?;

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn track_whose_first_output_fails_to_open_is_ready_to_play() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let opens = internal.test_outputs().opens.clone();
        internal
            .test_outputs()
            .failing_opens
            .store(1, Ordering::SeqCst);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let track = library_item(library_id, file_uuid);
                    commands_sender.send(add_library_tracks(library_id, &[file_uuid]))?;
                    commands_sender.send(PlayerCommand::Switch(0))?;
                    // `Loaded` is what marks a track ready in the player's status, which lets the
                    // UI offer Play.
                    assert_about(expect_loaded(&mut events, &track).await?, Duration::ZERO);
                    assert_nothing_plays(&commands_sender, &mut events).await?;

                    commands_sender.send(PlayerCommand::Play)?;
                    expect_playing(&mut events, &track).await?;
                    assert_eq!(opens.load(Ordering::SeqCst), 2);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn seek_while_a_new_output_opens_is_where_playback_goes_on() -> Result<()> {
        let file_uuids = [Uuid::new_v4()];
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (resolver, wav_path) = delayed_resolver_fixture_with_samples(
            &file_uuids,
            Arc::new(Mutex::new(Vec::new())),
            started.clone(),
            release.clone(),
            &[1],
            LONG_TRACK_SAMPLES,
        );
        let (mut internal, commands_sender, mut events) = library_engine(resolver);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let track = library_item(library_id, file_uuids[0]);
                    commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                    commands_sender.send(PlayerCommand::Switch(0))?;
                    tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                    release.notify_one();
                    expect_playing(&mut events, &track).await?;
                    commands_sender.send(PlayerCommand::Output(OutputEvent::DeviceLost))?;
                    expect_paused(&mut events, &track).await?;

                    // Play loads the track again for a new output, and the resolver holds it.
                    commands_sender.send(PlayerCommand::Play)?;
                    tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                    commands_sender.send(PlayerCommand::Seek(3.0))?;
                    release.notify_one();
                    assert_about(
                        expect_playing(&mut events, &track).await?,
                        Duration::from_secs(3),
                    );

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn changing_mixing_during_a_switch_stops_the_old_output_first() -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4()];
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (resolver, wav_path) = delayed_resolver_fixture_with_samples(
            &file_uuids,
            Arc::new(Mutex::new(Vec::new())),
            started.clone(),
            release.clone(),
            &[2],
            LONG_TRACK_SAMPLES,
        );
        let (mut internal, commands_sender, mut events) = library_engine(resolver);
        let suspends = internal.test_outputs().suspends.clone();
        let resumes = internal.test_outputs().resumes.clone();
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let current = library_item(library_id, file_uuids[0]);
                    let expected = library_item(library_id, file_uuids[1]);
                    commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                    commands_sender.send(PlayerCommand::Switch(0))?;
                    expect_playing(&mut events, &current).await?;

                    // The old track keeps its output while the new one loads. The session only
                    // changes while no output runs, and the old track plays on afterwards.
                    commands_sender.send(PlayerCommand::Switch(1))?;
                    tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                    commands_sender.send(PlayerCommand::SetMixWithOthers(true))?;
                    wait_for_output_reopen(&suspends, &resumes).await?;
                    let before = next_progress(&mut events).await?;
                    assert_eq!(suspends.load(Ordering::SeqCst), 1);
                    assert_eq!(resumes.load(Ordering::SeqCst), 1);
                    let later =
                        progress_at_or_after(&mut events, before + Duration::from_millis(300))
                            .await?;
                    assert!(later >= before + Duration::from_millis(300), "{later:?}");

                    release.notify_one();
                    expect_playing(&mut events, &expected).await?;

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[test]
    fn a_seek_before_the_start_goes_to_the_start_and_one_to_no_place_is_dropped() {
        assert_eq!(seek_position(2.5), Some(Duration::from_millis(2500)));
        assert_eq!(seek_position(-3.0), Some(Duration::ZERO));
        assert_eq!(seek_position(f64::NEG_INFINITY), Some(Duration::ZERO));
        assert_eq!(seek_position(f64::NAN), None);
        assert_eq!(seek_position(f64::INFINITY), None);
    }

    #[tokio::test]
    async fn realtime_fft_tracks_played_tone_and_stops_when_disabled_or_paused() -> Result<()> {
        use crate::realtime_fft::SPECTRUM_BANDS;
        use std::f32::consts::TAU;

        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let sample_rate = 48_000_u32;
        let channels = 2_u16;
        let frames = sample_rate as usize * 5;
        let hz = 440.0_f32;
        let data_len = (frames * usize::from(channels) * 2) as u32;
        let mut wav = Vec::with_capacity(44 + data_len as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_len).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&channels.to_le_bytes());
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&(sample_rate * u32::from(channels) * 2).to_le_bytes());
        wav.extend_from_slice(&(channels * 2).to_le_bytes());
        wav.extend_from_slice(&16_u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..frames {
            let s = ((TAU * hz * i as f32 / sample_rate as f32).sin() * 16_000.0) as i16;
            let bytes = s.to_le_bytes();
            for _ in 0..channels {
                wav.extend_from_slice(&bytes);
            }
        }
        fs::write(&wav_path, wav)?;
        let local = LocalSet::new();
        let result = local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let track = library_item(library_id, file_uuid);
                    commands_sender.send(add_library_tracks(library_id, &[file_uuid]))?;
                    commands_sender.send(PlayerCommand::Switch(0))?;
                    expect_playing(&mut events, &track).await?;

                    // While disabled (default), playing emits no RealtimeFFT events.
                    let deadline = Instant::now() + Duration::from_millis(120);
                    while let Ok(Some(event)) =
                        tokio_time::timeout_at(deadline, events.recv()).await
                    {
                        assert!(
                            !matches!(event, PlayerEvent::RealtimeFFT(_)),
                            "unexpected RealtimeFFT while disabled"
                        );
                    }

                    // Enable realtime FFT and confirm a 512-bin flame_visualization frame arrives
                    // with a normalized peak of 1.0 and Nuttall-tapered edges.
                    commands_sender.send(PlayerCommand::SetRealtimeFFTEnabled(true))?;
                    let spectrum = tokio_time::timeout(TEST_DEADLINE, async {
                        loop {
                            match events.recv().await {
                                Some(PlayerEvent::RealtimeFFT(bins)) => {
                                    let val = bins.iter().copied().fold(0.0_f32, f32::max);
                                    if val > 0.99 {
                                        return Ok(bins);
                                    }
                                }
                                Some(_) => {}
                                None => bail!("player events closed"),
                            }
                        }
                    })
                    .await??;
                    assert_eq!(spectrum.len(), SPECTRUM_BANDS);
                    assert!(spectrum[0] < 1e-6 && spectrum[SPECTRUM_BANDS - 1] < 1e-6);
                    assert!(
                        spectrum
                            .iter()
                            .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
                    );

                    // Pausing stops emitting new spectra once any in-flight frame drains.
                    commands_sender.send(PlayerCommand::Pause)?;
                    expect_paused(&mut events, &track).await?;
                    tokio_time::sleep(Duration::from_millis(60)).await;
                    while events.try_recv().is_ok() {}
                    let quiet_deadline = Instant::now() + Duration::from_millis(120);
                    while let Ok(Some(event)) =
                        tokio_time::timeout_at(quiet_deadline, events.recv()).await
                    {
                        assert!(
                            !matches!(event, PlayerEvent::RealtimeFFT(_)),
                            "unexpected RealtimeFFT while paused"
                        );
                    }

                    // Resuming and then disabling also stops emitting spectra.
                    commands_sender.send(PlayerCommand::Play)?;
                    expect_playing(&mut events, &track).await?;
                    commands_sender.send(PlayerCommand::SetRealtimeFFTEnabled(false))?;
                    tokio_time::sleep(Duration::from_millis(60)).await;
                    while events.try_recv().is_ok() {}
                    let off_deadline = Instant::now() + Duration::from_millis(120);
                    while let Ok(Some(event)) =
                        tokio_time::timeout_at(off_deadline, events.recv()).await
                    {
                        assert!(
                            !matches!(event, PlayerEvent::RealtimeFFT(_)),
                            "unexpected RealtimeFFT after disabling"
                        );
                    }

                    runner.abort();
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await;
        let _ = fs::remove_file(wav_path);
        result
    }

    #[tokio::test]
    async fn seek_before_the_start_plays_from_the_start() -> Result<()> {
        let file_uuid = Uuid::new_v4();
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[file_uuid]);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let track = start_playing(&commands_sender, &mut events, file_uuid).await?;
                    commands_sender.send(PlayerCommand::Seek(-3.0))?;
                    assert_about(expect_playing(&mut events, &track).await?, Duration::ZERO);

                    // A seek to no place is dropped, and the player still answers.
                    commands_sender.send(PlayerCommand::Seek(f64::NAN))?;
                    commands_sender.send(PlayerCommand::SetVolume(0.5))?;
                    tokio_time::timeout(TEST_DEADLINE, async {
                        loop {
                            match events.recv().await {
                                Some(PlayerEvent::VolumeUpdate(_)) => return Ok(()),
                                Some(event @ PlayerEvent::Playing { .. }) => bail!("{event:?}"),
                                Some(_) => {}
                                None => bail!("player events closed"),
                            }
                        }
                    })
                    .await??;

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    fn load_at_position(index: usize, seconds: f64, play: bool) -> PlayerCommand {
        PlayerCommand::LoadAtPosition {
            index,
            position: Duration::from_secs_f64(seconds),
            play,
        }
    }

    // Loads the second of two tracks at 2 s and checks that it comes up there, playing or
    // paused. A paused one starts playing there too, on an output that the play opens for the
    // same track.
    async fn check_load_at_position(play: bool) -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4()];
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&file_uuids);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let track = library_item(library_id, file_uuids[1]);
                    commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                    commands_sender.send(load_at_position(1, 2.0, play))?;
                    let position = if play {
                        expect_playing(&mut events, &track).await?
                    } else {
                        expect_loaded(&mut events, &track).await?
                    };
                    assert_about(position, Duration::from_secs(2));

                    if !play {
                        commands_sender.send(PlayerCommand::Play)?;
                        assert_about(
                            expect_playing(&mut events, &track).await?,
                            Duration::from_secs(2),
                        );
                    }

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await
    }

    #[tokio::test]
    async fn load_at_a_position_comes_up_playing_there() -> Result<()> {
        check_load_at_position(true).await
    }

    #[tokio::test]
    async fn load_at_a_position_comes_up_paused_there() -> Result<()> {
        check_load_at_position(false).await
    }

    // As `check_load_at_position`, while the first track is still loading. The newer request
    // wins, with its own position.
    async fn check_load_at_position_during_a_load(play: bool) -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4()];
        let ids = Arc::new(Mutex::new(Vec::new()));
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (resolver, wav_path) = delayed_resolver_fixture_with_samples(
            &file_uuids,
            ids.clone(),
            started.clone(),
            release.clone(),
            &[1],
            LONG_TRACK_SAMPLES,
        );
        let (mut internal, commands_sender, mut events) = library_engine(resolver);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let track = library_item(library_id, file_uuids[1]);
                    commands_sender.send(add_library_tracks(library_id, &file_uuids))?;
                    commands_sender.send(PlayerCommand::Switch(0))?;
                    tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                    commands_sender.send(load_at_position(1, 2.0, play))?;
                    release.notify_one();

                    let position = if play {
                        expect_playing(&mut events, &track).await?
                    } else {
                        expect_loaded(&mut events, &track).await?
                    };
                    assert_about(position, Duration::from_secs(2));
                    assert_eq!(&*ids.lock().unwrap(), &[1, 2]);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await
    }

    #[tokio::test]
    async fn load_at_a_position_during_a_load_comes_up_playing_there() -> Result<()> {
        check_load_at_position_during_a_load(true).await
    }

    #[tokio::test]
    async fn load_at_a_position_during_a_load_comes_up_paused_there() -> Result<()> {
        check_load_at_position_during_a_load(false).await
    }

    // A shuffled order with the first rank pinned at the queue's first track, as the
    // production shuffle draws it, and the rest reversed, so that an index taken as a queue
    // position names another track.
    const PINNED_ORDER: TestShuffleOrder =
        TestShuffleOrder(|index, len| if index == 0 { 0 } else { len - index });

    // Switching the playback mode reinterprets the cursor the mode is replaced with. Next must
    // continue the track the mode change left playing, in a shuffled order as much as in the
    // queue's own.
    #[tokio::test]
    async fn switching_to_repeat_one_keeps_the_playing_track() -> Result<()> {
        for mode in [PlaybackMode::Sequential, PlaybackMode::Shuffle] {
            let library = Uuid::new_v4();
            let ids = [(); 4].map(|_| Uuid::new_v4());
            let (mut player, _, mut events, wav_path) = long_track_engine(&ids);
            player.add_to_playlist(library_tracks(library, &ids), AddMode::AppendToEnd);
            player.playback_mode = mode;
            if mode == PlaybackMode::Shuffle {
                player.playback_strategy = Box::new(PINNED_ORDER);
            }
            player.load(Some(0), true, false)?;
            let started = run_until_track_state(&mut player, &mut events).await?;
            assert!(
                matches!(started, PlayerEvent::Playing { index: 0, ref item, .. }
                if *item == library_item(library, ids[0])),
                "{mode:?} {started:?}"
            );

            player.next()?;
            let successor = run_until_track_state(&mut player, &mut events).await?;
            let PlayerEvent::Playing { index, item, .. } = successor else {
                bail!("unexpected successor event for {mode:?}: {successor:?}");
            };
            // A nonidentity shuffle order moves the cursor away from the position it plays:
            // position 0 is the order's first rank, so Next plays its second rank, the last
            // track, while a cursor read as a queue position would name the second.
            let expected = if mode == PlaybackMode::Shuffle {
                ids[3]
            } else {
                ids[1]
            };
            assert_eq!(item, library_item(library, expected), "{mode:?} {index}");
            if mode == PlaybackMode::Shuffle {
                assert_ne!(item, library_item(library, ids[1]), "{mode:?} precondition");
                assert_eq!(index, 3, "{mode:?}");
            }

            player.set_playback_mode(PlaybackMode::RepeatOne)?;
            player.next()?;
            let repeated = run_until_track_state(&mut player, &mut events).await?;
            let _ = fs::remove_file(wav_path);
            assert!(
                matches!(&repeated, PlayerEvent::Playing { item: repeated_item, index: repeated_index, .. }
                    if *repeated_item == item && *repeated_index == index),
                "{mode:?} expected {item:?} at {index}: {repeated:?}"
            );
        }
        Ok(())
    }

    // A track can stand in the queue more than once. Repeat one must repeat the occurrence that
    // is playing, not another queue position that holds the same track.
    #[tokio::test]
    async fn switching_to_repeat_one_keeps_the_playing_occurrence() -> Result<()> {
        let library = Uuid::new_v4();
        let [a, b, c] = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
        let (mut player, _, mut events, wav_path) = long_track_engine(&[a, b, a, c]);
        player.add_to_playlist(library_tracks(library, &[a, b, a, c]), AddMode::AppendToEnd);
        player.playback_mode = PlaybackMode::Shuffle;
        player.playback_strategy = Box::new(SHIFTED_ORDER);
        player.load(Some(2), true, false)?;
        let started = run_until_track_state(&mut player, &mut events).await?;
        assert!(
            matches!(started, PlayerEvent::Playing { index: 2, ref item, .. }
            if *item == library_item(library, a)),
            "{started:?}"
        );

        player.set_playback_mode(PlaybackMode::RepeatOne)?;
        player.next()?;
        let repeated = run_until_track_state(&mut player, &mut events).await?;
        let _ = fs::remove_file(wav_path);
        assert!(
            matches!(&repeated, PlayerEvent::Playing { index: 2, item, .. }
                if *item == library_item(library, a)),
            "{repeated:?}"
        );
        Ok(())
    }

    // A track picked by its queue position keeps a position cursor. In a shuffled order Next
    // must go on from where the track stands, not from the rank the position would name.
    #[tokio::test]
    async fn next_after_a_direct_selection_follows_the_shuffled_order() -> Result<()> {
        let library = Uuid::new_v4();
        let ids = [(); 4].map(|_| Uuid::new_v4());
        let (mut player, _, mut events, wav_path) = long_track_engine(&ids);
        player.add_to_playlist(library_tracks(library, &ids), AddMode::AppendToEnd);
        player.playback_mode = PlaybackMode::Shuffle;
        player.playback_strategy = Box::new(PINNED_ORDER);
        player.load(Some(3), true, false)?;
        let started = run_until_track_state(&mut player, &mut events).await?;
        assert!(
            matches!(started, PlayerEvent::Playing { index: 3, ref item, .. }
            if *item == library_item(library, ids[3])),
            "{started:?}"
        );

        // Position 3 is the order's rank 1, so Next plays rank 2: the track at position 2.
        player.next()?;
        let successor = run_until_track_state(&mut player, &mut events).await?;
        let _ = fs::remove_file(wav_path);
        assert!(
            matches!(successor, PlayerEvent::Playing { index: 2, ref item, .. }
            if *item == library_item(library, ids[2])),
            "{successor:?}"
        );
        Ok(())
    }

    // A track that ends on its own follows the same cursor as Next: repeat one started during a
    // shuffled playback replays it, and progress keeps reporting its queue position.
    #[tokio::test]
    async fn natural_end_after_switching_to_repeat_one_replays_the_track() -> Result<()> {
        let ids = [(); 4].map(|_| Uuid::new_v4());
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&ids);
        internal.playback_mode = PlaybackMode::Shuffle;
        internal.playback_strategy = Box::new(PINNED_ORDER);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library = Uuid::new_v4();
                    commands_sender.send(add_library_tracks(library, &ids))?;
                    commands_sender.send(PlayerCommand::Switch(0))?;
                    expect_playing(&mut events, &library_item(library, ids[0])).await?;

                    commands_sender.send(PlayerCommand::Next)?;
                    expect_playing(&mut events, &library_item(library, ids[3])).await?;
                    commands_sender
                        .send(PlayerCommand::SetPlaybackMode(PlaybackMode::RepeatOne))?;
                    commands_sender.send(PlayerCommand::Seek(4.9))?;

                    // Progress and the end of the track report a queue position. Before the
                    // track repeats they must all name position 3, where the track stands.
                    let mut wrong_positions = Vec::new();
                    // A successful seek also emits a Playing event for the current track, so a
                    // Playing event only counts as the repeat after the track actually ended.
                    let mut ended = false;
                    let repeated = tokio_time::timeout(TEST_DEADLINE, async {
                        loop {
                            match events.recv().await {
                                Some(PlayerEvent::Progress {
                                    index: Some(index),
                                    item,
                                    ..
                                }) => {
                                    if item.as_ref() == Some(&library_item(library, ids[3]))
                                        && index != 3
                                    {
                                        wrong_positions.push(index);
                                    }
                                }
                                Some(PlayerEvent::EndOfTrack { index, item, .. }) => {
                                    if item == library_item(library, ids[3]) {
                                        if index != 3 {
                                            wrong_positions.push(index);
                                        }
                                        ended = true;
                                    }
                                }
                                Some(event @ PlayerEvent::Playing { .. }) if ended => break event,
                                Some(_) => {}
                                None => panic!("player events closed"),
                            }
                        }
                    })
                    .await?;
                    runner.abort();
                    let _ = fs::remove_file(&wav_path);
                    assert!(
                        matches!(&repeated, PlayerEvent::Playing { index: 3, item, .. }
                            if *item == library_item(library, ids[3])),
                        "{repeated:?}"
                    );
                    assert!(
                        wrong_positions.is_empty(),
                        "wrong positions: {wrong_positions:?}"
                    );
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    // Hosted tracks, which a platform host plays. The fake host records the batches it is sent
    // and applies them to a model of a host's queue, which checks them against the host
    // contract: every index the player sends names an entry, an `add` carries one id, and only
    // the entry after the current one is ever removed. The tests report the host's events,
    // written out or taken from the model.

    #[derive(Clone, Copy)]
    enum HandbackQueue {
        Unchanged,
        MovedDuplicate,
        RemovedInterrupted,
        PlayingOutside,
        UniqueTrack,
    }

    #[tokio::test]
    async fn handback_from_inside_restores_the_second_occurrence() -> Result<()> {
        check_handback_occurrence(HandbackQueue::Unchanged).await
    }

    #[tokio::test]
    async fn handback_follows_the_interrupted_occurrence_after_a_queue_move() -> Result<()> {
        check_handback_occurrence(HandbackQueue::MovedDuplicate).await
    }

    #[tokio::test]
    async fn handback_falls_back_when_the_interrupted_occurrence_is_removed() -> Result<()> {
        check_handback_occurrence(HandbackQueue::RemovedInterrupted).await
    }

    #[tokio::test]
    async fn handback_keeps_the_playing_occurrence_outside_the_block() -> Result<()> {
        check_handback_occurrence(HandbackQueue::PlayingOutside).await
    }

    #[tokio::test]
    async fn handback_restores_an_interrupted_unique_track() -> Result<()> {
        check_handback_occurrence(HandbackQueue::UniqueTrack).await
    }

    #[tokio::test]
    async fn clearing_handoff_blocks_discards_their_interrupted_occurrences() -> Result<()> {
        let library_id = Uuid::new_v4();
        let ids = [(); 2].map(|_| Uuid::new_v4());
        let (mut player, commands, mut events, wav_path) = long_track_engine(&ids);
        let cancel = player.cancellation_token.clone();
        LocalSet::new()
            .run_until(async move {
                let runner = task::spawn_local(async move {
                    player.run().await?;
                    Ok::<_, anyhow::Error>(player)
                });
                commands.send(add_library_tracks(library_id, &ids[..1]))?;
                commands.send(PlayerCommand::Switch(0))?;
                expect_playing(&mut events, &library_item(library_id, ids[0])).await?;

                let block = HandoffBlockId(Uuid::new_v4());
                let (response, loaded) = oneshot::channel();
                commands.send(PlayerCommand::HandoffLoad {
                    tracks: library_tracks(library_id, &ids[1..]),
                    block,
                    start_index: None,
                    position: Duration::ZERO,
                    play: false,
                    playback_mode: None,
                    origin: None,
                    replace_blocks: Vec::new(),
                    revision: None,
                    response,
                })?;
                let loaded = tokio_time::timeout(TEST_DEADLINE, loaded).await??;
                assert!(matches!(
                    loaded.interrupted,
                    InterruptedItem::Item { index_hint: 0, .. }
                ));
                assert_eq!(loaded.items[1].block, Some(block));

                let (response, cleared) = oneshot::channel();
                commands.send(PlayerCommand::ClearHandoffBlocks {
                    revision: None,
                    response,
                })?;
                let cleared = tokio_time::timeout(TEST_DEADLINE, cleared).await??;
                assert!(cleared.changed);
                assert_eq!(cleared.items.len(), 2);
                assert!(cleared.items.iter().all(|item| item.block.is_none()));

                cancel.cancel();
                let player = tokio_time::timeout(TEST_DEADLINE, runner).await???;
                assert!(player.interrupted_occurrences.is_empty());
                let _ = fs::remove_file(wav_path);
                Ok(())
            })
            .await
    }

    async fn check_handback_occurrence(queue_case: HandbackQueue) -> Result<()> {
        let library_id = Uuid::new_v4();
        let ids = [(); 5].map(|_| Uuid::new_v4());
        let [x, y, z, handoff, unique] = ids;
        let interrupted = match queue_case {
            HandbackQueue::UniqueTrack => unique,
            _ => x,
        };
        let interrupted_item = library_item(library_id, interrupted);
        let handoff_item = library_item(library_id, handoff);
        let (mut internal, commands, mut events, wav_path) = long_track_engine(&ids);
        LocalSet::new()
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                commands.send(add_library_tracks(library_id, &[x, y, interrupted, z]))?;
                commands.send(PlayerCommand::Switch(2))?;
                let event = next_track_state(&mut events).await?;
                assert!(
                    matches!(&event, PlayerEvent::Playing { item, index: 2, .. } if *item == interrupted_item),
                    "the second occurrence must be playing before handoff: {event:?}"
                );

                let block = HandoffBlockId(Uuid::new_v4());
                let (response, handed) = oneshot::channel();
                commands.send(PlayerCommand::HandoffLoad {
                    tracks: library_tracks(library_id, &[handoff]),
                    block,
                    start_index: Some(0),
                    position: Duration::ZERO,
                    play: true,
                    playback_mode: None,
                    origin: None,
                    replace_blocks: Vec::new(),
                    revision: None,
                    response,
                })?;
                let handed = tokio_time::timeout(TEST_DEADLINE, handed).await??;
                let event = next_track_state(&mut events).await?;
                assert!(
                    matches!(&event, PlayerEvent::Playing { item, index: 3, .. } if *item == handoff_item),
                    "the transferred track must play immediately after the interrupted item: {event:?}"
                );
                assert!(matches!(
                    &handed.interrupted,
                    InterruptedItem::Item { item, index_hint: 2, .. } if *item == interrupted_item
                ));

                let (expected_queue, restore_index, successor, successor_index) = match queue_case {
                    HandbackQueue::MovedDuplicate => {
                        commands.send(PlayerCommand::MovePlayListItem {
                            old_index: 0,
                            new_index: 2,
                            revision: None,
                        })?;
                        (vec![y, x, x, z], Some(1), x, 2)
                    }
                    HandbackQueue::RemovedInterrupted => {
                        commands.send(PlayerCommand::RemoveFromPlaylist {
                            index: 2,
                            revision: None,
                        })?;
                        (vec![x, y, z], Some(0), y, 1)
                    }
                    HandbackQueue::PlayingOutside => {
                        commands.send(PlayerCommand::Switch(2))?;
                        let event = next_track_state(&mut events).await?;
                        assert!(
                            matches!(&event, PlayerEvent::Playing { item, index: 2, .. } if *item == interrupted_item),
                            "the second occurrence must be playing outside the block: {event:?}"
                        );
                        (vec![x, y, x, z], None, z, 3)
                    }
                    HandbackQueue::Unchanged | HandbackQueue::UniqueTrack => {
                        (vec![x, y, interrupted, z], Some(2), z, 3)
                    }
                };
                let (response, taken) = oneshot::channel();
                commands.send(PlayerCommand::TakeBackBlock {
                    block,
                    interrupted: handed.interrupted,
                    revision: None,
                    resume: false,
                    response,
                })?;
                let taken = tokio_time::timeout(TEST_DEADLINE, taken)
                    .await??
                    .context("the transferred block must be taken back")?;
                assert_eq!(taken.items.len(), 1);
                assert_eq!(taken.items[0].item, handoff_item);
                let expected_items = expected_queue
                    .into_iter()
                    .map(|id| library_item(library_id, id))
                    .collect::<Vec<_>>();
                assert!(
                    taken.remaining.iter().map(|entry| &entry.item).eq(&expected_items),
                    "handback changed the target queue: {:?}", taken.remaining
                );
                if let Some(expected_index) = restore_index {
                    let event = next_track_state(&mut events).await?;
                    let (PlayerEvent::Loaded { item, index, .. } | PlayerEvent::Paused { item, index, .. }) = event else {
                        bail!("the interrupted track must come back paused: {event:?}");
                    };
                    assert_eq!(item, interrupted_item);
                    assert_eq!(index, expected_index, "handback restored the wrong queue occurrence");
                }
                commands.send(PlayerCommand::Next)?;
                let event = next_track_state(&mut events).await?;
                let expected = library_item(library_id, successor);
                assert!(
                    matches!(&event, PlayerEvent::Playing { item, index, .. } if *item == expected && *index == successor_index),
                    "Next must play index {successor_index} after handback, got {event:?}"
                );
                runner.abort();
                let _ = fs::remove_file(wav_path);
                Ok(())
            })
            .await
    }

    // A handoff that is rolled back restores what it interrupted: the same occurrence of a
    // repeated track, the playback mode it replaced and the playing state. A target that was
    // playing in RepeatAll goes on playing the second copy of its track, not the first copy
    // paused in RepeatOne, and a paused target comes back paused.
    async fn check_rolled_back_handoff(playing_target: bool) -> Result<()> {
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4()];
        let (internal, commands_sender, mut events, wav_path) = long_track_engine(&file_uuids);
        let mut internal = internal;
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let [a, b] = file_uuids;
                    let a_item = library_item(library_id, a);
                    // The target plays the second copy of a repeated track in RepeatAll.
                    commands_sender.send(add_library_tracks(library_id, &[a, b, a, b]))?;
                    commands_sender
                        .send(PlayerCommand::SetPlaybackMode(PlaybackMode::RepeatAll))?;
                    commands_sender.send(PlayerCommand::Switch(2))?;
                    let event = next_track_state(&mut events).await?;
                    assert!(
                        matches!(&event, PlayerEvent::Playing { item, index: 2, playback_mode: PlaybackMode::RepeatAll, .. } if *item == a_item),
                        "{event:?}"
                    );
                    if !playing_target {
                        commands_sender.send(PlayerCommand::Pause)?;
                        let event = next_track_state(&mut events).await?;
                        assert!(
                            matches!(&event, PlayerEvent::Paused { item, index: 2, playback_mode: PlaybackMode::RepeatAll, .. } if *item == a_item),
                            "{event:?}"
                        );
                    }
                    // The handoff inserts its block after the current track, starts it playing
                    // and brings its own playback mode along.
                    let block = HandoffBlockId(Uuid::new_v4());
                    let (handed, handed_receiver) = oneshot::channel();
                    commands_sender.send(PlayerCommand::HandoffLoad {
                        tracks: library_tracks(library_id, &[b]),
                        block,
                        start_index: Some(0),
                        position: Duration::ZERO,
                        play: true,
                        playback_mode: Some(PlaybackMode::RepeatOne),
                        origin: None,
                        replace_blocks: Vec::new(),
                        revision: None,
                        response: handed,
                    })?;
                    let result = tokio_time::timeout(TEST_DEADLINE, handed_receiver).await??;
                    let event = next_track_state(&mut events).await?;
                    assert!(
                        matches!(&event, PlayerEvent::Playing { index: 3, playback_mode: PlaybackMode::RepeatOne, .. }),
                        "{event:?}"
                    );
                    let InterruptedItem::Item {
                        index_hint,
                        item,
                        position,
                        playback_mode,
                        playing,
                    } = result.interrupted.clone()
                    else {
                        bail!("a playing target has an interrupted item: {:?}", result.interrupted)
                    };
                    assert_eq!(index_hint, 2);
                    assert_eq!(item, a_item);
                    assert_eq!(playback_mode, Some(PlaybackMode::RepeatAll));
                    assert_eq!(playing, playing_target);

                    // The handoff never confirms, so the block is taken back to roll it back.
                    let (taken, taken_receiver) = oneshot::channel();
                    commands_sender.send(PlayerCommand::TakeBackBlock {
                        block,
                        interrupted: result.interrupted.clone(),
                        revision: None,
                        resume: true,
                        response: taken,
                    })?;
                    let taken_back = tokio_time::timeout(TEST_DEADLINE, taken_receiver)
                        .await??
                        .context("the block is there to take back")?;
                    assert_eq!(taken_back.items.len(), 1);
                    // The play that follows the load reports the track that is giving way
                    // first, like every play during a load; the restored track settles it.
                    let event = tokio_time::timeout(TEST_DEADLINE, async {
                        let mut last = None;
                        loop {
                            match next_track_state(&mut events).await {
                                Ok(event) => {
                                    let settled = matches!(&event, PlayerEvent::Loaded { item, index: 2, .. } | PlayerEvent::Playing { item, index: 2, .. } | PlayerEvent::Paused { item, index: 2, .. } if *item == a_item);
                                    if settled {
                                        break Ok::<PlayerEvent, anyhow::Error>(event);
                                    }
                                    last = Some(event);
                                }
                                Err(error) => break Err(error.context(format!("before settling, last track state: {last:?}"))),
                            }
                        }
                    })
                    .await??;
                    if playing_target {
                        assert!(
                            matches!(&event, PlayerEvent::Playing {
                                item,
                                index: 2,
                                playback_mode: PlaybackMode::RepeatAll,
                                ..
                            } if *item == a_item),
                            "the rollback restores the second copy in RepeatAll playing: {event:?}"
                        );
                        assert!(
                            position_of(&event) + Duration::from_millis(500) >= position
                                && position_of(&event) <= position + Duration::from_secs(2),
                            "restored {:?} vs interrupted {position:?}",
                            position_of(&event)
                        );
                    } else {
                        assert!(
                            matches!(&event, PlayerEvent::Paused {
                                item,
                                index: 2,
                                playback_mode: PlaybackMode::RepeatAll,
                                ..
                            } | PlayerEvent::Loaded {
                                item,
                                index: 2,
                                playback_mode: PlaybackMode::RepeatAll,
                                ..
                            } if *item == a_item),
                            "the rollback restores the second copy in RepeatAll, not playing: {event:?}"
                        );
                        assert_about(position_of(&event), position);
                    }

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await
    }

    #[tokio::test]
    async fn a_rolled_back_handoff_restores_the_interrupted_state() -> Result<()> {
        check_rolled_back_handoff(true).await
    }

    #[tokio::test]
    async fn a_rolled_back_handoff_restores_the_interrupted_paused_state() -> Result<()> {
        check_rolled_back_handoff(false).await
    }

    #[tokio::test]
    async fn a_rolled_back_handoff_leaves_an_idle_target_without_a_cursor() -> Result<()> {
        check_stopped_take_back(None, None, None).await
    }

    #[tokio::test]
    async fn rollback_restores_the_local_cursor_retained_by_stop() -> Result<()> {
        check_stopped_take_back(Some(1), None, Some(1)).await
    }

    #[tokio::test]
    async fn handback_keeps_a_stopped_cursor_only_outside_the_block() -> Result<()> {
        check_stopped_take_back(None, Some(5), None).await?;
        check_stopped_take_back(None, Some(1), Some(1)).await
    }

    // Roll back a failed handoff, or stop at a chosen track and hand back normally.
    async fn check_stopped_take_back(
        stopped_before: Option<usize>,
        stop_before_handback: Option<usize>,
        expected_cursor: Option<usize>,
    ) -> Result<()> {
        let library = Uuid::new_v4();
        let ids = [(); 7].map(|_| Uuid::new_v4());
        let (mut player, commands, mut events, wav_path) = long_track_engine(&ids);
        commands.send(add_library_tracks(library, &ids[..3]))?;
        commands.send(PlayerCommand::SetPlaybackMode(PlaybackMode::RepeatAll))?;
        if let Some(index) = stopped_before {
            commands.send(PlayerCommand::Switch(index))?;
            run_until_track_state(&mut player, &mut events).await?;
            commands.send(PlayerCommand::Stop)?;
        }

        let block = HandoffBlockId(Uuid::new_v4());
        let (response, loaded) = oneshot::channel();
        commands.send(PlayerCommand::HandoffLoad {
            tracks: library_tracks(library, &ids[3..]),
            block,
            start_index: Some(2),
            position: Duration::ZERO,
            play: true,
            playback_mode: Some(PlaybackMode::Sequential),
            origin: None,
            replace_blocks: Vec::new(),
            revision: None,
            response,
        })?;
        let event = run_until_track_state(&mut player, &mut events).await?;
        assert!(
            matches!(event, PlayerEvent::Playing { index: 5, .. }),
            "{event:?}"
        );
        if let Some(index) = stop_before_handback {
            if index != 5 {
                commands.send(PlayerCommand::Switch(index))?;
                run_until_track_state(&mut player, &mut events).await?;
            }
            commands.send(PlayerCommand::Stop)?;
        }

        let (response, taken) = oneshot::channel();
        commands.send(PlayerCommand::TakeBackBlock {
            block,
            interrupted: loaded.await?.interrupted,
            revision: None,
            resume: stop_before_handback.is_none(),
            response,
        })?;
        let result = tokio::select! {
            result = player.run() => bail!("the player stopped: {result:?}"),
            result = tokio_time::timeout(TEST_DEADLINE, taken) => result??.context("missing block")?,
        };
        assert_eq!(result.remaining.len(), 3);
        assert_eq!(result.index, stop_before_handback.is_none().then_some(2));
        assert_eq!(player.state, InternalPlaybackState::Stopped);
        assert_eq!(player.current_playlist_index(), expected_cursor);
        player.next()?;
        if let Some(index) = expected_cursor {
            let event = run_until_track_state(&mut player, &mut events).await?;
            assert!(matches!(event, PlayerEvent::Playing { index: next, .. } if next == index + 1));
        } else {
            // RepeatAll would wrap a stale cursor into the target's own queue.
            assert_eq!(player.state, InternalPlaybackState::Stopped);
        }
        let _ = fs::remove_file(wav_path);
        Ok(())
    }

    #[tokio::test]
    async fn library_unavailable_does_not_cascade_across_same_library_tracks() -> Result<()> {
        struct UnavailableLibraryResolver {
            resolve_calls: Arc<AtomicUsize>,
        }

        impl PlaybackSourceResolver for UnavailableLibraryResolver {
            fn resolve_track(
                &self,
                _library_id: String,
                _track: String,
            ) -> futures::future::BoxFuture<'static, Result<LibraryTrackKey>> {
                self.resolve_calls.fetch_add(1, Ordering::SeqCst);
                Box::pin(async {
                    Err(anyhow::Error::new(RemoteAudioError::LibraryUnavailable)
                        .context("Permission denied accessing media folder"))
                })
            }

            fn resolve(
                &self,
                _: i32,
            ) -> futures::future::BoxFuture<'static, Result<RemoteAudioSource>> {
                Box::pin(async { Err(RemoteAudioError::LibraryUnavailable.into()) })
            }
        }

        let resolve_calls = Arc::new(AtomicUsize::new(0));
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&[]);
        *internal.source_resolver.write().unwrap() = Some(Arc::new(UnavailableLibraryResolver {
            resolve_calls: Arc::clone(&resolve_calls),
        }));
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let tracks = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
                    let first = library_item(library_id, tracks[0]);
                    commands_sender.send(PlayerCommand::Restore {
                        tracks: library_tracks(library_id, &tracks),
                        index: None,
                        position: Duration::from_secs(12),
                        mode: PlaybackMode::RepeatAll,
                    })?;
                    commands_sender.send(PlayerCommand::LoadAtPosition {
                        index: 0,
                        position: Duration::from_secs(12),
                        play: true,
                    })?;

                    let mut unavailable_items = Vec::new();
                    let mut saw_end = false;
                    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
                    while !saw_end {
                        let event = tokio::time::timeout_at(deadline, events.recv())
                            .await
                            .context("timed out waiting for EndOfPlaylist")?
                            .context("event channel closed")?;
                        match event {
                            PlayerEvent::Unavailable(item, reason) => {
                                assert_eq!(reason, UnavailableReason::LibraryUnavailable);
                                unavailable_items.push(item);
                            }
                            PlayerEvent::EndOfPlaylist => {
                                saw_end = true;
                            }
                            _ => {}
                        }
                    }

                    assert_eq!(unavailable_items, vec![first]);
                    assert_eq!(resolve_calls.load(Ordering::SeqCst), 1);

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn track_ended_emits_on_each_repeat_one_loop_and_resets_listen() -> Result<()> {
        let file_uuids = [Uuid::new_v4()];
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&file_uuids);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let first = library_item(library_id, file_uuids[0]);
                    let origin = PlaybackOrigin {
                        context: "album".to_owned(),
                        entity_uuid: Some(Uuid::new_v4().to_string()),
                    };
                    commands_sender.send(PlayerCommand::EditPlaylist(
                        PlaylistEdit {
                            tracks: vec![(first.clone(), PlaybackSource::LibraryStream)],
                            placement: PlaylistPlacement::Replace,
                            playback_mode: Some(PlaybackMode::RepeatOne),
                            load: Some(PlaylistLoad {
                                start_index: 0,
                                position: Duration::from_secs(4),
                                play: true,
                            }),
                            block: None,
                            origin: Some(origin.clone()),
                            item_origins: Vec::new(),
                            started_playback: None,
                        },
                        None,
                    ))?;

                    let mut ended_events = Vec::new();
                    tokio_time::timeout(TEST_DEADLINE, async {
                        while ended_events.len() < 2 {
                            match events.recv().await {
                                Some(PlayerEvent::TrackEnded(ev)) if ev.item == first => {
                                    ended_events.push(ev);
                                    if ended_events.len() == 1 {
                                        // Seek near the end of loop 2 so the test finishes quickly.
                                        expect_playing(&mut events, &first).await?;
                                        commands_sender.send(PlayerCommand::Seek(4.0))?;
                                    }
                                }
                                Some(_) => {}
                                None => bail!("player events closed"),
                            }
                        }
                        Ok::<(), anyhow::Error>(())
                    })
                    .await??;

                    assert_eq!(ended_events.len(), 2);
                    for ev in &ended_events {
                        assert!(ev.ended_naturally);
                        assert_eq!(ev.origin.as_ref(), Some(&origin));
                        assert!(ev.listened < Duration::from_secs(3));
                    }

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn track_ended_does_not_double_emit_on_eof_or_seek_inflate() -> Result<()> {
        let file_uuids = [Uuid::new_v4()];
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&file_uuids);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let first = library_item(library_id, file_uuids[0]);
                    let origin = PlaybackOrigin {
                        context: "playlist".to_owned(),
                        entity_uuid: Some(Uuid::new_v4().to_string()),
                    };
                    commands_sender.send(PlayerCommand::EditPlaylist(
                        PlaylistEdit {
                            tracks: vec![(first.clone(), PlaybackSource::LibraryStream)],
                            placement: PlaylistPlacement::Replace,
                            playback_mode: Some(PlaybackMode::Sequential),
                            load: Some(PlaylistLoad {
                                start_index: 0,
                                position: Duration::ZERO,
                                play: true,
                            }),
                            block: None,
                            origin: Some(origin.clone()),
                            item_origins: Vec::new(),
                            started_playback: None,
                        },
                        None,
                    ))?;

                    expect_playing(&mut events, &first).await?;
                    progress_at_or_after(&mut events, Duration::from_millis(400)).await?;
                    // Jump forward from ~0.4s to 4.2s on a 5s track: listened must stay < 3s.
                    commands_sender.send(PlayerCommand::Seek(4.2))?;

                    let mut ended_events = Vec::new();
                    tokio_time::timeout(TEST_DEADLINE, async {
                        loop {
                            match events.recv().await {
                                Some(PlayerEvent::TrackEnded(ev)) if ev.item == first => {
                                    ended_events.push(ev);
                                }
                                Some(PlayerEvent::Stopped) => break,
                                Some(_) => {}
                                None => bail!("player events closed"),
                            }
                        }
                        Ok::<(), anyhow::Error>(())
                    })
                    .await??;

                    // Sending Stop and ClearPlaylist after natural EOF must not emit a second TrackEnded.
                    commands_sender.send(PlayerCommand::Stop)?;
                    commands_sender.send(PlayerCommand::ClearPlaylist { revision: None })?;
                    let (tx, rx) = oneshot::channel();
                    commands_sender.send(PlayerCommand::StatusAfterPending(tx))?;
                    tokio_time::timeout(TEST_DEADLINE, async {
                        loop {
                            match events.recv().await {
                                Some(PlayerEvent::TrackEnded(ev)) if ev.item == first => {
                                    ended_events.push(ev);
                                }
                                Some(PlayerEvent::StatusAfterPending(resp)) => {
                                    let _ = resp.send(PlayerStatus {
                                        item: None,
                                        index: None,
                                        path: None,
                                        position: Duration::ZERO,
                                        state: crate::player::PlaybackState::Stopped,
                                        playlist: Arc::from([]),
                                        unavailable: Arc::from([]),
                                        unavailable_reasons: Arc::new(HashMap::new()),
                                        playback_mode: PlaybackMode::Sequential,
                                        ready: false,
                                        volume: 1.0,
                                        hosted_by: None,
                                        host_shows_in_media_controls: false,
                                        buffering: false,
                                    });
                                    break;
                                }
                                Some(_) => {}
                                None => bail!("player events closed"),
                            }
                        }
                        Ok::<(), anyhow::Error>(())
                    })
                    .await??;
                    let _ = rx.await;

                    assert_eq!(ended_events.len(), 1, "TrackEnded must emit exactly once");
                    let ev = &ended_events[0];
                    assert!(ev.ended_naturally);
                    assert_eq!(ev.origin.as_ref(), Some(&origin));
                    assert!(
                        ev.listened < Duration::from_secs(3),
                        "forward seek inflated listened duration: {:?}",
                        ev.listened
                    );

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn handoff_load_preserves_playback_origin_on_abandoned_track_ended() -> Result<()> {
        let file_uuids = [Uuid::new_v4()];
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&file_uuids);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let first = library_item(library_id, file_uuids[0]);
                    let origin = PlaybackOrigin {
                        context: "mix".to_owned(),
                        entity_uuid: Some(Uuid::new_v4().to_string()),
                    };
                    let (resp_tx, resp_rx) = oneshot::channel();
                    commands_sender.send(PlayerCommand::HandoffLoad {
                        tracks: vec![(first.clone(), PlaybackSource::LibraryStream)],
                        block: HandoffBlockId(Uuid::new_v4()),
                        start_index: Some(0),
                        position: Duration::ZERO,
                        play: true,
                        playback_mode: None,
                        origin: Some(origin.clone()),
                        replace_blocks: Vec::new(),
                        revision: None,
                        response: resp_tx,
                    })?;
                    let _ = tokio_time::timeout(TEST_DEADLINE, resp_rx).await??;
                    expect_playing(&mut events, &first).await?;
                    progress_at_or_after(&mut events, Duration::from_millis(250)).await?;

                    commands_sender.send(PlayerCommand::Stop)?;
                    let ended = tokio_time::timeout(TEST_DEADLINE, async {
                        loop {
                            match events.recv().await {
                                Some(PlayerEvent::TrackEnded(ev)) if ev.item == first => {
                                    return Ok(ev);
                                }
                                Some(_) => {}
                                None => bail!("player events closed"),
                            }
                        }
                    })
                    .await??;

                    assert!(!ended.ended_naturally);
                    assert_eq!(ended.origin.as_ref(), Some(&origin));
                    assert!(ended.listened >= Duration::from_millis(200));

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn handoff_load_replacing_active_block_without_start_index_stops_and_clears_current()
    -> Result<()> {
        let library = Uuid::new_v4();
        let ids = [Uuid::new_v4(), Uuid::new_v4()];
        let (mut player, commands, mut events, wav_path) = long_track_engine(&ids);
        let local_track = library_item(library, ids[0]);
        let first_block = HandoffBlockId(Uuid::new_v4());
        let replacement_block = HandoffBlockId(Uuid::new_v4());

        commands.send(add_library_tracks(library, &ids[..1]))?;

        let (resp_tx, resp_rx) = oneshot::channel();
        commands.send(PlayerCommand::HandoffLoad {
            tracks: library_tracks(library, &ids[1..]),
            block: first_block,
            start_index: Some(0),
            position: Duration::ZERO,
            play: true,
            playback_mode: None,
            origin: None,
            replace_blocks: Vec::new(),
            revision: None,
            response: resp_tx,
        })?;
        let event = run_until_track_state(&mut player, &mut events).await?;
        assert!(
            matches!(event, PlayerEvent::Playing { index: 1, .. }),
            "{event:?}"
        );
        let _ = tokio_time::timeout(TEST_DEADLINE, resp_rx).await??;

        let (replace_tx, replace_rx) = oneshot::channel();
        commands.send(PlayerCommand::HandoffLoad {
            tracks: Vec::new(),
            block: replacement_block,
            start_index: None,
            position: Duration::ZERO,
            play: false,
            playback_mode: None,
            origin: None,
            replace_blocks: vec![first_block],
            revision: None,
            response: replace_tx,
        })?;
        let replaced = tokio::select! {
            result = player.run() => bail!("the player stopped: {result:?}"),
            result = tokio_time::timeout(TEST_DEADLINE, replace_rx) => result??,
        };
        assert_eq!(replaced.replaced_active_block, Some(first_block));
        assert_eq!(replaced.items.len(), 1);
        assert_eq!(replaced.items[0].item, local_track);
        assert_eq!(player.state, InternalPlaybackState::Stopped);
        assert_eq!(player.current_item, None);

        let _ = fs::remove_file(wav_path);
        Ok(())
    }

    #[tokio::test]
    async fn remove_from_playlist_out_of_bounds_returns_cannot_apply_without_crashing() -> Result<()>
    {
        let file_uuids = [Uuid::new_v4()];
        let (mut internal, commands_sender, _events, wav_path) = long_track_engine(&file_uuids);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let first = library_item(library_id, file_uuids[0]);
                    commands_sender.send(PlayerCommand::AddToPlaylist {
                        tracks: vec![(first.clone(), PlaybackSource::LibraryStream)],
                        mode: AddMode::AppendToEnd,
                        revision: Some(1),
                    })?;

                    let (resp_tx, resp_rx) = oneshot::channel();
                    commands_sender.send(PlayerCommand::WithCompletion {
                        command: Box::new(PlayerCommand::RemoveFromPlaylist {
                            index: 99,
                            revision: Some(2),
                        }),
                        response: resp_tx,
                    })?;
                    let res = tokio_time::timeout(TEST_DEADLINE, resp_rx).await??;
                    assert_eq!(res, Err(PlayerCommandError::CannotApply));

                    // Run loop must remain alive and accept subsequent commands.
                    let (ok_tx, ok_rx) = oneshot::channel();
                    commands_sender.send(PlayerCommand::WithCompletion {
                        command: Box::new(PlayerCommand::SetVolume(0.5)),
                        response: ok_tx,
                    })?;
                    assert_eq!(tokio_time::timeout(TEST_DEADLINE, ok_rx).await??, Ok(()));

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn load_at_inner_out_of_bounds_preserves_playing_state() -> Result<()> {
        let file_uuids = [Uuid::new_v4()];
        let (mut internal, commands_sender, mut events, wav_path) = long_track_engine(&file_uuids);
        let local = LocalSet::new();
        local
            .run_until(async move {
                let runner = task::spawn_local(async move { internal.run().await });
                async {
                    let library_id = Uuid::new_v4();
                    let first = library_item(library_id, file_uuids[0]);
                    commands_sender.send(PlayerCommand::AddToPlaylist {
                        tracks: vec![(first.clone(), PlaybackSource::LibraryStream)],
                        mode: AddMode::AppendToEnd,
                        revision: None,
                    })?;
                    commands_sender.send(PlayerCommand::LoadAtPosition {
                        index: 0,
                        position: Duration::ZERO,
                        play: true,
                    })?;
                    expect_playing(&mut events, &first).await?;

                    // Request an out-of-bounds load while actively playing.
                    let (resp_tx, resp_rx) = oneshot::channel();
                    commands_sender.send(PlayerCommand::WithCompletion {
                        command: Box::new(PlayerCommand::LoadAtPosition {
                            index: 42,
                            position: Duration::ZERO,
                            play: true,
                        }),
                        response: resp_tx,
                    })?;
                    assert_eq!(
                        tokio_time::timeout(TEST_DEADLINE, resp_rx).await??,
                        Err(PlayerCommandError::CannotApply)
                    );

                    // Playback must still be progressing rather than corrupted to Stopped.
                    progress_at_or_after(&mut events, Duration::from_millis(150)).await?;

                    runner.abort();
                    let _ = fs::remove_file(wav_path);
                    Ok::<(), anyhow::Error>(())
                }
                .await
            })
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn remove_from_playlist_updates_queue_revision_before_flushing_playlist() -> Result<()> {
        let (commands_sender, commands) = mpsc::unbounded_channel();
        let (event_sender, mut events) = mpsc::unbounded_channel();
        let mut internal = PlayerInternal::new(
            commands,
            event_sender,
            CancellationToken::new(),
            commands_sender.clone(),
            Arc::new(FsIo::new_noop()),
            PcmTap::new(),
            Arc::new(RwLock::new(None)),
            Arc::new(crate::output_stream::DeviceOutputs),
        );

        let a = PlayingItem::IndependentFile("a.flac".into());
        let b = PlayingItem::IndependentFile("b.flac".into());
        internal.add_to_playlist(
            vec![
                (a.clone(), PlaybackSource::Local(PathBuf::from("a.flac"))),
                (b.clone(), PlaybackSource::Local(PathBuf::from("b.flac"))),
            ],
            AddMode::AppendToEnd,
        );
        internal.queue_revision = 5;
        // Mark `a` unavailable while a debounced playlist update is pending so `remove_from_playlist_tagged`
        // triggers `clear_unavailable` -> `flush_playlist_update` -> `send_playlist_updated`.
        internal.mark_unavailable(&a, UnavailableReason::Unreadable, None);
        assert!(internal.debounce_timer.is_some());

        let mutated = internal.remove_from_playlist_tagged(0, Some(6))?;
        assert!(mutated);

        let mut flushed = None;
        while let Ok(ev) = events.try_recv() {
            if let PlayerEvent::PlaylistUpdated(items, rev) = ev {
                flushed = Some((items, rev));
                break;
            }
        }
        let (items, rev) = flushed.expect("expected flushed PlaylistUpdated event");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].item, b);
        assert_eq!(
            rev, 6,
            "flushed PlaylistUpdated must carry the new queue_revision"
        );
        Ok(())
    }

    #[tokio::test]
    async fn adaptive_previous_seeks_to_zero_without_reloading_active_sink() -> Result<()> {
        let (commands_sender, commands) = mpsc::unbounded_channel();
        let (event_sender, mut events) = mpsc::unbounded_channel();
        let mut internal = PlayerInternal::new(
            commands,
            event_sender,
            CancellationToken::new(),
            commands_sender,
            Arc::new(FsIo::new_noop()),
            PcmTap::new(),
            Arc::new(RwLock::new(None)),
            Arc::new(crate::output_stream::DeviceOutputs),
        );

        let item = PlayingItem::IndependentFile("track.wav".into());
        internal.add_to_playlist(
            vec![(
                item.clone(),
                PlaybackSource::Local(PathBuf::from("track.wav")),
            )],
            AddMode::AppendToEnd,
        );
        let (sink, mut queue) = rodio::Player::new();
        let samples = vec![0.25_f32; 48_000 * 10]; // 10 seconds mono 48 kHz
        let buf = rodio::buffer::SamplesBuffer::new(
            std::num::NonZero::new(1).unwrap(),
            std::num::NonZero::new(48_000).unwrap(),
            samples,
        );
        sink.append(buf);
        // Advance sink to 4 seconds (> 3 s adaptive switching threshold).
        for _ in 0..(48_000 * 4) {
            queue.next();
        }
        assert!(sink.get_pos() > Duration::from_secs(3));

        // Pump the mixer queue on a background thread so `sink.try_seek` completes immediately.
        let stop_pump = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let pump_flag = Arc::clone(&stop_pump);
        let pump = std::thread::spawn(move || {
            while !pump_flag.load(std::sync::atomic::Ordering::Relaxed) {
                if queue.next().is_none() {
                    break;
                }
                std::thread::yield_now();
            }
        });

        internal.sink = Some(sink);
        internal.state = InternalPlaybackState::Playing;
        internal.current_track_index = Some(0);
        internal.current_item = Some(item);
        internal.current_track_path = Some(PathBuf::from("track.wav"));
        internal.adaptive_switching = true;
        let gen_before = internal.load_generation;

        internal.previous()?;
        stop_pump.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = pump.join();

        // Must have sought in-place without triggering a track reload.
        assert_eq!(internal.load_generation, gen_before);
        assert_eq!(internal.state, InternalPlaybackState::Playing);
        assert!(
            internal.sink.as_ref().unwrap().get_pos() < Duration::from_secs(1),
            "expected sink position near 0s after adaptive previous"
        );
        let mut saw_playing_at_zero = false;
        while let Ok(ev) = events.try_recv() {
            if let PlayerEvent::Playing { position, .. } = ev
                && position < Duration::from_secs(1)
            {
                saw_playing_at_zero = true;
            }
        }
        assert!(saw_playing_at_zero);
        Ok(())
    }

    #[tokio::test]
    async fn adaptive_previous_while_paused_emits_playing_without_paused_and_flushes_listen()
    -> Result<()> {
        let (commands_sender, commands) = mpsc::unbounded_channel();
        let (event_sender, mut events) = mpsc::unbounded_channel();
        let mut internal = PlayerInternal::new(
            commands,
            event_sender,
            CancellationToken::new(),
            commands_sender,
            Arc::new(FsIo::new_noop()),
            PcmTap::new(),
            Arc::new(RwLock::new(None)),
            Arc::new(crate::output_stream::DeviceOutputs),
        );

        let item = PlayingItem::IndependentFile("track.wav".into());
        internal.add_to_playlist(
            vec![(
                item.clone(),
                PlaybackSource::Local(PathBuf::from("track.wav")),
            )],
            AddMode::AppendToEnd,
        );
        let (sink, mut queue) = rodio::Player::new();
        let samples = vec![0.25_f32; 48_000 * 10];
        let buf = rodio::buffer::SamplesBuffer::new(
            std::num::NonZero::new(1).unwrap(),
            std::num::NonZero::new(48_000).unwrap(),
            samples,
        );
        sink.append(buf);
        for _ in 0..(48_000 * 4) {
            queue.next();
        }
        sink.pause();
        assert!(sink.get_pos() > Duration::from_secs(3));

        let stop_pump = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let pump_flag = Arc::clone(&stop_pump);
        let pump = std::thread::spawn(move || {
            while !pump_flag.load(std::sync::atomic::Ordering::Relaxed) {
                if queue.next().is_none() {
                    break;
                }
                std::thread::yield_now();
            }
        });

        internal.sink = Some(sink);
        internal.state = InternalPlaybackState::Paused;
        internal.current_track_index = Some(0);
        internal.current_item = Some(item);
        internal.current_track_path = Some(PathBuf::from("track.wav"));
        internal.adaptive_switching = true;
        let started_at = Instant::now() - Duration::from_secs(4);
        internal.listen.reset(Duration::ZERO, true, started_at);
        internal
            .listen
            .update(Duration::from_secs(4), false, Instant::now());
        let gen_before = internal.load_generation;

        internal.previous()?;
        stop_pump.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = pump.join();

        assert_eq!(internal.load_generation, gen_before);
        assert_eq!(internal.state, InternalPlaybackState::Playing);
        assert!(!internal.listen_ended_emitted);
        assert!(
            internal.listen.heard() < Duration::from_secs(1),
            "expected listen tracker to be reset after restart, got {:?}",
            internal.listen.heard()
        );

        let mut saw_track_ended = false;
        let mut saw_playing_at_zero = false;
        let mut saw_paused = false;
        while let Ok(ev) = events.try_recv() {
            match ev {
                PlayerEvent::TrackEnded(ended) => {
                    assert!(!ended.ended_naturally);
                    assert!(ended.listened >= Duration::from_secs(3));
                    saw_track_ended = true;
                }
                PlayerEvent::Playing { position, .. } if position < Duration::from_secs(1) => {
                    saw_playing_at_zero = true;
                }
                PlayerEvent::Paused { .. } => {
                    saw_paused = true;
                }
                _ => {}
            }
        }
        assert!(saw_track_ended, "expected TrackEnded for abandoned pass");
        assert!(saw_playing_at_zero, "expected Playing at 0s");
        assert!(
            !saw_paused,
            "must not emit spurious Paused(0) before Playing"
        );
        Ok(())
    }

    #[tokio::test]
    async fn adaptive_previous_while_loading_falls_back_to_load() -> Result<()> {
        let (commands_sender, commands) = mpsc::unbounded_channel();
        let (event_sender, _events) = mpsc::unbounded_channel();
        let mut internal = PlayerInternal::new(
            commands,
            event_sender,
            CancellationToken::new(),
            commands_sender,
            Arc::new(FsIo::new_noop()),
            PcmTap::new(),
            Arc::new(RwLock::new(None)),
            Arc::new(crate::output_stream::DeviceOutputs),
        );

        let item = PlayingItem::IndependentFile("track.wav".into());
        internal.add_to_playlist(
            vec![(
                item.clone(),
                PlaybackSource::Local(PathBuf::from("track.wav")),
            )],
            AddMode::AppendToEnd,
        );
        let (sink, mut queue) = rodio::Player::new();
        let samples = vec![0.25_f32; 48_000 * 10];
        let buf = rodio::buffer::SamplesBuffer::new(
            std::num::NonZero::new(1).unwrap(),
            std::num::NonZero::new(48_000).unwrap(),
            samples,
        );
        sink.append(buf);
        for _ in 0..(48_000 * 4) {
            queue.next();
        }
        assert!(sink.get_pos() > Duration::from_secs(3));

        internal.sink = Some(sink);
        internal.state = InternalPlaybackState::Loading;
        internal.current_track_index = Some(0);
        internal.current_item = Some(item);
        internal.current_track_path = Some(PathBuf::from("track.wav"));
        internal.adaptive_switching = true;

        internal.previous()?;

        let pending = internal
            .pending_load
            .as_ref()
            .expect("Loading state must fall back to queuing a load");
        assert_eq!(pending.position.playlist_index, 0);
        assert!(pending.play);
        assert!(
            internal.sink.as_ref().unwrap().get_pos() > Duration::from_secs(3),
            "Loading state must not seek active sink in-place"
        );
        Ok(())
    }

    #[test]
    fn set_volume_ignores_non_finite_and_clamps_negative() -> Result<()> {
        let (commands_sender, commands) = mpsc::unbounded_channel();
        let (event_sender, mut events) = mpsc::unbounded_channel();
        let mut internal = PlayerInternal::new(
            commands,
            event_sender,
            CancellationToken::new(),
            commands_sender,
            Arc::new(FsIo::new_noop()),
            PcmTap::new(),
            Arc::new(RwLock::new(None)),
            Arc::new(crate::output_stream::DeviceOutputs),
        );

        internal.set_volume(0.75)?;
        assert_eq!(internal.volume, 0.75);
        assert!(matches!(
            events.try_recv(),
            Ok(PlayerEvent::VolumeUpdate(v)) if (v - 0.75).abs() < f32::EPSILON
        ));

        for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            internal.set_volume(invalid)?;
            assert_eq!(internal.volume, 0.75);
            assert!(events.try_recv().is_err());
        }

        internal.set_volume(-0.5)?;
        assert_eq!(internal.volume, 0.0);
        assert!(matches!(
            events.try_recv(),
            Ok(PlayerEvent::VolumeUpdate(v)) if v == 0.0
        ));
        Ok(())
    }

    #[test]
    fn adjusted_position_subtracts_underrun_and_freezes_monotonic() {
        use rodio::source::SeekError;
        use std::cell::Cell;
        use std::num::NonZero;
        use std::sync::{Condvar, Mutex, PoisonError};

        struct GateGuard(Arc<(Mutex<bool>, Condvar)>);
        impl Drop for GateGuard {
            fn drop(&mut self) {
                let (lock, cv) = &*self.0;
                let mut open = lock.lock().unwrap_or_else(PoisonError::into_inner);
                *open = true;
                cv.notify_all();
            }
        }

        struct GatedTwoStageSource {
            gate1: Arc<(Mutex<bool>, Condvar)>,
            gate2: Arc<(Mutex<bool>, Condvar)>,
            index: usize,
        }
        impl Iterator for GatedTwoStageSource {
            type Item = f32;
            fn next(&mut self) -> Option<Self::Item> {
                match self.index {
                    0 => {
                        let (lock, cv) = &*self.gate1;
                        let mut open = lock.lock().unwrap_or_else(PoisonError::into_inner);
                        while !*open {
                            open = cv.wait(open).unwrap_or_else(PoisonError::into_inner);
                        }
                        self.index += 1;
                        Some(0.25)
                    }
                    1..=3 => {
                        self.index += 1;
                        Some(0.25)
                    }
                    4 => {
                        let (lock, cv) = &*self.gate2;
                        let mut open = lock.lock().unwrap_or_else(PoisonError::into_inner);
                        while !*open {
                            open = cv.wait(open).unwrap_or_else(PoisonError::into_inner);
                        }
                        self.index += 1;
                        None
                    }
                    _ => None,
                }
            }
        }
        impl Source for GatedTwoStageSource {
            fn current_span_len(&self) -> Option<usize> {
                None
            }
            fn channels(&self) -> rodio::ChannelCount {
                NonZero::new(2).expect("non-zero")
            }
            fn sample_rate(&self) -> rodio::SampleRate {
                NonZero::new(1_000).expect("non-zero")
            }
            fn total_duration(&self) -> Option<Duration> {
                Some(Duration::from_secs(300))
            }
            fn try_seek(&mut self, _pos: Duration) -> Result<(), SeekError> {
                Ok(())
            }
        }

        let gate1 = Arc::new((Mutex::new(false), Condvar::new()));
        let gate2 = Arc::new((Mutex::new(false), Condvar::new()));

        let mut src = crate::buffered_source::BufferedDecoderSource::with_capacity(
            GatedTwoStageSource {
                gate1: Arc::clone(&gate1),
                gate2: Arc::clone(&gate2),
                index: 0,
            },
            4,
        );
        // Declare guards after `src` so Rust drops them first (opening both gates) before
        // `BufferedDecoderSource::drop` joins the decoder thread.
        let _guard1 = GateGuard(Arc::clone(&gate1));
        let _guard2 = GateGuard(Arc::clone(&gate2));
        let health = src.health();

        // Without health, returns raw position directly.
        let pos_no_health = adjusted_position(None, || Duration::from_secs(3), None, true);
        assert_eq!(pos_no_health, Duration::from_secs(3));

        // Drive a sub-threshold underrun (100 samples at 2,000 samples/sec = 50 ms).
        for _ in 0..100 {
            assert_eq!(src.next(), Some(0.0));
        }
        assert!(!health.is_buffering());

        // Open gate1 so a single real sample recovers and flushes the 50 ms underrun.
        {
            let (lock, cv) = &*gate1;
            let mut open = lock.lock().unwrap_or_else(PoisonError::into_inner);
            *open = true;
            cv.notify_all();
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !src.has_buffered_samples() {
            assert!(
                std::time::Instant::now() < deadline,
                "post-gate1 sample did not arrive"
            );
            std::thread::yield_now();
        }
        for _ in 0..4 {
            assert_eq!(src.next(), Some(0.25));
        }
        assert!(!health.is_buffering());
        assert_eq!(health.underrun_duration(), Duration::from_millis(50));

        // (a) Non-buffering with non-zero underrun: adjusted < prev with monotonic: true returns prev.
        let prev = Duration::from_millis(1_000);
        assert_eq!(
            adjusted_position(
                Some(&health),
                || Duration::from_millis(1_020),
                Some(prev),
                true
            ),
            prev
        );
        // (b) Non-buffering with non-zero underrun: adjusted >= prev returns raw - underrun.
        assert_eq!(
            adjusted_position(
                Some(&health),
                || Duration::from_millis(1_150),
                Some(prev),
                true
            ),
            Duration::from_millis(1_100)
        );
        // (c) Non-buffering with non-zero underrun: adjusted < prev with monotonic: false returns adjusted.
        assert_eq!(
            adjusted_position(
                Some(&health),
                || Duration::from_millis(1_020),
                Some(prev),
                false
            ),
            Duration::from_millis(970)
        );

        // (d) Cell<Option<Duration>> advances from 0:00 to 2:30 during normal playback...
        let last_reported = Cell::new(Some(Duration::ZERO));
        let advance = |raw: Duration| -> Duration {
            let pos = adjusted_position(Some(&health), || raw, last_reported.get(), true);
            last_reported.set(Some(pos));
            pos
        };
        assert_eq!(
            advance(Duration::from_secs(150) + Duration::from_millis(50)),
            Duration::from_secs(150)
        );
        assert_eq!(last_reported.get(), Some(Duration::from_secs(150)));

        // Drive 200 underrun samples at 2,000 samples/sec = 100 ms -> buffering true (total 150 ms).
        for _ in 0..200 {
            assert_eq!(src.next(), Some(0.0));
        }
        assert!(health.is_buffering());
        assert_eq!(health.underrun_duration(), Duration::from_millis(150));

        // ...and freezes at 2:30 (not 0:00) when buffering starts even if raw sink advances.
        assert_eq!(advance(Duration::from_secs(155)), Duration::from_secs(150));
        assert_eq!(last_reported.get(), Some(Duration::from_secs(150)));

        // Without last_reported (e.g. post-load), subtracts cumulative underrun duration.
        let post_seek =
            adjusted_position(Some(&health), || Duration::from_millis(500), None, false);
        assert_eq!(post_seek, Duration::from_millis(350));
    }

    #[test]
    fn adjusted_position_does_not_dip_below_seek_target_on_underrun() {
        use rodio::source::SeekError;
        use std::num::NonZero;
        use std::sync::{Condvar, Mutex, PoisonError};

        struct GateGuard(Arc<(Mutex<bool>, Condvar)>);
        impl Drop for GateGuard {
            fn drop(&mut self) {
                let (lock, cv) = &*self.0;
                let mut open = lock.lock().unwrap_or_else(PoisonError::into_inner);
                *open = true;
                cv.notify_all();
            }
        }

        struct BlockedSource {
            gate: Arc<(Mutex<bool>, Condvar)>,
        }
        impl Iterator for BlockedSource {
            type Item = f32;
            fn next(&mut self) -> Option<Self::Item> {
                let (lock, cv) = &*self.gate;
                let mut open = lock.lock().unwrap_or_else(PoisonError::into_inner);
                while !*open {
                    open = cv.wait(open).unwrap_or_else(PoisonError::into_inner);
                }
                None
            }
        }
        impl Source for BlockedSource {
            fn current_span_len(&self) -> Option<usize> {
                None
            }
            fn channels(&self) -> rodio::ChannelCount {
                NonZero::new(2).expect("non-zero")
            }
            fn sample_rate(&self) -> rodio::SampleRate {
                NonZero::new(1_000).expect("non-zero")
            }
            fn total_duration(&self) -> Option<Duration> {
                Some(Duration::from_secs(30))
            }
            fn try_seek(&mut self, _pos: Duration) -> Result<(), SeekError> {
                Ok(())
            }
        }

        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let mut src = crate::buffered_source::BufferedDecoderSource::with_capacity(
            BlockedSource {
                gate: Arc::clone(&gate),
            },
            4,
        );
        // Drop the guard before `src` so the decoder thread can exit on drop.
        let _guard = GateGuard(Arc::clone(&gate));
        let health = src.health();

        // Emit 4 silence samples (2 ms at 2,000 samples/sec), simulating an underrun right after
        // try_seek before rodio's 5 ms periodic_access refreshes controls.position.
        for _ in 0..4 {
            assert_eq!(src.next(), Some(0.0));
        }
        assert!(!health.is_buffering());
        let seek_target = Duration::from_secs(2);

        // Passing Some(seek_target) with monotonic = true keeps the reported position from
        // dipping below the seek target even when underrun > 0 and raw == seek_target.
        let clamped = adjusted_position(Some(&health), || seek_target, Some(seek_target), true);
        assert_eq!(clamped, seek_target);

        // Once the sink advances past seek_target + underrun, normal subtraction resumes.
        let underrun = health.underrun_duration();
        let advanced = adjusted_position(
            Some(&health),
            || seek_target + underrun + Duration::from_millis(8),
            Some(seek_target),
            true,
        );
        assert_eq!(advanced, seek_target + Duration::from_millis(8));
    }

    #[tokio::test]
    async fn paused_remote_restore_defers_open_until_play() -> Result<()> {
        use fsio::{OpenDalConfig, test_fixtures::WebDavFixture};
        use tokio::runtime::Handle;

        let fixture = WebDavFixture::start(vec![(
            "startup_0.ogg".into(),
            include_bytes!("../../assets/startup_0.ogg").to_vec(),
        )])
        .await?;
        let fsio = Arc::new(FsIo::new_opendal(
            OpenDalConfig::WebDav {
                endpoint: fixture.endpoint.clone(),
                root: "/dav/library/".into(),
                username: "user".into(),
                password: "pass".into(),
            },
            Handle::current(),
        )?);
        let (commands_sender, commands) = mpsc::unbounded_channel();
        let (event_sender, mut events) = mpsc::unbounded_channel();
        let mut internal = PlayerInternal::new(
            commands,
            event_sender,
            CancellationToken::new(),
            commands_sender.clone(),
            fsio,
            PcmTap::new(),
            Arc::new(RwLock::new(None)),
            Arc::new(TestOutputs::default()),
        );
        let item = PlayingItem::IndependentFile("startup_0.ogg".into());
        let saved_position = Duration::from_millis(1_500);
        let local = LocalSet::new();
        local
            .run_until(async move {
                commands_sender.send(PlayerCommand::Restore {
                    tracks: vec![(
                        item.clone(),
                        PlaybackSource::Local(PathBuf::from("startup_0.ogg")),
                    )],
                    index: Some(0),
                    position: saved_position,
                    mode: PlaybackMode::Sequential,
                })?;
                let event = run_until_track_state(&mut internal, &mut events).await?;
                assert!(
                    matches!(&event, PlayerEvent::Loaded { item: loaded, position, .. }
                        if *loaded == item && *position == saved_position),
                    "{event:?}"
                );
                assert_eq!(internal.state, InternalPlaybackState::Stopped);
                assert!(internal.output_stale);
                assert_eq!(internal.restore_position, Some(saved_position));
                assert!(
                    fixture.stat_requests().is_empty(),
                    "paused remote restore should not issue stat requests: {:?}",
                    fixture.stat_requests()
                );
                assert!(
                    fixture.write_requests().is_empty(),
                    "paused remote restore should not issue write requests"
                );

                // Sending Play should open the deferred remote file and start playback cleanly.
                let runner = task::spawn_local(async move {
                    let _ = internal.run().await;
                    internal
                });
                let play = completed_command(&commands_sender, PlayerCommand::Play);
                let playing_at = expect_playing(&mut events, &item).await?;
                assert_about(playing_at, saved_position);
                assert_eq!(tokio_time::timeout(TEST_DEADLINE, play).await??, Ok(()));
                assert!(
                    !fixture.stat_requests().is_empty(),
                    "play after paused remote restore should open the remote file"
                );
                assert!(
                    fixture.write_requests().is_empty(),
                    "play after paused remote restore should not issue write requests"
                );
                commands_sender.send(PlayerCommand::Stop)?;
                runner.abort();
                Ok::<(), anyhow::Error>(())
            })
            .await
    }

    #[tokio::test]
    async fn restore_upgraded_by_play_propagates_failure() -> Result<()> {
        use futures::future::BoxFuture;

        struct GatedFailingRestoreResolver {
            started: Arc<Notify>,
            release: Arc<Notify>,
        }

        impl PlaybackSourceResolver for GatedFailingRestoreResolver {
            fn resolve_id(&self, _file_uuid: Uuid) -> BoxFuture<'static, Result<Option<i32>>> {
                let started = self.started.clone();
                let release = self.release.clone();
                Box::pin(async move {
                    started.notify_one();
                    release.notified().await;
                    Err(anyhow!(RemoteAudioError::LibraryUnavailable))
                })
            }

            fn resolve(&self, _id: i32) -> BoxFuture<'static, Result<RemoteAudioSource>> {
                Box::pin(async { Err(anyhow!(RemoteAudioError::LibraryUnavailable)) })
            }
        }

        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (commands_sender, commands) = mpsc::unbounded_channel();
        let (event_sender, mut events) = mpsc::unbounded_channel();
        let mut internal = PlayerInternal::new(
            commands,
            event_sender,
            CancellationToken::new(),
            commands_sender.clone(),
            Arc::new(FsIo::new_noop()),
            PcmTap::new(),
            Arc::new(RwLock::new(Some(Arc::new(GatedFailingRestoreResolver {
                started: started.clone(),
                release: release.clone(),
            })))),
            Arc::new(TestOutputs::default()),
        );
        let library_id = Uuid::new_v4();
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4()];
        let first_item = library_item(library_id, file_uuids[0]);
        let saved_position = Duration::from_secs(2);
        let local = LocalSet::new();
        local
            .run_until(async move {
                commands_sender.send(PlayerCommand::Restore {
                    tracks: library_tracks(library_id, &file_uuids),
                    index: Some(0),
                    position: saved_position,
                    mode: PlaybackMode::Sequential,
                })?;
                let runner = task::spawn_local(async move {
                    let _ = internal.run().await;
                    internal
                });
                // Wait until the restore load is in flight before upgrading it with Play.
                tokio_time::timeout(TEST_DEADLINE, started.notified()).await?;
                let play = completed_command(&commands_sender, PlayerCommand::Play);
                for _ in 0..10 {
                    task::yield_now().await;
                }
                release.notify_one();

                let mut saw_unavailable = false;
                tokio_time::timeout(TEST_DEADLINE, async {
                    while let Some(event) = events.recv().await {
                        if let PlayerEvent::Unavailable(item, reason) = event {
                            assert_eq!(item, first_item);
                            assert_eq!(reason, UnavailableReason::LibraryUnavailable);
                            saw_unavailable = true;
                            break;
                        }
                    }
                })
                .await?;
                assert!(
                    saw_unavailable,
                    "restore upgraded by Play must emit Unavailable on failure"
                );
                assert_eq!(
                    tokio_time::timeout(TEST_DEADLINE, play).await??,
                    Err(PlayerCommandError::SourceUnavailable)
                );
                commands_sender.send(PlayerCommand::Stop)?;
                runner.abort();
                Ok::<(), anyhow::Error>(())
            })
            .await
    }

    #[tokio::test]
    async fn failed_restore_degrades_silently_without_unavailable_or_skip() -> Result<()> {
        use futures::future::BoxFuture;

        struct FailingRestoreResolver;

        impl PlaybackSourceResolver for FailingRestoreResolver {
            fn resolve_id(&self, _file_uuid: Uuid) -> BoxFuture<'static, Result<Option<i32>>> {
                Box::pin(async { Err(anyhow!(RemoteAudioError::LibraryUnavailable)) })
            }

            fn resolve(&self, _id: i32) -> BoxFuture<'static, Result<RemoteAudioSource>> {
                Box::pin(async { Err(anyhow!(RemoteAudioError::LibraryUnavailable)) })
            }
        }

        let (commands_sender, commands) = mpsc::unbounded_channel();
        let (event_sender, mut events) = mpsc::unbounded_channel();
        let mut internal = PlayerInternal::new(
            commands,
            event_sender,
            CancellationToken::new(),
            commands_sender.clone(),
            Arc::new(FsIo::new_noop()),
            PcmTap::new(),
            Arc::new(RwLock::new(Some(Arc::new(FailingRestoreResolver)))),
            Arc::new(TestOutputs::default()),
        );
        let library_id = Uuid::new_v4();
        let file_uuids = [Uuid::new_v4(), Uuid::new_v4()];
        let first_item = library_item(library_id, file_uuids[0]);
        let saved_position = Duration::from_secs(2);
        let local = LocalSet::new();
        local
            .run_until(async move {
                commands_sender.send(PlayerCommand::Restore {
                    tracks: library_tracks(library_id, &file_uuids),
                    index: Some(0),
                    position: saved_position,
                    mode: PlaybackMode::Sequential,
                })?;
                let runner = task::spawn_local(async move {
                    let _ = internal.run().await;
                    internal
                });
                let mut saw_log_answered = false;
                let mut saw_loaded_first = false;
                tokio_time::timeout(TEST_DEADLINE, async {
                    while let Some(event) = events.recv().await {
                        match event {
                            PlayerEvent::Unavailable(item, reason) => {
                                panic!(
                                    "restore failure must not emit Unavailable: {item:?} {reason:?}"
                                );
                            }
                            PlayerEvent::Log(log) => {
                                assert!(
                                    log.answered,
                                    "restore failure log must be marked answered"
                                );
                                assert!(
                                    !log.chain_continuation,
                                    "restore failure must not start a failure chain"
                                );
                                saw_log_answered = true;
                            }
                            PlayerEvent::Loaded {
                                item,
                                index,
                                position,
                                ..
                            } => {
                                assert_eq!(index, 0, "restore failure must not skip to next track");
                                assert_eq!(item, first_item);
                                assert_eq!(position, saved_position);
                                saw_loaded_first = true;
                                break;
                            }
                            _ => {}
                        }
                    }
                })
                .await?;
                assert!(saw_log_answered);
                assert!(saw_loaded_first);
                commands_sender.send(PlayerCommand::Stop)?;
                runner.abort();
                Ok::<(), anyhow::Error>(())
            })
            .await
    }

    // Hosted tracks, which a platform host plays. The fake host records the batches it is sent
    // and applies them to a model of a host's queue, which checks them against the host
    // contract: every index the player sends names an entry, an `add` carries one id, and only
    // the entry after the current one is ever removed. The tests report the host's events,
    // written out or taken from the model.
    mod hosted;
    // Corrupt ranged audio responses of a faulty peer, which validation refuses: playback must
    // fail typed and logged instead of stopping silently.
    mod range_failures;
}
