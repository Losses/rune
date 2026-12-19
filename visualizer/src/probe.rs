//! Test-only counters of a guard: how often its comparison ran
//! (`executions`) and how often it took the guard branch (`triggers`). The probes are
//! `#[cfg(test)]` lines before the comparison, so the production build does not have them.

use std::collections::BTreeMap;
use std::sync::Mutex;

static COUNTS: Mutex<BTreeMap<&'static str, (u64, u64)>> = Mutex::new(BTreeMap::new());

/// The comparison of guard `name` ran, and `tripped` says whether it took the guard branch.
pub(crate) fn seen(name: &'static str, tripped: bool) {
    let mut counts = COUNTS.lock().unwrap_or_else(|e| e.into_inner());
    let entry = counts.entry(name).or_default();
    entry.0 += 1;
    entry.1 += u64::from(tripped);
}

static PEAKS: Mutex<BTreeMap<&'static str, f64>> = Mutex::new(BTreeMap::new());

/// The largest value of `name` seen (the options of a `pick`).
pub(crate) fn peak(name: &'static str, value: f64) {
    let mut peaks = PEAKS.lock().unwrap_or_else(|e| e.into_inner());
    let entry = peaks.entry(name).or_insert(value);
    *entry = entry.max(value);
}

/// The peaks so far, and starts again.
pub(crate) fn take_peaks() -> BTreeMap<&'static str, f64> {
    std::mem::take(&mut *PEAKS.lock().unwrap_or_else(|e| e.into_inner()))
}

/// The counts so far, and starts again from 0.
pub(crate) fn take() -> BTreeMap<&'static str, (u64, u64)> {
    std::mem::take(&mut *COUNTS.lock().unwrap_or_else(|e| e.into_inner()))
}
