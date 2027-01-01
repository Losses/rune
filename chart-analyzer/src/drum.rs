//! How much a song sounds like it has drums: the song's drum weight `w_song`, 0 to 1, that the
//! analysis gives the percussive streams.
//!
//! The measure is the median, over the events of one stream, of the share of the percussive part
//! in the mid band, taken over the frames around the event. `Params::drum_stream` says which
//! stream: the low one (measure (iii)) or the mid one (measure (i)). With
//! drums, the low hits come with snares and hats in the mid band, and the share is high; with a
//! piano or a pad, a "low hit" is a bass note and the mid band around it is harmonic. The song's
//! measure is mapped to a weight with a ramp from `drum_a` to `drum_b` (see [`Params`]); where
//! they are equal, the ramp is a step at `drum_b`.
//!
//! The weight is read after the streams are picked ([`relabel`]): an event of the low, mid or high
//! stream stays when its strength times the weight is still at least `pick_floor`. The weight is
//! the larger of the song's and a local one, from the measure of the events around it, so that a
//! drum section in a piano song keeps its drums.
//!
//! This is not a per-event share against a reference: it is one
//! number for the song. It is computed on the stream's events as they are picked, before the
//! drum weight is applied to them.

use crate::front::{FPS, Front};
use crate::np::{median, round_to};
use crate::params::Params;
use crate::prior::SanitizedPrior;

/// The band of the share the measure reads: the mid band (0 is low, 1 mid, 2 high).
pub const MEASURE_BAND: usize = 1;

/// The shares of the percussive part in the three bands, `(P, H)` per fine frame, of the first
/// `nf` frames: band 0 low, 1 mid, 2 high.
pub fn band(f: &Front, b: usize, nf: usize) -> (&[f64], &[f64]) {
    match b {
        0 => (&f.share_low[..nf], &f.h_low[..nf]),
        1 => (&f.share_mid[..nf], &f.h_mid[..nf]),
        _ => (&f.share_high[..nf], &f.h_high[..nf]),
    }
}

/// The share of a pair of energies, `f32` as the energies are.
pub fn share(p: f64, h: f64) -> f64 {
    let (p, h) = (p as f32, h as f32);
    f64::from(p / (p + h + crate::front::EPS32))
}

/// The frame of an event at time `t`: its time times `FPS`, rounded to the nearest frame.
pub fn event_frame(t: f64, nf: usize) -> usize {
    ((t * FPS).round() as usize).min(nf.saturating_sub(1))
}

/// For each of `events` (`[t, strength]`), the share of band `b` over the frames `gap` seconds
/// either side of it (the ratio of the sums of `P_b` and `H_b`), rounded to 4 decimals. Empty
/// when there are no frames.
pub fn window_shares(f: &Front, nf: usize, b: usize, events: &[[f64; 2]], gap: f64) -> Vec<f64> {
    if nf == 0 {
        return vec![];
    }
    let w = 1.max((gap * FPS) as usize);
    let (p, h) = band(f, b, nf);
    events
        .iter()
        .map(|&[t, _]| {
            let at = event_frame(t, nf);
            let (lo, hi) = (at.saturating_sub(w), (at + w + 1).min(nf));
            let (sp, sh) = (p[lo..hi].iter().sum::<f64>(), h[lo..hi].iter().sum::<f64>());
            round_to(share(sp, sh), 4)
        })
        .collect()
}

/// The song's measure `m`: the median of the mid band's windowed share at the `events` of one
/// stream, 0 with no events. `gap` is that stream's pick gap.
pub fn song_measure(f: &Front, nf: usize, events: &[[f64; 2]], gap: f64) -> f64 {
    let shares = window_shares(f, nf, MEASURE_BAND, events, gap);
    if shares.is_empty() {
        0.0
    } else {
        median(&shares)
    }
}

/// The ramp from a song's measure `m` to its drum weight: 0 up to `drum_a`, 1 from `drum_b`. With
/// `drum_a == drum_b` it is a step: 1 from `drum_b`, 0 below.
pub fn drum_weight(m: f64, p: &Params) -> f64 {
    if p.drum_a >= p.drum_b {
        return if m >= p.drum_b { 1.0 } else { 0.0 };
    }
    ((m - p.drum_a) / (p.drum_b - p.drum_a)).clamp(0.0, 1.0)
}

/// The drum weight of a measure `m` with a semantic prior (`prior.rs`): a bounded transfer
/// function that can only lower the weight of an ambiguous measure.
///
/// - Above `drum_clear_upper` it is 1 whatever the prior says: loud real drums cannot be erased.
/// - Under `drum_b` it is the signal's own `drum_weight` (the prior does not rescue it).
/// - From `drum_b` to `drum_clear_upper` (a dry piano or light percussion) it is
///   `1 - atten_max * conf * (1 - p_sem)`, at least `drum_w_min_ambig`, with `p_sem` the semantic
///   drum probability (`SanitizedPrior::drum_evidence`).
///
/// With no prior, or a prior with no head to read, it is `drum_weight` to the bit.
pub fn fused_drum_weight(m: f64, prior: Option<&SanitizedPrior>, p: &Params) -> f64 {
    let w = drum_weight(m, p);
    let Some((p_sem, conf)) = prior.and_then(|pr| pr.drum_evidence(p)) else {
        return w;
    };
    if m > p.drum_clear_upper {
        return 1.0;
    }
    if m < p.drum_b {
        return w;
    }
    (1.0 - p.prior_drum_atten_max * conf * (1.0 - p_sem))
        .clamp(p.drum_w_min_ambig, 1.0)
        .min(w)
}

/// The four picked streams, `[t, strength]` each.
pub struct Streams {
    pub low: Vec<[f64; 2]>,
    pub mid: Vec<[f64; 2]>,
    pub high: Vec<[f64; 2]>,
    pub harmonic: Vec<[f64; 2]>,
}

/// Clusters of `events` (sorted by time, `[t, strength]`) by single linkage: an event joins the
/// cluster when it is at most `gap` after the previous event. A cluster is one event at its mean
/// time, with its largest strength. The same rule as the evaluation's `merge_close`.
pub fn merge_events(events: &[[f64; 2]], gap: f64) -> Vec<[f64; 2]> {
    let mut out = vec![];
    let (mut sum, mut n, mut best, mut prev) = (0.0, 0usize, 0.0f64, f64::NEG_INFINITY);
    for e in events {
        if n > 0 && e[0] - prev > gap {
            out.push([round_to(sum / n as f64, 3), best]);
            (sum, n, best) = (0.0, 0, 0.0);
        }
        sum += e[0];
        n += 1;
        best = best.max(e[1]);
        prev = e[0];
    }
    if n > 0 {
        out.push([round_to(sum / n as f64, 3), best]);
    }
    out
}

/// Computes the median of `buf` in place (same bits as `np::median`).
fn median_in_place(buf: &mut [f64]) -> f64 {
    if buf.is_empty() {
        return 0.0;
    }
    let n = buf.len();
    let mid = n / 2;
    let (left, &mut upper, _) = buf.select_nth_unstable_by(mid, f64::total_cmp);
    if n % 2 == 1 {
        upper
    } else {
        let lower = left.iter().copied().max_by(f64::total_cmp).unwrap_or(upper);
        (lower + upper) / 2.0
    }
}

fn weight_at_with_buf(
    t: f64,
    w_song: f64,
    measured: &[[f64; 2]],
    shares: &[f64],
    prior: Option<&SanitizedPrior>,
    p: &Params,
    buf: &mut Vec<f64>,
) -> f64 {
    let half = p.drum_window / 2.0;
    let lo = measured.partition_point(|e| e[0] < t - half);
    let hi = measured.partition_point(|e| e[0] <= t + half);
    let w_window = if hi > lo {
        buf.clear();
        buf.extend_from_slice(&shares[lo..hi]);
        fused_drum_weight(median_in_place(buf), prior, p)
    } else {
        0.0
    };
    w_song.max(w_window)
}

/// The drum weight at time `t`: the larger of the song's `w_song` and the window's, the drum
/// weight of the median of `shares` (the windowed mid-band shares at the `measured` events, one
/// each) over the events within `drum_window / 2` seconds either side of `t`, 0 with none. The
/// weight [`relabel`] gives an event, and [`weight_curve`] gives each frame. The window's weight is
/// [`fused_drum_weight`] of its measure (the song's `w_song` is the caller's: the fused weight of
/// the song's measure for the relabel, which is the plain one with no prior).
pub fn weight_at(
    t: f64,
    w_song: f64,
    measured: &[[f64; 2]],
    shares: &[f64],
    prior: Option<&SanitizedPrior>,
    p: &Params,
) -> f64 {
    let mut buf = Vec::new();
    weight_at_with_buf(t, w_song, measured, shares, prior, p, &mut buf)
}

/// The drum weight of each of `times` (s): [`weight_at`] with the `measured` events (the stream
/// `drum_stream` names, as picked) of the first `nf` fine frames and that stream's pick `gap`. All
/// 1 where the song's weight is 1.
#[allow(clippy::too_many_arguments)]
pub fn weight_curve(
    f: &Front,
    nf: usize,
    w_song: f64,
    measured: &[[f64; 2]],
    gap: f64,
    times: &[f64],
    prior: Option<&SanitizedPrior>,
    p: &Params,
) -> Vec<f64> {
    if w_song >= 1.0 || nf == 0 {
        return vec![1.0; times.len()];
    }
    let shares = window_shares(f, nf, MEASURE_BAND, measured, gap);
    let mut buf = Vec::new();
    times
        .iter()
        .map(|&t| weight_at_with_buf(t, w_song, measured, &shares, prior, p, &mut buf))
        .collect()
}

/// The phantom-drum relabel, after `pick`. The weight of an event of `low`, `mid` or `high` is
/// the larger of the song's `w_song` and the window's: the drum weight of the median windowed
/// mid-band share at the `measured` events (the stream `drum_stream` names) within
/// `drum_window / 2` seconds either side, 0 with none. The event stays when `strength * weight`
/// is at least `pick_floor` (compared in `f32`, as `pick` does). A `mid` event that does not stay
/// moves into the harmonic stream with its strength; events of that stream within `drum_merge`
/// of each other then become one. A `low` or `high` event that does not stay is dropped. With
/// `w_song` of 1 the streams are returned as they are.
#[allow(clippy::too_many_arguments)]
pub fn relabel(
    f: &Front,
    nf: usize,
    w_song: f64,
    measured: &[[f64; 2]],
    gap: f64,
    s: Streams,
    prior: Option<&SanitizedPrior>,
    p: &Params,
) -> Streams {
    if w_song >= 1.0 || nf == 0 {
        return s;
    }
    let shares = window_shares(f, nf, MEASURE_BAND, measured, gap);
    let mut buf = Vec::new();
    let mut keep = |e: &[f64; 2]| {
        let w = weight_at_with_buf(e[0], w_song, measured, &shares, prior, p, &mut buf);
        ((e[1] * w) as f32) >= p.pick_floor
    };
    let mut harmonic = s.harmonic;
    let mut mid = vec![];
    for e in s.mid {
        if keep(&e) {
            mid.push(e);
        } else {
            harmonic.push(e);
        }
    }
    harmonic.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let low = s.low.into_iter().filter(|e| keep(e)).collect();
    let high = s.high.into_iter().filter(|e| keep(e)).collect();
    Streams {
        low,
        mid,
        high,
        harmonic: merge_events(&harmonic, p.drum_merge),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_20_ms_apart_are_one_and_40_ms_apart_are_two() {
        let one = merge_events(&[[1.0, 0.3], [1.02, 0.5]], 0.03);
        assert_eq!(one, vec![[1.01, 0.5]]);
        let two = merge_events(&[[1.0, 0.3], [1.04, 0.5]], 0.03);
        assert_eq!(two, vec![[1.0, 0.3], [1.04, 0.5]]);
        // Single linkage: a chain of 25 ms steps is one cluster.
        let chain = merge_events(&[[1.0, 0.2], [1.025, 0.4], [1.05, 0.3], [1.2, 0.3]], 0.03);
        assert_eq!(chain, vec![[1.025, 0.4], [1.2, 0.3]]);
        // Events further apart than the gap are not touched, even when the stream is ordinary.
        let far = merge_events(&[[1.0, 0.3], [1.1, 0.5]], 0.03);
        assert_eq!(far, vec![[1.0, 0.3], [1.1, 0.5]]);
    }

    #[test]
    fn the_ramp_ends_are_right() {
        let p = Params {
            drum_a: 0.04,
            drum_b: 0.05,
            ..Params::default()
        };
        assert_eq!(drum_weight(0.0, &p), 0.0);
        assert_eq!(drum_weight(p.drum_a, &p), 0.0);
        assert_eq!(drum_weight(p.drum_b, &p), 1.0);
        assert_eq!(drum_weight(0.9, &p), 1.0);
        let mid = drum_weight((p.drum_a + p.drum_b) / 2.0, &p);
        assert!((mid - 0.5).abs() < 1e-12, "{mid}");
    }

    #[test]
    fn the_default_is_a_step_at_b() {
        let p = Params::default();
        assert!(p.drum_a >= p.drum_b);
        assert_eq!(drum_weight(p.drum_b - 1e-6, &p), 0.0);
        assert_eq!(drum_weight(p.drum_b, &p), 1.0);
    }

    #[test]
    fn equal_ends_make_a_step_at_b() {
        let p = Params {
            drum_a: 0.05,
            drum_b: 0.05,
            ..Params::default()
        };
        assert_eq!(drum_weight(0.0, &p), 0.0);
        assert_eq!(drum_weight(0.0499, &p), 0.0);
        assert_eq!(drum_weight(0.05, &p), 1.0);
        assert_eq!(drum_weight(0.3, &p), 1.0);
    }

    fn prior(d: f64, solo: f64, conf: f64) -> SanitizedPrior {
        SanitizedPrior {
            drum_presence: Some((d, conf)),
            acoustic_solo: Some((solo, conf)),
            ..Default::default()
        }
    }

    #[test]
    fn the_fused_weight_is_the_plain_one_without_a_prior() {
        let p = Params::default();
        let none = SanitizedPrior::default();
        for m in [0.0, 0.03, p.drum_b, 0.08, p.drum_clear_upper, 0.5, 1.0] {
            assert_eq!(
                fused_drum_weight(m, None, &p).to_bits(),
                drum_weight(m, &p).to_bits()
            );
            assert_eq!(
                fused_drum_weight(m, Some(&none), &p).to_bits(),
                drum_weight(m, &p).to_bits()
            );
        }
    }

    #[test]
    fn loud_drums_stay_and_a_low_measure_is_the_plain_one() {
        let p = Params::default();
        let no_drums = prior(0.0, 1.0, 1.0);
        assert_eq!(
            fused_drum_weight(p.drum_clear_upper + 1e-6, Some(&no_drums), &p),
            1.0
        );
        assert_eq!(fused_drum_weight(1.0, Some(&no_drums), &p), 1.0);
        // Under `drum_b` the prior does not rescue: the plain weight, 0 for the step.
        let yes = prior(1.0, 0.0, 1.0);
        assert_eq!(fused_drum_weight(p.drum_b - 1e-6, Some(&yes), &p), 0.0);
        assert_eq!(fused_drum_weight(0.0, Some(&no_drums), &p), 0.0);
    }

    #[test]
    fn in_the_ambiguous_band_the_weight_is_bounded_and_monotone() {
        let p = Params::default();
        let m = (p.drum_b + p.drum_clear_upper) / 2.0;
        // Drums: nothing off. No drums, sure: the least it can be.
        assert_eq!(fused_drum_weight(m, Some(&prior(1.0, 0.0, 1.0)), &p), 1.0);
        let least = fused_drum_weight(m, Some(&prior(0.0, 1.0, 1.0)), &p);
        assert!((least - (1.0 - p.prior_drum_atten_max)).abs() < 1e-12);
        assert!(least >= p.drum_w_min_ambig);
        // Less sure, less off; every weight is between the floor and 1.
        let mut prev = 0.0;
        for i in 0..=10 {
            let conf = 1.0 - i as f64 / 10.0;
            let w = fused_drum_weight(m, Some(&prior(0.0, 1.0, conf)), &p);
            assert!(w >= prev && (p.drum_w_min_ambig..=1.0).contains(&w), "{w}");
            prev = w;
        }
        // Edges of the band belong to it.
        assert!(fused_drum_weight(p.drum_b, Some(&prior(0.0, 1.0, 1.0)), &p) < 1.0);
        assert!(fused_drum_weight(p.drum_clear_upper, Some(&prior(0.0, 1.0, 1.0)), &p) < 1.0);
    }

    #[test]
    fn an_empty_window_has_no_weight_and_the_fused_window_lowers_it() {
        let p = Params::default();
        let no_drums = prior(0.0, 1.0, 1.0);
        let m = (p.drum_b + p.drum_clear_upper) / 2.0;
        let measured = [[1.0, 0.5], [2.0, 0.5]];
        let shares = [m, m];
        // No event of the measure stream within the window: 0 (then the song's weight decides).
        assert_eq!(
            weight_at(100.0, 0.0, &measured, &shares, Some(&no_drums), &p),
            0.0
        );
        let plain = weight_at(1.5, 0.0, &measured, &shares, None, &p);
        let fused = weight_at(1.5, 0.0, &measured, &shares, Some(&no_drums), &p);
        assert_eq!(plain, 1.0);
        assert!(fused < 1.0 && fused >= p.drum_w_min_ambig);
    }
}
