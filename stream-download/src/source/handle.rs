use std::fmt::Debug;
use std::io;
use std::ops::Range;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use parking_lot::{Condvar, Mutex, RwLock};
use rangemap::RangeSet;
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{Notify, mpsc};
use tracing::{debug, error};

#[derive(Debug, Clone)]
pub(crate) struct SourceHandle {
    pub(super) downloaded: Downloaded,
    pub(super) download_status: DownloadStatus,
    pub(super) requested_position: RequestedPosition,
    pub(super) position_reached: PositionReached,
    pub(super) content_length: Option<u64>,
    pub(super) seek_tx: mpsc::Sender<u64>,
    pub(super) notify_read: NotifyRead,
    pub(super) interrupted: Interrupted,
}

impl SourceHandle {
    pub(crate) fn get_downloaded_at_position(&self, position: u64) -> Option<Range<u64>> {
        self.downloaded.get(position)
    }

    pub(crate) fn contiguous_end(&self, position: u64) -> u64 {
        self.downloaded.contiguous_end(position)
    }

    /// Whether every byte of the content is downloaded. With a known length, the downloaded
    /// ranges cover all of it. A stream of unknown length has no end to check the ranges
    /// against: it is whole only when it ran from its start to its end in one request, with no
    /// chunk error, reconnect or seek along the way (see [`Interrupted`]), and one run of bytes.
    pub(crate) fn has_all_content(&self) -> bool {
        match self.content_length {
            Some(length) => self.downloaded.next_gap(0..length).is_none(),
            None => {
                !self.interrupted.get()
                    && self.downloaded.next_gap(0..self.downloaded.end()).is_none()
            }
        }
    }

    pub(crate) fn is_stream_complete(&self) -> bool {
        self.download_status.is_failed() || self.position_reached.is_stream_done()
    }

    pub(crate) fn wait_for_position(&self, start: u64, requested_position: u64) {
        self.request_position(start, requested_position);
        debug!(
            requested_position = requested_position,
            "waiting for requested position"
        );
        self.notify_read.notify_waiting();
        self.position_reached.wait_for_position_reached();
    }

    pub(crate) fn seek(&self, seek_position: u64) {
        self.request_position(seek_position, seek_position);
        self.request_seek(seek_position);
        debug!(
            requested_position = seek_position,
            "waiting for requested position"
        );
        self.position_reached.wait_for_position_reached();
    }

    pub(crate) fn notify_read(&self) {
        self.notify_read.notify_read();
    }

    pub(crate) fn content_length(&self) -> Option<u64> {
        self.content_length
    }

    pub(crate) fn is_failed(&self) -> bool {
        self.download_status.is_failed()
    }

    /// The error the download failed with, if it carried one, as a new error that shares the
    /// original error chain.
    pub(crate) fn failure_error(&self) -> Option<io::Error> {
        self.download_status.failure_error()
    }

    fn request_position(&self, start: u64, end: u64) {
        self.requested_position.set(start, end);
    }

    fn request_seek(&self, position: u64) {
        self.seek_tx
            .try_send(position)
            .inspect_err(|e| {
                if let TrySendError::Full(_) = e {
                    error!("Sent multiple seek requests without waiting");
                }
            })
            .ok();
    }
}

/// A position the reader is waiting for, as the inclusive start and exclusive end of the
/// range it is about to read. A seek stores the position twice. Writes check the whole
/// range for gaps, not only whether the stream passed its end: a disjoint write past the
/// end must not wake the reader over an unfilled hole, and a write that fills the hole
/// must wake it even when the write itself stops before the end.
///
/// `start` is the presence marker: clearing moves the end out first, so a writer that
/// sees a request at all sees either its whole range or an end that fails the check.
#[derive(Debug, Clone)]
pub(super) struct RequestedPosition {
    start: Arc<AtomicU64>,
    end: Arc<AtomicU64>,
}

const NO_REQUESTED_POSITION: u64 = u64::MAX;

impl Default for RequestedPosition {
    fn default() -> Self {
        Self {
            start: Arc::new(AtomicU64::new(NO_REQUESTED_POSITION)),
            end: Arc::new(AtomicU64::new(NO_REQUESTED_POSITION)),
        }
    }
}

impl RequestedPosition {
    /// Clears the request if it still waits for `start` and `end`, so a newer request is
    /// kept.
    pub(super) fn clear(&self, start: u64, end: u64) {
        if end != self.end.load(Ordering::SeqCst) {
            return;
        }
        if self
            .start
            .compare_exchange(
                start,
                NO_REQUESTED_POSITION,
                Ordering::SeqCst,
                Ordering::Relaxed,
            )
            .is_ok()
        {
            self.end.store(NO_REQUESTED_POSITION, Ordering::SeqCst);
        }
    }

    /// The start of the reader's range and the position one past its last byte.
    pub(super) fn get_range(&self) -> Option<(u64, u64)> {
        let start = self.start.load(Ordering::SeqCst);
        if start == NO_REQUESTED_POSITION {
            return None;
        }
        let end = self.end.load(Ordering::SeqCst);
        if end == NO_REQUESTED_POSITION {
            return None;
        }
        Some((start, end))
    }

    fn set(&self, start: u64, end: u64) {
        self.end.store(end, Ordering::SeqCst);
        self.start.store(start, Ordering::SeqCst);
    }
}

#[derive(Default, Debug)]
struct Waiter {
    position_reached: bool,
    stream_done: bool,
}

// parking_lot's synchronization primitive's aren't unwind safe: https://github.com/Amanieu/parking_lot/issues/32
// Libraries that use FFI sometimes require these traits, which can cause compilation failures for
// anything that tries to hold a reference to this struct.
// Here we can use AssertUnwindSafe as long as we ensure we don't panic while holding a lock.
#[derive(Default, Clone, Debug)]
pub(super) struct PositionReached(Arc<(AssertUnwindSafe<Mutex<Waiter>>, Condvar, AtomicBool)>);

impl PositionReached {
    pub(super) fn notify_position_reached(&self) {
        let (mutex, cvar, _) = self.0.as_ref();
        mutex.lock().position_reached = true;
        cvar.notify_all();
    }

    pub(super) fn notify_stream_done(&self) {
        let (mutex, cvar, stream_done) = self.0.as_ref();
        stream_done.store(true, Ordering::Release);
        mutex.lock().stream_done = true;
        cvar.notify_all();
    }

    pub(super) fn is_stream_done(&self) -> bool {
        self.0.2.load(Ordering::Acquire)
    }

    fn wait_for_position_reached(&self) {
        if self.is_stream_done() {
            return;
        }
        let (mutex, cvar, _) = self.0.as_ref();
        let mut waiter = mutex.lock();
        if waiter.stream_done {
            return;
        }

        let wait_start = Instant::now();

        cvar.wait_while(&mut waiter, |waiter| {
            !waiter.stream_done && !waiter.position_reached
        });
        debug!(
            elapsed = format!("{:?}", wait_start.elapsed()),
            "position reached"
        );
        if !waiter.stream_done {
            waiter.position_reached = false;
        }
    }
}

/// Whether the download left its single request from the start: a chunk error it skipped, a
/// reconnect or a seek. With a known length the downloaded ranges tell whether bytes are
/// missing; with an unknown length nothing else does, since the end of what was downloaded may
/// not be the end of the content (a body cut short, a seek past the end) and a reconnect to a
/// server without ranges starts the content again at the writer's position.
#[derive(Debug, Clone, Default)]
pub(super) struct Interrupted(Arc<AtomicBool>);

impl Interrupted {
    pub(super) fn set(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub(super) fn get(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct Downloaded(Arc<AssertUnwindSafe<RwLock<RangeSet<u64>>>>);

impl Downloaded {
    pub(super) fn add(&self, range: Range<u64>) {
        // explicit check here prevents panic
        if range.end > range.start {
            self.0.write().insert(range);
        }
    }

    pub(super) fn get(&self, position: u64) -> Option<Range<u64>> {
        self.0.read().get(&position).cloned()
    }

    /// One past the last downloaded byte, or 0 when nothing is downloaded.
    pub(super) fn end(&self) -> u64 {
        self.0
            .read()
            .iter()
            .map(|range| range.end)
            .max()
            .unwrap_or(0)
    }

    pub(super) fn next_gap(&self, range: Range<u64>) -> Option<Range<u64>> {
        self.0.read().gaps(&range).next()
    }

    /// The end of the uninterrupted run of downloaded bytes at `position`, or `position`
    /// itself when nothing is downloaded there.
    pub(super) fn contiguous_end(&self, position: u64) -> u64 {
        match self.get(position) {
            Some(range) => range.end,
            None => position,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct NotifyRead {
    notify: Arc<Notify>,
    write_requested: Arc<AtomicBool>,
}

impl NotifyRead {
    pub(super) fn request(&self) {
        self.write_requested.store(true, Ordering::SeqCst);
    }

    fn notify_read(&self) {
        if self.write_requested.swap(false, Ordering::SeqCst) {
            self.notify.notify_one();
        }
    }

    fn notify_waiting(&self) {
        if self.write_requested.load(Ordering::SeqCst) {
            self.notify.notify_one();
        }
    }

    pub(super) async fn wait_for_read(&self) {
        self.notify.notified().await;
    }
}

#[derive(Default, Clone, Debug)]
pub(super) struct DownloadStatus {
    failed: Arc<AtomicBool>,
    error: Arc<Mutex<Option<Arc<io::Error>>>>,
}

impl DownloadStatus {
    pub(super) fn set_failed(&self) {
        self.failed.store(true, Ordering::SeqCst);
    }

    /// Fails the download, keeping the error it failed with so reads can report why instead of
    /// an untyped failure.
    pub(super) fn set_failed_with(&self, error: io::Error) {
        let mut failure = self.error.lock();
        failure.get_or_insert(Arc::new(error));
        drop(failure);
        self.set_failed();
    }

    /// The failure as a new error that shares the original error chain: an io error cannot be
    /// cloned, so the reads of several positions each get their own wrapper over it.
    pub(super) fn failure_error(&self) -> Option<io::Error> {
        let failure = self.error.lock();
        let original = failure.as_ref()?.clone();
        // `read_to_end` and `read_exact` retry `Interrupted`, so a terminal failure must never
        // carry that kind — a cancelled download would spin forever instead of failing the read.
        let kind = match original.kind() {
            io::ErrorKind::Interrupted => io::ErrorKind::Other,
            kind => kind,
        };
        Some(io::Error::new(kind, SharedFailure { original }))
    }

    fn is_failed(&self) -> bool {
        self.failed.load(Ordering::SeqCst)
    }
}

/// A read-side handle to the error a download failed with. Its source is the original error's
/// own source, so error chains that classify typed causes reach them unchanged.
struct SharedFailure {
    original: Arc<io::Error>,
}

impl Debug for SharedFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.original)
    }
}

impl std::fmt::Display for SharedFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.original)
    }
}

impl std::error::Error for SharedFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        std::error::Error::source(&*self.original)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct TypedCause;
    impl std::fmt::Display for TypedCause {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "the typed cause")
        }
    }
    impl std::error::Error for TypedCause {}

    /// A failure the reads of a download report is the failure the download died of: undoing
    /// the retention leaves reads with an untyped failure, which the typed classification of
    /// peer audio cannot read.
    #[test]
    fn a_failure_is_kept_for_reads_and_reports_its_own_chain() {
        let status = DownloadStatus::default();
        let failure = io::Error::new(io::ErrorKind::UnexpectedEof, TypedCause);
        status.set_failed_with(failure);

        let reported = status
            .failure_error()
            .expect("the failure is kept for reads");
        assert_eq!(reported.kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(reported.to_string(), "the typed cause");
        // The original error survives inside the shared handle: an io error does not report a
        // custom payload as its `source`, so the reads keep the whole original error instead
        // of a chain link.
        let inner = reported
            .get_ref()
            .expect("the shared failure is inside the reported error");
        assert_eq!(inner.to_string(), "the typed cause");

        // The first failure is what happened; a later teardown error must not overwrite it.
        status.set_failed_with(io::Error::new(io::ErrorKind::BrokenPipe, "teardown noise"));
        let reported = status
            .failure_error()
            .expect("the failure is kept for reads");
        assert_eq!(reported.to_string(), "the typed cause");

        // Every read position gets its own handle over the shared failure, and the original
        // error itself is still inside it for whoever inspects deeper.
        let second = status
            .failure_error()
            .expect("the failure is kept for reads");
        assert_eq!(second.kind(), io::ErrorKind::UnexpectedEof);
        assert!(
            second
                .get_ref()
                .is_some_and(|inner| inner.to_string() == "the typed cause"),
            "the original error is not reachable inside the reported one"
        );
    }

    /// `Interrupted` cannot be terminal: `read_exact` retries it, so a cancelled download would
    /// spin forever if its cancellation surfaced with that kind.
    #[test]
    fn an_interrupted_failure_does_not_report_as_interrupted() {
        let status = DownloadStatus::default();
        status.set_failed_with(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        let reported = status
            .failure_error()
            .expect("the failure is kept for reads");
        assert_ne!(reported.kind(), io::ErrorKind::Interrupted);
    }

    #[test]
    fn a_successful_download_reports_no_failure() {
        let status = DownloadStatus::default();
        assert!(status.failure_error().is_none());
    }
}
