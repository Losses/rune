//! Lane-parallel kernels of the front end (feature `simd`, `fearless_simd`), each bit for bit the
//! scalar code it stands in for. The rules:
//!
//! - lanes hold independent values (other bins or other frames), never parts of one sum;
//! - only `min` and `max`, which are exact: no FMA (`mul_add`), no reordered additions;
//! - a kernel runs only on the input domain its proof covers, and answers `false` (the caller then
//!   runs the scalar code) on anything else.
//!
//! The median of 17: [`median17_over_time`] and [`median17_over_bins`] replace the 17-sample
//! `ndimage::median_filter1d` of the harmonic and percussive medians (`front.rs`) with a pruned
//! sorting network over `n` lanes at once. A min/max network gives the order statistic of its
//! inputs exactly, and `total_cmp` orders non-negative finite floats as `min`/`max` do (`-0.0` and
//! NaN are the cases where they differ), so on a spectrum whose every value has its sign bit clear
//! and is finite the two give the same bits. `ndimage::median_filter1d` stays as the scalar code and
//! as the test oracle.

use std::sync::OnceLock;

use fearless_simd::{Level, Simd, dispatch, prelude::*};

use crate::ndimage::reflect;

/// The version of the kernels' set. A cache of results made with the kernels keys on it
/// ([`config`]), so a run with other kernels never reuses them.
pub const KERNEL_VERSION: u32 = 1;

/// Which kernels run, for a cache key: `simd:v1(median17)` here, `scalar` without the feature.
pub fn config() -> String {
    format!("simd:v{KERNEL_VERSION}(median17)")
}

const W: usize = 17;
const R: usize = W / 2;

/// The pruned sorting network: the comparators `(lo, hi)` (the minimum goes to `lo`) that wire
/// `R` of a 17-wire Batcher odd-even merge sort depends on, in order.
pub fn network() -> &'static [(u8, u8)] {
    static NET: OnceLock<Vec<(u8, u8)>> = OnceLock::new();
    NET.get_or_init(|| {
        // Batcher's odd-even merge sort for 32 wires; the 15 wires above 16 would hold `+inf`, which
        // never moves, so a comparator that touches one is dropped.
        let n = 32usize;
        let mut all = vec![];
        let mut p = 1;
        while p < n {
            let mut k = p;
            while k >= 1 {
                let mut j = k % p;
                while j + k < n {
                    for i in 0..k.min(n - j - k) {
                        if (i + j) / (2 * p) == (i + j + k) / (2 * p) && i + j + k < W {
                            all.push(((i + j) as u8, (i + j + k) as u8));
                        }
                    }
                    j += 2 * k;
                }
                k /= 2;
            }
            p *= 2;
        }
        // Keep what the median wire depends on: walk backwards, a comparator is kept when one of
        // its wires is live, and then both are.
        let mut live = [false; W];
        live[R] = true;
        let mut kept = vec![];
        for &(a, b) in all.iter().rev() {
            if live[a as usize] || live[b as usize] {
                live[a as usize] = true;
                live[b as usize] = true;
                kept.push((a, b));
            }
        }
        kept.reverse();
        kept
    })
}

fn level() -> Level {
    static LEVEL: OnceLock<Level> = OnceLock::new();
    *LEVEL.get_or_init(Level::new)
}

#[inline(always)]
fn lanes<S: Simd>(_: S) -> usize {
    S::f32s::LEN
}

/// Whether every value is finite with its sign bit clear (so neither `-0.0` nor negative nor NaN
/// nor infinite): the domain on which `min`/`max` and `total_cmp` agree.
pub fn nonneg_finite(x: &[f32]) -> bool {
    x.iter().all(|v| {
        let b = v.to_bits();
        b >> 31 == 0 && (b >> 23) & 0xFF != 0xFF
    })
}

/// Scratch of the median kernels.
#[derive(Default)]
pub struct Median17Scratch {
    padded: Vec<f32>,
    out: Vec<f32>,
}

#[inline(always)]
fn median17_kernel<S: Simd>(simd: S, padded: &[f32], len: usize, out: &mut [f32]) {
    let n = S::f32s::LEN;
    let net = network();
    for t in 0..len {
        let mut w: [S::f32s; W] = std::array::from_fn(|i| {
            S::f32s::from_slice(simd, &padded[(t + i) * n..(t + i + 1) * n])
        });
        for &(a, b) in net {
            let (x, y) = (w[a as usize], w[b as usize]);
            w[a as usize] = x.min(y);
            w[b as usize] = x.max(y);
        }
        w[R].store_slice(&mut out[t * n..(t + 1) * n]);
    }
}

/// Runs the kernel over `padded` (`len + 16` rows of `n` lanes) into `scratch.out` (`len` rows).
fn run(scratch: &mut Median17Scratch, n: usize, len: usize) {
    scratch.out.resize(len * n, 0.0);
    let Median17Scratch { padded, out } = scratch;
    dispatch!(level(), simd => median17_kernel(simd, padded, len, out));
}

/// `ndimage::median_filter1d(column, 17)` of every bin's column (the values of one bin over the
/// frames of `rows`, which holds `bins` values per frame), into `out` (same length as `rows`).
/// `false`, with `out` untouched, when the kernel does not cover the input.
pub fn median17_over_time(
    rows: &[f32],
    bins: usize,
    out: &mut [f32],
    scratch: &mut Median17Scratch,
) -> bool {
    if bins == 0 || rows.is_empty() || !rows.len().is_multiple_of(bins) || out.len() != rows.len() {
        return false;
    }
    if !nonneg_finite(rows) {
        return false;
    }
    let frames = rows.len() / bins;
    let n = dispatch!(level(), simd => lanes(simd));
    for g in (0..bins).step_by(n) {
        scratch.padded.clear();
        scratch.padded.reserve((frames + 2 * R) * n);
        for k in 0..frames + 2 * R {
            let t = reflect(k as isize - R as isize, frames);
            for lane in 0..n {
                scratch
                    .padded
                    .push(rows[t * bins + (g + lane).min(bins - 1)]);
            }
        }
        run(scratch, n, frames);
        for t in 0..frames {
            for lane in 0..n.min(bins - g) {
                out[t * bins + g + lane] = scratch.out[t * n + lane];
            }
        }
    }
    true
}

/// `ndimage::median_filter1d(row, 17)` of every row of `rows` (`bins` values each), into `out`
/// (same length as `rows`). `false`, with `out` untouched, when the kernel does not cover the input.
pub fn median17_over_bins(
    rows: &[f32],
    bins: usize,
    out: &mut [f32],
    scratch: &mut Median17Scratch,
) -> bool {
    if bins == 0 || rows.is_empty() || !rows.len().is_multiple_of(bins) || out.len() != rows.len() {
        return false;
    }
    if !nonneg_finite(rows) {
        return false;
    }
    let frames = rows.len() / bins;
    let n = dispatch!(level(), simd => lanes(simd));
    for f0 in (0..frames).step_by(n) {
        scratch.padded.clear();
        scratch.padded.reserve((bins + 2 * R) * n);
        for k in 0..bins + 2 * R {
            let b = reflect(k as isize - R as isize, bins);
            for lane in 0..n {
                scratch
                    .padded
                    .push(rows[(f0 + lane).min(frames - 1) * bins + b]);
            }
        }
        run(scratch, n, bins);
        for lane in 0..n.min(frames - f0) {
            for t in 0..bins {
                out[(f0 + lane) * bins + t] = scratch.out[t * n + lane];
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ndimage::median_filter1d;

    fn lcg(seed: &mut u64) -> f32 {
        *seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((*seed >> 40) as f32) / ((1u64 << 24) as f32)
    }

    /// The network's wire `R` is the median of every 0/1 input (so, by the 0/1 principle, of any
    /// input): one iff at least 9 of the 17 are ones.
    #[test]
    fn the_pruned_network_selects_the_median_of_every_zero_one_input() {
        for bits in 0u32..(1 << W) {
            let mut w: [u8; W] = std::array::from_fn(|i| ((bits >> i) & 1) as u8);
            for &(a, b) in network() {
                let (x, y) = (w[a as usize], w[b as usize]);
                w[a as usize] = x.min(y);
                w[b as usize] = x.max(y);
            }
            assert_eq!(w[R], u8::from(bits.count_ones() >= 9), "{bits:#x}");
        }
        assert!(network().len() < 100, "pruned: {}", network().len());
    }

    fn scalar_over_time(rows: &[f32], bins: usize) -> Vec<f32> {
        let frames = rows.len() / bins;
        let mut out = vec![0.0; rows.len()];
        let (mut buf, mut sorted, mut res) = (vec![], vec![], vec![0.0; frames]);
        for b in 0..bins {
            let col: Vec<f32> = (0..frames).map(|t| rows[t * bins + b]).collect();
            median_filter1d(&col, W, &mut buf, &mut sorted, &mut res);
            for t in 0..frames {
                out[t * bins + b] = res[t];
            }
        }
        out
    }

    fn scalar_over_bins(rows: &[f32], bins: usize) -> Vec<f32> {
        let mut out = vec![0.0; rows.len()];
        let (mut buf, mut sorted) = (vec![], vec![]);
        for (row, res) in rows.chunks(bins).zip(out.chunks_mut(bins)) {
            median_filter1d(row, W, &mut buf, &mut sorted, res);
        }
        out
    }

    /// Spectrum-like values: noise, exact ties, zeros, subnormals, large ones.
    fn spectrum(frames: usize, bins: usize, seed: u64) -> Vec<f32> {
        let mut s = seed;
        (0..frames * bins)
            .map(|i| match i % 7 {
                0 => 0.0,
                1 => 1.0,
                2 => f32::MIN_POSITIVE / 8.0,
                3 => lcg(&mut s) * 1e6,
                _ => lcg(&mut s),
            })
            .collect()
    }

    #[test]
    fn median17_network_matches_ndimage() {
        let mut scratch = Median17Scratch::default();
        for (frames, bins) in [
            (1, 1),
            (3, 5),
            (16, 17),
            (17, 16),
            (40, 9),
            (257, 33),
            (50, 2049),
        ] {
            let rows = spectrum(frames, bins, (frames * 31 + bins) as u64);
            let mut got = vec![0.0; rows.len()];
            assert!(median17_over_time(&rows, bins, &mut got, &mut scratch));
            let want = scalar_over_time(&rows, bins);
            assert!(
                got.iter()
                    .zip(&want)
                    .all(|(a, b)| a.to_bits() == b.to_bits()),
                "over time {frames}x{bins}"
            );
            let mut got = vec![0.0; rows.len()];
            assert!(median17_over_bins(&rows, bins, &mut got, &mut scratch));
            let want = scalar_over_bins(&rows, bins);
            assert!(
                got.iter()
                    .zip(&want)
                    .all(|(a, b)| a.to_bits() == b.to_bits()),
                "over bins {frames}x{bins}"
            );
        }
    }

    #[test]
    fn the_kernel_refuses_what_its_proof_does_not_cover() {
        let mut scratch = Median17Scratch::default();
        for bad in [-0.0f32, -1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut rows = spectrum(20, 8, 5);
            rows[37] = bad;
            let mut out = vec![7.0; rows.len()];
            assert!(
                !median17_over_time(&rows, 8, &mut out, &mut scratch),
                "{bad}"
            );
            assert!(
                !median17_over_bins(&rows, 8, &mut out, &mut scratch),
                "{bad}"
            );
            assert!(out.iter().all(|&v| v == 7.0), "out untouched");
        }
        // `-0.0` is where total_cmp and min/max differ: the oracle puts it below `+0.0`.
        assert!(!nonneg_finite(&[0.0, -0.0]));
        assert!(nonneg_finite(&[0.0, f32::MIN_POSITIVE / 2.0, f32::MAX]));
        assert!(!median17_over_time(&[], 4, &mut [], &mut scratch));
    }
}
