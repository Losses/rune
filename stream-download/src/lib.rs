#![deny(missing_docs)]
#![forbid(clippy::unwrap_used)]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc = include_str!("../README.md")]

use std::fmt::Debug;
use std::future::{self, Future};
use std::io::{self, Read, Seek, SeekFrom};

use educe::Educe;
pub use settings::*;
use source::handle::SourceHandle;
use source::{DecodeError, Source, SourceStream};
use storage::StorageProvider;
use tokio_util::sync::CancellationToken;
use tracing::{debug, instrument, trace};

#[cfg(feature = "async-read")]
pub mod async_read;
#[cfg(feature = "http")]
pub mod http;
#[cfg(feature = "process")]
pub mod process;
#[cfg(feature = "registry")]
pub mod registry;
mod settings;
pub mod source;
pub mod storage;

/// A handle that can be usd to interact with the stream remotely.
#[derive(Debug, Clone)]
pub struct StreamHandle {
    finished: CancellationToken,
}

impl StreamHandle {
    /// Wait for the stream download task to complete.
    ///
    /// This method can be useful when using a [`ProcessStream`][process::ProcessStream] if you want
    /// to ensure the subprocess has exited cleanly before continuing.
    pub async fn wait_for_completion(self) {
        self.finished.cancelled().await;
    }
}

/// Whether a stream's download ended with every byte of the content, for a reader other than
/// the stream's own that wants the whole content once it is there (see
/// [`StreamDownload::completion`]). It does not keep the download going.
#[derive(Debug, Clone)]
pub struct Completion {
    handle: SourceHandle,
    /// Cancelled by the download task itself once it is gone, after it recorded how it ended;
    /// not by a cancel, which the task may still be finishing.
    done: CancellationToken,
}

impl Completion {
    /// Whether the download ended and has every byte: it did not fail and was not cancelled,
    /// and no byte is missing. With a known length the downloaded ranges cover the content; a
    /// stream of unknown length must also have run from its start to its end without a chunk
    /// error, reconnect or seek, since nothing else tells whether its end is the content's.
    pub fn is_complete(&self) -> bool {
        self.handle.is_stream_complete()
            && !self.handle.is_failed()
            && self.handle.has_all_content()
    }

    /// Whether the download task is gone, however it ended. Once it is, what
    /// [`Self::is_complete`] says no longer changes: read this first, then that.
    pub fn is_finished(&self) -> bool {
        self.done.is_cancelled()
    }

    /// Wait until the download task is gone, however it ended, and tell whether it left the
    /// whole content (see [`Self::is_complete`]).
    pub async fn wait(&self) -> bool {
        self.done.cancelled().await;
        self.is_complete()
    }
}

/// Represents content streamed from a remote source.
/// This struct implements [read](https://doc.rust-lang.org/stable/std/io/trait.Read.html)
/// and [seek](https://doc.rust-lang.org/stable/std/io/trait.Seek.html)
/// so it can be used as a generic source for libraries and applications that operate on these
/// traits. On creation, an async task is spawned that will immediately start to download the remote
/// content.
///
/// Any read attempts that request part of the stream that hasn't been downloaded yet will block
/// until the requested portion is reached. Any seek attempts that meet the same criteria will
/// result in additional request to restart the stream download from the seek point.
///
/// If the stream download hasn't completed when this struct is dropped, the task will be cancelled.
///
/// If the stream stalls for any reason, the download task will attempt to automatically reconnect.
/// This reconnect interval can be controlled via [`Settings::retry_timeout`].
/// Server-side failures are not automatically handled and should be retried by the supplied
/// [`SourceStream`] implementation if desired.
#[derive(Debug)]
pub struct StreamDownload<P: StorageProvider> {
    output_reader: P::Reader,
    handle: SourceHandle,
    download_task_cancellation_token: CancellationToken,
    /// Cancelled once the download task is gone (see [`Completion`]).
    download_task_done: CancellationToken,
    cancel_on_drop: bool,
    content_length: Option<u64>,
    storage_capacity: Option<usize>,
}

impl<P: StorageProvider> StreamDownload<P> {
    #[cfg(feature = "reqwest")]
    /// Creates a new [`StreamDownload`] that accesses an HTTP resource at the given URL.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use std::error::Error;
    /// use std::io::{self, Read};
    /// use std::result::Result;
    ///
    /// use stream_download::source::DecodeError;
    /// use stream_download::storage::temp::TempStorageProvider;
    /// use stream_download::{Settings, StreamDownload};
    ///
    /// #[tokio::main]
    /// async fn main() -> Result<(), Box<dyn Error>> {
    ///     let mut reader = match StreamDownload::new_http(
    ///         "https://some-cool-url.com/some-file.mp3".parse()?,
    ///         TempStorageProvider::default(),
    ///         Settings::default(),
    ///     )
    ///     .await
    ///     {
    ///         Ok(reader) => reader,
    ///         Err(e) => return Err(e.decode_error().await)?,
    ///     };
    ///
    ///     tokio::task::spawn_blocking(move || {
    ///         let mut buf = Vec::new();
    ///         reader.read_to_end(&mut buf)?;
    ///         Ok::<_, io::Error>(())
    ///     })
    ///     .await??;
    ///     Ok(())
    /// }
    /// ```
    pub async fn new_http(
        url: ::reqwest::Url,
        storage_provider: P,
        settings: Settings<http::HttpStream<::reqwest::Client>>,
    ) -> Result<Self, StreamInitializationError<http::HttpStream<::reqwest::Client>>> {
        Self::new(url, storage_provider, settings).await
    }

    /// Creates a new [`StreamDownload`] that accesses an HTTP resource at the given URL.
    /// It uses the [`reqwest_middleware::ClientWithMiddleware`] client instead of the default
    /// [`reqwest`] client. Any global middleware set by [`Settings::add_default_middleware`] will
    /// be automatically applied.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use std::error::Error;
    /// use std::io::{self, Read};
    /// use std::result::Result;
    ///
    /// use reqwest_retry::RetryTransientMiddleware;
    /// use reqwest_retry::policies::ExponentialBackoff;
    /// use stream_download::source::DecodeError;
    /// use stream_download::storage::temp::TempStorageProvider;
    /// use stream_download::{Settings, StreamDownload};
    ///
    /// #[tokio::main]
    /// async fn main() -> Result<(), Box<dyn Error>> {
    ///     let retry_policy = ExponentialBackoff::builder().build_with_max_retries(3);
    ///     Settings::add_default_middleware(RetryTransientMiddleware::new_with_policy(retry_policy));
    ///
    ///     let mut reader = match StreamDownload::new_http_with_middleware(
    ///         "https://some-cool-url.com/some-file.mp3".parse()?,
    ///         TempStorageProvider::default(),
    ///         Settings::default(),
    ///     )
    ///     .await
    ///     {
    ///         Ok(reader) => reader,
    ///         Err(e) => return Err(e.decode_error().await)?,
    ///     };
    ///
    ///     tokio::task::spawn_blocking(move || {
    ///         let mut buf = Vec::new();
    ///         reader.read_to_end(&mut buf)?;
    ///         Ok::<_, io::Error>(())
    ///     })
    ///     .await??;
    ///     Ok(())
    /// }
    /// ```
    #[cfg(feature = "reqwest-middleware")]
    pub async fn new_http_with_middleware(
        url: ::reqwest::Url,
        storage_provider: P,
        settings: Settings<http::HttpStream<::reqwest_middleware::ClientWithMiddleware>>,
    ) -> Result<
        Self,
        StreamInitializationError<http::HttpStream<::reqwest_middleware::ClientWithMiddleware>>,
    > {
        Self::new(url, storage_provider, settings).await
    }

    /// Creates a new [`StreamDownload`] that uses an [`AsyncRead`][tokio::io::AsyncRead] resource.
    ///
    /// # Example reading from `stdin`
    ///
    /// ```no_run
    /// use std::error::Error;
    /// use std::io::{self, Read};
    /// use std::result::Result;
    ///
    /// use stream_download::async_read::AsyncReadStreamParams;
    /// use stream_download::storage::temp::TempStorageProvider;
    /// use stream_download::{Settings, StreamDownload};
    ///
    /// #[tokio::main]
    /// async fn main() -> Result<(), Box<dyn Error>> {
    ///     let mut reader = StreamDownload::new_async_read(
    ///         AsyncReadStreamParams::new(tokio::io::stdin()),
    ///         TempStorageProvider::new(),
    ///         Settings::default(),
    ///     )
    ///     .await?;
    ///
    ///     tokio::task::spawn_blocking(move || {
    ///         let mut buf = Vec::new();
    ///         reader.read_to_end(&mut buf)?;
    ///         Ok::<_, io::Error>(())
    ///     })
    ///     .await??;
    ///     Ok(())
    /// }
    /// ```
    #[cfg(feature = "async-read")]
    pub async fn new_async_read<T>(
        params: async_read::AsyncReadStreamParams<T>,
        storage_provider: P,
        settings: Settings<async_read::AsyncReadStream<T>>,
    ) -> Result<Self, StreamInitializationError<async_read::AsyncReadStream<T>>>
    where
        T: tokio::io::AsyncRead + Send + Sync + Unpin + 'static,
    {
        Self::new(params, storage_provider, settings).await
    }

    /// Creates a new [`StreamDownload`] that uses a [`Command`][process::Command] as input.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use std::error::Error;
    /// use std::io::{self, Read};
    /// use std::result::Result;
    ///
    /// use stream_download::process::{Command, ProcessStreamParams};
    /// use stream_download::storage::temp::TempStorageProvider;
    /// use stream_download::{Settings, StreamDownload};
    ///
    /// #[tokio::main]
    /// async fn main() -> Result<(), Box<dyn Error>> {
    ///     let mut reader = StreamDownload::new_process(
    ///         ProcessStreamParams::new(Command::new("cat").args(["./assets/music.mp3"]))?,
    ///         TempStorageProvider::new(),
    ///         Settings::default(),
    ///     )
    ///     .await?;
    ///
    ///     tokio::task::spawn_blocking(move || {
    ///         let mut buf = Vec::new();
    ///         reader.read_to_end(&mut buf)?;
    ///         Ok::<_, io::Error>(())
    ///     })
    ///     .await??;
    ///     Ok(())
    /// }
    /// ```
    #[cfg(feature = "process")]
    pub async fn new_process(
        params: process::ProcessStreamParams,
        storage_provider: P,
        settings: Settings<process::ProcessStream>,
    ) -> Result<Self, StreamInitializationError<process::ProcessStream>> {
        Self::new(params, storage_provider, settings).await
    }

    /// Creates a new [`StreamDownload`] that accesses a remote resource at the given URL.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use std::error::Error;
    /// use std::io::{self, Read};
    /// use std::result::Result;
    ///
    /// use reqwest::Client;
    /// use stream_download::http::HttpStream;
    /// use stream_download::storage::temp::TempStorageProvider;
    /// use stream_download::{Settings, StreamDownload};
    ///
    /// use crate::stream_download::source::DecodeError;
    ///
    /// #[tokio::main]
    /// async fn main() -> Result<(), Box<dyn Error>> {
    ///     let mut reader = match StreamDownload::new::<HttpStream<Client>>(
    ///         "https://some-cool-url.com/some-file.mp3".parse()?,
    ///         TempStorageProvider::default(),
    ///         Settings::default(),
    ///     )
    ///     .await
    ///     {
    ///         Ok(reader) => reader,
    ///         Err(e) => return Err(e.decode_error().await)?,
    ///     };
    ///
    ///     tokio::task::spawn_blocking(move || {
    ///         let mut buf = Vec::new();
    ///         reader.read_to_end(&mut buf)?;
    ///         Ok::<_, io::Error>(())
    ///     })
    ///     .await??;
    ///     Ok(())
    /// }
    /// ```
    pub async fn new<S>(
        params: S::Params,
        storage_provider: P,
        settings: Settings<S>,
    ) -> Result<Self, StreamInitializationError<S>>
    where
        S: SourceStream,
        S::Error: Debug + Send,
    {
        Self::from_create_stream(move || S::create(params), storage_provider, settings).await
    }

    /// Creates a new [`StreamDownload`] from a [`SourceStream`].
    ///
    /// # Example
    ///
    /// ```no_run
    /// use std::error::Error;
    /// use std::io::Read;
    /// use std::result::Result;
    ///
    /// use reqwest::Client;
    /// use stream_download::http::HttpStream;
    /// use stream_download::storage::temp::TempStorageProvider;
    /// use stream_download::{Settings, StreamDownload};
    ///
    /// use crate::stream_download::source::DecodeError;
    ///
    /// #[tokio::main]
    /// async fn main() -> Result<(), Box<dyn Error>> {
    ///     let stream = HttpStream::new(
    ///         Client::new(),
    ///         "https://some-cool-url.com/some-file.mp3".parse()?,
    ///     )
    ///     .await?;
    ///
    ///     let mut reader = match StreamDownload::from_stream(
    ///         stream,
    ///         TempStorageProvider::default(),
    ///         Settings::default(),
    ///     )
    ///     .await
    ///     {
    ///         Ok(reader) => reader,
    ///         Err(e) => Err(e.decode_error().await)?,
    ///     };
    ///     Ok(())
    /// }
    /// ```
    pub async fn from_stream<S>(
        stream: S,
        storage_provider: P,
        settings: Settings<S>,
    ) -> Result<Self, StreamInitializationError<S>>
    where
        S: SourceStream,
        S::Error: Debug + Send,
    {
        Self::from_create_stream(
            move || future::ready(Ok(stream)),
            storage_provider,
            settings,
        )
        .await
    }

    /// Cancels the background task that's downloading the stream content.
    /// This has no effect if the download is already completed.
    pub fn cancel_download(&self) {
        self.download_task_cancellation_token.cancel();
    }

    /// Returns the [`CancellationToken`] for the download task.
    /// This can be used to cancel the download task before it completes.
    pub fn cancellation_token(&self) -> CancellationToken {
        self.download_task_cancellation_token.clone()
    }

    /// Returns a [`StreamHandle`] that can be used to interact with
    /// the stream remotely.
    pub fn handle(&self) -> StreamHandle {
        StreamHandle {
            finished: self.download_task_cancellation_token.clone(),
        }
    }

    /// Returns a [`Completion`] that tells, also after this stream is dropped, whether the
    /// download ended with the whole content in the storage.
    pub fn completion(&self) -> Completion {
        Completion {
            handle: self.handle.clone(),
            done: self.download_task_done.clone(),
        }
    }

    /// Returns the content length of the stream, if available.
    pub fn content_length(&self) -> Option<u64> {
        self.content_length
    }

    async fn from_create_stream<S, F, Fut>(
        create_stream: F,
        storage_provider: P,
        settings: Settings<S>,
    ) -> Result<Self, StreamInitializationError<S>>
    where
        S: SourceStream<Error: Debug + Send>,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<S, S::StreamCreationError>> + Send,
    {
        let stream = create_stream()
            .await
            .map_err(StreamInitializationError::StreamCreationFailure)?;
        let content_length = stream.content_length();
        let storage_capacity = storage_provider.max_capacity_for(content_length);
        let (reader, writer) = storage_provider
            .into_reader_writer(content_length)
            .map_err(StreamInitializationError::StorageCreationFailure)?;
        let cancellation_token = CancellationToken::new();
        let cancel_on_drop = settings.cancel_on_drop;
        let mut source = Source::new(writer, content_length, settings, cancellation_token.clone());
        let handle = source.source_handle();

        let done = CancellationToken::new();
        tokio::spawn({
            let finished = cancellation_token.clone().drop_guard();
            let done = done.clone().drop_guard();
            async move {
                let _finished = finished;
                source.download(stream).await;
                debug!("download task finished");
                // How the download ended is recorded before the completion is told it is done.
                // A task dropped half way never completes, whichever of these goes first.
                drop(source);
                drop(done);
            }
        });

        Ok(Self {
            output_reader: reader,
            handle,
            download_task_cancellation_token: cancellation_token,
            download_task_done: done,
            cancel_on_drop,
            content_length,
            storage_capacity,
        })
    }

    fn get_absolute_seek_position(&mut self, relative_position: SeekFrom) -> io::Result<u64> {
        match relative_position {
            SeekFrom::Start(position) => {
                debug!(seek_position = position, "seeking from start");
                Ok(position)
            }
            SeekFrom::Current(position) => {
                debug!(seek_position = position, "seeking from current position");
                let current = i128::from(self.output_reader.stream_position()?);
                u64::try_from(current + i128::from(position)).map_err(|_| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "invalid seek to a negative or overflowing position",
                    )
                })
            }
            SeekFrom::End(position) => {
                debug!(seek_position = position, "seeking from end");
                if let Some(length) = self.handle.content_length() {
                    let end = i128::from(length);
                    u64::try_from(end + i128::from(position)).map_err(|_| {
                        io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "invalid seek to a negative or overflowing position",
                        )
                    })
                } else {
                    Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "cannot seek from end when content length is unknown",
                    ))
                }
            }
        }
    }

    fn handle_read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let res = self.output_reader.read(buf).inspect(|l| {
            trace!(read_length = format!("{l:?}"), "returning read");
        });
        self.handle.notify_read();
        res
    }

    /// Reads at most the bytes before `contiguous_end`, the end of the uninterrupted run
    /// of downloaded bytes at `stream_position`, so a hole in the storage never reaches
    /// the caller as zeros.
    fn handle_read_prefix(
        &mut self,
        buf: &mut [u8],
        contiguous_end: u64,
        stream_position: u64,
    ) -> io::Result<usize> {
        let prefix = contiguous_end.saturating_sub(stream_position) as usize;
        let read_len = prefix.min(buf.len());
        self.handle_read(&mut buf[..read_len])
    }

    fn normalize_requested_position(&self, requested_position: u64) -> u64 {
        if let Some(content_length) = self.content_length {
            // ensure we don't request a position beyond the end of the stream
            requested_position.min(content_length)
        } else {
            requested_position
        }
    }

    fn check_for_failure(&self) -> io::Result<()> {
        if self.handle.is_failed() {
            Err(self
                .handle
                .failure_error()
                .unwrap_or_else(|| io::Error::other("stream failed to download")))
        } else {
            Ok(())
        }
    }

    fn check_for_excessive_read(&self, buf_len: usize) -> io::Result<()> {
        // Ensure the buffer fits within the storage capacity.
        // We could get around this from erroring by breaking this into multiple smaller reads, but
        // if you're using a bounded storage type, that's probably not what you want.
        let capacity = self.storage_capacity.unwrap_or(usize::MAX);
        if buf_len > capacity {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("buffer size {buf_len} exceeds the max capacity of {capacity}",),
            ))
        } else {
            Ok(())
        }
    }

    fn check_for_excessive_seek(&mut self, absolute_seek_position: u64) -> io::Result<()> {
        // Ensure the seek position is within the available storage capacity.
        // We could get around this by issuing a few read requests until the seek position is within
        // bounds, but if you're using a bounded storage type, that's probably not what you want.
        if let Some(max_capacity) = self.storage_capacity {
            let max_possible_seek_position = self
                .output_reader
                .stream_position()?
                .saturating_add(max_capacity as u64);
            if absolute_seek_position > max_possible_seek_position {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "seek position {absolute_seek_position} exceeds maximum of \
                         {max_possible_seek_position}"
                    ),
                ));
            }
        }
        Ok(())
    }
}

/// Error returned when initializing a stream.
#[derive(thiserror::Error, Educe)]
#[educe(Debug)]
pub enum StreamInitializationError<S: SourceStream> {
    /// Storage creation failure.
    #[error("Storage creation failure: {0}")]
    StorageCreationFailure(io::Error),
    /// Stream creation failure.
    #[error("Stream creation failure: {0}")]
    StreamCreationFailure(<S as SourceStream>::StreamCreationError),
}

impl<S: SourceStream> DecodeError for StreamInitializationError<S> {
    async fn decode_error(self) -> String {
        match self {
            this @ Self::StorageCreationFailure(_) => this.to_string(),
            Self::StreamCreationFailure(e) => e.decode_error().await,
        }
    }
}

impl<P: StorageProvider> Drop for StreamDownload<P> {
    fn drop(&mut self) {
        if self.cancel_on_drop {
            self.cancel_download();
        }
    }
}

impl<P: StorageProvider> Read for StreamDownload<P> {
    #[instrument(skip_all, fields(len=buf.len()))]
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.check_for_failure()?;
        self.check_for_excessive_read(buf.len())?;

        trace!(buffer_length = buf.len(), "read requested");
        let stream_position = self.output_reader.stream_position()?;
        let requested_position =
            self.normalize_requested_position(stream_position.saturating_add(buf.len() as u64));
        trace!(
            current_position = stream_position,
            requested_position = requested_position
        );

        // Wait until the whole range the buffer asks for is in storage. Waking alone is
        // not enough: a write to a range disjoint from it, past its end, wakes the reader
        // without filling the hole, so the contiguous run at the reader's position is
        // checked again after every wake.
        loop {
            let contiguous_end = self.handle.contiguous_end(stream_position);
            if contiguous_end >= requested_position {
                trace!("requested range already contiguous");
                return self.handle_read(buf);
            }
            if contiguous_end == stream_position {
                debug!("stream position not yet downloaded");
            } else {
                debug!(
                    contiguous_end,
                    requested_position, "requested position not yet downloaded"
                );
            }

            if self.handle.is_stream_complete() {
                // The download is over and the gap in the range will never fill. Only the
                // uninterrupted run at the reader's position is stream content: past it,
                // sparse storage reads back zeros that were never received. A position
                // outside every downloaded range is the end of the stream or an
                // unreachable hole; both end the read, like a short read at EOF.
                debug!("stream complete with an unfilled gap, returning the contiguous prefix");
                return self.handle_read_prefix(buf, contiguous_end, stream_position);
            }

            self.handle
                .wait_for_position(stream_position, requested_position);
            self.check_for_failure()?;
            debug!(
                current_position = stream_position,
                requested_position = requested_position,
                output_stream_position = self.output_reader.stream_position()?,
                "reached requested position"
            );
        }
    }
}

impl<P: StorageProvider> Seek for StreamDownload<P> {
    #[instrument(skip(self))]
    fn seek(&mut self, relative_position: SeekFrom) -> io::Result<u64> {
        self.check_for_failure()?;

        if relative_position == SeekFrom::Current(0) {
            return self.output_reader.stream_position();
        }

        let absolute_seek_position = self.get_absolute_seek_position(relative_position)?;
        let absolute_seek_position = self.normalize_requested_position(absolute_seek_position);
        self.check_for_excessive_seek(absolute_seek_position)?;

        debug!(absolute_seek_position, "absolute seek position");
        if let Some(closest_set) = self
            .handle
            .get_downloaded_at_position(absolute_seek_position)
        {
            debug!(
                downloaded_range = format!("{closest_set:?}"),
                "seek position already downloaded"
            );
            return self
                .output_reader
                .seek(SeekFrom::Start(absolute_seek_position))
                .inspect_err(|p| debug!(position = format!("{p:?}"), "returning seek position"));
        }

        self.handle.seek(absolute_seek_position);
        self.check_for_failure()?;
        debug!("reached seek position");

        self.output_reader
            .seek(SeekFrom::Start(absolute_seek_position))
            .inspect_err(|p| debug!(position = format!("{p:?}"), "returning seek position"))
    }
}

pub(crate) trait WrapIoResult {
    fn wrap_err(self, msg: &str) -> Self;
}

impl<T> WrapIoResult for io::Result<T> {
    fn wrap_err(self, msg: &str) -> Self {
        if let Err(e) = self {
            Err(io::Error::new(e.kind(), format!("{msg}: {e}")))
        } else {
            self
        }
    }
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;
    use std::io::{Seek, SeekFrom};
    use std::pin::Pin;
    use std::task::{Context, Poll};

    use bytes::Bytes;
    use futures_util::Stream;

    use super::*;
    use crate::source::{SourceStream, StreamOutcome};
    use crate::storage::memory::MemoryStorageProvider;

    struct DummyStream {
        len: Option<u64>,
    }

    impl Stream for DummyStream {
        type Item = io::Result<Bytes>;

        fn poll_next(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            Poll::Ready(None)
        }
    }

    impl SourceStream for DummyStream {
        type Params = Option<u64>;
        type StreamCreationError = Infallible;

        async fn create(params: Self::Params) -> Result<Self, Self::StreamCreationError> {
            Ok(Self { len: params })
        }

        fn content_length(&self) -> Option<u64> {
            self.len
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

    #[tokio::test]
    async fn negative_seek_returns_invalid_input() {
        let mut reader = StreamDownload::new::<DummyStream>(
            Some(10),
            MemoryStorageProvider,
            Settings::default(),
        )
        .await
        .expect("create stream download");

        let err = reader
            .seek(SeekFrom::Current(-5))
            .expect_err("negative current seek should fail");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);

        let err = reader
            .seek(SeekFrom::End(-20))
            .expect_err("negative end seek should fail");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }
}
