use std::collections::VecDeque;
use std::convert::Infallible;
use std::future::Future;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::Stream;
use tokio::sync::oneshot;
use tokio::task::yield_now;
use tokio::time::{error::Elapsed, timeout};
use tokio_util::sync::CancellationToken;

use super::handle::SourceHandle;
use super::{Source, SourceStream, StreamOutcome};
use crate::storage::StorageProvider;
use crate::storage::bounded::BoundedStorageProvider;
use crate::storage::memory::{MemoryStorage, MemoryStorageProvider};
use crate::storage::temp::TempStorageProvider;
use crate::{Completion, Settings, StreamDownload};

enum TestStream {
    Pending,
    Ranges(Vec<(u64, Option<u64>)>),
    Panic(oneshot::Receiver<()>),
    Controlled(ControlledStream),
}

type SeekLog = Arc<std::sync::Mutex<Vec<(u64, Option<u64>)>>>;

struct ControlledStream {
    chunks: tokio::sync::mpsc::UnboundedReceiver<Option<Bytes>>,
    seeks: SeekLog,
    content_length: Option<u64>,
}

/// A stream the test drives by hand: `tx` feeds chunks, `None` ends the stream, and every
/// seek the downloader performs lands in `seeks`.
fn controlled_stream(
    content_length: Option<u64>,
) -> (
    TestStream,
    tokio::sync::mpsc::UnboundedSender<Option<Bytes>>,
    SeekLog,
) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let seeks = Arc::new(std::sync::Mutex::new(Vec::new()));
    let stream = TestStream::Controlled(ControlledStream {
        chunks: rx,
        seeks: seeks.clone(),
        content_length,
    });
    (stream, tx, seeks)
}

impl Stream for TestStream {
    type Item = io::Result<Bytes>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match self.get_mut() {
            Self::Panic(trigger) => {
                if Pin::new(trigger).poll(cx).is_ready() {
                    panic!("injected downloader panic");
                }
                Poll::Pending
            }
            Self::Controlled(controlled) => controlled
                .chunks
                .poll_recv(cx)
                .map(|chunk| chunk.flatten().map(Ok)),
            _ => Poll::Pending,
        }
    }
}

impl SourceStream for TestStream {
    type Params = ();
    type StreamCreationError = Infallible;

    async fn create((): ()) -> Result<Self, Infallible> {
        Ok(Self::Pending)
    }

    fn content_length(&self) -> Option<u64> {
        match self {
            Self::Controlled(controlled) => controlled.content_length,
            _ => Some(8),
        }
    }

    async fn seek_range(&mut self, start: u64, end: Option<u64>) -> io::Result<()> {
        match self {
            Self::Ranges(ranges) => {
                ranges.push((start, end));
                Ok(())
            }
            Self::Controlled(controlled) => {
                controlled
                    .seeks
                    .lock()
                    .expect("test operation")
                    .push((start, end));
                Ok(())
            }
            _ => panic!("cached seek must not request remote data"),
        }
    }

    async fn reconnect(&mut self, _: u64) -> io::Result<()> {
        panic!("cached seek must not reconnect");
    }

    fn supports_seek(&self) -> bool {
        true
    }
}

fn source_with_downloaded(
    writer_position: u64,
    downloaded: Range<u64>,
) -> Source<TestStream, MemoryStorage> {
    let (_, mut writer) = MemoryStorageProvider
        .into_reader_writer(Some(8))
        .expect("test operation");
    writer.write_all(b"abcdefgh").expect("test operation");
    writer
        .seek(SeekFrom::Start(writer_position))
        .expect("test operation");
    let source = Source::new(
        writer,
        Some(8),
        Settings::default().prefetch_bytes(0),
        CancellationToken::new(),
    );
    source.downloaded.add(downloaded);
    source
}

fn start_seek(
    source: &Source<TestStream, MemoryStorage>,
    position: u64,
) -> (JoinHandle<()>, oneshot::Receiver<()>) {
    let handle = source.source_handle();
    let (finished, reader_finished) = oneshot::channel();
    let reader = thread::spawn(move || {
        handle.seek(position);
        let _ = finished.send(());
    });
    (reader, reader_finished)
}

async fn wait_for_seek(
    source: &Source<TestStream, MemoryStorage>,
    position: u64,
) -> Result<(), Elapsed> {
    timeout(Duration::from_secs(1), async {
        while source.requested_position.get_range() != Some((position, position)) {
            yield_now().await;
        }
    })
    .await
}

#[tokio::test]
async fn queued_seek_after_last_write_has_no_missing_gap() {
    let mut source = source_with_downloaded(8, 0..8);
    source
        .handle_seek(&mut TestStream::Pending, 3)
        .await
        .expect("test operation");
}

#[tokio::test]
async fn seek_to_eof_has_no_missing_gap() {
    let mut source = source_with_downloaded(8, 0..8);
    source
        .handle_seek(&mut TestStream::Pending, 8)
        .await
        .expect("test operation");
}

#[tokio::test]
async fn cached_seek_wakes_reader_without_another_chunk() {
    let mut source = source_with_downloaded(3, 0..8);
    let (reader, mut reader_finished) = start_seek(&source, 3);
    let queued = wait_for_seek(&source, 3).await;
    if queued.is_ok() {
        source
            .handle_seek(&mut TestStream::Pending, 3)
            .await
            .expect("test operation");
    }
    let result = timeout(Duration::from_millis(250), &mut reader_finished).await;
    source.signal_download_complete();
    reader.join().expect("test operation");
    queued.expect("peer step timed out: queue cached seek");
    result
        .expect("peer step timed out: cached seek wakeup")
        .expect("test operation");
}

#[tokio::test]
async fn downloader_panic_wakes_reader_and_finishes_handle() {
    let (trigger, panic_when_triggered) = oneshot::channel();
    let mut stream = StreamDownload::from_stream(
        TestStream::Panic(panic_when_triggered),
        MemoryStorageProvider,
        Settings::default().prefetch_bytes(0),
    )
    .await
    .expect("create test stream");
    let requested = stream.handle.requested_position.clone();
    let handle = stream.handle();
    let (finished, reader_finished) = oneshot::channel();
    let reader = thread::spawn(move || {
        let result = stream.read(&mut [0; 1]);
        let _ = finished.send((result, stream));
    });
    timeout(Duration::from_secs(1), async {
        while requested.get_range() != Some((0, 1)) {
            yield_now().await;
        }
    })
    .await
    .expect("peer step timed out: queue read before downloader panic");
    trigger.send(()).expect("trigger downloader panic");
    let (result, _stream) = timeout(Duration::from_secs(1), reader_finished)
        .await
        .expect("peer step timed out: reader after downloader panic")
        .expect("reader result");
    reader.join().expect("reader thread");
    assert!(result.is_err(), "downloader panic must fail the read");
    timeout(Duration::from_secs(1), handle.wait_for_completion())
        .await
        .expect("peer step timed out: download handle after panic");
}

#[tokio::test]
async fn zero_prefetch_seek_wakes_when_tail_arrives_before_missing_prefix() {
    let mut source = source_with_downloaded(0, 0..0);
    let mut stream = TestStream::Ranges(Vec::new());
    let (reader, mut reader_finished) = start_seek(&source, 6);
    let queued = wait_for_seek(&source, 6).await;
    if queued.is_ok() {
        source.handle_seek(&mut stream, 6).await.expect("seek tail");
        source
            .handle_bytes(
                &mut stream,
                Some(Ok(Bytes::from_static(b"gh"))),
                Instant::now(),
            )
            .await
            .expect("publish tail bytes");
    }
    // The next range response can stall; no prefix bytes or EOF have arrived.
    let result = timeout(Duration::from_millis(250), &mut reader_finished).await;
    source.signal_download_complete();
    reader.join().expect("tail seeker thread");
    queued.expect("peer step timed out: queue tail seek");
    result
        .expect("peer step timed out: zero-prefetch tail seek")
        .expect("tail seeker result");
}

/// Seekable stream with a known length whose first item is an error.
struct ErrorThenData(VecDeque<io::Result<Bytes>>);

impl Stream for ErrorThenData {
    type Item = io::Result<Bytes>;

    fn poll_next(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Poll::Ready(self.0.pop_front())
    }
}

impl SourceStream for ErrorThenData {
    type Params = ();
    type StreamCreationError = Infallible;

    async fn create((): ()) -> Result<Self, Infallible> {
        Ok(Self(VecDeque::from([
            Err(io::Error::other("injected chunk failure")),
            Ok(Bytes::from_static(b"data")),
        ])))
    }

    fn content_length(&self) -> Option<u64> {
        Some(4)
    }

    async fn seek_range(&mut self, _: u64, _: Option<u64>) -> io::Result<()> {
        panic!("a complete download must not request remote data");
    }

    async fn reconnect(&mut self, _: u64) -> io::Result<()> {
        panic!("a complete download must not reconnect");
    }

    fn supports_seek(&self) -> bool {
        true
    }
}

#[tokio::test]
async fn seekable_stream_continues_after_a_chunk_error() {
    let mut stream =
        StreamDownload::new::<ErrorThenData>((), MemoryStorageProvider, Settings::default())
            .await
            .expect("create test stream");
    let handle = stream.handle();
    let read = tokio::task::spawn_blocking(move || {
        let mut output = Vec::new();
        let result = stream.read_to_end(&mut output).map(|_| output);
        (result, stream)
    });
    let (result, _stream) = timeout(Duration::from_secs(5), read)
        .await
        .expect("peer step timed out: read after chunk error")
        .expect("reader thread");
    timeout(Duration::from_secs(5), handle.wait_for_completion())
        .await
        .expect("peer step timed out: download handle after chunk error");
    assert_eq!(result.expect("the download must complete"), b"data");
}

/// The reader's part of #538: a read that spans an unfilled hole must not return when a
/// write to a disjoint range past its end arrives, and must return exactly the stream's
/// bytes once the hole is filled. On unpatched 0.24.5 the disjoint write wakes the read,
/// which returns the hole's zeros at once, so the first wait below does not time out.
#[tokio::test]
async fn read_across_gap_waits_for_the_hole_and_returns_stream_bytes() {
    let mut content = vec![0u8; 200];
    for (i, byte) in content.iter_mut().enumerate() {
        *byte = (i + 1) as u8;
    }
    let content = content;

    let (stream, tx, seeks) = controlled_stream(Some(200));
    let mut download = StreamDownload::from_stream(
        stream,
        MemoryStorageProvider,
        Settings::default().prefetch_bytes(0),
    )
    .await
    .expect("create test stream");
    let seeker_handle = download.handle.clone();

    // Bytes 0..50 arrive; a forward jump of another consumer takes the downloader to 150,
    // skipping 50..150. With prefetch off the downloader is waiting for chunks, so the
    // seek it picks up moves its next writes past the read's end.
    tx.send(Some(Bytes::copy_from_slice(&content[0..50])))
        .expect("send prefix chunk");
    timeout(Duration::from_secs(1), async {
        while download
            .handle
            .get_downloaded_at_position(0)
            .is_none_or(|range| range.end < 50)
        {
            yield_now().await;
        }
    })
    .await
    .expect("peer step timed out: prefix download");
    seeker_handle.seek_tx.try_send(150).expect("queue jump");

    // The reader asks for 0..100, across the hole at 50..150.
    let (finished, mut reader_finished) = oneshot::channel();
    let reader = thread::spawn(move || {
        let mut buf = vec![0u8; 100];
        let result = download.read(&mut buf);
        let _ = finished.send((result, buf, download));
    });
    // Let the reader thread reach its wait before the disjoint write lands.
    tokio::time::sleep(Duration::from_millis(100)).await;

    // 150..200 arrives, disjoint from the read's range and past its end. It must not
    // finish the read: on 0.24.5 it does, over the hole.
    tokio::time::sleep(Duration::from_millis(50)).await;
    tx.send(Some(Bytes::copy_from_slice(&content[150..200])))
        .expect("send tail chunk");
    tokio::time::sleep(Duration::from_millis(50)).await;
    let premature = timeout(Duration::from_millis(250), &mut reader_finished).await;
    assert!(
        premature.is_err(),
        "the read returned while the hole at 50..100 was still missing"
    );
    let seek_positions = seeks.lock().expect("test operation").clone();
    assert!(
        seek_positions.iter().any(|&(start, _)| start == 150),
        "the jump must restart the stream at 150, got {seek_positions:?}"
    );

    // The consumer at the tail jumps back over the hole, so the next chunk lands in it.
    // Filling the hole completes the read with exactly the stream's bytes, even though
    // the write ends at 100, before the read's end position reached the writer.
    seeker_handle.seek_tx.try_send(50).expect("queue jump back");
    tokio::time::sleep(Duration::from_millis(50)).await;
    tx.send(Some(Bytes::copy_from_slice(&content[50..100])))
        .expect("send hole bytes");
    let (result, buf, download) = timeout(Duration::from_secs(1), reader_finished)
        .await
        .expect("peer step timed out: read after the hole was filled")
        .expect("reader result");
    reader.join().expect("reader thread");
    let read = result.expect("read must succeed once the range is whole");
    assert_eq!(read, 100, "the read must fill the buffer");
    assert_eq!(
        buf,
        content[0..100],
        "the read must return the stream's bytes, not the hole's zeros"
    );
    drop(download);
}

/// The completion half of #538: a stream of unknown length can end with a hole that is
/// never re-downloaded, because the downloader looks for missing ranges only when the
/// length is known. The read must end with the uninterrupted run at its position; past
/// it, sparse storage reads back zeros that were never received. On unpatched 0.24.5 the
/// read below returns all 100 bytes with the hole and the tail in them.
#[tokio::test]
async fn read_at_eof_with_unfilled_hole_stops_at_the_hole() {
    let mut content = vec![0u8; 200];
    for (i, byte) in content.iter_mut().enumerate() {
        *byte = (i + 1) as u8;
    }
    let content = content;

    let (stream, tx, _seeks) = controlled_stream(None);
    let mut download = StreamDownload::from_stream(
        stream,
        TempStorageProvider::new(),
        Settings::default().prefetch_bytes(0),
    )
    .await
    .expect("create test stream");
    let seeker_handle = download.handle.clone();

    // 0..50 arrives; a forward jump takes the downloader to 150, and the stream ends
    // after the tail, so 50..150 is never downloaded.
    tx.send(Some(Bytes::copy_from_slice(&content[0..50])))
        .expect("send prefix chunk");
    timeout(Duration::from_secs(1), async {
        while download
            .handle
            .get_downloaded_at_position(0)
            .is_none_or(|range| range.end < 50)
        {
            yield_now().await;
        }
    })
    .await
    .expect("peer step timed out: prefix download");
    seeker_handle.seek_tx.try_send(150).expect("queue jump");
    tokio::time::sleep(Duration::from_millis(50)).await;
    tx.send(Some(Bytes::copy_from_slice(&content[150..200])))
        .expect("send tail chunk");
    tx.send(None).expect("end the stream");
    timeout(
        Duration::from_secs(1),
        download.handle().wait_for_completion(),
    )
    .await
    .expect("peer step timed out: stream completion");

    // The read over the hole must end at 50 with exactly the downloaded prefix, never the
    // hole's zeros or bytes from the disjoint tail.
    let mut buf = vec![0u8; 100];
    let read = timeout(Duration::from_secs(1), async {
        tokio::task::spawn_blocking(move || {
            let read = download.read(&mut buf);
            (read, buf)
        })
        .await
        .expect("reader task")
    })
    .await
    .expect("peer step timed out: read at eof with hole");
    let (result, buf) = read;
    let read = result.expect("read must succeed");
    assert_eq!(
        read, 50,
        "the read must stop at the hole, not return its zeros"
    );
    assert_eq!(
        buf[..50],
        content[0..50],
        "the read must return the downloaded prefix"
    );
}

/// #540: cancelling a download whose writer waits for ring-buffer space must finish the
/// task's cleanup without another read. On unpatched master the writer's inner
/// `wait_for_read` cannot observe the cancellation, so the download task never reaches
/// its cleanup: the stream never reports completion, and readers are never released by
/// it. The cancellation token the completion handle waits on fires on cancel even while
/// the task is still stuck, so the cleanup is observed through the stream completion it
/// signals.
///
/// Setup: a ring of 8 and a chunk of 24 bytes, which cannot fit in the ring at once.
/// Once the reader drains the first ringful the writer fills it again and stalls inside
/// its write loop with positions 16..24 of its chunk unwritten, because freeing a slot
/// needs a read, and the frozen consumer never reads again.
#[tokio::test]
async fn cancellation_finishes_a_writer_waiting_for_space() {
    use std::num::NonZeroUsize;

    let mut content = vec![0u8; 32];
    for (i, byte) in content.iter_mut().enumerate() {
        *byte = (i + 1) as u8;
    }
    let content = content;

    let (stream, tx, _seeks) = controlled_stream(Some(32));
    let mut download = StreamDownload::from_stream(
        stream,
        BoundedStorageProvider::new(MemoryStorageProvider, NonZeroUsize::new(8).expect("nonzero")),
        Settings::default().prefetch_bytes(0),
    )
    .await
    .expect("create test stream");
    let download_handle = download.handle.clone();
    let completion = download.handle();
    let cancel = download.cancellation_token();

    tx.send(Some(Bytes::copy_from_slice(&content[0..24])))
        .expect("send chunk larger than the ring");

    // The reader drains exactly the first ringful, then the consumer stops: no further
    // read can ever free a slot for the writer.
    let (finished, reader_finished) = oneshot::channel();
    let reader = thread::spawn(move || {
        let mut received = Vec::new();
        while received.len() < 8 {
            let mut buf = [0u8; 1];
            match download.read(&mut buf) {
                Ok(0) => break,
                Ok(read) => received.extend_from_slice(&buf[..read]),
                Err(e) => panic!("the first reads must succeed: {e}"),
            }
        }
        let _ = finished.send((received, download));
    });

    // Once the first ringful is drained the writer fills it again and stalls: positions
    // 16..24 of its chunk remain unwritten. The freeze check proves the writer is inside
    // its write loop waiting for a read, not waiting for the next chunk in the outer
    // select, which observes cancellation on unpatched master too.
    timeout(Duration::from_secs(2), async {
        loop {
            let end = download_handle
                .get_downloaded_at_position(0)
                .map_or(0, |range| range.end);
            if end >= 16 {
                break;
            }
            yield_now().await;
        }
    })
    .await
    .expect("peer step timed out: writer filling the ring ahead of the reader");
    // Let the writer settle into its wait for a read.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let end_at_cancel = download_handle
        .get_downloaded_at_position(0)
        .map_or(0, |range| range.end);
    assert!(
        end_at_cancel < 24,
        "the writer must still hold unwritten positions of its chunk at cancellation, \
         got end {end_at_cancel}"
    );

    cancel.cancel();

    timeout(Duration::from_secs(1), async {
        while !download_handle.is_stream_complete() {
            yield_now().await;
        }
    })
    .await
    .expect(
        "the download task must finish its cleanup after cancellation instead of waiting          for a read that can never happen",
    );
    timeout(Duration::from_secs(1), completion.wait_for_completion())
        .await
        .expect("peer step timed out: download completion");

    let (received, download) = timeout(Duration::from_secs(1), reader_finished)
        .await
        .expect("the draining reader must finish")
        .expect("reader result");
    reader.join().expect("reader thread");
    assert_eq!(received.len(), 8, "the reader drained the first ringful");
    drop(download);
}

/// Control for the same backpressure scenario without a cancellation: the second chunk
/// fills the ring exactly and the writer stalls, then reads that free space must resume
/// the writer, and the download must complete with the whole stream.
#[tokio::test]
async fn a_read_resumes_a_writer_waiting_for_space() {
    use std::num::NonZeroUsize;

    let mut first = vec![0u8; 32];
    for (i, byte) in first.iter_mut().enumerate() {
        *byte = (i + 1) as u8;
    }
    let mut tail = vec![0u8; 8];
    for (i, byte) in tail.iter_mut().enumerate() {
        *byte = (i + 33) as u8;
    }
    let mut content = first.clone();
    content.extend_from_slice(&tail);

    let (stream, tx, _seeks) = controlled_stream(Some(40));
    let mut download = StreamDownload::from_stream(
        stream,
        BoundedStorageProvider::new(MemoryStorageProvider, NonZeroUsize::new(8).expect("nonzero")),
        Settings::default().prefetch_bytes(0),
    )
    .await
    .expect("create test stream");
    let download_handle = download.handle.clone();
    let completion = download.handle();

    tx.send(Some(Bytes::copy_from_slice(&first)))
        .expect("send first chunk");

    // The reader consumes the whole stream one byte at a time.
    let content_len = content.len();
    let (finished, reader_finished) = oneshot::channel();
    let reader = thread::spawn(move || {
        let mut received = Vec::new();
        let mut buf = [0u8; 1];
        while received.len() < content_len {
            match download.read(&mut buf) {
                Ok(0) => break,
                Ok(read) => received.extend_from_slice(&buf[..read]),
                Err(e) => panic!("reads must succeed: {e}"),
            }
        }
        let _ = finished.send((received, download));
    });

    // Once the writer passes 16, the reader has drained the first ringful and the ring
    // holds exactly 16..24. The second chunk stalls the writer at 24: no read is possible
    // until 8 is written, and writing 8 needs a read. The reader's reads resume it.
    timeout(Duration::from_secs(2), async {
        loop {
            let end = download_handle
                .get_downloaded_at_position(0)
                .map_or(0, |range| range.end);
            if end >= 16 {
                break;
            }
            yield_now().await;
        }
    })
    .await
    .expect("peer step timed out: writer passing the first ringful");
    tx.send(Some(Bytes::copy_from_slice(&tail)))
        .expect("send second chunk");
    tx.send(None).expect("end the stream");

    let (received, download) = timeout(Duration::from_secs(2), reader_finished)
        .await
        .expect("peer step timed out: reads resuming the writer through the full ring")
        .expect("reader result");
    reader.join().expect("reader thread");
    assert_eq!(received, content, "the reads return the whole stream");
    timeout(Duration::from_secs(1), completion.wait_for_completion())
        .await
        .expect("peer step timed out: download completion");
    drop(download);
}

/// Bytes 1..=len, so that a read of a hole's zeros never matches them.
fn numbered(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i % 255 + 1) as u8).collect()
}

/// Waits until the downloader holds `0..end` in one run.
async fn wait_for_prefix(handle: &SourceHandle, end: u64) {
    timeout(Duration::from_secs(1), async {
        while handle
            .get_downloaded_at_position(0)
            .is_none_or(|range| range.end < end)
        {
            yield_now().await;
        }
    })
    .await
    .expect("peer step timed out: prefix download");
}

/// A seek leaves a hole in a stream of known length; at the stream's end the downloader goes
/// back for it, and only once it is filled is the download complete.
#[tokio::test]
async fn completion_waits_for_the_hole_a_seek_left() {
    let content = numbered(200);
    let (stream, tx, seeks) = controlled_stream(Some(200));
    let download = StreamDownload::from_stream(
        stream,
        TempStorageProvider::new(),
        Settings::default().prefetch_bytes(0),
    )
    .await
    .expect("create test stream");
    let completion = download.completion();

    tx.send(Some(Bytes::copy_from_slice(&content[0..50])))
        .expect("send prefix chunk");
    wait_for_prefix(&download.handle, 50).await;
    download.handle.seek_tx.try_send(150).expect("queue jump");
    tokio::time::sleep(Duration::from_millis(50)).await;
    tx.send(Some(Bytes::copy_from_slice(&content[150..200])))
        .expect("send tail chunk");
    tx.send(None).expect("end the tail");
    timeout(Duration::from_secs(1), async {
        while !seeks
            .lock()
            .expect("test operation")
            .contains(&(50, Some(150)))
        {
            yield_now().await;
        }
    })
    .await
    .expect("the downloader must go back for the hole");
    assert!(
        !completion.is_complete() && !completion.is_finished(),
        "the download is not complete while the hole is missing"
    );

    tx.send(Some(Bytes::copy_from_slice(&content[50..150])))
        .expect("send hole bytes");
    tx.send(None).expect("end the hole's range");
    let complete = timeout(Duration::from_secs(1), completion.wait())
        .await
        .expect("peer step timed out: completion");
    assert!(complete, "every byte was downloaded");
    drop(download);
    assert!(
        completion.is_complete(),
        "the completion outlives the stream it tells of"
    );
}

/// A stream of unknown length that ends with a hole a seek left is not complete: nothing
/// downloads the hole again.
#[tokio::test]
async fn completion_of_unknown_length_with_a_hole_is_incomplete() {
    let content = numbered(200);
    let (stream, tx, _seeks) = controlled_stream(None);
    let download = StreamDownload::from_stream(
        stream,
        TempStorageProvider::new(),
        Settings::default().prefetch_bytes(0),
    )
    .await
    .expect("create test stream");
    let completion = download.completion();

    tx.send(Some(Bytes::copy_from_slice(&content[0..50])))
        .expect("send prefix chunk");
    wait_for_prefix(&download.handle, 50).await;
    download.handle.seek_tx.try_send(150).expect("queue jump");
    tokio::time::sleep(Duration::from_millis(50)).await;
    tx.send(Some(Bytes::copy_from_slice(&content[150..200])))
        .expect("send tail chunk");
    tx.send(None).expect("end the stream");
    let complete = timeout(Duration::from_secs(1), completion.wait())
        .await
        .expect("peer step timed out: completion");
    assert!(!complete, "the hole at 50..150 was never downloaded");
}

/// A stream of unknown length downloaded from its start to its end is complete.
#[tokio::test]
async fn completion_of_unknown_length_in_one_run_is_complete() {
    let content = numbered(120);
    let (stream, tx, _seeks) = controlled_stream(None);
    let download = StreamDownload::from_stream(
        stream,
        TempStorageProvider::new(),
        Settings::default().prefetch_bytes(0),
    )
    .await
    .expect("create test stream");
    let completion = download.completion();
    tx.send(Some(Bytes::copy_from_slice(&content[0..60])))
        .expect("send first chunk");
    tx.send(Some(Bytes::copy_from_slice(&content[60..120])))
        .expect("send second chunk");
    tx.send(None).expect("end the stream");
    let complete = timeout(Duration::from_secs(1), completion.wait())
        .await
        .expect("peer step timed out: completion");
    assert!(complete, "the stream ended after all of its bytes");
}

/// A download cancelled half way, as when the player moves on to another track, is not
/// complete, and a stream dropped before its end cancels it the same way.
#[tokio::test]
async fn completion_of_a_cancelled_download_is_incomplete() {
    let content = numbered(200);
    let (stream, tx, _seeks) = controlled_stream(Some(200));
    let download = StreamDownload::from_stream(
        stream,
        TempStorageProvider::new(),
        Settings::default().prefetch_bytes(0),
    )
    .await
    .expect("create test stream");
    let completion = download.completion();
    tx.send(Some(Bytes::copy_from_slice(&content[0..50])))
        .expect("send prefix chunk");
    wait_for_prefix(&download.handle, 50).await;
    drop(download);
    let complete = timeout(Duration::from_secs(1), completion.wait())
        .await
        .expect("peer step timed out: completion");
    assert!(!complete, "a dropped stream stops downloading");
    assert!(completion.is_finished(), "the download ended");
}

/// A stream whose script the test sends: chunks, chunk errors and its end, with whether it can
/// seek, and every seek and reconnect it is asked for. With a gate, `on_finish` waits for a
/// permit of it, so the download task cannot end before the test lets it.
struct ScriptedStream {
    items: tokio::sync::mpsc::UnboundedReceiver<Option<io::Result<Bytes>>>,
    content_length: Option<u64>,
    seekable: bool,
    reconnects: Arc<std::sync::Mutex<Vec<u64>>>,
    finish_gate: Option<Arc<tokio::sync::Semaphore>>,
}

type Script = tokio::sync::mpsc::UnboundedSender<Option<io::Result<Bytes>>>;

fn scripted_stream(
    content_length: Option<u64>,
    seekable: bool,
) -> (ScriptedStream, Script, Arc<std::sync::Mutex<Vec<u64>>>) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let reconnects = Arc::new(std::sync::Mutex::new(Vec::new()));
    let stream = ScriptedStream {
        items: rx,
        content_length,
        seekable,
        reconnects: reconnects.clone(),
        finish_gate: None,
    };
    (stream, tx, reconnects)
}

impl Stream for ScriptedStream {
    type Item = io::Result<Bytes>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.get_mut().items.poll_recv(cx).map(Option::flatten)
    }
}

impl SourceStream for ScriptedStream {
    type Params = ();
    type StreamCreationError = Infallible;

    async fn create((): ()) -> Result<Self, Infallible> {
        unreachable!("tests build the stream themselves")
    }

    fn content_length(&self) -> Option<u64> {
        self.content_length
    }

    async fn seek_range(&mut self, _: u64, _: Option<u64>) -> io::Result<()> {
        Ok(())
    }

    async fn reconnect(&mut self, position: u64) -> io::Result<()> {
        self.reconnects
            .lock()
            .expect("test operation")
            .push(position);
        Ok(())
    }

    fn supports_seek(&self) -> bool {
        self.seekable
    }

    fn on_finish(
        &mut self,
        result: io::Result<()>,
        _outcome: StreamOutcome,
    ) -> impl Future<Output = io::Result<()>> + Send {
        let gate = self.finish_gate.clone();
        async move {
            if let Some(gate) = gate {
                gate.acquire().await.expect("the gate stays open").forget();
            }
            result
        }
    }
}

async fn scripted_download(
    stream: ScriptedStream,
    settings: Settings<ScriptedStream>,
) -> StreamDownload<TempStorageProvider> {
    StreamDownload::from_stream(stream, TempStorageProvider::new(), settings.prefetch_bytes(0))
        .await
        .expect("create test stream")
}

/// Waits for the end of the download and tells whether it left the whole content; once it is
/// finished, the answer does not change.
async fn complete_at_end(completion: &Completion) -> bool {
    let complete = timeout(Duration::from_secs(2), completion.wait())
        .await
        .expect("peer step timed out: completion");
    assert!(completion.is_finished());
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(completion.is_complete(), complete, "settled once finished");
    complete
}

/// A stream of unknown length whose body breaks off with an error and then ends looks like a
/// normal end to the downloader of a seekable stream, which skips the chunk: the bytes before
/// the error are all one run, yet the content is cut short.
#[tokio::test]
async fn completion_of_unknown_length_after_a_chunk_error_is_incomplete() {
    let content = numbered(120);
    let (stream, tx, _) = scripted_stream(None, true);
    let download = scripted_download(stream, Settings::default()).await;
    let completion = download.completion();
    tx.send(Some(Ok(Bytes::copy_from_slice(&content[0..60]))))
        .expect("send a chunk");
    tx.send(Some(Err(io::Error::other("connection reset"))))
        .expect("send the error");
    tx.send(None).expect("end the stream");
    assert!(!complete_at_end(&completion).await);
    assert!(!download.handle.is_failed(), "the player reads to the break as before");
}

/// The same with the error on the first chunk: nothing at all was downloaded.
#[tokio::test]
async fn completion_of_unknown_length_after_a_first_chunk_error_is_incomplete() {
    let (stream, tx, _) = scripted_stream(None, true);
    let download = scripted_download(stream, Settings::default()).await;
    let completion = download.completion();
    tx.send(Some(Err(io::Error::other("connection reset"))))
        .expect("send the error");
    tx.send(None).expect("end the stream");
    assert!(!complete_at_end(&completion).await);
}

/// A stream of unknown length that ends after a seek, as one past its end that finds nothing
/// there, may have left bytes before its end that nothing counts.
#[tokio::test]
async fn completion_of_unknown_length_after_a_seek_is_incomplete() {
    let content = numbered(120);
    let (stream, tx, _) = scripted_stream(None, true);
    let download = scripted_download(stream, Settings::default()).await;
    let completion = download.completion();
    tx.send(Some(Ok(Bytes::copy_from_slice(&content[0..60]))))
        .expect("send a chunk");
    wait_for_prefix(&download.handle, 60).await;
    download.handle.seek_tx.try_send(500).expect("queue a seek");
    tokio::time::sleep(Duration::from_millis(50)).await;
    tx.send(None).expect("nothing past the seek");
    assert!(!complete_at_end(&completion).await);
}

/// A stream of unknown length that stalled and was reconnected may have started again from its
/// start at the writer's position (a server without ranges).
#[tokio::test]
async fn completion_of_unknown_length_after_a_reconnect_is_incomplete() {
    let content = numbered(120);
    let (stream, tx, reconnects) = scripted_stream(None, true);
    let download = scripted_download(
        stream,
        Settings::default().retry_timeout(Duration::from_millis(30)),
    )
    .await;
    let completion = download.completion();
    tx.send(Some(Ok(Bytes::copy_from_slice(&content[0..60]))))
        .expect("send a chunk");
    timeout(Duration::from_secs(1), async {
        while reconnects.lock().expect("test operation").is_empty() {
            yield_now().await;
        }
    })
    .await
    .expect("the stalled stream must be reconnected");
    tx.send(Some(Ok(Bytes::copy_from_slice(&content[60..120]))))
        .expect("send the rest");
    tx.send(None).expect("end the stream");
    assert!(!complete_at_end(&completion).await);
}

/// A stream of known length that cannot seek and breaks off with an error fails: its missing
/// bytes cannot be fetched again.
#[tokio::test]
async fn completion_of_a_failed_download_is_incomplete() {
    let content = numbered(200);
    let (stream, tx, _) = scripted_stream(Some(200), false);
    let download = scripted_download(stream, Settings::default()).await;
    let completion = download.completion();
    tx.send(Some(Ok(Bytes::copy_from_slice(&content[0..50]))))
        .expect("send a chunk");
    tx.send(Some(Err(io::Error::other("connection reset"))))
        .expect("send the error");
    assert!(!complete_at_end(&completion).await);
    assert!(download.handle.is_failed());
}

/// A stream of known length that cannot seek and ends early is missing its tail.
#[tokio::test]
async fn completion_of_a_known_length_cut_short_is_incomplete() {
    let content = numbered(200);
    let (stream, tx, _) = scripted_stream(Some(200), false);
    let download = scripted_download(stream, Settings::default()).await;
    let completion = download.completion();
    tx.send(Some(Ok(Bytes::copy_from_slice(&content[0..150]))))
        .expect("send a chunk");
    tx.send(None).expect("end the stream early");
    assert!(!complete_at_end(&completion).await);
}

/// A download cancelled through its handle is not complete, and is finished only once the task
/// is gone: a cancel that races the natural end cannot report a whole download as lost.
#[tokio::test]
async fn completion_of_an_explicit_cancel_is_incomplete() {
    let content = numbered(200);
    let (stream, tx, _) = scripted_stream(Some(200), true);
    let download = scripted_download(stream, Settings::default()).await;
    let completion = download.completion();
    tx.send(Some(Ok(Bytes::copy_from_slice(&content[0..50]))))
        .expect("send a chunk");
    wait_for_prefix(&download.handle, 50).await;
    download.cancel_download();
    assert!(!complete_at_end(&completion).await);
}

/// A cancel, or the stream's drop, does not make the download finished while its task still
/// runs: only the task's end does, after it recorded how it ended.
#[tokio::test]
async fn completion_is_finished_only_once_the_task_is_gone() {
    for drop_stream in [false, true] {
        let content = numbered(200);
        let (mut stream, tx, _) = scripted_stream(Some(200), true);
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        stream.finish_gate = Some(Arc::clone(&gate));
        let download = scripted_download(stream, Settings::default()).await;
        let completion = download.completion();
        tx.send(Some(Ok(Bytes::copy_from_slice(&content[0..50]))))
            .expect("send a chunk");
        wait_for_prefix(&download.handle, 50).await;
        // Kept to the end of the iteration when only cancelled, so its drop cancels nothing.
        let _kept = if drop_stream {
            drop(download);
            None
        } else {
            download.cancel_download();
            Some(download)
        };
        // The task is held in `on_finish`: cancelled, not yet gone.
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!completion.is_finished(), "finished before the task ended");
        gate.add_permits(2);
        assert!(!complete_at_end(&completion).await);
    }
}

/// A stream of known length that skipped a chunk error is whole once the gap it left is fetched
/// again: the downloaded ranges tell, whatever interrupted it.
#[tokio::test]
async fn completion_of_known_length_after_a_chunk_error_refilled_is_complete() {
    let content = numbered(200);
    let (stream, tx, _) = scripted_stream(Some(200), true);
    let download = scripted_download(stream, Settings::default()).await;
    let completion = download.completion();
    tx.send(Some(Ok(Bytes::copy_from_slice(&content[0..50]))))
        .expect("send a chunk");
    tx.send(Some(Err(io::Error::other("connection reset"))))
        .expect("send the error");
    // The body ends after its error; the downloader asks for the gap again.
    tx.send(None).expect("end the body");
    tx.send(Some(Ok(Bytes::copy_from_slice(&content[50..200]))))
        .expect("send the gap");
    tx.send(None).expect("end the gap");
    assert!(complete_at_end(&completion).await);
}

/// A stream of known length that stalled and was reconnected is whole once its ranges cover it.
#[tokio::test]
async fn completion_of_known_length_after_a_reconnect_is_complete() {
    let content = numbered(200);
    let (stream, tx, reconnects) = scripted_stream(Some(200), true);
    let download = scripted_download(
        stream,
        Settings::default().retry_timeout(Duration::from_millis(30)),
    )
    .await;
    let completion = download.completion();
    tx.send(Some(Ok(Bytes::copy_from_slice(&content[0..60]))))
        .expect("send a chunk");
    timeout(Duration::from_secs(1), async {
        while reconnects.lock().expect("test operation").is_empty() {
            yield_now().await;
        }
    })
    .await
    .expect("the stalled stream must be reconnected");
    tx.send(Some(Ok(Bytes::copy_from_slice(&content[60..200]))))
        .expect("send the rest");
    tx.send(None).expect("end the stream");
    assert!(complete_at_end(&completion).await);
}

enum ReconnectOutcome {
    Fail(io::ErrorKind),
    Hang,
}

struct ReconnectTestStream {
    outcome: ReconnectOutcome,
}

impl Stream for ReconnectTestStream {
    type Item = io::Result<Bytes>;

    fn poll_next(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Poll::Pending
    }
}

impl SourceStream for ReconnectTestStream {
    type Params = ();
    type StreamCreationError = Infallible;

    async fn create((): ()) -> Result<Self, Infallible> {
        unreachable!("tests build the stream themselves")
    }

    fn content_length(&self) -> Option<u64> {
        Some(16)
    }

    async fn seek_range(&mut self, _: u64, _: Option<u64>) -> io::Result<()> {
        Ok(())
    }

    async fn reconnect(&mut self, _: u64) -> io::Result<()> {
        match self.outcome {
            ReconnectOutcome::Fail(kind) => Err(io::Error::new(kind, "reconnect rejected")),
            ReconnectOutcome::Hang => std::future::pending().await,
        }
    }

    fn supports_seek(&self) -> bool {
        true
    }
}

#[tokio::test]
async fn handle_reconnect_propagates_stream_reconnect_error() {
    let (_, writer) = MemoryStorageProvider
        .into_reader_writer(Some(16))
        .expect("create memory storage");
    let mut source = Source::new(
        writer,
        Some(16),
        Settings::default()
            .prefetch_bytes(0)
            .retry_timeout(Duration::from_millis(50)),
        CancellationToken::new(),
    );
    let mut stream = ReconnectTestStream {
        outcome: ReconnectOutcome::Fail(io::ErrorKind::PermissionDenied),
    };
    let err = source
        .handle_reconnect(&mut stream)
        .await
        .expect_err("reconnect error must be propagated");
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
}

#[tokio::test]
async fn handle_reconnect_errors_after_consecutive_timeout_cap() {
    let (_, writer) = MemoryStorageProvider
        .into_reader_writer(Some(16))
        .expect("create memory storage");
    let mut source = Source::new(
        writer,
        Some(16),
        Settings::default()
            .prefetch_bytes(0)
            .retry_timeout(Duration::from_millis(10)),
        CancellationToken::new(),
    );
    let mut stream = ReconnectTestStream {
        outcome: ReconnectOutcome::Hang,
    };
    for _ in 0..super::MAX_CONSECUTIVE_RECONNECT_TIMEOUTS - 1 {
        source
            .handle_reconnect(&mut stream)
            .await
            .expect("timeouts below cap retry");
    }
    let err = source
        .handle_reconnect(&mut stream)
        .await
        .expect_err("reaching timeout cap must fail");
    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
}
