use std::cell::Cell;
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::time as tokio_time;

pub(crate) const TEST_DEADLINE: Duration = Duration::from_secs(60);

/// A longer per-wait deadline for a heavy test that opts in with [`HeavyDeadline`].
const HEAVY_DEADLINE: Duration = Duration::from_secs(180);

thread_local! {
    /// The deadline override in scope on this thread, if a heavy test set one. A thread-local
    /// rather than a task-local: the root test future is driven on one thread by `block_on`, so
    /// every inline wait sees it, and entering it adds no future nesting (a heavy test's future
    /// is already near the worker stack limit).
    static WAIT_DEADLINE: Cell<Option<Duration>> = const { Cell::new(None) };
}

/// The deadline a wait uses: the heavy-test override when one is in scope, else the default.
pub(crate) fn wait_deadline() -> Duration {
    WAIT_DEADLINE
        .with(|deadline| deadline.get())
        .unwrap_or(TEST_DEADLINE)
}

/// Raises the per-wait deadline for the rest of the current test, restoring it on drop. Tests
/// that pair and replicate many nodes can outrun [`TEST_DEADLINE`] on a slow, shared CI runner
/// even though every wait is still making progress; the extra headroom keeps them from failing
/// on runner load alone. Hold the guard for the whole test body.
pub(crate) struct HeavyDeadline(Option<Duration>);

impl HeavyDeadline {
    pub(crate) fn enter() -> Self {
        Self(WAIT_DEADLINE.with(|deadline| deadline.replace(Some(HEAVY_DEADLINE))))
    }
}

impl Drop for HeavyDeadline {
    fn drop(&mut self) {
        WAIT_DEADLINE.with(|deadline| deadline.set(self.0));
    }
}

pub(crate) async fn wait_until<T, F, Fut>(what: &str, mut probe: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Option<T>>>,
{
    tokio_time::timeout(wait_deadline(), async {
        loop {
            if let Some(value) = probe().await? {
                return Ok(value);
            }
            tokio_time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .with_context(|| format!("timed out waiting for {what}"))?
}
