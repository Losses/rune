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
        /// Mirrors revocation observed in `failed` so `WholeFile::read` can check
        /// the atomic fast-path without locking `failed` on every read.
        revoked: AtomicBool,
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
                completion,
                failed,
                revoked,
                ..
            } => {
                if is_revoked(failed, revoked) {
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

/// How many bytes `WholeFile::read` reads between refreshing the atomic
/// revocation mirror from the `failed` mutex.
const REVOCATION_CHECK_INTERVAL_BYTES: usize = 64 * 1024;

/// Whether access to the track was taken away, so that what was downloaded is not to be read.
fn is_revoked(failed: &Mutex<Option<UnavailableReason>>, revoked: &AtomicBool) -> bool {
    if revoked.load(Ordering::Acquire) {
        return true;
    }
    if matches!(
        *failed.lock().unwrap_or_else(PoisonError::into_inner),
        Some(UnavailableReason::AccessRevoked | UnavailableReason::CredentialsRejected)
    ) {
        revoked.store(true, Ordering::Release);
        return true;
    }
    false
}

/// A reader of a whole downloaded file from its start, with a position of its own. Readers share
/// the file's handle without a lock: each reads at its own position. It looks at the file's
/// length only when it first needs it, on the thread that reads.
struct WholeFile {
    audio: Arc<Inner>,
    position: u64,
    length: OnceLock<u64>,
    bytes_since_revocation_check: usize,
}

impl WholeFile {
    fn new(audio: Arc<Inner>) -> Self {
        Self {
            audio,
            position: 0,
            length: OnceLock::new(),
            bytes_since_revocation_check: REVOCATION_CHECK_INTERVAL_BYTES,
        }
    }

    fn parts(&self) -> (&File, &Mutex<Option<UnavailableReason>>, &AtomicBool) {
        match &self.audio.content {
            Content::Download {
                file,
                failed,
                revoked,
                ..
            } => (file, failed, revoked),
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
        let (_, failed, revoked) = self.parts();
        let needs_refresh = !revoked.load(Ordering::Acquire)
            && self.bytes_since_revocation_check >= REVOCATION_CHECK_INTERVAL_BYTES;
        let was_revoked = if needs_refresh {
            is_revoked(failed, revoked)
        } else {
            revoked.load(Ordering::Acquire)
        };
        if needs_refresh {
            self.bytes_since_revocation_check = 0;
        }
        if was_revoked {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "access to the track was revoked",
            ));
        }
        let left = self.length()?.saturating_sub(self.position);
        let wanted = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        if wanted == 0 {
            return Ok(0);
        }
        let (file, _, _) = self.parts();
        let read = read_at(file, &mut buf[..wanted], self.position)?;
        self.position += read as u64;
        self.bytes_since_revocation_check = self.bytes_since_revocation_check.saturating_add(read);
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
