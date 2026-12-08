//! A tiny resident thread pool for the frame pipeline, standard library only.
//!
//! The canvas owns its pool: no global work-stealing scheduler may take the
//! cores audio playback and Flutter's raster thread need. Worker count follows
//! the device tier; with one thread every primitive runs the same closure
//! inline, so callers carry no single-thread special cases.

use std::sync::mpsc::{self, Sender};
use std::thread::JoinHandle;

use crate::scene::rv::DeviceTier;

type Job = Box<dyn FnOnce() + Send + 'static>;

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

struct Worker {
    tx: Sender<Option<Job>>,
    handle: JoinHandle<()>,
}

/// Releases the caller even when a job unwinds.
struct Done(Sender<()>);

impl Drop for Done {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

/// A fixed set of worker threads fed over channels; every submission blocks
/// until all its jobs finished, so jobs may borrow the caller's stack.
pub struct ThreadPool {
    workers: Vec<Worker>,
}

impl ThreadPool {
    /// `threads <= 1` spawns nothing and runs every closure inline.
    pub fn new(threads: usize) -> Self {
        let mut workers = Vec::new();
        if threads > 1 {
            for _ in 0..threads {
                let (tx, rx) = mpsc::channel::<Option<Job>>();
                let handle = std::thread::Builder::new()
                    .name("pixel-city".into())
                    .spawn(move || {
                        while let Ok(Some(job)) = rx.recv() {
                            // A panicking job must not kill its worker: the
                            // pool outlives any single frame, and `Done`
                            // still releases the caller.
                            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                        }
                    })
                    .expect("spawn pixel-city worker");
                workers.push(Worker { tx, handle });
            }
        }
        Self { workers }
    }

    /// Workers available (at least one: the calling thread).
    pub fn threads(&self) -> usize {
        self.workers.len().max(1)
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

    fn par_items<T: Send>(&self, scratch: &mut [T], f: impl Fn(usize, &mut T) + Sync) {
        if self.workers.is_empty() || scratch.len() <= 1 {
            for (k, s) in scratch.iter_mut().enumerate() {
                f(k, s);
            }
            return;
        }
        let f = &f;
        let jobs: Vec<_> = scratch
            .iter_mut()
            .enumerate()
            .map(|(k, s)| move || f(k, s))
            .collect();
        self.execute(jobs);
    }

    fn execute(&self, jobs: Vec<impl FnOnce() + Send>) {
        let (done_tx, done_rx) = mpsc::channel();
        let n = jobs.len();
        let mut sent = 0;
        for (i, job) in jobs.into_iter().enumerate() {
            let done_tx = done_tx.clone();
            let job: Box<dyn FnOnce() + Send + '_> = Box::new(job);
            // SAFETY: the job borrows the caller's stack, but this function
            // waits for every sent job to signal completion (`Done` fires
            // even on unwind) before returning, so no borrow outlives it.
            let job: Job = unsafe { std::mem::transmute(job) };
            let wrapped = Box::new(move || {
                let _done = Done(done_tx);
                job();
            });
            if self.workers[i % self.workers.len()]
                .tx
                .send(Some(wrapped))
                .is_ok()
            {
                sent += 1;
            }
        }
        drop(done_tx);
        for _ in 0..sent {
            done_rx.recv().expect("pixel-city job finished");
        }
        assert_eq!(sent, n, "pixel-city workers alive");
    }
}

impl Drop for ThreadPool {
    fn drop(&mut self) {
        for w in &self.workers {
            let _ = w.tx.send(None);
        }
        for w in self.workers.drain(..) {
            let _ = w.handle.join();
        }
    }
}
