//! Sections and phrase starts, ported from the "features" and "sections" parts of the prototype
//! (`zscore`, `novelty`, `peaks` and what `back()` does with them): the coarse frames' chroma,
//! timbre and loudness are stacked into one feature per frame, averaged over beats (half
//! seconds when there is no beat), and a Foote novelty curve over their cosine self-similarity
//! says where the music changes. The sections are cut at its peaks, labelled by their
//! similarity to the sections before, and the phrase starts are its peaks at a shorter scale.
//!
//! The Python's `chroma` and `loud01` are `float32` and its `timbre` `float64`: `zscore` of the
//! two `float32` ones is done in `f32` the way numpy sums them (in order down a column of
//! the chroma, pairwise down the loudness's single column), so that the features are numpy's
//! bit for bit; the similarities that follow differ from numpy's matrix product in the last
//! bits only (no BLAS here, plain dot products).

use std::collections::BTreeSet;

use crate::chart::{Beat, Section};
use crate::front::{CFPS, EPS, EPS32};
use crate::ndimage::{maximum_filter1d, reflect};
use crate::np::{median, pairwise_sum, round_half_even, round_to, searchsorted};
use crate::params::Params;

/// The features of a coarse frame: 12 chroma, 12 timbre coefficients, the loudness.
pub const FEATURES: usize = 25;
pub type Feature = [f64; FEATURES];

/// How many letters the labels cycle through.
const LABELS: usize = 26;

/// `zscore(X)` of a `float32` column summed `pairwise` (or in order, as numpy sums down the
/// columns of a 2-D array): the values minus their mean over their standard deviation plus
/// `EPS`, in `f32`. Writes into `out` via `write` using reusable `centred` and `squares` buffers.
fn zscore_f32_into(
    column: &[f32],
    pairwise: bool,
    centred: &mut Vec<f32>,
    squares: &mut Vec<f32>,
    mut write: impl FnMut(usize, f32),
) {
    let n = column.len() as f32;
    let sum = |v: &[f32]| {
        if pairwise {
            pairwise_sum(v)
        } else {
            v.iter().fold(0.0, |s, &x| s + x)
        }
    };
    let mean = sum(column) / n;
    centred.clear();
    centred.extend(column.iter().map(|&v| v - mean));
    squares.clear();
    squares.extend(centred.iter().map(|&d| d * d));
    let denom = (sum(squares) / n).sqrt() + EPS32;
    for (i, &d) in centred.iter().enumerate() {
        write(i, d / denom);
    }
}

/// `zscore(X)` of a `float32` column returning a new `Vec<f32>`.
#[cfg(test)]
fn zscore_f32(column: &[f32], pairwise: bool) -> Vec<f32> {
    let mut out = vec![0.0f32; column.len()];
    let mut centred = Vec::with_capacity(column.len());
    let mut squares = Vec::with_capacity(column.len());
    zscore_f32_into(column, pairwise, &mut centred, &mut squares, |i, v| {
        out[i] = v;
    });
    out
}

/// `zscore(X)` of a `float64` column, summed in order, writing directly via `write`.
fn zscore_f64_into(column: &[f64], mut write: impl FnMut(usize, f64)) {
    let n = column.len() as f64;
    let mean = column.iter().fold(0.0, |s, &x| s + x) / n;
    let denom = (column.iter().fold(0.0, |s, &x| s + (x - mean) * (x - mean)) / n).sqrt() + EPS;
    for (i, &v) in column.iter().enumerate() {
        write(i, (v - mean) / denom);
    }
}

/// The feature of every coarse frame: `zscore` of the chroma and of the timbre and twice that of
/// the loudness (`loud01`, 0 to 1), side by side.
pub fn feature_stack(
    chroma: &[[f64; 12]],
    timbre: &[[f64; 12]],
    loud01: &[f64],
    params: &Params,
) -> Vec<Feature> {
    let n = chroma.len();
    let mut stack = vec![[0.0; FEATURES]; n];
    let mut col_f32 = Vec::with_capacity(n);
    let mut centred = Vec::with_capacity(n);
    let mut squares = Vec::with_capacity(n);
    let mut col_f64 = Vec::with_capacity(n);
    for c in 0..12 {
        col_f32.clear();
        col_f32.extend(chroma.iter().map(|row| row[c] as f32));
        zscore_f32_into(&col_f32, false, &mut centred, &mut squares, |i, z| {
            stack[i][c] = f64::from(z);
        });
        col_f64.clear();
        col_f64.extend(timbre.iter().map(|row| row[c]));
        zscore_f64_into(&col_f64, |i, z| {
            stack[i][12 + c] = z;
        });
    }
    col_f32.clear();
    col_f32.extend(loud01.iter().map(|&v| v as f32));
    zscore_f32_into(&col_f32, true, &mut centred, &mut squares, |i, z| {
        stack[i][24] = params.loud_weight * f64::from(z);
    });
    stack
}

/// The mean of the features `from..to`, summed in order.
fn mean_feature(stack: &[Feature], from: usize, to: usize) -> Feature {
    let mut sum = [0.0; FEATURES];
    for row in &stack[from..to] {
        sum.iter_mut().zip(row).for_each(|(s, v)| *s += v);
    }
    sum.map(|s| s / (to - from) as f64)
}

/// `np.linalg.norm` of a feature.
fn norm(v: &Feature) -> f64 {
    pairwise_sum(&v.map(|x| x * x)).sqrt()
}

fn dot(a: &Feature, b: &Feature) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// `np.linspace(-1, 1, num)`.
#[cfg(test)]
fn linspace_unit(num: usize) -> Vec<f64> {
    let step = 2.0 / (num - 1) as f64;
    let mut out: Vec<f64> = (0..num).map(|i| i as f64 * step + -1.0).collect();
    out[num - 1] = 1.0;
    out
}

/// `novelty(X, K)`: the Foote novelty of the cosine self-similarity of the rows of `x`, kernel
/// half-width `k`, as the correlation of a checkerboard kernel (Gaussian-tapered) along the
/// diagonal of the similarity (edge-padded), clipped at 0 and scaled so that its highest value
/// is 1. The similarity is held as a band only: the `k`-wide diagonals the kernel can reach, made
/// once, and each point reads its window from that table.
pub fn novelty(x: &[Feature], k: usize) -> Vec<f64> {
    let n = x.len();
    if n == 0 {
        return vec![];
    }
    let unit: Vec<Feature> = x
        .iter()
        .map(|row| {
            let norm = norm(row) + EPS;
            row.map(|v| v / norm)
        })
        .collect();
    let m = 2 * k;
    let step = 2.0 / (m - 1) as f64;
    let g: Vec<f64> = (0..m)
        .map(|i| {
            let v = if i + 1 == m {
                1.0
            } else {
                i as f64 * step + -1.0
            };
            (-0.5 * (v * 2.0) * (v * 2.0)).exp()
        })
        .collect();
    // The kernel: its taper, positive where both indices are on the same side of the middle.
    let mut kernel = vec![0.0; m * m];
    for a in 0..m {
        let ga = g[a];
        let a_left = a < k;
        let row = a * m;
        for b in a..m {
            let sign = if a_left == (b < k) { 1.0 } else { -1.0 };
            let val = sign * (ga * g[b]);
            kernel[row + b] = val;
            kernel[b * m + a] = val;
        }
    }
    let mut sim = vec![0.0; n * m];
    for p in 0..n {
        let max_d = m.min(n - p);
        let row = &mut sim[p * m..p * m + max_d];
        let up = &unit[p];
        for (d, slot) in row.iter_mut().enumerate() {
            *slot = dot(up, &unit[p + d]);
        }
    }
    let mut at = vec![0usize; m];
    let mut window = vec![0.0; m * m];
    let mut nov: Vec<f64> = Vec::with_capacity(n);
    for i in 0..n {
        if i >= k && i + k <= n {
            // Interior frame: no edge clamping or indirection needed.
            let base = (i - k) * m;
            for a in 0..m {
                let sim_row = base + a * m;
                let win_a = a * m;
                for b in a..m {
                    let s = sim[sim_row + (b - a)];
                    let val = s * kernel[win_a + b];
                    window[win_a + b] = val;
                    window[b * m + a] = val;
                }
            }
        } else {
            for (a, slot) in at.iter_mut().enumerate() {
                *slot = (i as isize + a as isize - k as isize).clamp(0, n as isize - 1) as usize;
            }
            for a in 0..m {
                let lo = at[a];
                let sim_row = lo * m;
                let win_a = a * m;
                for b in a..m {
                    let hi = at[b];
                    let s = sim[sim_row + (hi - lo)];
                    let val = s * kernel[win_a + b];
                    window[win_a + b] = val;
                    window[b * m + a] = val;
                }
            }
        }
        nov.push(pairwise_sum(&window).max(0.0));
    }
    let top = nov.iter().copied().fold(f64::NEG_INFINITY, f64::max) + EPS;
    nov.iter_mut().for_each(|v| *v /= top);
    nov
}

/// `peaks(x, radius, thresh)`: the indices of the values that are the highest within `radius`
/// either side (every one of equal values) and at least `thresh`.
pub fn peaks(x: &[f64], radius: usize, thresh: f64) -> Vec<usize> {
    let (mut buf, mut mx) = (Vec::new(), vec![0.0; x.len()]);
    maximum_filter1d(x, 2 * radius + 1, &mut buf, &mut mx);
    (0..x.len())
        .filter(|&i| x[i] == mx[i] && x[i] >= thresh)
        .collect()
}

/// What `sections` needs of the rest of the analysis.
pub struct SectionInput<'a> {
    /// The feature of each coarse frame, and the times and loudness (0 to 1) of the frames.
    pub stack: &'a [Feature],
    pub ctimes: &'a [f64],
    pub loud01: &'a [f64],
    /// The beats (s), as found, and as the chart has them with their bar positions.
    pub beats_t: &'a [f64],
    pub beats: &'a [Beat],
    pub meter_confidence: f64,
    pub duration: f64,
}

/// The half-width of the novelty kernel and the least length of a section, both in units: the
/// seconds of `compare_seconds` and `section_seconds` over the length of a unit, and at least
/// `min_kernel` and `min_section_units` (one each by default: a kernel has a unit either side of
/// its centre in Foote's definition, and a section is at least a unit, so the seconds decide
/// wherever a unit is shorter than they are).
fn kernel_and_minlen(params: &Params, unit: f64) -> (usize, usize) {
    let k = params
        .min_kernel
        .max(round_half_even(params.compare_seconds / unit) as usize);
    let minlen = params
        .min_section_units
        .max(round_half_even(params.section_seconds / unit) as usize);
    (k, minlen)
}

/// The sections of the song. The units are the beats (so a section starts on one), or half
/// seconds when there is no beat; each unit's feature is the mean of its frames', lightly
/// smoothed. The novelty is compared 10 s either side; the sections are at least 8 s long and
/// there is at most one per 12 s of song; with a meter that is sure their starts move to the
/// nearest downbeat.
pub fn sections(i: &SectionInput, params: &Params) -> Vec<Section> {
    sections_smoothed(i, params, None)
}

/// [`sections`] with the units' features averaged over `window` units (1: not smoothed) in place of
/// the analysis's own (`None`: `smooth`, each unit with the one before it). Only a tool that
/// compares smoothing windows passes one.
#[doc(hidden)]
pub fn sections_smoothed(i: &SectionInput, params: &Params, window: Option<usize>) -> Vec<Section> {
    let nc = i.stack.len();
    if nc == 0 {
        return vec![];
    }
    let (mut edges, unit_t, unit): (Vec<usize>, Vec<f64>, f64) = if i.beats.is_empty() {
        let step = (params.half_second * CFPS) as usize;
        let edges: Vec<usize> = (0..nc).step_by(step).collect();
        let unit_t = edges.iter().map(|&e| i.ctimes[e]).collect();
        (edges, unit_t, step as f64 / CFPS)
    } else {
        let edges = i
            .beats_t
            .iter()
            .map(|&t| searchsorted(i.ctimes, t).min(nc - 1))
            .collect();
        let gaps: Vec<f64> = i.beats_t.windows(2).map(|w| w[1] - w[0]).collect();
        (edges, i.beats_t.to_vec(), median(&gaps))
    };
    let (k, minlen) = kernel_and_minlen(params, unit);
    edges.push(nc);
    let mut u: Vec<Feature> = edges
        .windows(2)
        .map(|w| mean_feature(i.stack, w[0], (w[0] + 1).max(w[1])))
        .collect();
    match window {
        None => smooth(&mut u),
        Some(size) => smooth_by(&mut u, size),
    }
    let nov = novelty(&u, k);
    let n = u.len();
    let mut cuts: Vec<usize> = peaks(&nov, minlen, params.section_threshold)
        .into_iter()
        .filter(|&c| minlen <= c && c + minlen / 2 <= n)
        .collect();
    // The highest first (equal ones in time order), as many as the song's length allows.
    cuts.sort_by(|&a, &b| nov[b].total_cmp(&nov[a]));
    cuts.truncate(1.max((i.duration / params.seconds_per_section) as usize));
    cuts.sort_unstable();
    let down: Vec<usize> = (0..i.beats.len())
        .filter(|&b| i.beats[b].pos == 0)
        .collect();
    if !i.beats.is_empty() && i.meter_confidence >= params.snap_confidence && !down.is_empty() {
        let snapped: BTreeSet<usize> = cuts.iter().map(|&c| nearest(&down, c)).collect();
        cuts = snapped.into_iter().collect();
    }
    let mut bounds = vec![0];
    bounds.extend(&cuts);
    bounds.push(n);
    let mut prototypes: Vec<Feature> = vec![];
    let mut proto_units: Vec<Feature> = vec![];
    let mut labels: Vec<usize> = vec![];
    let mut out = vec![];
    let mut inside: Vec<f32> = vec![];
    let mut c_start = 0usize;
    for w in bounds.windows(2).filter(|w| w[1] > w[0]) {
        let (a, b) = (w[0], w[1]);
        let mean = mean_feature(&u, a, b);
        let length = norm(&mean) + EPS;
        let v = mean.map(|x| x / length);
        let mut best: Option<(usize, f64)> = None;
        for (j, pu) in proto_units.iter().enumerate() {
            let s = dot(&v, pu);
            match best {
                Some((_, bs)) if bs >= s => {}
                _ => best = Some((j, s)),
            }
        }
        match best {
            Some((j, s)) if s > params.same_section => {
                labels.push(j);
                prototypes[j].iter_mut().zip(&v).for_each(|(p, x)| *p += x);
                let pl = norm(&prototypes[j]) + EPS;
                proto_units[j] = prototypes[j].map(|x| x / pl);
            }
            _ => {
                labels.push(prototypes.len());
                prototypes.push(v);
                let pl = norm(&v) + EPS;
                proto_units.push(v.map(|x| x / pl));
            }
        }
        let label = labels[labels.len() - 1];
        let start = if a == 0 { 0.0 } else { unit_t[a] };
        let end = if b >= n { i.duration } else { unit_t[b] };
        inside.clear();
        while c_start < nc && i.ctimes[c_start] < start {
            c_start += 1;
        }
        let mut c = c_start;
        while c < nc && i.ctimes[c] < end {
            inside.push(i.loud01[c] as f32);
            c += 1;
        }
        out.push(Section {
            start: round_to(start, 3),
            end: round_to(end, 3),
            label: char::from(b'A' + (label % LABELS) as u8).to_string(),
            energy: round_to(mean_loudness(&inside), 2),
            repeat: labels[..labels.len() - 1]
                .iter()
                .filter(|&&l| l == label)
                .count() as u32,
            confidence: if a == 0 { 1.0 } else { round_to(nov[a], 2) },
        });
    }
    out
}

/// The mean of `float32` values as `np.mean` makes it (summed pairwise in `f32`), 0 for none.
fn mean_loudness(values: &[f32]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    f64::from((f64::from(pairwise_sum(values)) / values.len() as f64) as f32)
}

/// `uniform_filter1d(U, 2, axis=0)`: each feature averaged with the unit before it.
fn smooth(u: &mut [Feature]) {
    smooth_by(u, 2);
}

/// `uniform_filter1d(U, size, axis=0)`; a `size` of 0 or 1 leaves the features as they are.
fn smooth_by(u: &mut [Feature], size: usize) {
    let n = u.len();
    if size <= 1 || n == 0 {
        return;
    }
    let before = size / 2;
    let after = size - before - 1;
    let mut column = Vec::with_capacity(n);
    let mut buf = Vec::with_capacity(before + n + after);
    let size_f = size as f64;
    for c in 0..FEATURES {
        column.clear();
        column.extend(u.iter().map(|row| row[c]));
        buf.clear();
        buf.extend((-(before as isize)..0).map(|i| column[reflect(i, n)]));
        buf.extend_from_slice(&column);
        buf.extend((n..n + after).map(|i| column[reflect(i as isize, n)]));
        let mut sum: f64 = buf[..size.min(buf.len())].iter().sum();
        for (i, row) in u.iter_mut().enumerate() {
            row[c] = sum / size_f;
            if i + size < buf.len() {
                sum += buf[i + size] - buf[i];
            }
        }
    }
}

/// The value of `down` nearest `to` (the first of two equally near).
fn nearest(down: &[usize], to: usize) -> usize {
    let distance = |d: usize| d.abs_diff(to);
    down.iter().copied().fold(down[0], |best, d| {
        if distance(d) < distance(best) {
            d
        } else {
            best
        }
    })
}

/// The phrase starts: the novelty (kernel half-width 8) of the features averaged over quarter
/// seconds, its peaks (6 units either side, from 0.3) where there is sound (`voiced` is 1 at a coarse
/// frame over the Tech 3342 gate, 0 under it), as `[t, strength]`.
pub fn phrase_starts(
    stack: &[Feature],
    ctimes: &[f64],
    loud01: &[f64],
    params: &Params,
) -> Vec<[f64; 2]> {
    let step = 1.max((params.phrase_unit * CFPS) as usize);
    let count = stack.len().div_ceil(step);
    let mut starts = Vec::with_capacity(count);
    let mut units = Vec::with_capacity(count);
    let mut a = 0;
    while a < stack.len() {
        starts.push(a);
        units.push(mean_feature(stack, a, (a + step).min(stack.len())));
        a += step;
    }
    let nov = novelty(&units, params.phrase_kernel);
    peaks(&nov, params.phrase_radius, params.phrase_threshold)
        .into_iter()
        .filter(|&p| loud01[starts[p]] > 0.0)
        .map(|p| [round_to(ctimes[starts[p]], 3), round_to(nov[p], 2)])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::array;

    /// `Params::min_kernel` and `Params::min_section_units` are the least a kernel and a section
    /// can be: one unit (Foote's kernel has a unit either side of its centre; a section is a unit
    /// at least). Their defaults are those, `validate` refuses less, and the seconds decide
    /// wherever a unit is shorter than they are (a beat of 1 s or less, the half seconds).
    #[test]
    fn a_kernel_and_a_section_are_at_least_one_unit() {
        let p = Params::default();
        assert_eq!((p.min_kernel, p.min_section_units), (1, 1));
        assert!(
            Params {
                min_kernel: 0,
                ..Params::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            Params {
                min_section_units: 0,
                ..Params::default()
            }
            .validate()
            .is_err()
        );
        // Half seconds: 10 s and 8 s are 20 and 16 units; a beat of 1 s: 10 and 8.
        assert_eq!(kernel_and_minlen(&p, 0.5), (20, 16));
        assert_eq!(kernel_and_minlen(&p, 1.0), (10, 8));
        // A unit longer than the seconds (an extreme tempo) is a kernel of one unit.
        assert_eq!(kernel_and_minlen(&p, 30.0), (1, 1));
        assert_eq!(kernel_and_minlen(&p, 12.0), (1, 1));
    }

    /// The smoothing is a window of two units (the unit and the one before it); a window of one
    /// leaves the features as they are, and `sections` is `sections_smoothed` with the default
    /// (the smoothing is kept: a window of one scored lower in the evaluation).
    #[test]
    fn the_smoothing_is_a_window_of_two_units_and_one_is_none() {
        let rows: Vec<Feature> = (0..6)
            .map(|i| [if i == 3 { 4.0 } else { 0.0 }; FEATURES])
            .collect();
        let mut one = rows.clone();
        smooth_by(&mut one, 1);
        assert_eq!(one, rows);
        let mut two = rows.clone();
        smooth(&mut two);
        // Each unit is the mean of itself and the one before it (the first reflects).
        assert_eq!(two[3][0], 2.0);
        assert_eq!(two[4][0], 2.0);
        assert_eq!(two[2][0], 0.0);
        let stack: Vec<Feature> = (0..80)
            .map(|i| {
                array::from_fn(|j| ((i / 20) as f64 + 0.3 * j as f64).sin() + (i % 3) as f64 * 0.1)
            })
            .collect();
        let ctimes: Vec<f64> = (0..80).map(|i| i as f64 * 0.5).collect();
        let loud01 = vec![0.5; 80];
        let input = SectionInput {
            stack: &stack,
            ctimes: &ctimes,
            loud01: &loud01,
            beats_t: &[],
            beats: &[],
            meter_confidence: 0.0,
            duration: 40.0,
        };
        let p = Params::default();
        assert_eq!(sections(&input, &p), sections_smoothed(&input, &p, Some(2)));
    }

    #[test]
    fn linspace_has_exact_ends() {
        let v = linspace_unit(8);
        assert_eq!((v[0], v[7]), (-1.0, 1.0));
        // np.linspace(-1, 1, 8)[3]
        assert_eq!(v[3], -0.1428571428571429);
    }

    #[test]
    fn zscore_sums_as_numpy_does() {
        let x = [0.1f32, 0.5, 0.2, 0.9, 0.4, 0.3, 0.8, 0.7, 0.05, 0.6];
        // zscore of a float32 array's first column (summed in order), numpy's values
        let want = [
            -1.2692745923995972,
            0.16089391708374023,
            -0.9117324352264404,
            1.5910624265670776,
            -0.19664819538593292,
            -0.5541903376579285,
            1.2335203886032104,
            0.8759781718254089,
            -1.4480456113815308,
            0.5184361338615417,
        ];
        let got: Vec<f64> = zscore_f32(&x, false).into_iter().map(f64::from).collect();
        assert_eq!(got, want);
        // and of the single column (n, 1), summed pairwise
        let x = [0.9f32, 0.2, 0.4, 0.3, 0.8, 0.1, 0.7, 0.6, 0.5, 0.35];
        let want = [
            1.666344165802002,
            -1.1443567276000977,
            -0.3412993252277374,
            -0.7428280115127563,
            1.2648155689239502,
            -1.5458855628967285,
            0.8632867336273193,
            0.46175819635391235,
            0.06022936850786209,
            -0.5420637130737305,
        ];
        let got: Vec<f64> = zscore_f32(&x, true).into_iter().map(f64::from).collect();
        assert_eq!(got, want);
    }

    #[test]
    fn novelty_matches_the_python() {
        // novelty(X, 4) of 14 rows that change at the 8th, numpy's values
        let x: Vec<Feature> = (0..14)
            .map(|i| {
                array::from_fn(|j| {
                    (0.5 * i as f64 * (j + 1) as f64 + j as f64).sin()
                        + if i >= 7 && j % 3 == 0 { 3.0 } else { 0.0 }
                })
            })
            .collect();
        let want = [
            0.33074373482428826,
            0.9999999998381282,
            0.6295374478033786,
            0.4983779776274738,
            0.4490019127670815,
            0.571689855086509,
            0.6758172840089889,
            0.8278053795901337,
            0.32099378568245834,
            0.1323980757029829,
            0.07442506240635564,
            0.01133213514236954,
            0.10342195271901189,
            0.15430574217803125,
        ];
        let got = novelty(&x, 4);
        for (a, b) in got.iter().zip(want) {
            assert!((a - b).abs() < 1e-12, "{got:?}");
        }
    }

    #[test]
    fn peaks_keep_every_equal_maximum() {
        let x = [0.0, 0.5, 0.5, 0.1, 0.9, 0.0];
        assert_eq!(peaks(&x, 1, 0.2), vec![1, 2, 4]);
        assert_eq!(peaks(&x, 3, 0.2), vec![4]);
        assert_eq!(peaks(&x, 1, 0.6), vec![4]);
    }

    #[test]
    fn nearest_takes_the_first_of_two() {
        assert_eq!(nearest(&[0, 4, 8], 6), 4);
        assert_eq!(nearest(&[0, 4, 8], 7), 8);
        assert_eq!(nearest(&[3], 100), 3);
    }
}
