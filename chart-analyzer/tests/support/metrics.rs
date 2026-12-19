//! The evaluation metrics of the tests: pure functions, no I/O, and their tests.
//!
//! The beat and onset metrics are ports of `mir_eval` (https://github.com/mir-evaluation/mir_eval,
//! MIT licence, Copyright (c) 2014 Colin Raffel and others); each function names the one it
//! follows. Nothing here calls Python. The tempo accuracies follow Gouyon et al., "An experimental
//! comparison of audio tempo induction algorithms", IEEE TASLP 14(5), 2006.
//!
//! The file is included by path (`#[path = "support/metrics.rs"] mod metrics;`) in the tests that
//! use it, which run the tests below.
#![allow(dead_code)]

/// Window (s) of the beat F-measure: `mir_eval.beat.f_measure`, `f_measure_threshold=0.07`.
pub const BEAT_WINDOW: f64 = 0.07;
/// Window (s) of the onset F-measure: `mir_eval.onset.f_measure`, `window=0.05`.
pub const ONSET_WINDOW: f64 = 0.05;
/// Bins of the information gain histogram: `mir_eval.beat.information_gain`, `bins=41`.
pub const IG_BINS: usize = 41;
/// Tempo tolerance of Acc1 and Acc2 (Gouyon et al. 2006): 4 %.
pub const TEMPO_TOL: f64 = 0.04;
/// Bins of the reliability diagram.
pub const ECE_BINS: usize = 10;

/// Precision, recall and F-measure.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Prf {
    pub p: f64,
    pub r: f64,
    pub f: f64,
}

/// `mir_eval.util.f_measure` with `beta=1`; 0 when both are 0.
fn f_of(p: f64, r: f64) -> f64 {
    if p + r > 0.0 {
        2.0 * p * r / (p + r)
    } else {
        0.0
    }
}

fn sorted(v: &[f64]) -> Vec<f64> {
    let mut v = v.to_vec();
    v.sort_by(f64::total_cmp);
    v
}

/// `mir_eval.util.match_events`: a largest set of pairs `(i, j)` with `estimated[j] - window <=
/// reference[i] <= estimated[j] + window` (the window edge counts, computed as `mir_eval`'s
/// `_fast_hit_windows` does), each event in at most one pair. For two sorted lists and a window
/// that is the same size everywhere, walking both lists once and pairing the first that fit
/// gives a maximum matching, as the bipartite matching of `mir_eval` does. Both must be sorted.
pub fn match_events(reference: &[f64], estimated: &[f64], window: f64) -> Vec<(usize, usize)> {
    let (mut i, mut j, mut out) = (0, 0, vec![]);
    while i < reference.len() && j < estimated.len() {
        if reference[i] > estimated[j] + window {
            j += 1;
        } else if reference[i] < estimated[j] - window {
            i += 1;
        } else {
            out.push((i, j));
            i += 1;
            j += 1;
        }
    }
    out
}

/// `mir_eval.beat.f_measure` and `mir_eval.onset.f_measure`: events within `window` of each
/// other are matched one to one; 0 for all when either list is empty. No `trim_beats`.
pub fn prf(reference: &[f64], estimated: &[f64], window: f64) -> Prf {
    if reference.is_empty() || estimated.is_empty() {
        return Prf {
            p: 0.0,
            r: 0.0,
            f: 0.0,
        };
    }
    let (reference, estimated) = (sorted(reference), sorted(estimated));
    let hits = match_events(&reference, &estimated, window).len() as f64;
    let (p, r) = (hits / estimated.len() as f64, hits / reference.len() as f64);
    Prf {
        p,
        r,
        f: f_of(p, r),
    }
}

/// `mir_eval.beat.trim_beats`: the beats from `min_beat_time` (5 s in mir_eval) on. The analysis
/// does not call it (the first seconds count); the tests do, because the expected scores of
/// mir_eval's fixtures come from `mir_eval.beat.evaluate`, which does.
pub fn trim_beats(beats: &[f64], min_beat_time: f64) -> Vec<f64> {
    beats
        .iter()
        .copied()
        .filter(|&t| t >= min_beat_time)
        .collect()
}

/// Beat F-measure at 70 ms.
pub fn beat_f(reference: &[f64], estimated: &[f64]) -> f64 {
    prf(reference, estimated, BEAT_WINDOW).f
}

/// Onset F-measure and the median signed offset (estimated minus reference, s). The offset pairs
/// each reference onset with the *nearest* estimated one (minimum distance, no one-to-one rule),
/// counting those within `window` (`None` when there are none), so that it does not depend on
/// which of two equally good matches the F-measure's matching took.
pub fn onset_f(reference: &[f64], estimated: &[f64], window: f64) -> (Prf, Option<f64>) {
    let score = prf(reference, estimated, window);
    let estimated = sorted(estimated);
    let offsets: Vec<f64> = reference
        .iter()
        .filter_map(|&r| {
            let k = estimated.partition_point(|&e| e < r);
            let before = k.checked_sub(1).map(|i| estimated[i] - r);
            let after = estimated.get(k).map(|e| e - r);
            let d = match (before, after) {
                (Some(b), Some(a)) => Some(if a.abs() <= b.abs() { a } else { b }),
                (b, a) => b.or(a),
            };
            d.filter(|d| d.abs() <= window)
        })
        .collect();
    (score, median(&offsets))
}

/// Events are sorted and grouped into clusters by single linkage: an event joins the cluster
/// when it is at most `gap` after the *previous raw event*; each cluster becomes its mean. A
/// rolled chord (`[0.799, 0.827, 0.831]`) is one onset at its mean, whichever note came first.
/// (madmom's `combine_events` compares each event with the running mean of the cluster instead,
/// which can split a long roll that single linkage keeps whole; this follows the plan's rule.)
pub fn merge_close(events: &[f64], gap: f64) -> Vec<f64> {
    let mut out = vec![];
    let (mut sum, mut n, mut prev) = (0.0, 0usize, f64::NEG_INFINITY);
    for t in sorted(events) {
        if n > 0 && t - prev > gap {
            out.push(sum / n as f64);
            (sum, n) = (0.0, 0);
        }
        sum += t;
        n += 1;
        prev = t;
    }
    if n > 0 {
        out.push(sum / n as f64);
    }
    out
}

pub fn median(v: &[f64]) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    let v = sorted(v);
    let n = v.len();
    Some(if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    })
}

pub fn mean(v: &[f64]) -> Option<f64> {
    (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
}

/// Python's `v[i]` for a possibly negative `i` (a negative index counts from the end).
fn at(v: &[f64], i: isize) -> f64 {
    v[if i < 0 { v.len() as isize + i } else { i } as usize]
}

/// `mir_eval.beat._get_reference_beat_variations`: the beats, the off-beats, the double tempo,
/// and the half tempo from the first and from the second beat.
fn reference_variations(reference: &[f64]) -> [Vec<f64>; 5] {
    let n = reference.len();
    // `np.interp(np.arange(0, n - 0.5, 0.5), ...)`: the beats and the midpoints between them.
    let mut double = Vec::with_capacity(2 * n);
    for (k, &t) in reference.iter().enumerate() {
        double.push(t);
        if k + 1 < n {
            double.push(t + (reference[k + 1] - t) * 0.5);
        }
    }
    [
        reference.to_vec(),
        double.iter().skip(1).step_by(2).copied().collect(),
        double.clone(),
        reference.iter().step_by(2).copied().collect(),
        reference.iter().skip(1).step_by(2).copied().collect(),
    ]
}

/// The four scores of `mir_eval.beat.continuity` with its defaults (phase and period threshold
/// 0.175).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Continuity {
    pub cml_c: f64,
    pub cml_t: f64,
    pub aml_c: f64,
    pub aml_t: f64,
}

/// `mir_eval.beat.continuity`, line by line, quirks included (the accuracies divide by the larger
/// of the two beat counts; a negative index wraps as it does in Python). Both lists must be
/// sorted. All 0 when either has at most one beat.
pub fn continuity(reference: &[f64], estimated: &[f64]) -> Continuity {
    const PHASE: f64 = 0.175;
    const PERIOD: f64 = 0.175;
    let zero = Continuity {
        cml_c: 0.0,
        cml_t: 0.0,
        aml_c: 0.0,
        aml_t: 0.0,
    };
    if estimated.len() <= 1 || reference.len() <= 1 {
        return zero;
    }
    let (mut continuous, mut total) = (vec![], vec![]);
    for reference in reference_variations(reference) {
        if reference.is_empty() {
            continue;
        }
        let n_annotations = reference.len().max(estimated.len());
        let mut used = vec![false; n_annotations];
        let mut successes = vec![0.0f64; n_annotations];
        for m in 0..estimated.len() {
            let mut success = false;
            // `np.argmin`: the first of equal differences.
            let (mut nearest, mut min_difference) = (0, f64::INFINITY);
            for (k, &r) in reference.iter().enumerate() {
                let d = (estimated[m] - r).abs();
                if d < min_difference {
                    (nearest, min_difference) = (k, d);
                }
            }
            if !used[nearest] {
                let (phase, period);
                if m == 0 || nearest == 0 {
                    let reference_interval = if nearest + 1 < reference.len() {
                        reference[nearest + 1] - reference[nearest]
                    } else {
                        at(&reference, nearest as isize) - at(&reference, nearest as isize - 1)
                    };
                    let estimated_interval = if m + 1 < estimated.len() {
                        estimated[m + 1] - estimated[m]
                    } else {
                        estimated[m] - at(estimated, m as isize - 1)
                    };
                    if reference_interval == 0.0 {
                        phase = if min_difference == 0.0 {
                            1.0
                        } else {
                            f64::INFINITY
                        };
                        period = if estimated_interval == 0.0 {
                            0.0
                        } else {
                            f64::INFINITY
                        };
                    } else {
                        phase = (min_difference / reference_interval).abs();
                        period = (1.0 - estimated_interval / reference_interval).abs();
                    }
                } else {
                    let reference_interval = reference[nearest] - reference[nearest - 1];
                    phase = (min_difference / reference_interval).abs();
                    let estimated_interval = estimated[m] - estimated[m - 1];
                    period = (1.0 - estimated_interval / reference_interval).abs();
                }
                if phase < PHASE && period < PERIOD {
                    used[nearest] = true;
                    success = true;
                }
            }
            successes[m] = f64::from(success);
        }
        // Zeros at both ends, so that the longest run is found between two failures.
        let mut padded = vec![0.0];
        padded.extend_from_slice(&successes);
        padded.push(0.0);
        let failures: Vec<usize> = (0..padded.len()).filter(|&k| padded[k] == 0.0).collect();
        let longest = failures.windows(2).map(|w| w[1] - w[0]).max().unwrap_or(1) - 1;
        let n = successes.len() as f64;
        continuous.push(longest as f64 / n);
        total.push(successes.iter().sum::<f64>() / n);
    }
    let max = |v: &[f64]| v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    Continuity {
        cml_c: continuous[0],
        cml_t: total[0],
        aml_c: max(&continuous),
        aml_t: max(&total),
    }
}

/// `mir_eval.beat._get_entropy`, quirks included: for the first annotation the interval is the
/// one before it (which wraps to the last one, as in Python), and for any annotation but the
/// last the `else` branch is the one that sets the interval.
fn beat_error_entropy(reference: &[f64], estimated: &[f64], bins: usize) -> f64 {
    let n_ref = reference.len();
    let mut beat_error = Vec::with_capacity(estimated.len());
    for &e in estimated {
        let (mut closest, mut best) = (0, f64::INFINITY);
        for (k, &r) in reference.iter().enumerate() {
            let d = (e - r).abs();
            if d < best {
                (closest, best) = (k, d);
            }
        }
        let absolute_error = e - reference[closest];
        let interval = if closest == n_ref - 1 {
            0.5 * (reference[n_ref - 1] - reference[n_ref - 2])
        } else if absolute_error < 0.0 {
            0.5 * (reference[closest] - at(reference, closest as isize - 1))
        } else {
            0.5 * (reference[closest + 1] - reference[closest])
        };
        beat_error.push(0.5 * absolute_error / interval);
    }
    // `np.mod(beat_error + 0.5, -1) + 0.5`: into (-0.5, 0.5].
    for v in &mut beat_error {
        let a = *v + 0.5;
        *v = (a - a.ceil()) + 0.5;
    }
    // `np.linspace(-0.5, 0.5, bins + 1)` and `np.histogram`: bin `k` is `edges[k] <= x <
    // edges[k + 1]`, the last one closed.
    let step = 1.0 / bins as f64;
    let mut edges: Vec<f64> = (0..=bins).map(|k| -0.5 + k as f64 * step).collect();
    edges[bins] = 0.5;
    let mut counts = vec![0.0f64; bins];
    for &x in &beat_error {
        // Also skips NaN and infinity (an interval of 0 between duplicate beats), as
        // `np.histogram` does with explicit bin edges.
        if !(x >= edges[0] && x <= edges[bins]) {
            continue;
        }
        let k = if x == edges[bins] {
            bins - 1
        } else {
            edges.partition_point(|&edge| edge <= x) - 1
        };
        counts[k] += 1.0;
    }
    let sum: f64 = counts.iter().sum();
    if sum == 0.0 {
        // numpy divides 0 by 0 here and gets NaN.
        return f64::NAN;
    }
    -counts
        .iter()
        .map(|&c| {
            let p = if c == 0.0 { 1.0 } else { c / sum };
            p * p.log2()
        })
        .sum::<f64>()
}

/// `mir_eval.beat.information_gain`: the K-L divergence of the beat error histogram to a uniform
/// one, from the larger of the two entropies (reference to estimated and back), over `log2(bins)`.
/// 0 when either has at most one beat.
pub fn information_gain(reference: &[f64], estimated: &[f64], bins: usize) -> f64 {
    if estimated.len() <= 1 || reference.len() <= 1 {
        return 0.0;
    }
    let forward = beat_error_entropy(reference, estimated, bins);
    let backward = beat_error_entropy(estimated, reference, bins);
    let norm = (bins as f64).log2();
    // `if forward > backward` as in mir_eval, so that a NaN entropy is handled as it is there.
    let larger = if forward > backward {
        forward
    } else {
        backward
    };
    (norm - larger) / norm
}

/// How the estimated tempo relates to the truth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TempoClass {
    Ok,
    Double,
    Half,
    Other,
    None,
}

impl TempoClass {
    pub const ALL: [TempoClass; 5] = [
        TempoClass::Ok,
        TempoClass::Double,
        TempoClass::Half,
        TempoClass::Other,
        TempoClass::None,
    ];

    pub fn name(self) -> &'static str {
        match self {
            TempoClass::Ok => "ok",
            TempoClass::Double => "double",
            TempoClass::Half => "half",
            TempoClass::Other => "other",
            TempoClass::None => "none",
        }
    }
}

/// The tempo (bpm) of beats: 60 over the median inter-beat interval. `None` under two beats.
pub fn truth_tempo(beats: &[f64]) -> Option<f64> {
    let beats = sorted(beats);
    let intervals: Vec<f64> = beats.windows(2).map(|w| w[1] - w[0]).collect();
    median(&intervals).filter(|&m| m > 0.0).map(|m| 60.0 / m)
}

/// Whether `estimated` is within 4 % of `factor` times `truth`.
fn within(estimated: f64, truth: f64, factor: f64) -> bool {
    (estimated / (truth * factor) - 1.0).abs() <= TEMPO_TOL
}

/// Acc1: within 4 % of the truth.
pub fn tempo_acc1(estimated: f64, truth: f64) -> bool {
    estimated > 0.0 && within(estimated, truth, 1.0)
}

/// Acc2: within 4 % of the truth times 1, 2, 1/2, 3 or 1/3.
pub fn tempo_acc2(estimated: f64, truth: f64) -> bool {
    estimated > 0.0
        && [1.0, 2.0, 0.5, 3.0, 1.0 / 3.0]
            .into_iter()
            .any(|f| within(estimated, truth, f))
}

/// `none` for no tempo (0 bpm), else `ok`, `double` (twice the truth), `half` or `other` (which
/// includes the thirds, so that Acc2 can be true for it).
pub fn tempo_class(estimated: f64, truth: f64) -> TempoClass {
    if estimated <= 0.0 {
        TempoClass::None
    } else if within(estimated, truth, 1.0) {
        TempoClass::Ok
    } else if within(estimated, truth, 2.0) {
        TempoClass::Double
    } else if within(estimated, truth, 0.5) {
        TempoClass::Half
    } else {
        TempoClass::Other
    }
}

/// One bin of a reliability diagram: how many beats, the sum of their confidences, and how many
/// were right.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Bin {
    pub n: f64,
    pub conf: f64,
    pub hit: f64,
}

/// The reliability bins of `confidences` against whether each beat is within `BEAT_WINDOW` of a
/// truth beat (`reference` sorted), in `ECE_BINS` equal bins of the confidence; 1 is in the last.
pub fn reliability_bins(confidences: &[f64], hits: &[bool]) -> [Bin; ECE_BINS] {
    let mut bins = [Bin::default(); ECE_BINS];
    for (&c, &h) in confidences.iter().zip(hits) {
        let k = ((c.clamp(0.0, 1.0) * ECE_BINS as f64) as usize).min(ECE_BINS - 1);
        bins[k].n += 1.0;
        bins[k].conf += c;
        bins[k].hit += f64::from(h);
    }
    bins
}

/// For each estimated beat (sorted), whether it is matched to a truth beat (sorted) within
/// `BEAT_WINDOW` in the same one-to-one matching as the beat F-measure, so that one truth beat
/// cannot make two estimated beats right.
pub fn beat_hits(reference: &[f64], estimated: &[f64]) -> Vec<bool> {
    let mut hits = vec![false; estimated.len()];
    for (_, j) in match_events(reference, estimated, BEAT_WINDOW) {
        hits[j] = true;
    }
    hits
}

/// Whether `v` is in non-decreasing order (mir_eval's `validate_events` refuses other beats).
pub fn is_sorted(v: &[f64]) -> bool {
    v.windows(2).all(|w| w[0] <= w[1])
}

/// How far the mean inter-beat interval is from the median one, as a fraction of the median
/// (`None` under two beats). Above `TEMPO_TOL` the truth tempo (from the median) is ill-defined
/// at the accuracy Acc1 and Acc2 ask for, as on rubato music.
pub fn ibi_skew(beats: &[f64]) -> Option<f64> {
    let beats = sorted(beats);
    let intervals: Vec<f64> = beats.windows(2).map(|w| w[1] - w[0]).collect();
    let (m, a) = (median(&intervals)?, mean(&intervals)?);
    (m > 0.0).then(|| (a / m - 1.0).abs())
}

/// Section boundary precision and recall at +-2 s after the prototype's `evaluate.py` (`hits`
/// and `boundaries`): the boundaries are the section starts between 1 s and 1 s before the end of
/// the song; precision is the share of estimated ones with a true one within 2 s, recall the share
/// of true ones with an estimated one within 2 s. `None` without true boundaries; both 0 (as
/// in `evaluate.py`) without estimated ones.
pub fn boundary_pr(estimated: &[f64], truth: &[f64], tolerance: f64) -> Option<(f64, f64)> {
    if truth.is_empty() {
        return None;
    }
    if estimated.is_empty() {
        return Some((0.0, 0.0));
    }
    let near = |t: f64, others: &[f64]| others.iter().any(|&o| (o - t).abs() <= tolerance);
    let p = estimated.iter().filter(|&&t| near(t, truth)).count() as f64 / estimated.len() as f64;
    let r = truth.iter().filter(|&&t| near(t, estimated)).count() as f64 / truth.len() as f64;
    Some((p, r))
}

/// [`boundary_pr`] at +-2 s on the section starts as `evaluate.py` takes them: only those between
/// 1 s and 1 s before the end of the `duration` (s) long song.
pub fn section_scores(estimated: &[f64], truth: &[f64], duration: f64) -> Option<(f64, f64)> {
    let inner = |v: &[f64]| -> Vec<f64> {
        v.iter()
            .copied()
            .filter(|&x| x > 1.0 && x < duration - 1.0)
            .collect()
    };
    boundary_pr(&inner(estimated), &inner(truth), 2.0)
}

/// Changes of the lead stream per minute: the spans of `lead` whose stream differs from the one
/// before, over the duration (s). 0 for a song of no length.
pub fn lead_switches_per_minute(lead: &[Option<&str>], duration: f64) -> f64 {
    if duration <= 0.0 {
        return 0.0;
    }
    let switches = lead.windows(2).filter(|w| w[0] != w[1]).count();
    switches as f64 / (duration / 60.0)
}

/// The expected calibration error (Naeini et al. 2015; Guo et al. 2017): the beat-weighted mean
/// of |accuracy - mean confidence| over the bins. `None` with no beats.
pub fn ece(bins: &[Bin]) -> Option<f64> {
    let total: f64 = bins.iter().map(|b| b.n).sum();
    (total > 0.0).then(|| {
        bins.iter()
            .filter(|b| b.n > 0.0)
            .map(|b| b.n / total * (b.hit / b.n - b.conf / b.n).abs())
            .sum()
    })
}

/// A small deterministic generator (SplitMix64), for the bootstrap.
pub struct SplitMix(pub u64);

impl SplitMix {
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }
}

/// The 2.5 % and 97.5 % percentiles of a `statistic` of `reps` resamples (with replacement, of
/// the same size) of `items`: a percentile bootstrap (Efron 1979) with a fixed seed.
pub fn bootstrap_ci<T>(
    items: &[T],
    reps: usize,
    seed: u64,
    statistic: impl Fn(&[&T]) -> Option<f64>,
) -> Option<(f64, f64)> {
    if items.is_empty() {
        return None;
    }
    let mut rng = SplitMix(seed);
    let mut stats = Vec::with_capacity(reps);
    let mut sample: Vec<&T> = Vec::with_capacity(items.len());
    for _ in 0..reps {
        sample.clear();
        sample.extend((0..items.len()).map(|_| &items[rng.below(items.len())]));
        stats.extend(statistic(&sample));
    }
    if stats.is_empty() {
        return None;
    }
    stats.sort_by(f64::total_cmp);
    let pick =
        |q: f64| stats[((q * (stats.len() - 1) as f64).round() as usize).min(stats.len() - 1)];
    Some((pick(0.025), pick(0.975)))
}

/// The bootstrap interval of the mean of `values`.
pub fn mean_ci(values: &[f64], reps: usize, seed: u64) -> Option<(f64, f64)> {
    bootstrap_ci(values, reps, seed, |s| {
        Some(s.iter().map(|&&v| v).sum::<f64>() / s.len() as f64)
    })
}

/// FNV-1a, 64 bits: a hash that is the same on every Rust version and machine (the standard
/// library's hashers are not promised to be), for the dev/test split.
pub fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn close(got: f64, want: f64, tol: f64) {
        assert!((got - want).abs() <= tol, "{got} != {want}");
    }

    /// Reads beat times as `mir_eval.io.load_events` does: one per line, `#` lines skipped.
    fn load(name: &str) -> Vec<f64> {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/mir_eval")
            .join(name);
        fs::read_to_string(path)
            .unwrap()
            .lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
            .map(|l| l.trim().parse().unwrap())
            .collect()
    }

    fn arange(n: usize) -> Vec<f64> {
        (0..n).map(|k| k as f64).collect()
    }

    fn json(name: &str) -> serde_json::Value {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/mir_eval")
            .join(name);
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    fn score_matches(reference: &[f64], estimated: &[f64], want: [f64; 6], what: &str) {
        let [f, cml_c, cml_t, aml_c, aml_t, ig] = want;
        let c = continuity(reference, estimated);
        let got = [
            beat_f(reference, estimated),
            c.cml_c,
            c.cml_t,
            c.aml_c,
            c.aml_t,
            information_gain(reference, estimated, IG_BINS),
        ];
        for (name, (g, w)) in ["F", "CMLc", "CMLt", "AMLc", "AMLt", "IG"]
            .iter()
            .zip(got.iter().zip([f, cml_c, cml_t, aml_c, aml_t, ig]))
        {
            // Equal, NaN included (mir_eval can return NaN for a histogram with nothing in it).
            assert!(
                (g - w).abs() <= 1e-12 || (g.is_nan() && w.is_nan()),
                "{what}: {name} {g} != {w}"
            );
        }
    }

    /// `tests/data/beat/{ref,est,output}NN` of mir_eval: the expected scores are read from its
    /// `output00.json` and `output01.json` (tolerance 1e-12 there, as in `tests/test_beat.py`).
    #[test]
    fn beat_metrics_match_mir_eval_fixtures() {
        for set in ["00", "01"] {
            // `mir_eval.beat.evaluate` trims the first 5 s before it scores; the port does not, so
            // the test does it.
            let reference = trim_beats(&load(&format!("ref{set}.txt")), 5.0);
            let estimated = trim_beats(&load(&format!("est{set}.txt")), 5.0);
            let out = json(&format!("output{set}.json"));
            let get = |k: &str| out[k].as_f64().unwrap();
            score_matches(
                &reference,
                &estimated,
                [
                    get("F-measure"),
                    get("Correct Metric Level Continuous"),
                    get("Correct Metric Level Total"),
                    get("Any Metric Level Continuous"),
                    get("Any Metric Level Total"),
                    get("Information gain"),
                ],
                set,
            );
        }
    }

    /// `edge_cases.json`: scores of mir_eval 0.8.2 (made by `gen_edge_cases.py` next to it) for the
    /// window edge (beats on a 1 ms grid, many exactly 70 ms apart), duplicates, empty and one-beat
    /// inputs.
    #[test]
    fn beat_metrics_match_mir_eval_edge_cases() {
        let doc = json("edge_cases.json");
        let cases = doc["cases"].as_array().unwrap();
        assert!(cases.len() >= 50);
        for c in cases {
            let list = |k: &str| -> Vec<f64> {
                c[k].as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_f64().unwrap())
                    .collect()
            };
            let get = |k: &str| c[k].as_f64().unwrap_or(f64::NAN);
            score_matches(
                &list("ref"),
                &list("est"),
                [
                    get("f"),
                    get("cml_c"),
                    get("cml_t"),
                    get("aml_c"),
                    get("aml_t"),
                    get("ig"),
                ],
                c["name"].as_str().unwrap(),
            );
        }
    }

    /// Duplicate truth beats make a zero interval: no panic, and mir_eval's value (1.0 for these).
    #[test]
    fn information_gain_survives_duplicate_beats() {
        close(
            information_gain(&[1.0, 2.0, 2.0, 3.0], &[1.0, 2.0, 3.0], IG_BINS),
            1.0,
            1e-12,
        );
        let _ = information_gain(&[2.0, 2.0, 2.0], &[2.0, 2.0, 2.0], IG_BINS);
    }

    #[test]
    fn window_edge_counts() {
        // On a 1 ms grid the edge is hit exactly: 70 ms apart matches, as in mir_eval.
        for t in [1.0, 2.001, 3.5] {
            assert_eq!(beat_f(&[t], &[t + 0.07]), 1.0, "{t}");
            assert_eq!(beat_f(&[t + 0.07], &[t]), 1.0, "{t}");
            assert_eq!(beat_f(&[t], &[t + 0.071]), 0.0, "{t}");
        }
    }

    #[test]
    fn merge_close_is_single_linkage_with_the_cluster_mean() {
        // A rolled chord is one onset at its mean.
        let m = merge_close(&[0.831, 0.799, 0.827], 0.03);
        assert_eq!(m.len(), 1);
        close(m[0], (0.799 + 0.827 + 0.831) / 3.0, 1e-12);
        // A long roll stays whole while each step is within the gap, and a bigger step splits.
        let m = merge_close(&[1.0, 1.025, 1.05, 1.075, 1.2], 0.03);
        assert_eq!(m.len(), 2);
        close(m[0], 1.0375, 1e-12);
        assert_eq!(m[1], 1.2);
        assert!(merge_close(&[], 0.03).is_empty());
    }

    #[test]
    fn beat_hits_are_one_to_one() {
        // One truth beat makes one estimated beat right, not two.
        assert_eq!(beat_hits(&[1.0], &[0.98, 1.02]), [true, false]);
        assert_eq!(beat_hits(&[1.0, 1.05], &[0.98, 1.02]), [true, true]);
    }

    #[test]
    fn small_helpers() {
        assert!(is_sorted(&[1.0, 1.0, 2.0]) && !is_sorted(&[2.0, 1.0]));
        // Steady beats: no skew; one long gap: the mean leaves the median.
        assert!(ibi_skew(&arange(10)).unwrap() < 1e-12);
        assert!(ibi_skew(&[0.0, 1.0, 2.0, 3.0, 10.0]).unwrap() > TEMPO_TOL);
        assert_eq!(ibi_skew(&[1.0]), None);
        // Boundaries at +-2 s: 10.5 is near 10 and 31 is not near 20 or 40.
        assert_eq!(
            boundary_pr(&[10.5, 31.0], &[10.0, 20.0, 40.0], 2.0),
            Some((0.5, 1.0 / 3.0))
        );
        assert_eq!(boundary_pr(&[], &[10.0], 2.0), Some((0.0, 0.0)));
        assert_eq!(boundary_pr(&[10.0], &[], 2.0), None);
        // The starts at 0 and in the last second are no boundaries; a rubato piece has true ones
        // and no beats to score.
        assert_eq!(
            section_scores(&[0.0, 10.5, 59.5], &[0.0, 10.0, 59.8], 60.0),
            Some((1.0, 1.0))
        );
        assert_eq!(section_scores(&[], &[0.0, 10.0], 60.0), Some((0.0, 0.0)));
        assert_eq!(section_scores(&[10.0], &[0.0, 59.5], 60.0), None);
        let lead = [
            None,
            Some("harmonic"),
            Some("harmonic"),
            Some("low"),
            Some("harmonic"),
        ];
        close(lead_switches_per_minute(&lead, 120.0), 1.5, 1e-12);
    }

    /// `test_beat_perfect` in mir_eval's `tests/test_beat.py`: `np.arange(10)` against itself
    /// scores 1.
    #[test]
    fn identical_beats_score_one() {
        let beats = arange(10);
        close(beat_f(&beats, &beats), 1.0, 1e-12);
        let c = continuity(&beats, &beats);
        for v in [c.cml_c, c.cml_t, c.aml_c, c.aml_t] {
            close(v, 1.0, 1e-12);
        }
        close(information_gain(&beats, &beats, IG_BINS), 1.0, 1e-12);
    }

    /// `test_continuity_edge_cases` in mir_eval's `tests/test_beat.py`: repeated beats score 0.
    #[test]
    fn continuity_edge_cases() {
        for (r, e) in [([6.0, 6.0], [6.0, 7.0]), ([6.0, 6.0], [6.5, 7.0])] {
            let c = continuity(&r, &e);
            assert_eq!((c.cml_c, c.cml_t, c.aml_c, c.aml_t), (0.0, 0.0, 0.0, 0.0));
        }
        // One beat on either side: 0 (mir_eval warns and returns 0).
        let c = continuity(&[10.0], &arange(10));
        assert_eq!(c.cml_t, 0.0);
        assert_eq!(information_gain(&arange(10), &[10.0], IG_BINS), 0.0);
    }

    /// By hand: 1 and 3 match (within 0.07 s), 2.2 and 5 do not.
    #[test]
    fn beat_f_by_hand() {
        let s = prf(&[1.0, 2.0, 3.0, 4.0], &[1.01, 2.2, 3.05, 5.0], BEAT_WINDOW);
        assert_eq!((s.p, s.r, s.f), (0.5, 0.5, 0.5));
        // Empty on either side is 0, as in mir_eval.
        assert_eq!(beat_f(&[], &[1.0]), 0.0);
        assert_eq!(beat_f(&[1.0], &[]), 0.0);
        // One estimated beat between two reference beats matches one of them only.
        let s = prf(&[1.0, 1.05], &[1.02], BEAT_WINDOW);
        assert_eq!((s.p, s.r), (1.0, 0.5));
        // The edge of the window counts (<=); 1.0 and 1.0625 are exact in binary.
        assert_eq!(prf(&[1.0], &[1.0625], 0.0625).f, 1.0);
        // The window is 70 ms, not 5 s: no trimming of the first seconds.
        assert_eq!(beat_f(&[1.0, 2.0], &[1.0, 2.0]), 1.0);
    }

    /// A track tapped at half tempo: the correct metric level fails and any metric level holds.
    #[test]
    fn continuity_levels_by_hand() {
        let reference = arange(20);
        let half: Vec<f64> = reference.iter().step_by(2).copied().collect();
        let c = continuity(&reference, &half);
        assert!(c.cml_t < 0.1, "{c:?}");
        // Against the half-tempo variation of the reference both have 10 beats, all matched.
        close(c.aml_t, 1.0, 1e-12);
        close(c.aml_c, 1.0, 1e-12);
    }

    #[test]
    fn tempo_truth_and_classes() {
        let beats: Vec<f64> = (0..20).map(|k| 0.3 + 0.5 * k as f64).collect();
        close(truth_tempo(&beats).unwrap(), 120.0, 1e-9);
        assert_eq!(truth_tempo(&[1.0]), None);
        let truth = 120.0;
        assert_eq!(tempo_class(0.0, truth), TempoClass::None);
        assert_eq!(tempo_class(120.0, truth), TempoClass::Ok);
        assert_eq!(tempo_class(124.5, truth), TempoClass::Ok);
        assert_eq!(tempo_class(125.0, truth), TempoClass::Other);
        assert_eq!(tempo_class(240.0, truth), TempoClass::Double);
        assert_eq!(tempo_class(60.0, truth), TempoClass::Half);
        assert_eq!(tempo_class(180.0, truth), TempoClass::Other);
        assert_eq!(tempo_class(130.0, truth), TempoClass::Other);
        // Acc2 allows 2, 1/2, 3 and 1/3 as well; Acc1 only 1.
        for (est, a1, a2) in [
            (120.0, true, true),
            (240.0, false, true),
            (60.0, false, true),
            (360.0, false, true),
            (40.0, false, true),
            (130.0, false, false),
            (0.0, false, false),
        ] {
            assert_eq!(tempo_acc1(est, truth), a1, "{est}");
            assert_eq!(tempo_acc2(est, truth), a2, "{est}");
        }
    }

    /// By hand: confidences 0.05, 0.15 (bin 1), 0.95 and 1.0 (bin 9). Bin 0: 0.05, wrong. Bin 1:
    /// 0.15, right. Bin 9: mean confidence 0.975, one right of two. ECE = 1/4 * 0.05 + 1/4 * 0.85
    /// + 2/4 * 0.475.
    #[test]
    fn ece_by_hand() {
        let bins = reliability_bins(&[0.05, 0.15, 0.95, 1.0], &[false, true, true, false]);
        assert_eq!((bins[0].n, bins[1].n, bins[9].n), (1.0, 1.0, 2.0));
        close(
            ece(&bins).unwrap(),
            0.25 * 0.05 + 0.25 * 0.85 + 0.5 * 0.475,
            1e-12,
        );
        assert_eq!(ece(&[Bin::default(); ECE_BINS]), None);
        // A perfectly calibrated bin has no error: 4 beats at 0.75, three of them right.
        let bins = reliability_bins(&[0.75; 4], &[true, true, true, false]);
        close(ece(&bins).unwrap(), 0.0, 1e-12);
    }

    #[test]
    fn beat_hits_use_the_nearest_truth_beat() {
        let truth = [1.0, 2.0, 3.0];
        assert_eq!(
            beat_hits(&truth, &[0.0, 0.95, 1.5, 2.06, 3.08, 9.0]),
            [false, true, false, true, false, false]
        );
    }

    #[test]
    fn onset_f_and_offset() {
        let truth = [1.0, 2.0, 3.0, 4.0];
        let est = [1.02, 2.04, 3.04, 4.5, 7.0];
        let (s, off) = onset_f(&truth, &est, ONSET_WINDOW);
        close(s.p, 3.0 / 5.0, 1e-12);
        close(s.r, 3.0 / 4.0, 1e-12);
        close(off.unwrap(), 0.04, 1e-12); // offsets 0.02, 0.04, 0.04
        assert_eq!(onset_f(&truth, &[9.0], ONSET_WINDOW).1, None);
        let m = merge_close(&[1.0, 1.01, 1.2, 1.21], 0.03);
        assert!((m[0] - 1.005).abs() < 1e-12 && (m[1] - 1.205).abs() < 1e-12);
    }

    #[test]
    fn bootstrap_is_deterministic_and_brackets_the_mean() {
        let values: Vec<f64> = (0..50).map(|k| f64::from(k % 5)).collect();
        let a = mean_ci(&values, 500, 7).unwrap();
        assert_eq!(a, mean_ci(&values, 500, 7).unwrap());
        assert!(a.0 < 2.0 && 2.0 < a.1, "{a:?}");
        assert_eq!(mean_ci(&[3.0; 10], 100, 1).unwrap(), (3.0, 3.0));
        assert_eq!(mean_ci(&[], 100, 1), None);
    }

    #[test]
    fn fnv1a_is_the_published_hash() {
        // FNV-1a 64 test vectors from the FNV reference (http://www.isthe.com/chongo/tech/comp/fnv/).
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a(b"foobar"), 0x8594_4171_f739_67e8);
    }
}
