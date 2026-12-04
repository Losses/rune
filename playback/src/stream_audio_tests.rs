//! Tests of [`StreamAudio`] on real downloads: the stream's own file read through the extra
//! handle, by how the download ends.

use std::convert::Infallible;
use std::pin::Pin;
use std::sync::Mutex as StdMutex;
use std::task::{Context, Poll};
use std::time::Duration;

use futures::Stream;
use stream_download::source::SourceStream;
use stream_download::storage::temp::TempStorageProvider;
use stream_download::{Settings, StreamDownload};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::timeout;
use uuid::Uuid;

use super::*;
use crate::stream_utils::AudioStorage;

fn item(track: &str) -> PlayingItem {
    PlayingItem::LibraryTrack {
        library_id: Uuid::nil(),
        track: track.to_owned(),
    }
}

/// Bytes 1..=len, so that a read of a hole's zeros never matches them.
fn numbered(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i % 255 + 1) as u8).collect()
}

fn read_all(whole: Whole) -> Vec<u8> {
    let Whole::Ready(mut reader) = whole else {
        panic!("the audio is not ready");
    };
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).unwrap();
    bytes
}

fn is_pending(whole: &Whole) -> bool {
    matches!(whole, Whole::Pending)
}

fn is_lost(whole: &Whole) -> bool {
    matches!(whole, Whole::Lost)
}

type Seeks = Arc<StdMutex<Vec<(u64, Option<u64>)>>>;

/// A stream the test feeds by hand: chunks, a chunk error, and its end (`None`).
struct Fed {
    items: UnboundedReceiver<Option<io::Result<Bytes>>>,
    length: Option<u64>,
    seekable: bool,
    seeks: Seeks,
}

impl Stream for Fed {
    type Item = io::Result<Bytes>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.get_mut().items.poll_recv(cx).map(Option::flatten)
    }
}

impl SourceStream for Fed {
    type Params = ();
    type StreamCreationError = Infallible;

    async fn create((): ()) -> Result<Self, Infallible> {
        unreachable!("tests build the stream themselves")
    }

    fn content_length(&self) -> Option<u64> {
        self.length
    }

    async fn seek_range(&mut self, start: u64, end: Option<u64>) -> io::Result<()> {
        self.seeks.lock().unwrap().push((start, end));
        Ok(())
    }

    async fn reconnect(&mut self, _: u64) -> io::Result<()> {
        Ok(())
    }

    fn supports_seek(&self) -> bool {
        self.seekable
    }
}

/// A download into the storage the player gives a stream, with its audio as the player keeps it.
struct Download {
    stream: Option<StreamDownload<TempStorageProvider>>,
    audio: StreamAudio,
    feed: UnboundedSender<Option<io::Result<Bytes>>>,
    failed: Arc<Mutex<Option<UnavailableReason>>>,
    seeks: Seeks,
}

impl Download {
    async fn new(length: Option<u64>) -> Self {
        Self::with(length, true).await
    }

    async fn with(length: Option<u64>, seekable: bool) -> Self {
        let (feed, items) = unbounded_channel();
        let seeks = Seeks::default();
        let (storage, provider) = AudioStorage::new();
        let stream = StreamDownload::from_stream(
            Fed {
                items,
                length,
                seekable,
                seeks: Arc::clone(&seeks),
            },
            provider,
            Settings::default().prefetch_bytes(0),
        )
        .await
        .unwrap();
        let failed = Arc::new(Mutex::new(None));
        let audio = storage
            .audio(&stream, Arc::clone(&failed), Some("mp3".into()))
            .expect("the stream's file has another handle");
        Self {
            stream: Some(stream),
            audio,
            feed,
            failed,
            seeks,
        }
    }

    fn send(&self, bytes: &[u8]) {
        self.feed
            .send(Some(Ok(Bytes::copy_from_slice(bytes))))
            .unwrap();
    }

    fn end(&self) {
        self.feed.send(None).unwrap();
    }

    async fn settled(&self) -> Whole {
        timeout(Duration::from_secs(2), self.audio.wait())
            .await
            .expect("the download must end")
    }
}

impl StreamAudio {
    async fn wait(&self) -> Whole {
        self.downgrade().wait().await
    }
}

#[test]
fn buffered_audio_is_whole_at_once() {
    let audio = StreamAudio::buffered(Bytes::from_static(b"abcdef"), Some("mp3".into()));
    assert_eq!(read_all(audio.whole()), b"abcdef");
    assert_eq!(audio.extension(), Some("mp3"));
    // An extension that names nothing is no hint.
    assert_eq!(
        StreamAudio::buffered(Bytes::new(), Some(String::new())).extension(),
        None
    );
}

#[test]
fn every_audio_is_another_id() {
    let first = StreamAudio::buffered(Bytes::from_static(b"same"), None);
    let second = StreamAudio::buffered(Bytes::from_static(b"same"), None);
    assert_ne!(first.id(), second.id());
    assert!(first.is(&first.clone()));
    assert!(!first.is(&second));
    assert_eq!(first.downgrade().id(), first.id());
}

#[test]
fn a_note_lasts_while_the_audio_is_held() {
    let audios = StreamAudios::default();
    let first = StreamAudio::buffered(Bytes::from_static(b"first"), None);
    audios.note(&item("a"), &first);
    assert_eq!(
        audios.get(&item("a")).map(|audio| audio.id()),
        Some(first.id())
    );
    assert!(audios.get(&item("b")).is_none());

    // A later audio of the same item is the one asked for; once it goes, the earlier one
    // still held is.
    let second = StreamAudio::buffered(Bytes::from_static(b"second"), None);
    audios.note(&item("a"), &second);
    assert_eq!(
        audios.get(&item("a")).map(|audio| audio.id()),
        Some(second.id())
    );
    drop(second);
    assert_eq!(
        audios.get(&item("a")).map(|audio| audio.id()),
        Some(first.id())
    );
    drop(first);
    assert!(audios.get(&item("a")).is_none());
}

#[test]
fn notes_of_audio_no_longer_held_go() {
    let audios = StreamAudios::default();
    for track in ["a", "b", "c"] {
        let audio = StreamAudio::buffered(Bytes::from_static(b"x"), None);
        audios.note(&item(track), &audio);
    }
    let held = StreamAudio::buffered(Bytes::from_static(b"y"), None);
    audios.note(&item("d"), &held);
    assert_eq!(audios.len(), 1, "only the audio still held is noted");
}

#[test]
fn a_weak_handle_neither_keeps_the_audio_nor_reads_it_once_gone() {
    let audio = StreamAudio::buffered(Bytes::from_static(b"abc"), Some("flac".into()));
    let weak = audio.downgrade();
    assert_eq!(read_all(weak.whole()), b"abc");
    drop(audio);
    assert!(is_lost(&weak.whole()));
    assert_eq!(weak.extension(), Some("flac"));
}

#[test]
fn a_reader_keeps_the_audio_while_it_reads() {
    let audio = StreamAudio::buffered(Bytes::from_static(b"abc"), None);
    let weak = audio.downgrade();
    let Whole::Ready(mut reader) = weak.whole() else {
        panic!("ready");
    };
    drop(audio);
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"abc");
}

#[tokio::test]
async fn a_download_of_known_length_is_pending_then_whole() {
    let content = numbered(300);
    let download = Download::new(Some(300)).await;
    assert!(is_pending(&download.audio.whole()));
    download.send(&content[..100]);
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(
        is_pending(&download.audio.whole()),
        "a part is not the whole"
    );
    download.send(&content[100..]);
    download.end();
    assert_eq!(read_all(download.settled().await), content);
}

#[tokio::test]
async fn a_download_of_unknown_length_in_one_run_is_whole() {
    let content = numbered(300);
    let download = Download::new(None).await;
    download.send(&content[..120]);
    download.send(&content[120..]);
    download.end();
    assert_eq!(read_all(download.settled().await), content);
}

#[tokio::test]
async fn a_hole_a_seek_left_is_read_once_filled_and_after_the_stream_goes() {
    let content = numbered(200);
    let mut download = Download::new(Some(200)).await;
    download.send(&content[..50]);
    // The player seeks ahead: the bytes at 150 come first, and the hole after the end.
    let mut stream = download.stream.take().unwrap();
    let seek = tokio::task::spawn_blocking(move || {
        // Played up to 50 first, so the seek comes after those bytes are written.
        let mut played = [0u8; 50];
        stream.read_exact(&mut played).unwrap();
        stream.seek(SeekFrom::Start(150)).unwrap();
        stream
    });
    timeout(Duration::from_secs(2), async {
        while !download.seeks.lock().unwrap().contains(&(150, Some(200))) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the downloader must seek");
    download.send(&content[150..]);
    download.end();
    download.stream = Some(seek.await.unwrap());
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(
        is_pending(&download.audio.whole()),
        "not whole while the hole is missing"
    );
    download.send(&content[50..150]);
    download.end();
    let whole = download.settled().await;
    // The stream goes, as when the player moves on: what was downloaded is still read whole.
    drop(download.stream.take());
    assert_eq!(read_all(whole), content);
    assert_eq!(read_all(download.audio.whole()), content);
}

#[tokio::test]
async fn a_cancelled_download_is_lost() {
    let content = numbered(200);
    let download = Download::new(Some(200)).await;
    download.send(&content[..50]);
    tokio::time::sleep(Duration::from_millis(20)).await;
    let mut download = download;
    drop(download.stream.take());
    let whole = timeout(Duration::from_secs(2), download.audio.wait())
        .await
        .unwrap();
    assert!(is_lost(&whole));
}

/// A stream of unknown length whose body breaks off: what came is one run, yet not the whole.
#[tokio::test]
async fn a_download_of_unknown_length_broken_off_is_lost() {
    let content = numbered(200);
    let download = Download::new(None).await;
    download.send(&content[..50]);
    download
        .feed
        .send(Some(Err(io::Error::other("connection reset"))))
        .unwrap();
    download.end();
    assert!(is_lost(&download.settled().await));
}

/// A stream that cannot seek fails on a chunk error: nothing can fetch the rest again.
#[tokio::test]
async fn a_failed_download_is_lost() {
    let content = numbered(200);
    let download = Download::with(Some(200), false).await;
    download.send(&content[..50]);
    download
        .feed
        .send(Some(Err(io::Error::other("connection reset"))))
        .unwrap();
    assert!(is_lost(&download.settled().await));
}

/// Access taken away while the download runs: what it downloads is not to be read.
#[tokio::test]
async fn revoked_access_before_the_end_loses_the_download() {
    let content = numbered(100);
    let download = Download::new(Some(100)).await;
    download.send(&content[..40]);
    *download.failed.lock().unwrap() = Some(UnavailableReason::AccessRevoked);
    assert!(is_lost(&download.audio.whole()));
    download.send(&content[40..]);
    download.end();
    assert!(is_lost(&download.settled().await));
}

#[tokio::test]
async fn revoked_access_loses_even_a_whole_download() {
    for reason in [
        UnavailableReason::AccessRevoked,
        UnavailableReason::CredentialsRejected,
    ] {
        let content = numbered(100);
        let download = Download::new(Some(100)).await;
        download.send(&content);
        download.end();
        let whole = download.settled().await;
        *download.failed.lock().unwrap() = Some(reason);
        assert!(is_lost(&download.audio.whole()), "{reason:?}");
        // A reader handed out before is stopped at its next read.
        let Whole::Ready(mut reader) = whole else {
            panic!("ready before the revocation");
        };
        let error = reader.read(&mut [0; 8]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{reason:?}");
    }
}

#[tokio::test]
async fn another_reason_leaves_a_whole_download_whole() {
    let content = numbered(100);
    let download = Download::new(Some(100)).await;
    download.send(&content);
    download.end();
    download.settled().await;
    *download.failed.lock().unwrap() = Some(UnavailableReason::TrackGone);
    assert_eq!(read_all(download.audio.whole()), content);
}

#[tokio::test]
async fn readers_of_a_file_keep_their_own_positions() {
    let content = numbered(10);
    let download = Download::new(Some(10)).await;
    download.send(&content);
    download.end();
    download.settled().await;
    let (Whole::Ready(mut first), Whole::Ready(mut second)) =
        (download.audio.whole(), download.audio.whole())
    else {
        panic!("ready");
    };
    let mut buf = [0u8; 4];
    first.read_exact(&mut buf).unwrap();
    assert_eq!(buf, content[..4]);
    second.seek(SeekFrom::End(-3)).unwrap();
    let mut rest = Vec::new();
    second.read_to_end(&mut rest).unwrap();
    assert_eq!(rest, content[7..]);
    first.read_exact(&mut buf).unwrap();
    assert_eq!(buf, content[4..8]);
    assert_eq!(first.byte_len(), Some(10));
}

#[tokio::test]
async fn the_player_letting_the_download_go_loses_it_for_a_weak_handle() {
    let content = numbered(100);
    let download = Download::new(Some(100)).await;
    download.send(&content);
    download.end();
    download.settled().await;
    let weak = download.audio.downgrade();
    assert_eq!(read_all(weak.whole()), content);
    drop(download);
    assert!(is_lost(&weak.whole()));
    assert!(is_lost(
        &timeout(Duration::from_secs(1), weak.wait()).await.unwrap()
    ));
}
