//! Pulse-aligned activity, periodicity and optimal partition into metered,
//! changing and unpulsed passages. All cuts are half-open grid intervals.

use super::{
    DEFAULT_SHIFTING_BASELINE, DEFAULT_SWITCH_PENALTY, MeterState, MeterTimeline, Point, Pulse,
    TempoReport, form, pulse,
};
use crate::{
    back::Rhythm,
    front::{CFPS, EPS, FPS, Front, MeterInput, SR},
    ndimage::uniform_filter1d,
    np::{argmax, interp, median, percentile, round_to, searchsorted, std},
    params::Params,
    tempo::feel,
};
use serde::Serialize;
use std::f64::consts::TAU;
use std::ops::Range;

const FREE: usize = 0;
const SHIFTING: usize = 1;
const MIN_SPAN: usize = 10;
const AUDIBLE: f64 = 0.12;
// Candidate periods in grid slots, including multi-bar phrases.
const MODELS: [usize; 29] = [
    FREE, SHIFTING, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 26,
    28, 30, 32, 34, 36, 42,
];

fn peak(acf: &[f32], lag: f64) -> f64 {
    let i = lag.round_ties_even() as usize;
    acf[i - 2..=i + 2]
        .iter()
        .copied()
        .fold(f32::NEG_INFINITY, f32::max) as f64
}

// Require both recurrent triplet lags and stronger phase locking of real
// onsets at three subdivisions per beat. Ignore isolated window decisions.
fn triplets(pulse: &Pulse, odf: &[f64]) -> Vec<bool> {
    let mut hits = vec![false; pulse.times.len()];
    for (i, &center) in pulse.times.iter().enumerate() {
        let p = pulse.periods[i];
        let ac = &pulse.acfs[i];
        let three = (peak(ac, p / 3.0) + peak(ac, 2.0 * p / 3.0)) / 2.0;
        if three <= 0.22 || three <= 1.25 * peak(ac, p / 2.0) {
            continue;
        }
        let a = ((center - 2.0) * FPS).round() as usize;
        let b = (((center + 2.0) * FPS).round() as usize).min(odf.len());
        let energy = |div: f64| {
            let (mut x, mut y) = (0.0, 0.0);
            for (j, &v) in odf[a..b].iter().enumerate() {
                let (sin, cos) = (TAU * div * j as f64 / p).sin_cos();
                x += v * cos;
                y += v * sin;
            }
            x * x + y * y
        };
        hits[i] = energy(3.0) > energy(2.0);
    }
    (0..hits.len())
        .map(|i| {
            let window = &hits[i.saturating_sub(2)..(i + 3).min(hits.len())];
            window.iter().filter(|&&v| v).count() >= 3
        })
        .collect()
}

// One continuous path across changes of subdivision, with a log penalty
// around the local slot period. Return frame indices and their grid type.
fn grid(odf: &[f64], pulse: &Pulse, starts_audibly: bool) -> (Vec<usize>, Vec<bool>) {
    let triple = triplets(pulse, odf);
    let middle: Vec<_> = pulse
        .times
        .windows(2)
        .map(|x| (x[0] + x[1]) * 0.5)
        .collect();
    let ternary = |i: usize| triple[searchsorted(&middle, i as f64 / FPS)];
    let period = |i: usize| {
        interp(i as f64 / FPS, &pulse.times, &pulse.periods) / if ternary(i) { 3.0 } else { 2.0 }
    };
    let mut score = odf.to_vec();
    let mut prev = vec![usize::MAX; score.len()];
    let max_step = (pulse.periods.iter().copied().fold(0.0, f64::max) * 0.75).ceil() as usize;
    let logs: Vec<_> = (0..=max_step).map(|d| (d as f64).ln()).collect();
    for i in 0..score.len() {
        let p = period(i);
        let lo = (0.65 * p).round_ties_even() as usize;
        let hi = ((1.5 * p).round_ties_even() as usize).min(i);
        let log_p = p.ln();
        let mut best = 0.0;
        for d in lo..=hi {
            let value = score[i - d] - 200.0 * (logs[d] - log_p).powi(2);
            if value > best {
                best = value;
                prev[i] = i - d;
            }
        }
        score[i] += best;
    }
    let tail = score
        .len()
        .saturating_sub((1.6 * period(score.len() - 1)) as usize);
    let mut i = tail + argmax(&score[tail..]);
    let mut frames = vec![i];
    while prev[i] != usize::MAX {
        i = prev[i];
        frames.push(i);
    }
    // Cover a silent lead-in even when it has no onset to backtrack to.
    while frames.len() > 1 && i as f64 > 1.6 * period(i) {
        i -= period(i).round_ties_even() as usize;
        frames.push(i);
    }
    // Flux cannot measure an attack at frame zero. Recover the missing slot
    // only when the grid lands there (to one frame) and the song starts audibly.
    if frames.len() > 1 && i.abs_diff(period(i).round_ties_even() as usize) <= 1 && starts_audibly {
        frames.push(0);
    }
    frames.reverse();
    let kinds = frames.iter().copied().map(ternary).collect();
    (frames, kinds)
}

fn dot(a: &[f64; 12], b: &[f64; 12]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

struct Grid {
    duration: f64,
    pulse: Pulse,
    points: Vec<Point>,
    triple: Vec<bool>,
}

fn features(
    samples: usize,
    speed: f64,
    odf: &[f64],
    drums: [&[f64]; 3],
    chroma: &[[f64; 12]],
    loud: &[f64],
) -> Grid {
    let n = odf.len();
    let pulse = pulse::track(odf, speed);
    let top = percentile(loud, 99.0);
    let floor = percentile(loud, 5.0).max(top - 40.0);
    let coarse = |frame: usize| ((frame as f64 / FPS * CFPS).ceil() as usize).min(loud.len() - 1);
    let level = |c: usize| ((loud[c] - floor) / (top - floor + EPS)).clamp(0.0, 1.0);
    let (mut frames, mut triple) = grid(odf, &pulse, level(0) >= AUDIBLE);
    // Keep long silent tails on the grid for FREE. Shorter tails cannot form
    // their own segment, and their projected slots would bias the last bar.
    if let Some(last) = (0..loud.len()).rfind(|&c| level(c) >= AUDIBLE) {
        let keep = frames.partition_point(|&frame| coarse(frame) <= last);
        if keep > 0 && frames.len() - keep < MIN_SPAN {
            frames.truncate(keep);
            triple.truncate(keep);
        }
    }
    let mut pts: Vec<_> = frames
        .into_iter()
        .map(|frame| {
            let t = frame as f64 / FPS;
            let c = coarse(frame);
            let level = level(c);
            let i = frame.clamp(1, n.saturating_sub(2).max(1));
            let near = |v: &[f64]| v[i - 1..(i + 2).min(n)].iter().copied().fold(0.0, f64::max);
            let clarity = interp(t, &pulse.times, &pulse.clarity);
            let [kick, snare, hat] = drums.map(near);
            Point {
                t,
                kick,
                snare,
                hat,
                odf: near(odf),
                hchg: 0.0,
                loud: level,
                chroma: chroma[c],
                pulsed: level >= AUDIBLE && clarity >= 0.17,
                confidence: clarity.clamp(0.0, 1.0),
            }
        })
        .collect();
    for i in 2..pts.len().saturating_sub(2) {
        let avg =
            |j: usize| std::array::from_fn(|k| (pts[j].chroma[k] + pts[j + 1].chroma[k]) * 0.5);
        let (u, v) = (avg(i - 2), avg(i));
        pts[i].hchg = 1.0 - dot(&u, &v) / ((dot(&u, &u).sqrt() + EPS) * (dot(&v, &v).sqrt() + EPS));
    }
    Grid {
        duration: samples as f64 / SR as f64,
        pulse,
        points: pts,
        triple,
    }
}

type Features = [f64; 5];

fn normalize(points: &[Point]) -> Vec<Features> {
    let mut x: Vec<_> = points
        .iter()
        .map(|p| [p.kick, p.snare, p.odf, p.hat, p.hchg])
        .collect();
    for k in 0..5 {
        let v: Vec<_> = x.iter().map(|row| row[k]).collect();
        let floor = 0.12 * std(&v) + EPS;
        let mean = uniform_filter1d(&v, 24);
        let var = uniform_filter1d(
            &v.iter()
                .zip(&mean)
                .map(|(a, b)| (a - b).powi(2))
                .collect::<Vec<_>>(),
            24,
        );
        for ((row, m), s) in x.iter_mut().zip(mean).zip(var) {
            // Round-off in rolling sums over silent samples may make s negative.
            row[k] = ((row[k] - m) / (s.max(0.0).sqrt() + floor)).clamp(-3.5, 3.5);
        }
    }
    x
}

// For each grid lag, prefix sums of combined and rhythm-only similarity.
// The first lag slots in a segment have no corresponding earlier slot.
struct Similarity {
    sums: [Vec<[f64; 2]>; 43],
}

impl Similarity {
    fn new(points: &[Point], x: &[Features]) -> Self {
        let inner = |a: &Features, b: &Features| {
            a.iter()
                .zip(b)
                .zip([1.2, 1.1, 1.0, 0.4, 0.8])
                .map(|((a, b), w)| a * b * w)
                .sum::<f64>()
                / 4.5
        };
        let norms: Vec<_> = x.iter().map(|v| inner(v, v).sqrt() + 0.3).collect();
        let baseline: Vec<_> = points
            .iter()
            .enumerate()
            .map(|(i, p)| {
                (5..=i.min(24))
                    .map(|lag| dot(&p.chroma, &points[i - lag].chroma))
                    .sum::<f64>()
                    / 20.0
            })
            .collect();
        let mut sums = std::array::from_fn(|_| Vec::new());
        for &lag in &MODELS[2..] {
            let row = &mut sums[lag];
            row.resize(points.len() + 1, [0.0; 2]);
            for i in lag..points.len() {
                let j = i - lag;
                row[i + 1] = row[i];
                if points[i].pulsed && points[j].pulsed {
                    let rhythm = inner(&x[i], &x[j]) / (norms[i] * norms[j]);
                    let chord = 2.0 * (dot(&points[i].chroma, &points[j].chroma) - baseline[i]);
                    row[i + 1][0] += 0.82 * rhythm + 0.18 * chord.clamp(-0.5, 0.5);
                    row[i + 1][1] += rhythm;
                }
            }
        }
        Self { sums }
    }

    fn score(&self, lag: usize, a: usize, b: usize) -> [f64; 2] {
        if b - a < 2 * lag {
            return [-1.0; 2];
        }
        let s = &self.sums[lag];
        std::array::from_fn(|i| (s[b][i] - s[a + lag][i]) / (b - a - lag) as f64)
    }

    // Separate a repeating drum pattern from its longer harmonic phrase.
    fn fundamental(&self, mut lag: usize, a: usize, b: usize) -> usize {
        while lag >= 10 {
            let [full, rhythm] = self.score(lag, a, b);
            let shorter = [4, 3, 2].into_iter().find_map(|m| {
                let d = lag / m;
                if !lag.is_multiple_of(m) || self.sums[d].is_empty() {
                    return None;
                }
                let [s, r] = self.score(d, a, b);
                let combined = s >= 0.16 && s >= 0.65 * full;
                let drums = r >= 0.18 && r >= 0.72 * rhythm && s >= 0.10;
                let common = lag == 16
                    && d == 8
                    && ((s >= 0.12 && s >= 0.45 * full)
                        || (r >= 0.15 && r >= 0.55 * rhythm && s >= 0.10));
                (combined || drums || common).then_some(d)
            });
            let Some(d) = shorter else { break };
            lag = d;
        }
        lag
    }

    // Leave-one-out variance explained by phase in the most coherent six bars.
    fn local_r2(&self, x: &[Features], a: usize, b: usize, lag: usize) -> f64 {
        // A lag of 1 has no phases to tell apart, and half of it is a step of 0.
        if lag < 2 || b - a < 2 * lag {
            return 0.0;
        }
        let n = (b - a).min(6 * lag);
        let start = (a..=b - n)
            .step_by((lag / 2).max(1))
            .max_by(|&i, &j| self.score(lag, i, i + n)[0].total_cmp(&self.score(lag, j, j + n)[0]))
            .unwrap();
        let sub = &x[start..start + n];
        let error = |step: usize| {
            let mut total = 0.0;
            for phase in 0..step {
                let samples = sub[phase..].iter().step_by(step);
                let k = samples.len() as f64;
                for channel in 0..5 {
                    let mean = samples.clone().map(|v| v[channel]).sum::<f64>() / k;
                    total += samples
                        .clone()
                        .map(|v| (v[channel] - mean).powi(2))
                        .sum::<f64>()
                        * (k / (k - 1.0)).powi(2);
                }
            }
            total
        };
        let base = error(1);
        if base < 1e-5 {
            0.0
        } else {
            (1.0 - error(lag) / base).max(0.0)
        }
    }
}

struct Segment {
    start: usize,
    end: usize,
    model: usize,
    cycles: Vec<usize>,
}

// A candidate can continue its own state at no cost or follow the best state
// at the previous cut. Only the latter pays the switch penalty.
fn partition(points: &[Point], sim: &Similarity, penalty: f64, baseline: f64) -> Vec<Segment> {
    let n = points.len();
    let step = if n <= 1500 { 2 } else { 4 };
    let min_span = (MIN_SPAN / step).min(n.div_ceil(step));
    let max_span = (200 / step).max(55);
    let cuts: Vec<_> = (0..n).step_by(step).chain([n]).collect();
    let mut count = vec![0; n + 1];
    for (i, p) in points.iter().enumerate() {
        count[i + 1] = count[i] + usize::from(p.pulsed);
    }
    let mut changing = vec![0usize; n + 1];
    for run in form::variable_bars(points) {
        changing[run[0] + 1..=run[run.len() - 1]].fill(1);
    }
    for i in 0..n {
        changing[i + 1] += changing[i];
    }
    let prior = MODELS.map(|lag| 0.010 * (lag.max(6) as f64 / 6.0).log2());
    let mut scores = vec![[f64::NEG_INFINITY; MODELS.len()]; cuts.len()];
    let mut back = vec![[(0, 0); MODELS.len()]; cuts.len()];
    let mut best = vec![0; cuts.len()];
    scores[0].fill(0.0);
    for j in min_span..cuts.len() {
        let b = cuts[j];
        for i in j.saturating_sub(max_span)..=j - min_span {
            let a = cuts[i];
            let active = (count[b] - count[a]) as f64;
            let silent = (b - a) as f64 - active;
            // Strong, irregular bar starts argue against an accidental long
            // lag assembled from fragments of differently sized bars.
            let changing_slots = (changing[b] - changing[a]) as f64;
            let alternative = scores[i][best[i]] - penalty;
            for (k, &lag) in MODELS.iter().enumerate() {
                let evidence = match lag {
                    FREE => 0.22 * silent - 0.45 * active,
                    SHIFTING => baseline * active - 0.30 * silent,
                    _ => {
                        if b - a < 2 * lag || active < 0.55 * (b - a) as f64 {
                            continue;
                        }
                        let s = sim.score(lag, a, b)[0];
                        if s <= 0.10 {
                            continue;
                        }
                        active * (s - prior[k]) - 0.25 * silent - changing_slots
                    }
                };
                let same = scores[i][k];
                let value = same.max(alternative) + evidence;
                if value > scores[j][k] {
                    scores[j][k] = value;
                    back[j][k] = (i, if same >= alternative { k } else { best[i] });
                }
            }
        }
        best[j] = argmax(&scores[j]);
    }
    let mut segments: Vec<Segment> = vec![];
    let mut j = cuts.len() - 1;
    let mut k = best[j];
    while j > 0 {
        let (i, state) = back[j][k];
        let (start, end) = (cuts[i], cuts[j]);
        let lag = MODELS[k];
        let model = sim.fundamental(lag, start, end);
        if let Some(last) = segments.last_mut().filter(|s| s.model == model) {
            last.start = start;
            if !last.cycles.contains(&lag) {
                last.cycles.push(lag);
            }
        } else {
            segments.push(Segment {
                start,
                end,
                model,
                cycles: vec![lag],
            });
        }
        (j, k) = (i, state);
    }
    segments.reverse();
    segments
}

// Split at jumps between tempo plateaus only where both parts can
// independently support at least two repetitions of the selected meter.
fn tempo_cuts(points: &[Point], pulse: &Pulse, model: usize, t0: f64, t1: f64) -> Vec<usize> {
    let mut cuts = vec![0];
    if model != FREE {
        let min_slots = (2 * model).max(4);
        let start = searchsorted(&pulse.times, t0 + 3.0).max(2);
        let mut last = t0;
        for i in start..pulse.times.len() {
            let t = pulse.times[i];
            if t >= t1 - 3.0 {
                break;
            }
            if t - last > 3.0 && (pulse.periods[i - 2] / pulse.periods[i] - 1.0).abs() > 0.10 {
                let cut = points.partition_point(|p| p.t < t);
                if cut - cuts.last().unwrap() >= min_slots && points.len() - cut >= min_slots {
                    cuts.push(cut);
                    last = t;
                }
            }
        }
    }
    cuts.push(points.len());
    cuts
}

fn cross_rhythm(pulse: &Pulse, windows: Range<usize>, triple: bool) -> String {
    if windows.len() < 2 {
        return String::new();
    }
    let p = median(&pulse.periods[windows.clone()]);
    let acfs = &pulse.acfs[windows];
    let at = |ratio: f64| {
        let i = (p * ratio).round_ties_even() as usize;
        (i - 2..=i + 2)
            .map(|lag| acfs.iter().map(|row| row[lag] as f64).sum::<f64>() / acfs.len() as f64)
            .fold(f64::NEG_INFINITY, f64::max)
    };
    let beat = at(1.0);
    let mut hints = vec![];
    if beat > 0.15 {
        let threshold = (0.78 * beat).max(0.25);
        if !triple && at(2.0 / 3.0).max(at(4.0 / 3.0)) > threshold {
            hints.push("2:3");
        }
        if at(5.0 / 6.0).max(at(6.0 / 5.0)) > threshold {
            hints.push("5:6");
        }
    }
    hints.join(",")
}

fn tempo(points: &[Point], slots: f64, periods: &[f64]) -> (f64, f64, f64, &'static str) {
    if points.len() < 3 {
        return (0.0, 0.0, 0.0, "steady");
    }
    let n = points.len() - 1;
    let speed =
        |a: usize, b: usize| 60.0 * (b - a) as f64 / (slots * (points[b].t - points[a].t) + EPS);
    // A single slot can be a frame early or late. Measure overlapping spans
    // of eight beats so quantization has little effect on the median.
    let width = n.min(8 * slots as usize);
    let rates: Vec<_> = (width..=n).map(|i| speed(i - width, i)).collect();
    let bpm = median(&rates);
    if n < 12 {
        return (bpm, bpm, bpm, "steady");
    }
    let k = (n / 4).max(4);
    let (start, end) = (speed(0, k), speed(n - k, n));
    let delta = end - start;
    let kind = if delta.abs() <= 0.06 * start {
        "steady"
    } else {
        let jump = periods
            .windows(2)
            .map(|p| 60.0 * FPS * (p[1].recip() - p[0].recip()).abs())
            .fold(0.0, f64::max);
        if jump > 0.55 * delta.abs() && delta.abs() > 8.0 {
            "step_change"
        } else if delta > 0.0 {
            "accelerando"
        } else {
            "ritardando"
        }
    };
    (start, end, bpm, kind)
}

fn report_seconds<S: serde::Serializer>(t: &f64, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_f64(round_to(*t, 2))
}

/// Meter, tempo and local fit measurements for one interval of a standalone analysis.
#[derive(Serialize)]
pub struct SegmentReport {
    /// Start of the interval in seconds, rounded only when serialized.
    #[serde(serialize_with = "report_seconds")]
    pub t0: f64,
    /// Exclusive end of the interval in seconds.
    #[serde(serialize_with = "report_seconds")]
    pub t1: f64,
    /// The kind of rhythmic evidence present.
    pub state: MeterState,
    /// Meter label for the primary cycle, or FREE or SHIFTING.
    pub meter: String,
    tree: String,
    subdivision: &'static str,
    polyrhythm: String,
    cycle_eighths: usize,
    fundamental_eighths: usize,
    phrase: String,
    bpm_start: f64,
    bpm_end: f64,
    bpm_median: f64,
    tempo_kind: &'static str,
    sim: f64,
    r2_local: f64,
    syncopation: f64,
    rest_ratio: f64,
}

/// Track pulse, local meter and tempo from the streaming meter front end.
/// The two scores control the penalty for changing model and the evidence
/// required to accept a periodic meter instead of a changing pulse.
pub fn analyze(
    front: MeterInput,
    switch_penalty: f64,
    shifting_baseline: f64,
    include_curve: bool,
) -> (TempoReport, Vec<SegmentReport>) {
    let grid = {
        let MeterInput {
            samples,
            odf,
            kick,
            snare,
            hat,
            flux,
            chroma,
            loud,
        } = front;
        let speed = feel(&flux, &Params::default()).song_feel();
        drop(flux);
        features(samples, speed, &odf, [&kick, &snare, &hat], &chroma, &loud)
    };
    let mut segments = Vec::new();
    let mut compound = Vec::new();
    resolve(
        &grid,
        switch_penalty,
        shifting_baseline,
        Output::Report {
            segments: &mut segments,
            compound: &mut compound,
        },
    );
    let tempo = pulse::report(&grid.pulse, grid.duration, include_curve, &compound);
    (tempo, segments)
}

pub(crate) fn timeline(front: &Front, r: &Rhythm) -> MeterTimeline {
    let grid = features(
        front.samples,
        r.song_feel,
        &r.odf,
        [&r.odfs.low, &r.odfs.mid, &r.odfs.high],
        &front.chroma,
        &front.loud,
    );
    let mut timeline = MeterTimeline::default();
    resolve(
        &grid,
        DEFAULT_SWITCH_PENALTY,
        DEFAULT_SHIFTING_BASELINE,
        Output::Timeline(&mut timeline),
    );
    timeline
}

enum Output<'a> {
    Timeline(&'a mut MeterTimeline),
    Report {
        segments: &'a mut Vec<SegmentReport>,
        compound: &'a mut Vec<(f64, f64, f64)>,
    },
}

// Resolve each interval once. Playback needs the original grid points and
// downbeat phase; the standalone report adds local diagnostic scores.
fn resolve(grid: &Grid, switch_penalty: f64, shifting_baseline: f64, mut output: Output<'_>) {
    let Grid {
        pulse,
        points,
        triple,
        duration,
    } = grid;
    let edge = |i: usize| {
        if i == 0 {
            0.0
        } else {
            points.get(i).map_or(*duration, |p| p.t)
        }
    };
    // Never compare lags across a change of grid scale.
    let mut offset = 0;
    while offset < points.len() {
        let ternary = triple[offset];
        let size = triple[offset..]
            .iter()
            .take_while(|&&t| t == ternary)
            .count();
        let region = &points[offset..offset + size];
        let x = normalize(region);
        let sim = Similarity::new(region, &x);
        for block in partition(region, &sim, switch_penalty, shifting_baseline) {
            let cuts = tempo_cuts(
                &region[block.start..block.end],
                pulse,
                block.model,
                edge(offset + block.start),
                edge(offset + block.end),
            );
            for cut in cuts.windows(2) {
                let (a, b) = (block.start + cut[0], block.start + cut[1]);
                let (t0, t1) = (edge(offset + a), edge(offset + b));
                let local = &region[a..b];
                let meter = block.model > SHIFTING;
                let length = if meter { block.model } else { 0 };
                let (mut cycle, mut score) = (0, 0.0);
                if meter {
                    cycle = length;
                    score = sim.score(length, a, b)[0];
                    for &lag in &block.cycles {
                        let s = sim.score(lag, a, b)[0];
                        if s > score || (s == score && lag < cycle) {
                            (cycle, score) = (lag, s);
                        }
                    }
                }
                let (state, desc) = match block.model {
                    FREE => (MeterState::Free, form::Description::free()),
                    SHIFTING => (MeterState::Shifting, form::describe(local, 0, 0, ternary)),
                    _ => (
                        MeterState::Meter,
                        form::describe(local, length, cycle, ternary),
                    ),
                };
                let (segments, compound) = match &mut output {
                    Output::Timeline(timeline) => {
                        timeline.push(t0, t1, local, desc, cycle, state);
                        continue;
                    }
                    Output::Report { segments, compound } => (segments, compound),
                };
                let fundamental = desc.length;
                let phrase = if fundamental > 0 && cycle > fundamental {
                    format!("{}bar", cycle / fundamental)
                } else {
                    String::new()
                };
                let windows = searchsorted(&pulse.times, t0)..searchsorted(&pulse.times, t1);
                let (start, end, bpm, kind, subdivision, hints) = if block.model == FREE {
                    (0.0, 0.0, 0.0, "unpulsed", "", String::new())
                } else {
                    let grouped = ternary || desc.compound;
                    if grouped {
                        compound.push((t0, t1, if ternary { 1.0 } else { 2.0 / 3.0 }));
                    }
                    let (start, end, bpm, kind) = tempo(
                        local,
                        if grouped { 3.0 } else { 2.0 },
                        &pulse.periods[windows.clone()],
                    );
                    (
                        start,
                        end,
                        bpm,
                        kind,
                        if grouped { "triple" } else { "duple" },
                        cross_rhythm(pulse, windows, grouped),
                    )
                };
                segments.push(SegmentReport {
                    t0,
                    t1,
                    state,
                    meter: desc.meter,
                    tree: desc.tree,
                    subdivision,
                    polyrhythm: hints,
                    cycle_eighths: cycle,
                    fundamental_eighths: fundamental,
                    phrase,
                    bpm_start: round_to(start, 1),
                    bpm_end: round_to(end, 1),
                    bpm_median: round_to(bpm, 1),
                    tempo_kind: kind,
                    sim: round_to(score, 3),
                    r2_local: round_to(sim.local_r2(&x, a, b, fundamental), 2),
                    syncopation: round_to(desc.sync, 2),
                    rest_ratio: round_to(desc.rest, 2),
                });
            }
        }
        offset += size;
    }
}

// A bass drum on each downbeat and a hat on each eighth.
#[cfg(test)]
fn drum_pattern(lengths: impl IntoIterator<Item = usize>, snares: &[usize]) -> Vec<f32> {
    let mut audio = Vec::new();
    for length in lengths {
        for slot in 0..length {
            audio.extend((0..SR / 5).map(|i| {
                let t = i as f64 / SR as f64;
                let hit = |hz: f64, rate: f64| (TAU * hz * t).sin() * (-rate * t).exp();
                let drum = match slot {
                    0 => 0.8 * hit(61.0, 16.0) + 0.2 * hit(131.0, 7.0),
                    slot if snares.contains(&slot) => 0.2 * hit(212.0, 18.0),
                    _ => 0.0,
                };
                (drum + 0.08 * hit(7000.0, 65.0)) as f32
            }));
        }
    }
    audio
}

#[test]
fn audible_start_and_silent_tail_do_not_shift_the_bar_count() {
    let mut audio = drum_pattern([8; 7], &[2, 6]);
    let len = audio.len();
    // One extra sample can open a new spectral frame at the silent end.
    for tail in [0, 99, 100, SR / 5] {
        audio.resize(len + tail, 0.0);
        let timeline = crate::analyze_with_meter_tree(&audio).meter_tree.unwrap();
        let first = timeline.actions.first().unwrap();
        let last = timeline.actions.last().unwrap();
        assert_eq!((first.t, first.bar, first.pos), (0.0, 0, 0));
        assert_eq!((last.bar, last.pos), (6, 3));
        assert_eq!(timeline.actions.len(), 28);
    }
}

#[test]
fn changing_bars_on_both_sides_of_a_steady_groove() {
    use crate::front::MeterBuilder;
    let mixed = [5, 7, 9, 5, 11, 7, 5, 8, 9, 5, 7, 11];
    let audio = drum_pattern(mixed.into_iter().chain([8; 12]).chain(mixed), &[2]);
    let mut front = MeterBuilder::with_block(64);
    front.push(&audio);
    let (_, segments) = analyze(
        front.finish(),
        DEFAULT_SWITCH_PENALTY,
        DEFAULT_SHIFTING_BASELINE,
        false,
    );
    let timeline = crate::analyze_with_meter_tree(&audio).meter_tree.unwrap();
    assert_eq!(timeline.spans.len(), segments.len());
    for (span, report) in timeline.spans.iter().zip(&segments) {
        assert_eq!(span.state, report.state);
        assert_eq!(span.t0, report.t0);
        assert_eq!(span.t1, report.t1);
        assert_eq!(span.tree, report.tree);
    }
    let at = |t| {
        segments
            .iter()
            .find(|s| s.t0 <= t && s.t1 > t)
            .unwrap()
            .meter
            .as_str()
    };
    assert_eq!(
        [at(9.0), at(27.0), at(45.0)],
        ["SHIFTING", "4/4", "SHIFTING"]
    );
}

#[test]
fn local_r2_of_a_lag_of_one_is_0_and_does_not_step_by_zero() {
    let n = 40;
    let sim = Similarity {
        sums: std::array::from_fn(|_| vec![[0.0; 2]; n + 1]),
    };
    let x: Vec<Features> = (0..n).map(|i| [(i % 3) as f64; 5]).collect();
    assert_eq!(sim.local_r2(&x, 0, n, 1), 0.0);
    assert_eq!(sim.local_r2(&x, 0, n, 0), 0.0);
    // A lag of 2 is the shortest that has a step (1).
    let r2 = sim.local_r2(&x, 0, n, 2);
    assert!((0.0..=1.0).contains(&r2), "{r2}");
}
