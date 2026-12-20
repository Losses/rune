//! Kick rolls: the stretches where the low-frequency hits run at a whole multiple of the beat
//! grid, fast enough to be a different kind of rhythm (a 16th-note kick run at 167 bpm is 667
//! hits a minute). Found beside the grid and never in it: the shipped beats, tempo and meter are
//! read and not touched, so a chart without a roll is the chart it was byte for byte.
//!
//! For every window of `ROLL_BEATS` beats (the eight beats of the tempo window `Chart::at` reads)
//! the normalised autocorrelation of the low onset curve is read at the period of the beat over
//! `k` (the whole multiples of `Params::multiples` above 1: 2, 3 and 4). A window qualifies for the
//! multiple `k` when
//!
//! - the autocorrelation has a peak of at least `roll_peak` within a frame of the period over
//!   `k`: the hits repeat;
//! - it is at most `roll_anti` half a period later: between two hits the curve is empty;
//! - the peak's lag is within `roll_lock` of the period over `k` (the same 4 % as the visualizer's
//!   `TEMPO_JND`): the hits sit on the beat grid, they do not drift against it;
//! - that period is `roll_min_bpm` hits a minute or more: a rule of the music (a shuffle, a
//!   disco bass line, a samba surdo run at 440 a minute and under) is not a roll.
//!
//! Windows that qualify one after the other for the same `k` make a span; spans of one `k` that
//! meet or overlap are one. A span is kept when it lasts `roll_min_seconds` and the mean of the
//! percussive share of the sound (`curves.percussive`) over it is at least `roll_percussive`: a
//! fast piano left hand repeats just as well and has no drum in it.

use crate::chart::KickRoll;
use crate::front::{EPS, FPS};
use crate::np::median;
use crate::params::Params;

/// The beats of a window: the 8-beat window the tempo is read over.
const ROLL_BEATS: usize = 8;

/// Where in a window's span the autocorrelation is searched for its peak: the lags within this many
/// frames of the period over `k`.
const PEAK_FRAMES: usize = 1;

/// One window that qualified: the first beat, the multiple and what the autocorrelation says.
struct Hit {
    first: usize,
    k: u8,
    lag: f64,
    strength: f64,
}

/// The whole multiples `k` of `Params::multiples` above 1 (2, 3 and 4 for the default), in order.
fn multiples(params: &Params) -> Vec<u8> {
    let mut ks: Vec<u8> = params
        .multiples
        .iter()
        .map(|&(m, _)| m)
        .filter(|m| *m > 1.0 && *m <= f64::from(u8::MAX) && m.fract() == 0.0)
        .map(|m| m as u8)
        .collect();
    ks.sort_unstable();
    ks.dedup();
    ks
}

/// The kick rolls of a song: `low` is the low-band onset curve (one value per analysis frame, `FPS`
/// a second), `beats_t` the shipped beats (s), `percussive` the chart's percussive share per coarse
/// frame of `hop` seconds. Empty for a song with fewer than 9 beats.
pub fn detect(
    low: &[f64],
    beats_t: &[f64],
    percussive: &[f64],
    hop: f64,
    params: &Params,
) -> Vec<KickRoll> {
    if beats_t.len() <= ROLL_BEATS || low.is_empty() {
        return Vec::new();
    }
    let ks = multiples(params);
    if ks.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<Hit> = Vec::new();
    for first in 0..beats_t.len() - ROLL_BEATS {
        if let Some(hit) = window_hit(low, beats_t, first, &ks, params) {
            hits.push(hit);
        }
    }
    spans(&hits, beats_t, percussive, hop, params)
}

/// The best multiple that qualifies the window of the beats `first` to `first + ROLL_BEATS`.
fn window_hit(
    low: &[f64],
    beats_t: &[f64],
    first: usize,
    ks: &[u8],
    params: &Params,
) -> Option<Hit> {
    let frame = |t: f64| ((t * FPS).round().max(0.0) as usize).min(low.len());
    let f0 = frame(beats_t[first]);
    let f1 = frame(beats_t[first + ROLL_BEATS]);
    if f1 <= f0 + 4 {
        return None;
    }
    let seg = &low[f0..f1];
    let period = (f1 - f0) as f64 / ROLL_BEATS as f64;
    // Only the multiples that can reach the least rate need the autocorrelation at all.
    let rate = |lag: f64| 60.0 * FPS / lag;
    let wanted: Vec<u8> = ks
        .iter()
        .copied()
        .filter(|&k| rate(period / f64::from(k)) >= params.roll_min_bpm * (1.0 - params.roll_lock))
        .collect();
    if wanted.is_empty() {
        return None;
    }
    let reach = ((period / 2.0).floor() as usize + PEAK_FRAMES + 2).min(seg.len() - 1);
    let a = autocorrelation(seg, reach)?;
    let mut best: Option<Hit> = None;
    for &k in &wanted {
        let l = period / f64::from(k);
        let lo = (l.floor() as usize).saturating_sub(PEAK_FRAMES).max(1);
        // The parabola below reads both neighbours of the peak.
        let hi = ((l.floor() as usize) + PEAK_FRAMES + 1).min(a.len().saturating_sub(2));
        if lo > hi {
            continue;
        }
        let j = (lo..=hi).fold(lo, |best, j| if a[j] > a[best] { j } else { best });
        if j < 1 || j + 1 >= a.len() {
            continue;
        }
        let denominator = a[j - 1] - 2.0 * a[j] + a[j + 1];
        let offset = if denominator.abs() > EPS {
            (0.5 * (a[j - 1] - a[j + 1]) / denominator).clamp(-0.5, 0.5)
        } else {
            0.0
        };
        let lag = j as f64 + offset;
        let peak = a[j];
        let half = at(&a, l / 2.0)?;
        let qualifies = peak >= params.roll_peak
            && half <= params.roll_anti
            && (lag / l - 1.0).abs() <= params.roll_lock
            && rate(lag) >= params.roll_min_bpm;
        // The highest peak of the multiples that qualify in this window.
        if qualifies && best.as_ref().is_none_or(|b| peak > b.strength) {
            best = Some(Hit {
                first,
                k,
                lag,
                strength: peak,
            });
        }
    }
    best
}

/// The autocorrelation of `seg` with its mean taken out, over the lags `0..=reach`, divided by its
/// value at 0; `None` for a flat segment.
fn autocorrelation(seg: &[f64], reach: usize) -> Option<Vec<f64>> {
    let mean = seg.iter().sum::<f64>() / seg.len() as f64;
    let x: Vec<f64> = seg.iter().map(|v| v - mean).collect();
    let a0: f64 = x.iter().map(|v| v * v).sum();
    if a0.partial_cmp(&EPS) != Some(std::cmp::Ordering::Greater) {
        return None;
    }
    Some(
        (0..=reach.min(x.len() - 1))
            .map(|l| x.iter().zip(&x[l..]).map(|(a, b)| a * b).sum::<f64>() / a0)
            .collect(),
    )
}

/// The autocorrelation `a` at the fractional lag `lag`, linear between the two lags around it;
/// `None` past its end.
fn at(a: &[f64], lag: f64) -> Option<f64> {
    let i = lag.floor() as usize;
    let (x, y) = (a.get(i)?, a.get(i + 1)?);
    let w = lag - i as f64;
    Some(x * (1.0 - w) + y * w)
}

/// The spans of the windows that qualified. A run is the windows that qualify one after the other
/// (the next beat each) for one multiple; it is kept when it lasts `roll_min_seconds` (from its
/// first beat to the last beat of its last window) and its mean percussive share is at least
/// `roll_percussive`. Kept runs of one `k` that meet or overlap are one span.
fn spans(
    hits: &[Hit],
    beats_t: &[f64],
    percussive: &[f64],
    hop: f64,
    params: &Params,
) -> Vec<KickRoll> {
    // A span: where it runs, its multiple and the lags and peaks of its windows.
    struct Span {
        start: f64,
        end: f64,
        k: u8,
        lags: Vec<f64>,
        strengths: Vec<f64>,
    }
    let mut kept: Vec<Span> = Vec::new();
    let mut i = 0;
    while i < hits.len() {
        let mut j = i + 1;
        while j < hits.len() && hits[j].k == hits[i].k && hits[j].first == hits[j - 1].first + 1 {
            j += 1;
        }
        let run = &hits[i..j];
        i = j;
        let (start, end) = (
            beats_t[run[0].first],
            beats_t[run[run.len() - 1].first + ROLL_BEATS],
        );
        if end - start < params.roll_min_seconds
            || mean_percussive(percussive, hop, start, end) < params.roll_percussive
        {
            continue;
        }
        let lags = run.iter().map(|h| h.lag);
        let strengths = run.iter().map(|h| h.strength);
        // A kept run of the same multiple that meets or overlaps the last one kept is one with it.
        match kept
            .last_mut()
            .filter(|s| s.k == run[0].k && start <= s.end)
        {
            Some(s) => {
                s.end = s.end.max(end);
                s.lags.extend(lags);
                s.strengths.extend(strengths);
            }
            None => kept.push(Span {
                start,
                end,
                k: run[0].k,
                lags: lags.collect(),
                strengths: strengths.collect(),
            }),
        }
    }
    let mut out: Vec<KickRoll> = Vec::new();
    for s in kept {
        // The shipped tempo over the span: the median of the beat intervals inside it (a beat the
        // grid places a frame off does not move it).
        let inside: Vec<f64> = beats_t
            .windows(2)
            .filter(|w| w[0] >= s.start && w[1] <= s.end)
            .map(|w| w[1] - w[0])
            .collect();
        if inside.is_empty() || s.strengths.is_empty() {
            continue;
        }
        // Beats on the same time (a duplicate) or a median of lags that is 0 would make a tempo
        // of inf or NaN.
        let (med_inside, med_lag) = (median(&inside), median(&s.lags));
        if !(med_inside > 0.0 && med_inside.is_finite() && med_lag > 0.0 && med_lag.is_finite()) {
            continue;
        }
        out.push(KickRoll {
            start: s.start,
            end: s.end,
            k: s.k,
            bpm: f64::from(s.k) * 60.0 / med_inside,
            measured_bpm: 60.0 * FPS / med_lag,
            strength: s.strengths.iter().sum::<f64>() / s.strengths.len() as f64,
        });
    }
    out
}

/// The mean of the percussive share over `[start, end)`; 0 with no curve or no hop.
fn mean_percussive(percussive: &[f64], hop: f64, start: f64, end: f64) -> f64 {
    if percussive.is_empty() || hop.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
        return 0.0;
    }
    let from = ((start / hop).floor() as usize).min(percussive.len());
    let to = ((end / hop).ceil() as usize).clamp(from, percussive.len());
    if to == from {
        return 0.0;
    }
    percussive[from..to].iter().sum::<f64>() / (to - from) as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    const BEAT: f64 = 60.0 / 166.76;

    /// 60 beats of 166.76 bpm, and a low onset curve with a bump on every beat, and four a beat
    /// (a bump every quarter of it) from 5 s to 11 s.
    fn song(roll: bool) -> (Vec<f64>, Vec<f64>) {
        let beats: Vec<f64> = (0..60).map(|i| i as f64 * BEAT).collect();
        let frames = (60.0 * BEAT * FPS) as usize + 40;
        let low: Vec<f64> = (0..frames)
            .map(|j| {
                let t = j as f64 / FPS;
                let rate = if roll && (5.0..11.0).contains(&t) {
                    4.0
                } else {
                    1.0
                };
                0.5 * (1.0 + (2.0 * PI * rate * t / BEAT).cos())
            })
            .collect();
        (low, beats)
    }

    fn flat(share: f64) -> Vec<f64> {
        vec![share; 1000]
    }

    #[test]
    fn a_four_times_run_on_the_beat_grid_is_one_roll() {
        let (low, beats) = song(true);
        let rolls = detect(&low, &beats, &flat(0.3), 0.0232, &Params::default());
        assert_eq!(rolls.len(), 1, "{rolls:?}");
        let r = &rolls[0];
        assert_eq!(r.k, 4);
        assert!((660.0..=674.0).contains(&r.bpm), "{}", r.bpm);
        assert!(
            (655.0..=680.0).contains(&r.measured_bpm),
            "{}",
            r.measured_bpm
        );
        assert!(
            r.end - r.start >= 4.0 && r.start >= 3.0 && r.end <= 13.0,
            "{r:?}"
        );
        assert!(r.strength >= 0.2 && r.strength <= 1.0);
    }

    #[test]
    fn a_beat_every_beat_is_no_roll() {
        let (low, beats) = song(false);
        assert!(detect(&low, &beats, &flat(0.3), 0.0232, &Params::default()).is_empty());
    }

    #[test]
    fn a_run_without_percussive_sound_is_no_roll() {
        // The same periodicity in a piano: the share of percussive sound is under the gate.
        let (low, beats) = song(true);
        let p = Params::default();
        assert!(detect(&low, &beats, &flat(0.11), 0.0232, &p).is_empty());
        assert_eq!(detect(&low, &beats, &flat(0.13), 0.0232, &p).len(), 1);
        // No curve and no hop are no sound.
        assert!(detect(&low, &beats, &[], 0.0232, &p).is_empty());
        assert!(detect(&low, &beats, &flat(0.3), 0.0, &p).is_empty());
        assert!(detect(&low, &beats, &flat(0.3), f64::NAN, &p).is_empty());
    }

    #[test]
    fn a_run_under_the_least_rate_or_time_is_no_roll() {
        let (low, mut beats) = song(true);
        let p = Params::default();
        // A slower song: the multiple of 4 is under 600 a minute.
        for t in &mut beats {
            *t *= 1.5;
        }
        assert!(detect(&low, &beats, &flat(0.3), 0.0232, &p).is_empty());
        // A roll shorter than the least time.
        let (low, beats) = song(true);
        let p = Params {
            roll_min_seconds: 30.0,
            ..Params::default()
        };
        assert!(detect(&low, &beats, &flat(0.3), 0.0232, &p).is_empty());
    }

    #[test]
    fn short_or_flat_input_is_safe() {
        let p = Params::default();
        let (low, beats) = song(true);
        assert!(detect(&low, &beats[..9], &flat(0.3), 0.0232, &p).is_empty());
        assert!(detect(&[], &beats, &flat(0.3), 0.0232, &p).is_empty());
        assert!(detect(&vec![0.0; 6000], &beats, &flat(0.3), 0.0232, &p).is_empty());
        // Beats past the end of the curve, and beats that are not in order.
        assert!(detect(&low[..300], &beats, &flat(0.3), 0.0232, &p).is_empty());
        let mut backwards = beats.clone();
        backwards.reverse();
        assert!(detect(&low, &backwards, &flat(0.3), 0.0232, &p).is_empty());
        let nan: Vec<f64> = vec![f64::NAN; 6000];
        assert!(detect(&nan, &beats, &flat(0.3), 0.0232, &p).is_empty());
    }

    #[test]
    fn the_multiples_are_the_whole_ones_above_one() {
        assert_eq!(multiples(&Params::default()), [2, 3, 4]);
        let p = Params {
            multiples: vec![(0.5, 1.0), (1.0, 1.0), (2.5, 1.0), (4.0, 1.0), (1e9, 1.0)],
            ..Params::default()
        };
        assert_eq!(multiples(&p), [4]);
    }

    #[test]
    fn a_span_merges_only_with_the_one_before_it() {
        // Runs of k = 4, 3 and 4 again, each meeting the one before; the second 4 also overlaps
        // the first, but the 3 lies between them, so it is not one with it.
        let beats_t: Vec<f64> = (0..60).map(|i| i as f64 * 0.6).collect();
        let hit = |first, k| Hit {
            first,
            k,
            lag: 1.0,
            strength: 0.5,
        };
        let hits: Vec<Hit> = (0..=9)
            .map(|f| hit(f, 4))
            .chain([hit(10, 3)])
            .chain((11..=20).map(|f| hit(f, 4)))
            .collect();
        let rolls = spans(&hits, &beats_t, &flat(0.3), 0.0232, &Params::default());
        let ks: Vec<u8> = rolls.iter().map(|r| r.k).collect();
        assert_eq!(ks, [4, 3, 4], "{rolls:?}");
    }

    #[test]
    fn beats_on_the_same_time_make_no_roll_of_infinite_tempo() {
        let (low, beats) = song(true);
        // Every beat three times: the intervals inside a roll have a median of 0.
        let repeated: Vec<f64> = beats.iter().flat_map(|&t| [t, t, t]).collect();
        let rolls = detect(&low, &repeated, &flat(0.3), 0.0232, &Params::default());
        assert!(
            rolls
                .iter()
                .all(|r| r.bpm.is_finite() && r.bpm > 0.0 && r.measured_bpm.is_finite()),
            "{rolls:?}"
        );
    }
}
