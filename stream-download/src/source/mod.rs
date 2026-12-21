//! Provides the [`SourceStream`] trait which abstracts over the transport used to
//! stream remote content.

use std::convert::Infallible;
use std::error::Error;
use std::fmt::Debug;
use std::future;
use std::io::{self, SeekFrom};
use std::time::{Duration, Instant};

use bytes::{BufMut, Bytes, BytesMut};
use futures_util::{Future, Stream, StreamExt, TryStream};
use handle::{
    DownloadStatus, Downloaded, Interrupted, NotifyRead, PositionReached, RequestedPosition,
    SourceHandle,
};
use tokio::sync::mpsc;
use tokio::task::yield_now;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, instrument, trace, warn};

use crate::storage::StorageWriter;
use crate::{ProgressFn, ReconnectFn, Settings, StreamPhase, StreamState};

pub(crate) mod handle;

/// Enum representing the final outcome of the stream.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StreamOutcome {
    /// The stream completed naturally.
    Completed,
    /// The stream was cancelled by the user.
    CancelledByUser,
}

/// Represents a remote resource that can be streamed over the network. Streaming
/// over http is implemented via the [`HttpStream`](crate::http::HttpStream)
/// implementation if the `http` feature is enabled.
///
/// The implementation must also implement the
/// [Stream](https://docs.rs/futures/latest/futures/stream/trait.Stream.html) trait.
pub trait SourceStream:
    TryStream<Ok = Bytes>
    + Stream<Item = Result<Self::Ok, Self::Error>>
    + Unpin
    + Send
    + Sync
    + Sized
    + 'static
{
    /// Parameters used to create the remote resource.
    type Params: Send;

    /// Error type thrown when creating the stream.
    type StreamCreationError: DecodeError + Send;

    /// Creates an instance of the stream.
    fn create(
        params: Self::Params,
    ) -> impl Future<Output = Result<Self, Self::StreamCreationError>> + Send;

    /// Returns the size of the remote resource in bytes. The result should be `None`
    /// if the stream is infinite or doesn't have a known length.
    fn content_length(&self) -> Option<u64>;

    /// Seeks to a specific position in the stream. This method is only called if the
    /// requested range has not been downloaded, so this method should jump to the
    /// requested position in the stream as quickly as possible.
    ///
    /// The start value should be inclusive and the end value should be exclusive.
    fn seek_range(
        &mut self,
        start: u64,
        end: Option<u64>,
    ) -> impl Future<Output = io::Result<()>> + Send;

    /// Attempts to reconnect to the server when a failure occurs.
    fn reconnect(&mut self, current_position: u64) -> impl Future<Output = io::Result<()>> + Send;

    /// Returns whether seeking is supported in the stream.
    /// If this method returns `false`, [`SourceStream::seek_range`] will never be invoked.
    fn supports_seek(&self) -> bool;

    /// Called when the stream finishes downloading
    ///
    /// If the download is cancelled while the future this returns for a successful `result` is
    /// still pending, the future is dropped and `on_finish` is called again with the cancellation.
    fn on_finish(
        &mut self,
        result: io::Result<()>,
        #[expect(unused)] outcome: StreamOutcome,
    ) -> impl Future<Output = io::Result<()>> + Send {
        future::ready(result)
    }
}

/// Trait for decoding extra error information asynchronously.
pub trait DecodeError: Error + Send + Sized {
    /// Decodes extra error information.
    fn decode_error(self) -> impl Future<Output = String> + Send {
        future::ready(self.to_string())
    }
}

impl DecodeError for Infallible {
    async fn decode_error(self) -> String {
        // This will never get called since it's infallible
        String::new()
    }
}

const MAX_CONSECUTIVE_RECONNECT_TIMEOUTS: u32 = 3;
const MAX_CONSECUTIVE_CHUNK_ERRORS: u32 = 3;

#[derive(PartialEq, Eq)]
enum DownloadAction {
    Continue,
    Complete,
}

pub(crate) struct Source<S: SourceStream, W: StorageWriter> {
    writer: W,
    downloaded: Downloaded,
    download_status: DownloadStatus,
    requested_position: RequestedPosition,
    position_reached: PositionReached,
    notify_read: NotifyRead,
    content_length: Option<u64>,
    seek_tx: mpsc::Sender<u64>,
    seek_rx: mpsc::Receiver<u64>,
    prefetch_bytes: u64,
    batch_write_size: usize,
    retry_timeout: Duration,
    on_progress: Option<ProgressFn<S>>,
    on_reconnect: Option<ReconnectFn<S>>,
    prefetch_complete: bool,
    prefetch_start_position: u64,
    remaining_bytes: Option<Bytes>,
    cancellation_token: CancellationToken,
    finished: bool,
    interrupted: Interrupted,
    consecutive_reconnect_timeouts: u32,
    consecutive_chunk_errors: u32,
}

impl<S, W> Source<S, W>
where
    S: SourceStream<Error: Debug>,
    W: StorageWriter,
{
    pub(crate) fn new(
        writer: W,
        content_length: Option<u64>,
        settings: Settings<S>,
        cancellation_token: CancellationToken,
    ) -> Self {
        // buffer size of 1 is fine here because we wait for the position to update after we send
        // each request
        let (seek_tx, seek_rx) = mpsc::channel(1);
        Self {
            writer,
            downloaded: Downloaded::default(),
            download_status: DownloadStatus::default(),
            requested_position: RequestedPosition::default(),
            position_reached: PositionReached::default(),
            notify_read: NotifyRead::default(),
            seek_tx,
            seek_rx,
            content_length,
            prefetch_complete: settings.prefetch_bytes == 0,
            prefetch_bytes: settings.prefetch_bytes,
            batch_write_size: settings.batch_write_size,
            retry_timeout: settings.retry_timeout,
            on_progress: settings.on_progress,
            on_reconnect: settings.on_reconnect,
            prefetch_start_position: 0,
            remaining_bytes: None,
            cancellation_token,
            finished: false,
            interrupted: Interrupted::default(),
            consecutive_reconnect_timeouts: 0,
            consecutive_chunk_errors: 0,
        }
    }

    #[instrument(skip_all)]
    pub(crate) async fn download(&mut self, mut stream: S) {
        let res = self.download_inner(&mut stream).await;
        let (res, mut stream_res) = match res {
            Ok(StreamOutcome::Completed) => (Ok(()), StreamOutcome::Completed),
            Ok(StreamOutcome::CancelledByUser) => {
                (Err(cancelled_by_user()), StreamOutcome::CancelledByUser)
            }
            Err(e) => {
                // A cancel while the writer waits for ring-buffer space surfaces as the
                // writer's error, so the outcome is read from the token, not the error.
                if self.cancellation_token.is_cancelled() {
                    (Err(e), StreamOutcome::CancelledByUser)
                } else {
                    (Err(e), StreamOutcome::Completed)
                }
            }
        };
        let res = if res.is_ok() {
            // `on_finish` can wait, for a command to exit, and readers wait for it. A cancel
            // during that wait finishes the stream as cancelled, like a cancel during the
            // download. `biased` lets an `on_finish` that is already done win.
            let finished = tokio::select! {
                biased;
                res = stream.on_finish(res, stream_res) => Some(res),
                () = self.cancellation_token.cancelled() => None,
            };
            match finished {
                Some(res) => res,
                None => {
                    stream_res = StreamOutcome::CancelledByUser;
                    stream.on_finish(Err(cancelled_by_user()), stream_res).await
                }
            }
        } else {
            stream.on_finish(res, stream_res).await
        };
        if let Err(e) = res {
            if stream_res == StreamOutcome::Completed {
                error!("download failed: {e:?}");
            }
            self.download_status.set_failed_with(e);
        }
        self.signal_download_complete();
        self.finished = true;
    }

    async fn download_inner(&mut self, stream: &mut S) -> io::Result<StreamOutcome> {
        debug!("starting file download");
        let download_start = std::time::Instant::now();

        loop {
            // Some streams may get stuck if the connection has a hiccup while waiting for the next
            // chunk. Forcing the client to abort and retry may help in these cases.
            let next_chunk = timeout(self.retry_timeout, stream.next());
            tokio::select! {
                position = self.seek_rx.recv() => {
                    // seek_tx can't be dropped here since we keep a reference in this struct
                    self.handle_seek(stream, position.expect("seek_tx dropped")).await?;
                },
                bytes = next_chunk => {
                    let Ok(bytes) = bytes else {
                        self.handle_reconnect(stream).await?;
                        continue;
                    };
                    if self
                        .handle_bytes(stream, bytes, download_start)
                        .await?
                        == DownloadAction::Complete
                    {
                        debug!(
                            download_duration = format!("{:?}", download_start.elapsed()),
                            "stream finished downloading"
                        );
                        break;
                    }
                }
                () = self.cancellation_token.cancelled() => {
                    debug!("received cancellation request, stopping download task");
                    return Ok(StreamOutcome::CancelledByUser);
                }
            };
        }
        self.report_download_complete(stream, download_start)?;
        Ok(StreamOutcome::Completed)
    }

    async fn handle_seek(&mut self, stream: &mut S, position: u64) -> io::Result<()> {
        // The reader can queue a seek just before the writer publishes its range.
        // EOF also has no bytes to download, even while the source is still active.
        if self.content_length == Some(position) || self.downloaded.get(position).is_some() {
            if let Some((start, end)) = self.requested_position.get_range()
                && start == position
                && end == position
            {
                self.requested_position.clear(start, end);
                self.position_reached.notify_position_reached();
            }
            return Ok(());
        }
        if self.should_seek(stream, position)? {
            debug!("seek position not yet downloaded");
            let current_stream_position = self.writer.stream_position()?;
            if self.prefetch_complete {
                debug!("re-starting prefetch");
                self.prefetch_start_position = position;
                self.prefetch_complete = self.prefetch_bytes == 0;
            } else {
                debug!("seeking during prefetch, ending prefetch early");
                self.downloaded
                    .add(self.prefetch_start_position..current_stream_position);
                self.prefetch_complete = true;
            }
            if let Some(content_length) = self.content_length {
                // Get the minimum possible start position to ensure we capture the entire range
                let min_start_position = current_stream_position.min(position);
                debug!(
                    start = min_start_position,
                    end = content_length,
                    "checking for seek range",
                );
                if let Some(gap) = self.downloaded.next_gap(min_start_position..content_length) {
                    // Gap start may be too low if we're seeking forward, so check it against the
                    // position
                    let seek_start = gap.start.max(position);
                    debug!(seek_start, seek_end = gap.end, "requesting seek range");
                    self.seek(stream, seek_start, Some(gap.end)).await?;
                }
            } else {
                self.seek(stream, position, None).await?;
            }
        }
        Ok(())
    }

    async fn handle_reconnect(&mut self, stream: &mut S) -> io::Result<()> {
        warn!("timed out reading next chunk, retrying");
        self.interrupted.set();
        let pos = self.writer.stream_position()?;
        // We already know there's a network issue if we're attempting a reconnect.
        // A retry policy on the client may cause an exponential backoff to be triggered here, so
        // we'll cap the reconnect time to prevent additional delays between reconnect attempts.
        match tokio::time::timeout(self.retry_timeout, stream.reconnect(pos)).await {
            Ok(Ok(())) => {
                self.consecutive_reconnect_timeouts = 0;
                if let Some(on_reconnect) = &mut self.on_reconnect {
                    on_reconnect(stream, &self.cancellation_token);
                }
                Ok(())
            }
            Ok(Err(e)) => {
                warn!("error attempting to reconnect: {e:?}");
                Err(e)
            }
            Err(elapsed) => {
                self.consecutive_reconnect_timeouts += 1;
                warn!(
                    attempt = self.consecutive_reconnect_timeouts,
                    "timed out attempting to reconnect: {elapsed:?}"
                );
                if self.consecutive_reconnect_timeouts >= MAX_CONSECUTIVE_RECONNECT_TIMEOUTS {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "timed out attempting to reconnect",
                    ));
                }
                Ok(())
            }
        }
    }

    async fn handle_prefetch(
        &mut self,
        stream: &mut S,
        bytes: Option<Bytes>,
        start_position: u64,
        download_start: Instant,
    ) -> io::Result<DownloadAction> {
        let Some(bytes) = bytes else {
            self.prefetch_complete = true;
            debug!("file shorter than prefetch length, download finished");
            self.writer.flush()?;
            let position = self.writer.stream_position()?;
            self.downloaded.add(start_position..position);

            return self.finish_or_find_next_gap(stream).await;
        };
        let written = self.write_batched(&bytes).await?;
        self.writer.flush()?;

        let stream_position = self.writer.stream_position()?;
        let partial_write = written < bytes.len();

        // End prefetch early if we weren't able to write the entire contents
        if partial_write {
            debug!(
                written,
                bytes_len = bytes.len(),
                "failed to write all during prefetch"
            );
            self.remaining_bytes = Some(bytes.slice(written..));
        }
        if (stream_position >= start_position + self.prefetch_bytes) || partial_write {
            self.downloaded.add(start_position..stream_position);
            debug!("prefetch complete");
            self.prefetch_complete = true;
        }

        self.report_prefetch_progress(stream, stream_position, download_start, written);
        Ok(DownloadAction::Continue)
    }

    async fn finish_or_find_next_gap(&mut self, stream: &mut S) -> io::Result<DownloadAction> {
        if stream.supports_seek()
            && let Some(content_length) = self.content_length
        {
            let gap = self.downloaded.next_gap(0..content_length);
            if let Some(gap) = gap {
                debug!(
                    missing = format!("{gap:?}"),
                    "downloading missing stream chunk"
                );
                self.seek(stream, gap.start, Some(gap.end)).await?;
                return Ok(DownloadAction::Continue);
            }
        }
        // `download` signals completion after `SourceStream::on_finish`, which can still fail it.
        self.writer.flush()?;
        Ok(DownloadAction::Complete)
    }

    async fn write_batched(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut written = 0;
        while written < bytes.len() {
            let write_size = self.batch_write_size.min(bytes.len() - written);
            let batch_written = self.writer.write(&bytes[written..written + write_size])?;
            if batch_written == 0 {
                return Ok(written);
            }
            written += batch_written;
            if written >= bytes.len() {
                break;
            }
            // yield between writes to ensure we don't spend too long on writes
            // without an await point
            yield_now().await;
        }
        Ok(written)
    }

    async fn handle_bytes(
        &mut self,
        stream: &mut S,
        bytes: Option<Result<Bytes, S::Error>>,
        download_start: Instant,
    ) -> io::Result<DownloadAction> {
        let bytes = match bytes.transpose() {
            Ok(bytes) => {
                if bytes.is_some() {
                    self.consecutive_reconnect_timeouts = 0;
                }
                self.consecutive_chunk_errors = 0;
                bytes
            }
            Err(e) => {
                error!("Error fetching chunk from stream: {e:?}");
                // The chunk is lost: only the gaps of a known length can tell.
                self.interrupted.set();
                self.consecutive_chunk_errors += 1;
                if !stream.supports_seek()
                    || self.consecutive_chunk_errors >= MAX_CONSECUTIVE_CHUNK_ERRORS
                {
                    // Without seeking, the chunk cannot be fetched again, and the end of the
                    // stream would otherwise look like a normal finish.
                    return Err(io::Error::other(format!(
                        "error fetching chunk from stream: {e:?}"
                    )));
                }
                return Ok(DownloadAction::Continue);
            }
        };

        if !self.prefetch_complete {
            return self
                .handle_prefetch(stream, bytes, self.prefetch_start_position, download_start)
                .await;
        }

        let bytes = match (self.remaining_bytes.take(), bytes) {
            (Some(remaining), Some(bytes)) => {
                let mut combined = BytesMut::new();
                combined.put(remaining);
                combined.put(bytes);
                combined.freeze()
            }
            (Some(remaining), None) => remaining,
            (None, Some(bytes)) => bytes,
            (None, None) => {
                return self.finish_or_find_next_gap(stream).await;
            }
        };
        let bytes_len = bytes.len();
        let new_position = self.write(bytes).await?;
        self.report_downloading_progress(stream, new_position, download_start, bytes_len)?;

        Ok(DownloadAction::Continue)
    }

    async fn write(&mut self, bytes: Bytes) -> io::Result<u64> {
        let mut written = 0;
        let position = self.writer.stream_position()?;
        let mut new_position = position;
        // Keep writing until we process the whole buffer.
        // If the reader is falling behind, this may take several attempts.
        while written < bytes.len() {
            self.notify_read.request();
            let new_written = self.write_batched(&bytes[written..]).await?;
            trace!(written, new_written, len = bytes.len(), "wrote data");

            if new_written > 0 {
                self.writer.flush()?;
                written += new_written;
                new_position += new_written as u64;
            }
            if new_position > position {
                self.downloaded.add(position..new_position);
            }

            if let Some((start, end)) = self.requested_position.get_range() {
                debug!(
                    requested_position = end,
                    current_position = new_position,
                    "received requested position"
                );

                // The reader is woken once the whole range it asked for is in storage,
                // not when the writer passes its end: a disjoint write past the end must
                // not wake it over an unfilled hole, and a write filling the hole wakes it
                // even when the write ends before the requested position.
                if self.downloaded.contiguous_end(start) >= end {
                    debug!("notifying position reached");
                    self.requested_position.clear(start, end);
                    self.position_reached.notify_position_reached();
                }
            }
            if new_written == 0 {
                // We're not able to write any data, so we need to wait for space to be
                // available. This wait is inside the write loop the outer select drives,
                // so a cancellation while the ring is full must be observed here too:
                // without it the download task stays pending until the next read.
                debug!("waiting for next read");
                tokio::select! {
                    () = self.cancellation_token.cancelled() => {
                        debug!("received cancellation request while waiting for space");
                        return Err(cancelled_by_user());
                    }
                    () = self.notify_read.wait_for_read() => {}
                }
                debug!("read finished");
            }

            trace!(
                previous_position = position,
                new_position,
                chunk_size = bytes.len(),
                "received response chunk"
            );
        }
        Ok(new_position)
    }

    fn should_seek(&mut self, stream: &S, position: u64) -> io::Result<bool> {
        if !stream.supports_seek() {
            warn!("Attempting to seek, but it's unsupported. Waiting for stream to catch up.");
            return Ok(false);
        }
        Ok(if let Some(range) = self.downloaded.get(position) {
            !range.contains(&self.writer.stream_position()?)
        } else {
            true
        })
    }

    async fn seek(&mut self, stream: &mut S, start: u64, end: Option<u64>) -> io::Result<()> {
        self.interrupted.set();
        stream.seek_range(start, end).await?;
        self.writer.seek(SeekFrom::Start(start))?;
        Ok(())
    }

    fn signal_download_complete(&self) {
        self.position_reached.notify_stream_done();
    }

    fn report_progress(&mut self, stream: &S, info: StreamState) {
        if let Some(on_progress) = self.on_progress.as_mut() {
            on_progress(stream, info, &self.cancellation_token);
        }
    }

    fn report_prefetch_progress(
        &mut self,
        stream: &S,
        stream_position: u64,
        download_start: Instant,
        chunk_size: usize,
    ) {
        self.report_progress(
            stream,
            StreamState {
                current_position: stream_position,
                current_chunk: (0..stream_position),
                elapsed: download_start.elapsed(),
                phase: StreamPhase::Prefetching {
                    target: self.prefetch_bytes,
                    chunk_size,
                },
            },
        );
    }

    fn report_downloading_progress(
        &mut self,
        stream: &S,
        new_position: u64,
        download_start: Instant,
        chunk_size: usize,
    ) -> io::Result<()> {
        if self.on_progress.is_none() || new_position == 0 {
            return Ok(());
        }
        let pos = self.writer.stream_position()?;
        self.report_progress(
            stream,
            StreamState {
                current_position: pos,
                current_chunk: self
                    .downloaded
                    .get(new_position - 1)
                    .unwrap_or_default(),
                elapsed: download_start.elapsed(),
                phase: StreamPhase::Downloading { chunk_size },
            },
        );
        Ok(())
    }

    fn report_download_complete(&mut self, stream: &S, download_start: Instant) -> io::Result<()> {
        let pos = self.writer.stream_position()?;
        self.report_progress(
            stream,
            StreamState {
                current_position: pos,
                elapsed: download_start.elapsed(),
                // ensure no subtraction overflow
                current_chunk: self.downloaded.get(pos.max(1) - 1).unwrap_or_default(),
                phase: StreamPhase::Complete,
            },
        );
        Ok(())
    }

    pub(crate) fn source_handle(&self) -> SourceHandle {
        SourceHandle {
            downloaded: self.downloaded.clone(),
            download_status: self.download_status.clone(),
            requested_position: self.requested_position.clone(),
            notify_read: self.notify_read.clone(),
            position_reached: self.position_reached.clone(),
            seek_tx: self.seek_tx.clone(),
            content_length: self.content_length,
            interrupted: self.interrupted.clone(),
        }
    }
}

/// The error a stream that the user cancelled finishes with.
fn cancelled_by_user() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "stream cancelled by user")
}

impl<S: SourceStream, W: StorageWriter> Drop for Source<S, W> {
    fn drop(&mut self) {
        if !self.finished {
            self.download_status.set_failed();
        }
        self.position_reached.notify_stream_done();
    }
}

#[cfg(test)]
mod lifecycle_tests;

#[cfg(test)]
mod tests {
    use std::convert::Infallible;
    use std::io::Cursor;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    use bytes::Bytes;
    use futures_util::Stream;

    use super::*;

    struct TestStream;

    impl Stream for TestStream {
        type Item = io::Result<Bytes>;

        fn poll_next(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            Poll::Ready(None)
        }
    }

    impl SourceStream for TestStream {
        type Params = ();
        type StreamCreationError = Infallible;

        async fn create(_params: Self::Params) -> Result<Self, Self::StreamCreationError> {
            Ok(Self)
        }

        fn content_length(&self) -> Option<u64> {
            None
        }

        async fn seek_range(&mut self, _start: u64, _end: Option<u64>) -> io::Result<()> {
            Ok(())
        }

        async fn reconnect(&mut self, _current_position: u64) -> io::Result<()> {
            Ok(())
        }

        fn supports_seek(&self) -> bool {
            false
        }

        async fn on_finish(
            &mut self,
            result: io::Result<()>,
            _outcome: StreamOutcome,
        ) -> io::Result<()> {
            result
        }
    }

    #[test]
    fn report_downloading_progress_at_zero_does_not_panic() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let called = Arc::new(AtomicBool::new(false));
        let called_clone = called.clone();
        let settings = Settings::default().on_progress(move |_, _, _| {
            called_clone.store(true, Ordering::Relaxed);
        });
        let mut source = Source::new(
            Cursor::new(Vec::<u8>::new()),
            None,
            settings,
            CancellationToken::new(),
        );
        source
            .report_downloading_progress(&TestStream, 0, Instant::now(), 0)
            .expect("zero position progress should not fail");
        assert!(!called.load(Ordering::Relaxed));
    }
}
