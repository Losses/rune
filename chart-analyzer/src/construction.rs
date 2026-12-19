//! What an analysis builds, counted per thread (feature `count-construction`, off in the player).
//!
//! A test runs an entry point between [`reset`] and [`counts`] and says how many decodes,
//! STFTs, HPSS stages and front ends it made: each should be made once. The
//! counters are thread-local, so tests that run side by side do not see each other.

use std::cell::RefCell;

/// What was built on this thread since [`reset`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Calls of `decode_source_with` (every decode of a file or a source goes through it).
    pub decodes: usize,
    /// `Stft::new(n, hop)` as `(n, hop)`, in the order built.
    pub stfts: Vec<(usize, usize)>,
    /// `Hpss::new`.
    pub hpss: usize,
    /// `FrontBuilder::with_params` (and so every `FrontBuilder` constructor).
    pub fronts: usize,
}

thread_local! {
    static COUNTS: RefCell<Counts> = RefCell::new(Counts::default());
}

/// Forgets what was counted on this thread.
pub fn reset() {
    COUNTS.with(|c| *c.borrow_mut() = Counts::default());
}

/// What was counted on this thread since [`reset`].
pub fn counts() -> Counts {
    COUNTS.with(|c| c.borrow().clone())
}

pub(crate) fn decode() {
    COUNTS.with(|c| c.borrow_mut().decodes += 1);
}

pub(crate) fn stft(n: usize, hop: usize) {
    COUNTS.with(|c| c.borrow_mut().stfts.push((n, hop)));
}

pub(crate) fn hpss() {
    COUNTS.with(|c| c.borrow_mut().hpss += 1);
}

pub(crate) fn front() {
    COUNTS.with(|c| c.borrow_mut().fronts += 1);
}
