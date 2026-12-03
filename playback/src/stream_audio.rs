//! What the player keeps of a streamed track's audio for a reader other than itself, such as the
//! visualizer's analysis of the whole song: the file the stream downloads into, or the bytes of
//! a track buffered whole. Nothing is downloaded or held for it beyond what playback already
//! downloads and holds; the file is only kept until the last [`StreamAudio`] of it goes.
//!
//! The player notes the audio of each track it starts in its [`StreamAudios`], which the reader
//! asks by the track's item. The note holds the audio only while the player plays the track.

use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use bytes::Bytes;
use stream_download::Completion;
use symphonia::core::io::MediaSource;
use tempfile::NamedTempFile;

use crate::player::{PlayingItem, UnavailableReason};

/// The audio of one streamed track, shared: every clone is the same audio.
#[derive(Clone)]
pub struct StreamAudio(Arc<Inner>);

struct Inner {
    /// The file name extension the format goes by, as the stream's source named it.
    extension: Option<String>,
    content: Content,
}

enum Content {
    /// The file the stream downloads into, through a handle of its own (with its own position),
    /// and whether the download has all of it. On Unix the file stays readable after the stream
    /// removed it, until the last handle goes.
    Download {
        file: Mutex<File>,
        completion: Completion,
        /// Why the stream's audio became unavailable, as playback records it.
        failed: Arc<Mutex<Option<UnavailableReason>>>,
    },
    /// A track the player buffered whole, the same bytes it plays.
    Buffered(Bytes),
}

/// How far the whole of a [`StreamAudio`] is.
pub enum Whole {
    /// Some of it is still being downloaded.
    Pending,
    /// All of it is there: a reader of it from its start.
    Ready(Box<dyn MediaSource>),
    /// It never will be: the download failed or stopped, or access to the track was revoked.
    Lost,
}

impl StreamAudio {
    /// The audio of a stream downloading into `file`, a handle of the stream's own temporary file
    /// opened anew, whose download `completion` tells of.
    pub(crate) fn download(
        file: File,
        completion: Completion,
        failed: Arc<Mutex<Option<UnavailableReason>>>,
        extension: Option<String>,
    ) -> Self {
        Self(Arc::new(Inner {
            extension,
            content: Content::Download {
                file: Mutex::new(file),
                completion,
                failed,
            },
        }))
    }

    /// The audio of a track buffered whole in `bytes`.
    pub(crate) fn buffered(bytes: Bytes, extension: Option<String>) -> Self {
        Self(Arc::new(Inner {
            extension,
            content: Content::Buffered(bytes),
        }))
    }

    /// The file name extension the audio's format goes by, if its source named one.
    pub fn extension(&self) -> Option<&str> {
        self.0.extension.as_deref()
    }

    /// Whether all of the audio is there, and a reader of it if so.
    pub fn whole(&self) -> Whole {
        match &self.0.content {
            Content::Buffered(bytes) => Whole::Ready(Box::new(io::Cursor::new(bytes.clone()))),
            Content::Download {
                completion, failed, ..
            } => {
                if revoked(failed) {
                    return Whole::Lost;
                }
                if completion.is_complete() {
                    match WholeFile::open(&self.0) {
                        Ok(reader) => Whole::Ready(Box::new(reader)),
                        Err(error) => {
                            log::warn!("The downloaded audio cannot be read: {error}");
                            Whole::Lost
                        }
                    }
                } else if completion.is_finished() {
                    Whole::Lost
                } else {
                    Whole::Pending
                }
            }
        }
    }

    /// Waits until the download of the audio ends, and tells [`Self::whole`] then.
    pub async fn wait(&self) -> Whole {
        if let Content::Download { completion, .. } = &self.0.content {
            completion.wait().await;
        }
        self.whole()
    }

    /// Whether `other` is this same audio, not another download of the same track.
    pub fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl fmt::Debug for StreamAudio {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match &self.0.content {
            Content::Download { .. } => "download",
            Content::Buffered(_) => "buffered",
        };
        f.debug_struct("StreamAudio")
            .field("content", &kind)
            .field("extension", &self.0.extension)
            .finish()
    }
}

/// Whether access to the track was taken away, so that what was downloaded is not to be read.
fn revoked(failed: &Mutex<Option<UnavailableReason>>) -> bool {
    matches!(
        *failed.lock().unwrap_or_else(PoisonError::into_inner),
        Some(UnavailableReason::AccessRevoked | UnavailableReason::CredentialsRejected)
    )
}

/// A reader of a downloaded file from its start, with a position of its own: readers share the
/// file's handle and each seeks it to where it reads, under its lock.
struct WholeFile {
    audio: Arc<Inner>,
    position: u64,
    length: u64,
}

impl WholeFile {
    fn open(audio: &Arc<Inner>) -> io::Result<Self> {
        let Content::Download { file, .. } = &audio.content else {
            return Err(io::Error::other("not a downloaded file"));
        };
        let length = file
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .metadata()?
            .len();
        Ok(Self {
            audio: Arc::clone(audio),
            position: 0,
            length,
        })
    }

    fn file(&self) -> &Mutex<File> {
        match &self.audio.content {
            Content::Download { file, .. } => file,
            Content::Buffered(_) => unreachable!("a whole file reads a download"),
        }
    }
}

impl Read for WholeFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.length.saturating_sub(self.position);
        let wanted = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        if wanted == 0 {
            return Ok(0);
        }
        let read = {
            let mut file = self.file().lock().unwrap_or_else(PoisonError::into_inner);
            file.seek(SeekFrom::Start(self.position))?;
            file.read(&mut buf[..wanted])?
        };
        self.position += read as u64;
        Ok(read)
    }
}

impl Seek for WholeFile {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let position = match from {
            SeekFrom::Start(position) => Some(position),
            SeekFrom::End(offset) => self.length.checked_add_signed(offset),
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
        Some(self.length)
    }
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

    /// The latest audio of `item` the player still holds.
    pub fn get(&self, item: &PlayingItem) -> Option<StreamAudio> {
        let notes = self.notes.lock().unwrap_or_else(PoisonError::into_inner);
        notes
            .iter()
            .rev()
            .filter(|(noted, _)| noted == item)
            .find_map(|(_, audio)| audio.upgrade().map(StreamAudio))
    }
}

/// A temporary file for a stream to download into, and another handle of it for its
/// [`StreamAudio`]: what a `TempStorageProvider` makes, plus the handle.
pub(crate) fn temp_file_with_handle(handle: &Mutex<Option<File>>) -> io::Result<NamedTempFile> {
    let file = NamedTempFile::new()?;
    *handle.lock().unwrap_or_else(PoisonError::into_inner) = Some(file.reopen()?);
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use stream_download::storage::temp::TempStorageProvider;
    use uuid::Uuid;

    fn item(track: &str) -> PlayingItem {
        PlayingItem::LibraryTrack {
            library_id: Uuid::nil(),
            track: track.to_owned(),
        }
    }

    fn read_all(whole: Whole) -> Vec<u8> {
        let Whole::Ready(mut reader) = whole else {
            panic!("the audio is not ready");
        };
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).unwrap();
        bytes
    }

    #[test]
    fn buffered_audio_is_whole_at_once() {
        let audio = StreamAudio::buffered(Bytes::from_static(b"abcdef"), Some("mp3".into()));
        assert_eq!(read_all(audio.whole()), b"abcdef");
        assert_eq!(audio.extension(), Some("mp3"));
    }

    #[test]
    fn a_note_lasts_while_the_audio_is_held() {
        let audios = StreamAudios::default();
        let first = StreamAudio::buffered(Bytes::from_static(b"first"), None);
        audios.note(&item("a"), &first);
        assert!(audios.get(&item("a")).is_some_and(|audio| audio.is(&first)));
        assert!(audios.get(&item("b")).is_none());

        // A later audio of the same item is the one asked for; once it goes, the earlier one
        // still held is.
        let second = StreamAudio::buffered(Bytes::from_static(b"second"), None);
        audios.note(&item("a"), &second);
        assert!(
            audios
                .get(&item("a"))
                .is_some_and(|audio| audio.is(&second))
        );
        drop(second);
        assert!(audios.get(&item("a")).is_some_and(|audio| audio.is(&first)));
        drop(first);
        assert!(audios.get(&item("a")).is_none());
    }

    #[test]
    fn readers_of_a_file_keep_their_own_positions() {
        let slot = Mutex::new(None);
        let mut temp = temp_file_with_handle(&slot).unwrap();
        std::io::Write::write_all(&mut temp, b"0123456789").unwrap();
        let file = slot.lock().unwrap().take().unwrap();
        let inner = Arc::new(Inner {
            extension: None,
            content: Content::Download {
                file: Mutex::new(file),
                completion: completed(),
                failed: Arc::new(Mutex::new(None)),
            },
        });
        // The stream's own file goes, as when the player moves on: the handle still reads it.
        drop(temp);
        let mut first = WholeFile::open(&inner).unwrap();
        let mut second = WholeFile::open(&inner).unwrap();
        let mut buf = [0u8; 4];
        first.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"0123");
        second.seek(SeekFrom::End(-3)).unwrap();
        let mut rest = Vec::new();
        second.read_to_end(&mut rest).unwrap();
        assert_eq!(rest, b"789");
        first.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"4567");
        assert_eq!(first.byte_len(), Some(10));
    }

    /// The completion of a download that got all of its 0 bytes.
    fn completed() -> Completion {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let download = stream_download::StreamDownload::from_stream(
                Empty,
                TempStorageProvider::new(),
                stream_download::Settings::default().prefetch_bytes(0),
            )
            .await
            .unwrap();
            let completion = download.completion();
            assert!(completion.wait().await);
            completion
        })
    }

    /// A stream with nothing in it.
    struct Empty;

    impl futures::Stream for Empty {
        type Item = io::Result<bytes::Bytes>;

        fn poll_next(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Self::Item>> {
            std::task::Poll::Ready(None)
        }
    }

    impl stream_download::source::SourceStream for Empty {
        type Params = ();
        type StreamCreationError = std::convert::Infallible;

        async fn create((): ()) -> Result<Self, std::convert::Infallible> {
            Ok(Self)
        }

        fn content_length(&self) -> Option<u64> {
            Some(0)
        }

        async fn seek_range(&mut self, _: u64, _: Option<u64>) -> io::Result<()> {
            Ok(())
        }

        async fn reconnect(&mut self, _: u64) -> io::Result<()> {
            Ok(())
        }

        fn supports_seek(&self) -> bool {
            true
        }
    }
}
