//! A tiny resident thread pool for the frame pipeline, standard library only.
//!
//! The canvas owns its pool: no global work-stealing scheduler may take the
//! cores audio playback and Flutter's raster thread need. Worker count follows
//! the device tier; with one thread every primitive runs the same closure
//! inline, so callers carry no single-thread special cases.
//!
//! A submission is a synchronous barrier over a single shared task descriptor
//! (a trampoline `fn` plus a context pointer), so it allocates nothing: no
//! per-call channel, no boxed closures. The calling thread runs item 0 itself
//! while `threads - 1` resident workers claim items `1..n`.

use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use crate::scene::rv::DeviceTier;

/// Worker count of a tier: enough to spread a frame, few enough to leave
/// cores for audio and the raster thread. Past four workers the 481×271 art
/// saturates memory bandwidth.
pub fn thread_count(tier: DeviceTier) -> usize {
    let cap = match tier {
        DeviceTier::T0 | DeviceTier::T1 => 2,
        DeviceTier::T2 | DeviceTier::T3 => 4,
    };
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(cap)
}

/// One shared task: a monomorphized trampoline and its caller-stack context.
/// The context borrows the caller's frame, but the barrier below waits for
/// every claimed item before returning, so no borrow outlives the call.
#[derive(Clone, Copy)]
struct RawTask {
    run: fn(*const (), usize),
    ctx: *const (),
}

// SAFETY: `ctx` is only dereferenced while the synchronous barrier that
// published it is still running on the caller's stack.
unsafe impl Send for RawTask {}
unsafe impl Sync for RawTask {}

/// The caller-stack context of one `par_items` submission.
struct Items<'a, T, F> {
    f: &'a F,
    ptr: *mut T,
}

/// Trampoline: run item `k` against the shared context. Each item is claimed
/// by exactly one participant, so the `&mut` to `ptr.add(k)` never aliases.
fn run_item<T, F: Fn(usize, &mut T)>(ctx: *const (), k: usize) {
    // SAFETY: `ctx` points to a live `Items` on the caller's stack for the
    // whole barrier, and item `k` belongs to this participant alone.
    unsafe {
        let it = &*(ctx as *const Items<'_, T, F>);
        (it.f)(k, &mut *it.ptr.add(k));
    }
}

#[derive(Default)]
struct Inner {
    /// Bumped per submission so workers wake once per barrier.
    epoch: u64,
    task: Option<RawTask>,
    /// Next item index a worker may claim (item 0 is the caller's).
    next: usize,
    count: usize,
    /// Items `1..count` still running; the caller waits for this to hit 0.
    remaining: usize,
    /// First panic caught on a worker thread during the current epoch.
    panic: Option<Box<dyn std::any::Any + Send + 'static>>,
    shutdown: bool,
}

struct Shared {
    inner: Mutex<Inner>,
    ready: Condvar,
    done: Condvar,
}

/// A fixed set of worker threads sharing one task slot; every submission
/// blocks until all its items finished, so items may borrow the caller's
/// stack. The calling thread participates, running item 0 inline.
pub struct ThreadPool {
    shared: Arc<Shared>,
    workers: Vec<JoinHandle<()>>,
}

impl ThreadPool {
    /// `threads <= 1` spawns nothing and runs every closure inline. Otherwise
    /// `threads - 1` workers are spawned and the caller supplies the last one.
    pub fn new(threads: usize) -> Self {
        let shared = Arc::new(Shared {
            inner: Mutex::new(Inner::default()),
            ready: Condvar::new(),
            done: Condvar::new(),
        });
        let mut workers = Vec::new();
        for _ in 1..threads {
            let shared = Arc::clone(&shared);
            let handle = std::thread::Builder::new()
                .name("visualizer-cpu".into())
                .spawn(move || worker_loop(&shared))
                .expect("spawn visualizer-cpu worker");
            workers.push(handle);
        }
        Self { shared, workers }
    }

    /// Workers available (at least one: the calling thread).
    pub fn threads(&self) -> usize {
        self.workers.len() + 1
    }

    /// Row-band layout of `rows` rows: `(bands, rows_per_band)`. Every band
    /// holds `rows_per_band` rows but the last; `chunks_mut(rows_per_band *
    /// stride)` over a plane lines up with the bands exactly.
    pub fn row_bands(&self, rows: usize) -> (usize, usize) {
        let chunk = rows.div_ceil(self.threads()).max(1);
        (rows.div_ceil(chunk), chunk)
    }

    /// The three colour-channel tasks; task `k` owns `scratch[k]`.
    pub fn par_channels<T: Send>(&self, scratch: &mut [T], f: impl Fn(usize, &mut T) + Sync) {
        debug_assert_eq!(scratch.len(), 3);
        self.par_items(scratch, f);
    }

    /// Disjoint row bands of `rows` rows; worker `k` owns `scratch[k]` and
    /// rows `y0..y1`. `scratch` needs at least `row_bands(rows).0` entries.
    pub fn par_rows<T: Send>(
        &self,
        scratch: &mut [T],
        rows: usize,
        f: impl Fn(usize, &mut T, usize, usize) + Sync,
    ) {
        if rows == 0 {
            return;
        }
        let (bands, chunk) = self.row_bands(rows);
        self.par_items(&mut scratch[..bands], |k, s| {
            f(k, s, k * chunk, ((k + 1) * chunk).min(rows));
        });
    }

    /// Run `f(k, &mut scratch[k])` for every item `0..scratch.len()`, using
    /// the resident workers when more than one item is queued.
    pub fn par_items<T: Send, F: Fn(usize, &mut T) + Sync>(&self, scratch: &mut [T], f: F) {
        if self.workers.is_empty() || scratch.len() <= 1 {
            for (k, s) in scratch.iter_mut().enumerate() {
                f(k, s);
            }
            return;
        }
        let n = scratch.len();
        let items = Items {
            f: &f,
            ptr: scratch.as_mut_ptr(),
        };
        let task = RawTask {
            run: run_item::<T, F>,
            ctx: &items as *const Items<'_, T, F> as *const (),
        };
        {
            let mut inner = self.shared.inner.lock().unwrap();
            inner.epoch = inner.epoch.wrapping_add(1);
            inner.task = Some(task);
            inner.next = 1;
            inner.count = n;
            inner.remaining = n - 1;
            inner.panic = None;
            self.shared.ready.notify_all();
        }
        // The caller runs item 0 while the workers claim `1..n`. Catch an
        // unwind so the barrier still completes before it propagates.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            (task.run)(task.ctx, 0);
        }));
        let worker_panic = {
            let mut inner = self.shared.inner.lock().unwrap();
            while inner.remaining != 0 {
                inner = self.shared.done.wait(inner).unwrap();
            }
            inner.task = None;
            inner.panic.take()
        };
        if let Err(payload) = result {
            std::panic::resume_unwind(payload);
        }
        if let Some(payload) = worker_panic {
            std::panic::resume_unwind(payload);
        }
    }
}

/// Resident worker: sleep until a new epoch publishes a task, then claim and
/// run items until none remain. A panicking item must not kill the worker nor
/// strand the caller, so the completion counter is decremented even on unwind.
fn worker_loop(shared: &Shared) {
    let mut seen = 0u64;
    loop {
        let mut inner = shared.inner.lock().unwrap();
        loop {
            if inner.shutdown {
                return;
            }
            if inner.epoch != seen {
                break;
            }
            inner = shared.ready.wait(inner).unwrap();
        }
        seen = inner.epoch;
        // A completed epoch clears its task; a worker that slept through it
        // just adopts the epoch and waits for the next one.
        let Some(task) = inner.task else {
            continue;
        };
        loop {
            if inner.next >= inner.count {
                break;
            }
            let k = inner.next;
            inner.next += 1;
            drop(inner);
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                (task.run)(task.ctx, k);
            }));
            inner = shared.inner.lock().unwrap();
            if let Err(payload) = res
                && inner.panic.is_none()
            {
                inner.panic = Some(payload);
            }
            inner.remaining -= 1;
            if inner.remaining == 0 {
                shared.done.notify_all();
            }
        }
    }
}

impl Drop for ThreadPool {
    fn drop(&mut self) {
        {
            let mut inner = self.shared.inner.lock().unwrap();
            inner.shutdown = true;
            self.shared.ready.notify_all();
        }
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_panic_propagates_and_pool_stays_usable() {
        let pool = ThreadPool::new(4);
        let mut items = [0usize; 4];

        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            pool.par_items(&mut items, |k, slot| {
                if k == 2 {
                    panic!("worker item 2 failed");
                }
                *slot = k + 1;
            });
        }));

        let payload = panicked.expect_err("worker panic must propagate out of par_items");
        let message = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("");
        assert!(
            message.contains("worker item 2 failed"),
            "unexpected panic payload: {message:?}"
        );

        // Subsequent submissions must succeed cleanly on the same pool.
        let mut next = [0usize; 4];
        pool.par_items(&mut next, |k, slot| {
            *slot = k * 10 + 1;
        });
        assert_eq!(next, [1, 11, 21, 31]);
    }

    #[test]
    fn main_thread_panic_waits_for_workers_and_pool_stays_usable() {
        use std::sync::Barrier;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Duration;

        let pool = ThreadPool::new(4);
        let mut items = [0usize; 4];
        let started = Barrier::new(2);
        let worker_finished = AtomicBool::new(false);

        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            pool.par_items(&mut items, |k, slot| {
                if k == 0 {
                    // Rendezvous with worker item 1 so the main thread panics
                    // while item 1 is still actively executing.
                    started.wait();
                    panic!("main item 0 failed");
                }
                if k == 1 {
                    started.wait();
                    std::thread::sleep(Duration::from_millis(25));
                    *slot = k + 100;
                    worker_finished.store(true, Ordering::Release);
                    return;
                }
                *slot = k + 100;
            });
        }));

        assert!(panicked.is_err());
        assert!(
            worker_finished.load(Ordering::Acquire),
            "par_items unwound before slower worker finished"
        );
        assert_eq!(items[1..], [101, 102, 103]);

        let mut next = [0usize; 4];
        pool.par_items(&mut next, |k, slot| {
            *slot = k + 5;
        });
        assert_eq!(next, [5, 6, 7, 8]);
    }
}
