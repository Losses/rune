//! What the player keeps of a streamed track's audio for a reader other than itself, such as the
//! visualizer's analysis of the whole song: the file the stream downloads into, or the bytes of
//! a track buffered whole. Nothing is downloaded or held for it beyond what playback already
//! downloads and holds.
//!
//! The player holds each track's [`StreamAudio`] while it plays the track, and notes it in its
//! [`StreamAudios`]. Other readers hold a [`WeakStreamAudio`], which never keeps the audio: once
//! the player lets it go, the file goes (a reader that is reading keeps it until it is done).

use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
#[cfg(unix)]
use std::os::unix::fs::FileExt;
#[cfg(windows)]
use std::os::windows::fs::FileExt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

use bytes::Bytes;
use stream_download::Completion;
use symphonia::core::io::MediaSource;
use tempfile::NamedTempFile;

use crate::player::{PlayingItem, UnavailableReason};

/// The id of the next [`StreamAudio`]: every download of a track is another audio.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// The audio of one streamed track, shared: every clone is the same audio.
#[derive(Clone)]
pub struct StreamAudio(Arc<Inner>);

struct Inner {
    /// Which audio this is, unique in the process: another download of the same track has
    /// another id.
    id: u64,
    /// The file name extension the format goes by, as the stream's source named it.
    extension: Option<String>,
    content: Content,
}

enum Content {
    /// The file the stream downloads into, through a handle of its own, and whether the download
    /// has all of it. The file stays readable through the handle after the stream removed it,
    /// until the last handle goes: on Unix as on Windows, where the stream's temporary file is
    /// opened with delete sharing.
    Download {
        file: File,
        completion: Completion,
        /// Why the stream's audio became unavailable, as playback records it.
        failed: Arc<Mutex<Option<UnavailableReason>>>,
        /// Latched once revocation is observed so reads fail immediately without locking `failed`.
        revoked: AtomicBool,
        /// Latched once no external handle to `failed` remains and no revocation was recorded, so
        /// normal reads skip acquiring `failed` altogether.
        sole_owner_clean: AtomicBool,
    },
    /// A track the player buffered whole, the same bytes it plays. Playback keeps playing them
    /// after access is revoked, and so may a reader.
    Buffered(Bytes),
}

/// How far the whole of a [`StreamAudio`] is.
pub enum Whole {
    /// Some of it is still being downloaded.
    Pending,
    /// All of it is there: a reader of it from its start.
    Ready(Box<dyn MediaSource>),
    /// It never will be: the download failed or stopped, access to the track was revoked, or
    /// the player let the audio go.
    Lost,
}

impl StreamAudio {
    fn new(extension: Option<String>, content: Content) -> Self {
        Self(Arc::new(Inner {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            extension: extension.filter(|extension| !extension.is_empty()),
            content,
        }))
    }

    /// The audio of a stream downloading into `file`, a handle of the stream's own temporary file
    /// opened anew, whose download `completion` tells of.
    pub(crate) fn download(
        file: File,
        completion: Completion,
        failed: Arc<Mutex<Option<UnavailableReason>>>,
        extension: Option<String>,
    ) -> Self {
        Self::new(
            extension,
            Content::Download {
                file,
                completion,
                failed,
                revoked: AtomicBool::new(false),
                sole_owner_clean: AtomicBool::new(false),
            },
        )
    }

    /// The audio of a track buffered whole in `bytes`.
    pub fn buffered(bytes: impl Into<Bytes>, extension: Option<String>) -> Self {
        Self::new(extension, Content::Buffered(bytes.into()))
    }

    /// Which audio this is: another download of the same track is another id.
    pub fn id(&self) -> u64 {
        self.0.id
    }

    /// The file name extension the audio's format goes by, if its source named one.
    pub fn extension(&self) -> Option<&str> {
        self.0.extension.as_deref()
    }

    /// Whether all of the audio is there, and a reader of it if so. Costs no system call: the
    /// reader opens nothing until it reads.
    pub fn whole(&self) -> Whole {
        match &self.0.content {
            Content::Buffered(bytes) => Whole::Ready(Box::new(io::Cursor::new(bytes.clone()))),
            Content::Download {
                completion, failed, ..
            } => {
                if revoked(failed) {
                    return Whole::Lost;
                }
                // Finished first: once it is, whether the download is complete no longer
                // changes, so a download that completes between the two reads is not lost.
                let finished = completion.is_finished();
                if completion.is_complete() {
                    Whole::Ready(Box::new(WholeFile::new(Arc::clone(&self.0))))
                } else if finished {
                    Whole::Lost
                } else {
                    Whole::Pending
                }
            }
        }
    }

    /// A handle of this audio that does not keep it.
    pub fn downgrade(&self) -> WeakStreamAudio {
        WeakStreamAudio {
            id: self.0.id,
            extension: self.0.extension.clone(),
            audio: Arc::downgrade(&self.0),
        }
    }

    /// Whether `other` is this same audio, not another download of the same track.
    pub fn is(&self, other: &Self) -> bool {
        self.0.id == other.0.id
    }
}

impl fmt::Debug for StreamAudio {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match &self.0.content {
            Content::Download { .. } => "download",
            Content::Buffered(_) => "buffered",
        };
        f.debug_struct("StreamAudio")
            .field("id", &self.0.id)
            .field("content", &kind)
            .field("extension", &self.0.extension)
            .finish()
    }
}

/// A [`StreamAudio`] as a reader other than the player holds it: it does not keep the audio, which
/// is lost once the player lets it go.
#[derive(Clone)]
pub struct WeakStreamAudio {
    id: u64,
    extension: Option<String>,
    audio: Weak<Inner>,
}

impl WeakStreamAudio {
    /// Which audio this is (see [`StreamAudio::id`]).
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The file name extension the audio's format goes by, if its source named one.
    pub fn extension(&self) -> Option<&str> {
        self.extension.as_deref()
    }

    /// [`StreamAudio::whole`], or lost once the player let the audio go.
    pub fn whole(&self) -> Whole {
        match self.audio.upgrade() {
            Some(audio) => StreamAudio(audio).whole(),
            None => Whole::Lost,
        }
    }

    /// Waits until the download of the audio ends, without keeping the audio meanwhile, and
    /// tells [`Self::whole`] then.
    pub async fn wait(&self) -> Whole {
        let completion = match self.audio.upgrade().as_deref() {
            Some(Inner {
                content: Content::Download { completion, .. },
                ..
            }) => Some(completion.clone()),
            Some(_) | None => None,
        };
        if let Some(completion) = completion {
            completion.wait().await;
        }
        self.whole()
    }
}

impl fmt::Debug for WeakStreamAudio {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WeakStreamAudio")
            .field("id", &self.id)
            .field("extension", &self.extension)
            .finish_non_exhaustive()
    }
}

/// Whether access to the track was taken away, so that what was downloaded is not to be read.
fn revoked(failed: &Mutex<Option<UnavailableReason>>) -> bool {
    matches!(
        *failed.lock().unwrap_or_else(PoisonError::into_inner),
        Some(UnavailableReason::AccessRevoked | UnavailableReason::CredentialsRejected)
    )
}

/// A reader of a whole downloaded file from its start, with a position of its own. Readers share
/// the file's handle without a lock: each reads at its own position. It looks at the file's
/// length only when it first needs it, on the thread that reads.
struct WholeFile {
    audio: Arc<Inner>,
    position: u64,
    length: OnceLock<u64>,
}

impl WholeFile {
    fn new(audio: Arc<Inner>) -> Self {
        Self {
            audio,
            position: 0,
            length: OnceLock::new(),
        }
    }

    fn parts(
        &self,
    ) -> (
        &File,
        &Arc<Mutex<Option<UnavailableReason>>>,
        &AtomicBool,
        &AtomicBool,
    ) {
        match &self.audio.content {
            Content::Download {
                file,
                failed,
                revoked,
                sole_owner_clean,
                ..
            } => (file, failed, revoked, sole_owner_clean),
            Content::Buffered(_) => unreachable!("a whole file reads a download"),
        }
    }

    fn length(&self) -> io::Result<u64> {
        if let Some(length) = self.length.get() {
            return Ok(*length);
        }
        let length = self.parts().0.metadata()?.len();
        Ok(*self.length.get_or_init(|| length))
    }
}

impl Read for WholeFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        // Access taken away during a read stops it, as it stops playback's reads.
        // Fast-path via atomics avoids acquiring the mutex once revocation is latched or once no
        // external writer holds `failed`.
        let (file, failed, revoked_flag, sole_owner_clean) = self.parts();
        if revoked_flag.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "access to the track was revoked",
            ));
        }
        if !sole_owner_clean.load(Ordering::Acquire) {
            // Check sole ownership BEFORE reading `failed` so a concurrent writer cannot set a
            // failure and drop its Arc between the read and the count check.
            let sole_owner = Arc::strong_count(failed) == 1;
            if revoked(failed) {
                revoked_flag.store(true, Ordering::Release);
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "access to the track was revoked",
                ));
            }
            if sole_owner {
                sole_owner_clean.store(true, Ordering::Release);
            }
        }
        let left = self.length()?.saturating_sub(self.position);
        let wanted = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        if wanted == 0 {
            return Ok(0);
        }
        let read = read_at(file, &mut buf[..wanted], self.position)?;
        self.position += read as u64;
        Ok(read)
    }
}

impl Seek for WholeFile {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let position = match from {
            SeekFrom::Start(position) => Some(position),
            SeekFrom::End(offset) => self.length()?.checked_add_signed(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
        };
        let position = position
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before the start"))?;
        self.position = position;
        Ok(position)
    }
}

impl MediaSource for WholeFile {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        self.length().ok()
    }
}

/// Reads `file` at `offset`, without moving a position other readers of the handle share.
#[cfg(unix)]
fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    file.read_at(buf, offset)
}

/// Reads `file` at `offset`. Windows moves the handle's position as it reads, which no reader
/// here relies on: each reads at its own offset.
#[cfg(windows)]
fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    file.seek_read(buf, offset)
}

/// The audio of the tracks the player plays, by item, for readers other than the player. A note
/// lasts while the player holds the track's audio: it holds the audio, the note only refers to
/// it.
#[derive(Default)]
pub struct StreamAudios {
    notes: Mutex<Vec<(PlayingItem, Weak<Inner>)>>,
}

impl StreamAudios {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Notes `audio` as the audio of `item`, the latest of it. Notes of audio no longer held go.
    pub fn note(&self, item: &PlayingItem, audio: &StreamAudio) {
        let mut notes = self.notes.lock().unwrap_or_else(PoisonError::into_inner);
        notes.retain(|(_, audio)| audio.strong_count() > 0);
        notes.push((item.clone(), Arc::downgrade(&audio.0)));
    }

    /// The latest audio of `item` the player still holds, as a handle that does not keep it.
    pub fn get(&self, item: &PlayingItem) -> Option<WeakStreamAudio> {
        let notes = self.notes.lock().unwrap_or_else(PoisonError::into_inner);
        notes
            .iter()
            .rev()
            .filter(|(noted, _)| noted == item)
            .find_map(|(_, audio)| audio.upgrade().map(|audio| StreamAudio(audio).downgrade()))
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.notes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

/// A temporary file for a stream to download into, and another handle of it for its
/// [`StreamAudio`]: what a `TempStorageProvider` makes, plus the handle. Without the handle the
/// stream plays all the same; only the other readers go without the audio.
pub(crate) fn temp_file_with_handle(handle: &Mutex<Option<File>>) -> io::Result<NamedTempFile> {
    let file = NamedTempFile::new()?;
    let reopened = file
        .reopen()
        .inspect_err(|error| log::warn!("The stream's file cannot be opened again: {error}"))
        .ok();
    *handle.lock().unwrap_or_else(PoisonError::into_inner) = reopened;
    Ok(file)
}

#[cfg(test)]
#[path = "stream_audio_tests.rs"]
mod tests;

#[cfg(test)]
mod revocation_tests {
    use std::convert::Infallible;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    use futures::Stream;
    use stream_download::source::SourceStream;
    use stream_download::{Settings, StreamDownload};

    use super::*;
    use crate::stream_utils::AudioStorage;

    struct StaticStream(Option<Bytes>);

    impl Stream for StaticStream {
        type Item = io::Result<Bytes>;

        fn poll_next(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            Poll::Ready(self.get_mut().0.take().map(Ok))
        }
    }

    impl SourceStream for StaticStream {
        type Params = ();
        type StreamCreationError = Infallible;

        async fn create((): ()) -> Result<Self, Infallible> {
            unreachable!("test constructs StaticStream directly")
        }

        fn content_length(&self) -> Option<u64> {
            self.0.as_ref().map(|bytes| bytes.len() as u64)
        }

        async fn seek_range(&mut self, _: u64, _: Option<u64>) -> io::Result<()> {
            Ok(())
        }

        async fn reconnect(&mut self, _: u64) -> io::Result<()> {
            Ok(())
        }

        fn supports_seek(&self) -> bool {
            false
        }
    }

    #[tokio::test]
    async fn revoking_after_initial_read_fails_next_read_immediately() {
        for reason in [
            UnavailableReason::AccessRevoked,
            UnavailableReason::CredentialsRejected,
        ] {
            let payload = Bytes::from(vec![0x5Au8; 256]);
            let (storage, provider) = AudioStorage::new();
            let _stream = StreamDownload::from_stream(
                StaticStream(Some(payload.clone())),
                provider,
                Settings::default().prefetch_bytes(0),
            )
            .await
            .unwrap();
            let failed = Arc::new(Mutex::new(None));
            let audio = storage
                .audio(&_stream, Arc::clone(&failed), Some("mp3".into()))
                .expect("stream file has another handle");

            let Whole::Ready(mut reader) = audio.downgrade().wait().await else {
                panic!("download should be ready before revocation");
            };

            let mut first = [0u8; 8];
            let n = reader.read(&mut first).unwrap();
            assert_eq!(n, 8);
            assert_eq!(&first, &payload[..8]);

            *failed.lock().unwrap() = Some(reason);

            let mut next = [0u8; 8];
            let err = reader.read(&mut next).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::PermissionDenied, "{reason:?}");

            // Once revocation is latched in the AtomicBool fast-path, subsequent reads must fail
            // without touching the `failed` mutex (verified by holding the mutex lock here).
            let _held = failed.lock().unwrap();
            let err_fast = reader.read(&mut next).unwrap_err();
            assert_eq!(
                err_fast.kind(),
                io::ErrorKind::PermissionDenied,
                "{reason:?}"
            );
        }
    }

    #[tokio::test]
    async fn whole_file_latches_sole_owner_clean_fast_path_when_no_writer_remains() {
        let payload = Bytes::from(vec![0x3Cu8; 64]);
        let (storage, provider) = AudioStorage::new();
        let _stream = StreamDownload::from_stream(
            StaticStream(Some(payload.clone())),
            provider,
            Settings::default().prefetch_bytes(0),
        )
        .await
        .unwrap();
        let failed = Arc::new(Mutex::new(None));
        let audio = storage
            .audio(&_stream, failed, Some("mp3".into()))
            .expect("stream file has another handle");

        let Whole::Ready(mut reader) = audio.downgrade().wait().await else {
            panic!("download should be ready");
        };

        let mut buf = [0u8; 16];
        assert_eq!(reader.read(&mut buf).unwrap(), 16);
        assert_eq!(&buf, &payload[..16]);

        let Content::Download {
            ref sole_owner_clean,
            ref failed,
            ..
        } = audio.0.content
        else {
            panic!("expected download content");
        };
        assert!(
            sole_owner_clean.load(Ordering::Acquire),
            "sole_owner_clean should latch true when no external writer holds failed"
        );

        // Even while the mutex is held, normal reads succeed on the AtomicBool fast-path.
        let _held = failed.lock().unwrap();
        let mut next = [0u8; 16];
        assert_eq!(reader.read(&mut next).unwrap(), 16);
        assert_eq!(&next, &payload[16..32]);
    }
}
