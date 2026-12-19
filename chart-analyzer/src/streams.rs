//! The event streams and the lead, ported from `pick` and `lead_stream` of the prototype: the
//! peaks of each onset curve are the stream's events, and the lead says which stream stands
//! out at each moment, by how busy it is against its own busiest moments and how much of the
//! sound it is.
//!
//! The onset curves are `float32` in the Python, so `pick` compares in `f32`, as numpy does
//! with a `float32` array and a Python number; the shares of the sound in `lead_stream` are
//! `float32` up to the point where they meet a `float64`.

use crate::chart::LeadSpan;
use crate::front::{EPS, EPS32, FPS, Front};
use crate::ndimage::gaussian_filter1d;
use crate::np::{interp, percentile, round_to};
use crate::operators::peak_pick;
use crate::params::Params;
use std::array;

/// `pick(odf, gap)`: the onset peaks of a 0 to about 1 strength curve (its values `f32`s held in
/// `f64`s), as `[t, strength]`: the local maximum within `gap` seconds, `pick_delta` above the
/// mean of the surrounding `pick_average` seconds and at least `pick_floor`. After a peak the
/// next one is more than `gap` seconds later (the same frames as the maximum filter: librosa's
/// `peak_pick` `wait`), so a plateau of equal values gives one event, at its first frame.
pub fn pick(odf: &[f64], gap: f64, p: &Params) -> Vec<[f64; 2]> {
    let w = 1.max((gap * FPS) as usize);
    // A centred mean has a frame either side of its own (2 * 1 + 1): `validate` refuses a
    // `pick_average` under that, so the `max` never binds.
    let average = 3.max((p.pick_average * 2.0 * FPS) as usize);
    peak_pick(odf, w, average, p.pick_delta, p.pick_floor)
        .into_iter()
        .map(|i| [round_to(i as f64 / FPS, 3), round_to(odf[i].min(1.0), 2)])
        .collect()
}

/// The names of the streams the lead chooses between, in the order of `Front`'s four.
pub const LEAD_NAMES: [&str; 4] = ["low", "mid", "high", "harmonic"];

/// `lead_stream(...)`: the stream that leads, per `lead_step` seconds, as contiguous spans with
/// the short ones (under `min_lead`) and the repeated ones merged. `events` are the four
/// streams' events as the chart has them, `nf` the fine frames, `loud01` 1 where the coarse frames at
/// `ctimes` have sound (over the Tech 3342 gate) and 0 where they have none.
pub fn lead_stream(
    f: &Front,
    nf: usize,
    events: [&[[f64; 2]]; 4],
    loud01: &[f64],
    ctimes: &[f64],
    duration: f64,
    p: &Params,
) -> Vec<LeadSpan> {
    if nf == 0 || ctimes.is_empty() {
        return vec![];
    }
    let shares = [
        &f.share_low[..nf],
        &f.share_mid[..nf],
        &f.share_high[..nf],
        &f.energy_h[..nf],
    ];
    let comp: Vec<Vec<f32>> = shares
        .iter()
        .map(|v| {
            gaussian_filter1d(v, p.share_sigma * FPS)
                .iter()
                .map(|&x| (x as f32).powf(p.share_power))
                .collect()
        })
        .collect();
    let tot: Vec<f32> = (0..nf)
        .map(|t| ((comp[0][t] + comp[1][t]) + comp[2][t]) + comp[3][t] + EPS32)
        .collect();
    let loud_f: Vec<f64> = (0..nf)
        .map(|t| interp(t as f64 / FPS, ctimes, loud01))
        .collect();
    let sound: Vec<usize> = (0..nf).filter(|&t| loud_f[t] > 0.0).collect();
    let sal: Vec<Vec<f64>> = (0..4)
        .map(|k| {
            let mut imp = vec![0.0; nf];
            for &[t, s] in events[k] {
                imp[((t * FPS) as usize).min(nf - 1)] += s;
            }
            let act = gaussian_filter1d(&imp, p.busy_sigma * FPS);
            let reference = if sound.is_empty() {
                1.0
            } else {
                let loud: Vec<f64> = sound.iter().map(|&t| act[t]).collect();
                percentile(&loud, p.busy_percentile)
            };
            (0..nf)
                .map(|t| {
                    let share = p.share_base + comp[k][t] / tot[t];
                    (act[t] / (reference + EPS)).min(p.busy_ceiling) * f64::from(share)
                })
                .collect()
        })
        .collect();

    let (mut cur, mut rival, mut since) = (None, None, 0);
    // The spans so far: start, end (not known until the next starts) and stream.
    let mut lead: Vec<(f64, f64, Option<usize>)> = vec![];
    for g in (0..nf).step_by(1.max((p.lead_step * FPS) as usize)) {
        let vals: [f64; 4] = array::from_fn(|k| sal[k][g]);
        let top = vals
            .iter()
            .enumerate()
            .fold(0, |best, (k, &v)| if v > vals[best] { k } else { best });
        let want = (loud_f[g] > 0.0 && vals[top] >= p.min_salience).then_some(top);
        let new = match (cur, want) {
            (None, _) | (_, None) => want,
            (Some(c), Some(w)) if w != c && vals[w] > p.takeover_ratio * vals[c] => {
                since = if rival == Some(w) { since + 1 } else { 1 };
                rival = Some(w);
                if since >= p.takeover_steps { want } else { cur }
            }
            (Some(_), Some(_)) => {
                (rival, since) = (None, 0);
                cur
            }
        };
        if lead.last().is_none_or(|l| l.2 != new) {
            lead.push((round_to(g as f64 / FPS, 3), f64::NAN, new));
        }
        cur = new;
    }
    for i in 1..lead.len() {
        lead[i - 1].1 = lead[i].0;
    }
    if let Some(n) = lead.len().checked_sub(1) {
        lead[n].1 = round_to(duration, 3);
        lead[0].0 = 0.0;
    }
    let mut merged: Vec<(f64, f64, Option<usize>)> = vec![];
    for s in lead {
        match merged.last_mut() {
            Some(m) if s.1 - s.0 < p.min_lead || m.2 == s.2 => m.1 = s.1,
            _ => merged.push(s),
        }
    }
    merged
        .into_iter()
        .map(|(start, end, stream)| LeadSpan {
            start,
            end,
            stream: stream.map(|k| LEAD_NAMES[k].to_string()),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    /// `pick minimum average window` (`3.max(...)`): a mean centred on a frame has a frame either
    /// side of it, 2 * 1 + 1 = 3. `validate` refuses a `pick_average` under that, so the `max` of
    /// `pick` never binds: the window is the one `pick_average` says, for every `Params` that
    /// validates.
    #[test]
    fn the_minimum_average_window_is_a_centred_mean_and_pick_never_meets_it() {
        // 0.015 s is 3.0 frames over (the frame rate is 100.4 Hz): the least window there is.
        let least = 0.015;
        let p = Params {
            pick_average: least,
            ..Params::default()
        };
        assert_eq!(p.validate(), Ok(()));
        assert!((p.pick_average * 2.0 * FPS) as usize >= 3);
        let below = Params {
            pick_average: 0.014,
            ..Params::default()
        };
        assert!(below.validate().is_err());
        // A curve with one clear peak: `pick` on the least window gives it, and the frames it
        // reads either side are the window's own.
        let mut odf = vec![0.0; 100];
        odf[50] = 1.0;
        let events = pick(&odf, 0.06, &p);
        assert_eq!(events.len(), 1);
        assert!((events[0][0] - 0.5).abs() < 0.01, "{events:?}");
    }

    use super::*;

    #[test]
    fn pick_matches_the_python() {
        // pick(odf, 0.06) of a float32 curve, the Python's events
        let odf: Vec<f64> = (0..80)
            .map(|i| {
                let i = f64::from(i);
                let loud = if i % 3.0 != 0.0 { 1.0 } else { 0.4 };
                f64::from(
                    (0.9 * (0.45 * i).sin().powi(2) * loud + 0.1 * (1.3 * i).cos()).max(0.0) as f32,
                )
            })
            .collect();
        let want = [
            [0.1, 0.95],
            [0.249, 0.89],
            [0.379, 0.94],
            [0.529, 0.93],
            [0.728, 0.96],
        ];
        let p = Params::default();
        assert_eq!(pick(&odf, 0.06, &p), want);
        assert!(pick(&[0.0; 40], 0.06, &p).is_empty());
    }

    #[test]
    fn a_plateau_gives_one_event_at_its_first_frame() {
        let p = Params::default();
        let mut odf = vec![0.0; 100];
        odf[40] = 0.8;
        odf[41] = 0.8;
        let got = pick(&odf, 0.06, &p);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0][0], round_to(40.0 / FPS, 3));
        // Peaks further apart than the gap are both kept.
        odf[41] = 0.0;
        odf[48] = 0.8;
        assert_eq!(pick(&odf, 0.06, &p).len(), 2);
        // A longer plateau is still one event.
        let mut odf = vec![0.0; 100];
        odf[30..36].fill(0.9);
        assert_eq!(pick(&odf, 0.06, &p).len(), 1);
    }
}
