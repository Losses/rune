//! Tempo from short and long onset windows, then contiguous tempo regions.

use std::array::from_fn;
use std::ops::Range;

use crate::front::{EPS, FPS};
use crate::ndimage::reflect;
use crate::np::{argmax, mean, median, round_to};
use realfft::RealFftPlanner;
use serde::Serialize;

use super::Pulse;

/// Mirrors of `Params::default().{min_bpm, max_bpm, feel_fast}`; the test
/// `mirrors_match_params` holds them equal.
const MIN_BPM: f64 = 50.0;
const MAX_BPM: f64 = 220.0;
const FEEL_FAST: f64 = 5.8;

const HOP: usize = (0.5 * FPS) as usize;
const FIRST: usize = (60.0 * FPS / MAX_BPM) as usize;
const LAST: usize = (60.0 * FPS / MIN_BPM) as usize;
const PERIODS: usize = LAST - FIRST + 1;
const LAGS: usize = (4.0 * 60.0 * FPS / MIN_BPM) as usize + 5;
const CLEAR: f64 = 0.17;

type Scores = [f64; PERIODS];

/// Each window size owns its FFT buffers, reused for every hop.
fn autocorrelation(width: usize) -> impl FnMut(&[f64]) -> ([f64; LAGS], f64) {
    let n = width * 2;
    let mut planner = RealFftPlanner::<f64>::new();
    let forward = planner.plan_fft_forward(n);
    let inverse = planner.plan_fft_inverse(n);
    let mut data = vec![0.0; n];
    let mut spectrum = forward.make_output_vec();
    let mut scratch =
        vec![Default::default(); forward.get_scratch_len().max(inverse.get_scratch_len())];

    move |window| {
        let avg = mean(window);
        for (x, v) in data.iter_mut().zip(window) {
            *x = v - avg;
        }
        data[width..].fill(0.0);
        forward
            .process_with_scratch(&mut data, &mut spectrum, &mut scratch)
            .unwrap_or_default();
        for bin in &mut spectrum {
            *bin = bin.norm_sqr().into();
        }
        inverse
            .process_with_scratch(&mut spectrum, &mut data, &mut scratch)
            .unwrap_or_default();

        // The inverse transform is unscaled. Only the first half is nonnegative lags.
        let energy = data[0] / n as f64;
        let mut row = [0.0; LAGS];
        if energy > EPS {
            for (lag, value) in row.iter_mut().take(width).enumerate() {
                let overlap = (1.0 - lag as f64 / width as f64).max(0.5).sqrt();
                *value = (data[lag] / (data[0] * overlap + EPS * n as f64)).clamp(-1.0, 1.0);
            }
        }
        (row, (energy.max(0.0) / width as f64).sqrt())
    }
}

fn peak(row: &[f64; LAGS], center: usize, radius: usize) -> f64 {
    row[center - radius..=center + radius]
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max)
}

fn evidence(row: &[f64; LAGS], lag: usize) -> f64 {
    let half = peak(row, (lag as f64 / 2.0).round_ties_even() as usize, 1);
    let third = peak(row, (lag + 1) / 3, 1);
    let two_thirds = peak(row, (2 * lag + 1) / 3, 1);
    // A triplet can support a beat only when the beat itself is strong.
    let sub = if row[lag] >= 0.95 * two_thirds && third > 1.25 * half.max(0.05) {
        (third + two_thirds) * 0.5
    } else {
        half
    };
    0.5 * sub + row[lag] + row[2 * lag] + 0.8 * peak(row, 3 * lag, 1) + 0.6 * peak(row, 4 * lag, 1)
}

/// Viterbi path over periods. The global tempo resolves octave ambiguity;
/// a separate transition cost discourages half-time flips on gradual ramps.
fn path(scores: &[Scores], activity: &[f64], speed: f64) -> Vec<usize> {
    let bpm: Scores = from_fn(|j| 60.0 * FPS / (FIRST + j) as f64);
    let prior = bpm.map(|b| (-0.5 * (b / 140.0).log2().powi(2)).exp());
    let mut totals = [0.0; PERIODS];
    for (row, &a) in scores.iter().zip(activity) {
        for (total, v) in totals.iter_mut().zip(row) {
            *total += a * v;
        }
    }
    let mut home = argmax(&from_fn::<_, PERIODS, _>(|j| totals[j] * prior[j]));
    if speed >= FEEL_FAST && bpm[home] < 108.0 {
        let double = ((FIRST + home) / 2).saturating_sub(FIRST);
        if (bpm[double] / bpm[home] - 2.0).abs() < 0.1 {
            home = double;
        }
    }
    let log = bpm.map(f64::log2);
    let weights: Scores =
        from_fn(|j| prior[j] * (-0.5 * ((log[j] - log[home]) / 1.8).powi(2)).exp());
    let costs: Vec<Scores> = log
        .iter()
        .map(|b| {
            log.map(|prev| {
                let d = (prev - b).abs();
                (32.0 * d * d).min(2.8 + 2.2 * d) + 4.2 * (-((d - 1.0) / 0.08).powi(2)).exp()
            })
        })
        .collect();

    let loudest = activity.iter().copied().fold(0.0, f64::max);
    let mut back = vec![[0u8; PERIODS]; scores.len()];
    let mut best = [0.0; PERIODS];
    for (i, row) in scores.iter().enumerate() {
        let strength: Scores = from_fn(|j| row[j] * weights[j]);
        let top = strength.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let scale = activity[i] / (loudest + EPS);
        let prev = best;
        for (j, value) in best.iter_mut().enumerate() {
            *value = (strength[j] / (top + EPS)).max(1e-3).ln() * scale;
            if i > 0 {
                let candidates: Scores = from_fn(|k| prev[k] - costs[j][k]);
                let k = argmax(&candidates);
                back[i][j] = k as u8;
                *value += candidates[k];
            }
        }
    }
    let mut j = argmax(&best);
    let mut path = vec![0; scores.len()];
    for i in (0..path.len()).rev() {
        path[i] = j;
        j = back[i][j] as usize;
    }
    path
}

/// Track a beat every half second, retaining only the blended ACF for meter analysis.
pub(super) fn track(odf: &[f64], speed: f64) -> Pulse {
    let short = odf.len().min((4.0 * FPS) as usize);
    let long = odf.len().min((8.0 * FPS) as usize);
    let mut fast = autocorrelation(short);
    let mut slow = autocorrelation(long);
    let last_long = (odf.len() - long) / HOP * HOP;
    let count = (odf.len() - short) / HOP + 1;
    let mut times = Vec::with_capacity(count);
    let mut acfs = Vec::with_capacity(count);
    let mut activity = Vec::with_capacity(count);
    let mut scores = Vec::with_capacity(count);
    let mut clarity = Vec::with_capacity(count);
    for start in (0..=odf.len() - short).step_by(HOP) {
        // The first long window centred at or after the short one, clamped at both ends.
        let other = start.saturating_sub((long - short) / 2).min(last_long);
        let (agile, a) = fast(&odf[start..start + short]);
        let (steady, b) = slow(&odf[other..other + long]);
        let blended = from_fn(|lag| {
            let w = 0.55 * ((2.6 - lag as f64 / FPS) / 0.8).clamp(0.0, 1.0);
            w * agile[lag] + (1.0 - w) * steady[lag]
        });
        times.push((start as f64 + short as f64 * 0.5) / FPS);
        activity.push(0.55 * a + 0.45 * b);
        scores.push(from_fn(|j| evidence(&blended, FIRST + j)));
        // Store per-period clarity instead of retaining the second full ACF.
        clarity.push(from_fn::<_, PERIODS, _>(|j| {
            let p = FIRST + j;
            if p >= odf.len() {
                return 0.0;
            }
            let mut best = f64::NEG_INFINITY;
            for lag in [p / 3, p / 2, p, 2 * p] {
                best = best.max(peak(&agile, lag, 2)).max(peak(&blended, lag, 2));
            }
            0.94 * best
        }));
        // The longest lag read after tempo tracking is 4/3 of a beat,
        // with a two-frame margin on either side of the peak.
        acfs.push(
            blended[..(LAST * 4).div_ceil(3) + 3]
                .iter()
                .map(|&v| v as f32)
                .collect(),
        );
    }
    let path = path(&scores, &activity, speed);
    Pulse {
        periods: path.iter().map(|&j| (FIRST + j) as f64).collect(),
        clarity: path
            .iter()
            .enumerate()
            .map(|(i, &j)| clarity[i][j])
            .collect(),
        times,
        acfs,
    }
}

fn smooth<const N: usize>(values: &[f64]) -> Vec<f64> {
    (0..values.len())
        .map(|i| {
            let mut window: [f64; N] = from_fn(|k| {
                let j = (i + k) as isize - (N / 2) as isize;
                values[reflect(j, values.len())]
            });
            window.sort_unstable_by(f64::total_cmp);
            window[N / 2]
        })
        .collect()
}

struct Region {
    span: Range<usize>,
    kind: &'static str,
    start: f64,
    end: f64,
    bpm: f64,
}

/// Split on changes in pulse and abrupt jumps before estimating local slopes.
fn regions(pulse: &Pulse, bpm: &[f64]) -> Vec<Region> {
    let bpm = smooth::<3>(bpm);
    let active: Vec<_> = smooth::<5>(&pulse.clarity)
        .iter()
        .map(|&c| c >= CLEAR)
        .collect();
    let jump = |i: usize| {
        let change = |d| {
            let old = bpm[i.saturating_sub(d)];
            (bpm[i] - old).abs() / (old + EPS)
        };
        active[i] && (change(1) > 0.065 || change(2) > 0.095)
    };
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut a = 0;
    while a < bpm.len() {
        let b = (a + 1..bpm.len())
            .find(|&i| active[i] != active[a] || jump(i))
            .unwrap_or(bpm.len());
        // Five hops to either side is about 2.5 seconds.
        let slope = |i: usize| {
            if !active[a] || b - a < 4 {
                return 0;
            }
            let lo = a.max(i.saturating_sub(5));
            let hi = (b - 1).min(i + 5);
            let delta = (bpm[hi] / bpm[lo]).log2();
            let limit = 0.014 * (pulse.times[hi] - pulse.times[lo]);
            if delta > limit {
                1
            } else if delta < -limit {
                -1
            } else {
                0
            }
        };
        let mut start = a;
        for i in a + 1..=b {
            if i == b || slope(i) != slope(start) {
                if let Some(prev) = ranges.last_mut()
                    && i - start < 5
                    && active[prev.start] == active[start]
                    && !jump(start)
                {
                    prev.end = i;
                } else {
                    ranges.push(start..i);
                }
                start = i;
            }
        }
        a = b;
    }

    let mut merged: Vec<Region> = Vec::new();
    for span in ranges {
        let v = &bpm[span.clone()];
        let trim = usize::from(v.len() >= 12);
        let q = ((v.len() - 2 * trim) / 6).max(1);
        let first = median(&v[trim..trim + q]);
        let last = median(&v[v.len() - trim - q..v.len() - trim]);
        let rel = (last - first) / (first + EPS);
        let silent = !active[span.start] || mean(&pulse.clarity[span.clone()]) < CLEAR;
        let kind = if silent {
            "unpulsed"
        } else if rel > 0.055 {
            "accelerando"
        } else if rel < -0.055 {
            "ritardando"
        } else {
            "steady"
        };
        let start = if silent { 0.0 } else { round_to(first, 1) };
        let end = if silent { 0.0 } else { round_to(last, 1) };
        let mid = if silent { 0.0 } else { round_to(median(v), 1) };
        if let Some(prev) = merged.last_mut()
            && prev.kind == kind
        {
            let join = match kind {
                "unpulsed" => true,
                "steady" => (mid - prev.bpm).abs() < 0.045 * (prev.bpm + EPS),
                _ => !jump(span.start) && (start - prev.end).abs() < 0.10 * (prev.end + EPS),
            };
            if join {
                prev.span.end = span.end;
                prev.end = end;
                if !silent {
                    prev.bpm = round_to(median(&bpm[prev.span.clone()]), 1);
                }
                continue;
            }
        }
        merged.push(Region {
            span,
            kind,
            start,
            end,
            bpm: mid,
        });
    }
    merged
}

/// Global tempo statistics, contiguous tempo regions and an optional half-second curve.
#[derive(Serialize)]
pub struct TempoReport {
    /// Median speed in beats per minute, excluding windows without a pulse.
    pub median_bpm: f64,
    min_bpm: f64,
    max_bpm: f64,
    has_tempo_change: bool,
    regions: Vec<TempoRegion>,
    #[serde(skip_serializing_if = "Option::is_none")]
    curve: Option<Vec<TempoSample>>,
}

#[derive(Serialize)]
struct TempoRegion {
    t0: f64,
    t1: f64,
    kind: &'static str,
    bpm_start: f64,
    bpm_end: f64,
    bpm_median: f64,
}

#[derive(Serialize)]
struct TempoSample {
    t: f64,
    bpm: f64,
    clarity: f64,
}

/// Convert the pulse path to the beat unit selected for each meter segment.
pub(super) fn report(
    pulse: &Pulse,
    duration: f64,
    include_curve: bool,
    compound: &[(f64, f64, f64)],
) -> TempoReport {
    let times = &pulse.times;
    let mut bpm: Vec<_> = pulse.periods.iter().map(|p| 60.0 * FPS / p).collect();
    for &(t0, t1, scale) in compound {
        let a = times.partition_point(|&t| t < t0);
        let b = times.partition_point(|&t| t < t1);
        for value in &mut bpm[a..b] {
            *value *= scale;
        }
    }
    let parts = regions(pulse, &bpm);
    let mut low = f64::INFINITY;
    let mut high: f64 = 0.0;
    let mut ramp = false;
    for region in &parts {
        if region.kind != "unpulsed" {
            ramp |= region.kind != "steady";
            low = low.min(region.bpm);
            high = high.max(region.bpm);
        }
    }
    for (b, &c) in bpm.iter_mut().zip(&pulse.clarity) {
        if c < CLEAR {
            *b = 0.0;
        }
    }
    let mut valid: Vec<_> = bpm
        .iter()
        .copied()
        .filter(|&b| b > 0.0 && high > 0.0)
        .collect();
    if valid.is_empty() {
        valid.push(0.0);
    }
    let edge = |i: usize| {
        let t = if i == 0 {
            0.0
        } else if i == times.len() {
            duration
        } else {
            (times[i - 1] + times[i]) / 2.0
        };
        round_to(t, 2)
    };
    let regions = parts
        .iter()
        .map(|r| TempoRegion {
            t0: edge(r.span.start),
            t1: edge(r.span.end),
            kind: r.kind,
            bpm_start: r.start,
            bpm_end: r.end,
            bpm_median: r.bpm,
        })
        .collect();
    let curve = include_curve.then(|| {
        times
            .iter()
            .enumerate()
            .map(|(i, &t)| TempoSample {
                t: round_to(t, 2),
                bpm: round_to(bpm[i], 1),
                clarity: round_to(pulse.clarity[i], 2),
            })
            .collect()
    });
    TempoReport {
        median_bpm: round_to(median(&valid), 1),
        min_bpm: round_to(valid.iter().copied().fold(f64::INFINITY, f64::min), 1),
        max_bpm: round_to(valid.iter().copied().fold(0.0, f64::max), 1),
        has_tempo_change: ramp || high > 1.07 * low,
        regions,
        curve,
    }
}

#[test]
fn short_changes_of_pulse_survive_tempo_smoothing() {
    let pulse = Pulse {
        times: (0..12).map(|i| i as f64 * 0.5).collect(),
        periods: vec![FPS / 2.0; 12],
        clarity: [vec![0.8; 5], vec![0.0; 4], vec![0.8; 3]].concat(),
        acfs: vec![],
    };
    let tempo = report(&pulse, 6.0, false, &[]);
    let regions: Vec<_> = tempo
        .regions
        .iter()
        .map(|r| (r.kind, r.bpm_median))
        .collect();
    assert_eq!(
        regions,
        [("steady", 120.0), ("unpulsed", 0.0), ("steady", 120.0)]
    );
}

#[cfg(test)]
mod mirror_tests {
    use super::*;
    use crate::params::Params;

    #[test]
    fn mirrors_match_params() {
        let p = Params::default();
        assert_eq!(MIN_BPM, p.min_bpm);
        assert_eq!(MAX_BPM, p.max_bpm);
        assert_eq!(FEEL_FAST, p.feel_fast);
    }
}
