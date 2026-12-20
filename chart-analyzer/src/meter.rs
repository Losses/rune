//! Opt-in (`Params::enable_odd_meter`): odd and changing meters and a tempo a third too slow.
//!
//! `back::rhythm` finds a pulse (the beats of the tempo it chooses) and a bar of 3 or 4 of them.
//! Here the pulse is taken as a grid of eighth notes (the beats and the middle of each) and a meter
//! is looked for at every stretch of the song in a larger set (2/4, 3/4, 4/4, 5/4, 7/4, 5/8, 6/8, 7/8,
//! 9/8 and 12/8), two ways that must agree:
//!
//! 1. the audio's own periodicity, an unbiased autocorrelation of the onset strength over windows
//!    of 16 to 28 s, at the lag of each meter's bar (a window is long for the 7/4 of 50 bpm, 8.4 s
//!    a bar);
//! 2. the accent of the beats, as `back::meter_and_downbeats` reads it (harmony change, kick, snare,
//!    loudness rise) on the eighth grid, over windows of 32 beats: the autocorrelation of the accents
//!    at the bar's length, and the meter and the downbeat phase that put the strongest accents on
//!    the downbeats. 6/8 differs from 3/4 only in how a bar of six eighths groups (2 + 2 + 2 or
//!    3 + 3), which the onset levels at the middle of the bar say.
//!
//! A meter that `back::rhythm` does not choose is a candidate in a window only where both
//! periodicities find its bar and its accent contrast is strong; 3/4 and 4/4, the null hypotheses,
//! are always candidates. A path through the windows (a Viterbi, with a price for a change of meter)
//! says where each meter holds; the cut between two meters is put on the downbeat that fits both
//! best, so that each meter after the first starts on a downbeat of the beats this makes. A song
//! that stays in one of 3/4 or 4/4 all through keeps `back::rhythm`'s beats, bar and tempo (`plan`
//! returns `None`); a change between the two is a change like any other.
//!
//! The tempo is read twice, on the beats' own pulse and on one 3/2 as fast, and the pulse whose best
//! path over the whole song fits the accents better (by `odd_triplet_margin`) is the song's: the
//! flag `scaled_3_over_2` says that the quarter note's tempo moved by 3/2, which a compound meter
//! (its beat is three eighths) is not.
//!
//! The tempo is the quarter note's: a beat of an eighth-note meter (5/8, 7/8) counts 1/2 and a beat of
//! a compound one (9/8, 12/8) 3/2, so that 4/4 into 7/8 at one quarter-note tempo stays at it.

use crate::back::{Rhythm, period_steered};
use crate::bundle::MeterSegment;
use crate::chart::{Beat, Meter};
use crate::front::{FPS, Front};
use crate::np::{interp, mean, median, round_to, searchsorted, std};
use crate::operators::{AcfEngine, AcfNorm, PadMode};
use crate::params::Params;
use crate::tempo::{dp_beats, near_max};

use crate::front::EPS;

/// The lowest bar, in beats, whose period the audio's autocorrelation is looked at (2 beats).
pub const MIN_LAG_BEATS: f64 = 2.0;
/// The highest bar, in beats (7 beats: 7/4).
pub const MAX_LAG_BEATS: f64 = 7.0;
/// The least lag (s) searched: a meter's bar is not shorter than this.
pub const MIN_LAG_S: f64 = 0.45;
/// The greatest lag (s) searched at least (7/4 at 76 bpm).
pub const MAX_LAG_S: f64 = 5.5;
/// An autocorrelation window is this many times the greatest lag, so that at the greatest lag the
/// two copies still overlap over two thirds of it.
pub const WINDOW_LAGS: f64 = 3.0;
/// The shortest and longest autocorrelation window (s).
pub const WINDOW_MIN_S: f64 = 16.0;
pub const WINDOW_MAX_S: f64 = 28.0;
/// The window steps by this share of its length.
pub const WINDOW_STEP_SHARE: f64 = 0.25;
/// The accent windows are at least this many beats long.
pub const ACCENT_WINDOW_BEATS: usize = 32;
/// The accent windows step by this many beats (a quarter of the shortest).
pub const ACCENT_STEP_BEATS: usize = 8;
/// A peak of the autocorrelation is looked for this many fine frames either side of a lag, or this
/// share of the lag, whichever is more (a share of the 4 % of Gouyon et al.'s tempo accuracy).
pub const LAG_SLACK_FRAMES: usize = 2;
/// Half of the 4 % tempo tolerance of the Acc1 measure of Gouyon et al., "An experimental
/// comparison of audio tempo induction algorithms", IEEE TASLP, 2006.
pub const LAG_SLACK_SHARE: f64 = 0.02;
/// A cut between two meters is looked for this many beats either side of where the windows
/// change (half the shortest accent window).
pub const CUT_RADIUS_BEATS: usize = 16;

/// A meter the analysis can name: its time signature, the beats of a bar, the length of a beat in
/// quarter notes (a ratio), the bar in eighth notes, the eighth notes to a beat and whether
/// `back::rhythm` already chooses it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeterDef {
    pub numerator: u32,
    pub denominator: u32,
    pub beats: u32,
    pub quarter: (u16, u16),
    pub eighths: usize,
    pub step: usize,
    pub baseline: bool,
}

const fn def(
    numerator: u32,
    denominator: u32,
    beats: u32,
    quarter: (u16, u16),
    eighths: usize,
    step: usize,
    baseline: bool,
) -> MeterDef {
    MeterDef {
        numerator,
        denominator,
        beats,
        quarter,
        eighths,
        step,
        baseline,
    }
}

/// The meters tried, in the order of their number of eighth notes to a bar.
pub const CATALOG: [MeterDef; 10] = [
    def(2, 4, 2, (1, 1), 4, 2, false),
    def(5, 8, 5, (1, 2), 5, 1, false),
    def(3, 4, 3, (1, 1), 6, 2, true),
    def(6, 8, 2, (3, 2), 6, 3, false),
    def(7, 8, 7, (1, 2), 7, 1, false),
    def(4, 4, 4, (1, 1), 8, 2, true),
    def(9, 8, 3, (3, 2), 9, 3, false),
    def(5, 4, 5, (1, 1), 10, 2, false),
    def(12, 8, 4, (3, 2), 12, 3, false),
    def(7, 4, 7, (1, 1), 14, 2, false),
];

impl MeterDef {
    /// The bar in quarter notes.
    pub fn bar_quarters(&self) -> f64 {
        self.eighths as f64 / 2.0
    }

    /// The length of a beat in quarter notes.
    pub fn beat_quarters(&self) -> f64 {
        f64::from(self.quarter.0) / f64::from(self.quarter.1)
    }
}

/// What the meter search found: the beats and meter segments that replace `back::rhythm`'s, the
/// tempo in quarter notes a minute and whether the tempo was moved by 3/2.
#[derive(Debug, Clone)]
pub struct Plan {
    pub beats: Vec<Beat>,
    /// The beats' times (s), unrounded.
    pub beats_t: Vec<f64>,
    pub segments: Vec<MeterSegment>,
    pub meter: Meter,
    /// The denominator of the meter that holds longest.
    pub denominator: u32,
    pub bpm: f64,
    pub scaled_3_over_2: bool,
}

/// The tempo in quarter notes a minute from the beats' spacing over `span` beats: each beat counts the
/// quarter notes of its own meter, so that a change from 4/4 to 7/8 at a steady quarter note keeps
/// its tempo. With every beat a quarter note this is `back`'s own number to the last bit.
pub fn quarter_bpm(beats_t: &[f64], quarters: &[f64], fallback: f64, span: usize) -> f64 {
    let span = span.min(beats_t.len().saturating_sub(1));
    if span == 0 {
        return fallback;
    }
    let spb: Vec<f64> = (span..beats_t.len())
        .map(|i| {
            let q: f64 = quarters[i - span..i].iter().sum();
            (beats_t[i] - beats_t[i - span]) / q
        })
        .collect();
    60.0 / median(&spb)
}

fn fine(t: f64) -> usize {
    (t * FPS) as usize
}

/// Per eighth-note grid point the accent that makes a downbeat: harmony change, kick, snare and
/// loudness rise as `back::meter_and_downbeats` reads them for beats, z-scored over the grid and
/// weighted by `downbeat_weights`.
fn accents(f: &Front, nc: usize, r: &Rhythm, grid: &[f64], params: &Params) -> Vec<f64> {
    let ctimes = &r.ctimes;
    if ctimes.is_empty() || nc == 0 || f.chroma.is_empty() || r.loud01.is_empty() || grid.is_empty()
    {
        return vec![0.0; grid.len()];
    }
    // The frames there are chroma for: `nc` and the times may each be short of the other.
    let limit = nc.min(f.chroma.len()).min(ctimes.len()).min(r.loud01.len());
    let bi: Vec<usize> = grid
        .iter()
        .map(|&t| searchsorted(ctimes, t).min(limit - 1))
        .collect();
    let chroma = &f.chroma[..limit];
    let mut bchroma: Vec<[f64; 12]> = Vec::with_capacity(bi.len());
    for (i, &a) in bi.iter().enumerate() {
        let c = bi.get(i + 1).copied().unwrap_or(limit);
        let frames = &chroma[a..c.max(a + 1).min(limit)];
        let mut v = [0.0; 12];
        for fr in frames {
            v.iter_mut().zip(fr).for_each(|(x, y)| *x += y);
        }
        v.iter_mut().for_each(|x| *x /= frames.len() as f64);
        let norm = v.iter().map(|x| x * x).sum::<f64>().sqrt() + EPS;
        bchroma.push(v.map(|x| x / norm));
    }
    let n = bi.len();
    let change: Vec<f64> = (0..n)
        .map(|i| {
            if i == 0 {
                0.0
            } else {
                1.0 - bchroma[i]
                    .iter()
                    .zip(&bchroma[i - 1])
                    .map(|(a, b)| a * b)
                    .sum::<f64>()
            }
        })
        .collect();
    let fi: Vec<usize> = grid.iter().map(|&t| fine(t)).collect();
    let kick = near_max(&r.odfs.low, &fi, params.near_frames);
    let snare = near_max(&r.odfs.mid, &fi, params.near_frames);
    let bl: Vec<f64> = bi.iter().map(|&i| r.loud01[i]).collect();
    let rise: Vec<f64> = (0..n)
        .map(|i| {
            if i == 0 {
                0.0
            } else {
                (bl[i] - bl[i - 1]).max(0.0)
            }
        })
        .collect();
    let mut d = vec![0.0; n];
    for (col, w) in [change, kick, snare, rise]
        .iter()
        .zip(params.downbeat_weights)
    {
        let (m, s) = (mean(col), std(col) + EPS);
        for (dst, v) in d.iter_mut().zip(col) {
            *dst += w * (v - m) / s;
        }
    }
    d
}

/// The mean of the accent on the downbeats of a bar of `l` grid points whose first is `p`, less its
/// mean elsewhere, over `[lo, hi)`.
fn contrast(d: &[f64], lo: usize, hi: usize, l: usize, p: usize) -> f64 {
    let (mut on, mut off, mut non, mut noff) = (0.0, 0.0, 0usize, 0usize);
    for (k, v) in d.iter().enumerate().take(hi).skip(lo) {
        if k % l == p % l {
            on += v;
            non += 1;
        } else {
            off += v;
            noff += 1;
        }
    }
    if non == 0 || noff == 0 {
        return 0.0;
    }
    on / non as f64 - off / noff as f64
}

/// How much more a bar of 6 grid points whose first is `p` sounds at its middle (the second group of
/// three, as in 6/8) than at the points of the groups of two (3/4): the mean of the onset level `e`
/// at `p + 3` less its mean at `p + 2` and `p + 4`.
fn group_bias(d: &[f64], lo: usize, hi: usize, p: usize) -> f64 {
    let (mut mid, mut other, mut nm, mut no) = (0.0, 0.0, 0usize, 0usize);
    for (k, v) in d.iter().enumerate().take(hi).skip(lo) {
        match (k + 6 - p % 6) % 6 {
            3 => {
                mid += v;
                nm += 1;
            }
            2 | 4 => {
                other += v;
                no += 1;
            }
            _ => {}
        }
    }
    if nm == 0 || no == 0 {
        return 0.0;
    }
    mid / nm as f64 - other / no as f64
}

/// The fit of the meter `m` over `[lo, hi)` at its best downbeat phase: the contrast, and for 6/8
/// the grouping in threes added to it.
fn fit(m: &MeterDef, d: &[f64], e: &[f64], lo: usize, hi: usize, p: usize) -> f64 {
    let c = contrast(d, lo, hi, m.eighths, p);
    if m.step == 3 && m.eighths == 6 {
        c + group_bias(e, lo, hi, p)
    } else {
        c
    }
}

/// Per grid point the onset level (the strongest onset strength near it), z-scored: what sounds,
/// whatever its weight as a downbeat.
fn onset_levels(r: &Rhythm, grid: &[f64], params: &Params) -> Vec<f64> {
    let fi: Vec<usize> = grid.iter().map(|&t| fine(t)).collect();
    let e = near_max(&r.odf, &fi, params.near_frames);
    let (m, s) = (mean(&e), std(&e) + EPS);
    e.iter().map(|v| (v - m) / s).collect()
}

/// What one grid point adds to the fit of a bar of `l` whose downbeats are at `p` (mod `l`): the
/// sum over a stretch is `contrast` times its length.
fn point_fit(d: f64, k: usize, l: usize, p: usize) -> f64 {
    if k % l == p % l {
        d * l as f64
    } else {
        -d * l as f64 / (l - 1) as f64
    }
}

/// One autocorrelation window's reading: per meter the peak at its bar's lag, relative to the
/// strongest peak in the range.
struct Acf {
    centre: f64,
    support: Vec<f64>,
    /// The peak at one beat and at two thirds of a beat (a pulse 3/2 as fast), as they are, for the
    /// tempo hypotheses.
    at_beat: f64,
    at_two_thirds: f64,
}

fn acf_windows(acc: &[f64], u: f64) -> Vec<Acf> {
    let min_lag = (MIN_LAG_BEATS * u).max(MIN_LAG_S);
    let max_lag = (MAX_LAG_BEATS * u).max(MAX_LAG_S);
    let win_s = (WINDOW_LAGS * max_lag).clamp(WINDOW_MIN_S, WINDOW_MAX_S);
    let win = (win_s * FPS) as usize;
    let step = ((win as f64 * WINDOW_STEP_SHARE) as usize).max(1);
    let slack_frames = (LAG_SLACK_SHARE * max_lag * FPS).max(LAG_SLACK_FRAMES as f64) as usize;
    let max_frames = (max_lag * FPS) as usize + 1 + slack_frames + 2;
    let mut out = vec![];
    if acc.len() < win || max_frames >= win {
        return out;
    }
    let mut engine = AcfEngine::new();
    let mut row = vec![];
    let mut start = 0;
    while start + win <= acc.len() {
        engine.run(
            &acc[start..start + win],
            max_frames,
            AcfNorm::Unbiased,
            PadMode::PowerOfTwo,
            &mut row,
        );
        let peak_at = |lag_s: f64| -> f64 {
            let lag = lag_s * FPS;
            let slack = (LAG_SLACK_SHARE * lag).max(LAG_SLACK_FRAMES as f64) as usize;
            let c = lag.round() as usize;
            (c.saturating_sub(slack)..=(c + slack).min(row.len() - 1))
                .map(|l| row[l])
                .fold(f64::MIN, f64::max)
        };
        let lo = (min_lag * FPS) as usize;
        let strongest = (lo..row.len()).map(|l| row[l]).fold(f64::MIN, f64::max);
        let support = CATALOG
            .iter()
            .map(|m| {
                let lag = m.bar_quarters() * u;
                if lag >= min_lag && lag <= max_lag + 1.0 / FPS && strongest > 0.0 {
                    (peak_at(lag) / strongest).clamp(0.0, 1.0)
                } else {
                    0.0
                }
            })
            .collect();
        out.push(Acf {
            centre: (start + win / 2) as f64 / FPS,
            support,
            at_beat: peak_at(u).max(0.0),
            at_two_thirds: peak_at(u * 2.0 / 3.0).max(0.0),
        });
        start += step;
    }
    out
}

/// One hypothesis of the pulse (the beat of `back::rhythm`, or one 3/2 as fast) searched for its
/// meters.
struct Search {
    grid: Vec<f64>,
    d: Vec<f64>,
    windows: Vec<(usize, usize)>,
    score: Vec<Vec<f64>>,
    path: Vec<usize>,
    /// The score of the path (the Viterbi's best, with the prices of its meters and changes) per
    /// window: how well the pulse's coherent reading of the whole song explains the accents.
    path_score: f64,
    /// The share of the pulse's autocorrelation peak that the peak at two thirds of it has.
    third: f64,
}

/// The meters of each stretch of the song on the pulse `scale` times as fast as the beats of
/// `back::rhythm`.
fn search(f: &Front, nc: usize, r: &Rhythm, params: &Params, scale: f64) -> Option<Search> {
    let beats_t = &r.beats_t;
    let ibi: Vec<f64> = beats_t.windows(2).map(|w| w[1] - w[0]).collect();
    let u = median(&ibi) / scale;
    // The grid: eighth notes, found as the beats are (a path through the onset strength, kick and
    // snare steered) at half the beat period, so that a bar of an odd number of eighths (7/8) has
    // its downbeats on the grid, where the beats' own lattice would drift off them.
    let km: Vec<f64> = r
        .odfs
        .low
        .iter()
        .zip(&r.odfs.mid)
        .map(|(a, b)| a + b)
        .collect();
    let steered = period_steered(&r.odf, &km);
    let half: Vec<f64> = r.period.iter().map(|p| p / (2.0 * scale)).collect();
    // A period of less than two frames is not a grid (and `dp_beats` has no path through it).
    if half.len() != steered.len() || half.iter().any(|p| !p.is_finite() || *p < 2.0) {
        return None;
    }
    let found = dp_beats(&steered, &half, params.beat_tightness);
    // Put back what the path skipped, as `find_beats` does for the beats.
    let mut frames: Vec<usize> = found.clone();
    frames.extend(crate::back::skipped_midpoints(
        &found,
        &half,
        params.skipped_beat,
    ));
    frames.sort_unstable();
    frames.dedup();
    let grid: Vec<f64> = frames.iter().map(|&i| i as f64 / FPS).collect();
    let d = accents(f, nc, r, &grid, params);
    let e = onset_levels(r, &grid, params);
    // The audio's periodicity.
    let acfs = acf_windows(&steered, u);
    if acfs.is_empty() {
        return None;
    }
    let third = {
        let (b, t) = acfs
            .iter()
            .fold((0.0, 0.0), |(b, t), a| (b + a.at_beat, t + a.at_two_thirds));
        t / b.max(EPS)
    };
    // The accent windows, in grid points.
    let ng = grid.len();
    let (wn, st) = (2 * ACCENT_WINDOW_BEATS, 2 * ACCENT_STEP_BEATS);
    let mut windows: Vec<(usize, usize)> = vec![];
    let mut a = 0;
    while a + wn <= ng {
        windows.push((a, a + wn));
        a += st;
    }
    if windows.is_empty() {
        return None;
    }
    let prior = |m: &MeterDef| -> f64 {
        params
            .meters
            .iter()
            .find(|&&(b, _)| b as u32 == m.beats && m.baseline && m.denominator == 4)
            .map_or_else(
                || {
                    params
                        .meters
                        .iter()
                        .map(|&(_, p)| p)
                        .fold(f64::MAX, f64::min)
                },
                |&(_, p)| p,
            )
    };
    let priors: Vec<f64> = CATALOG.iter().map(prior).collect();
    // Scores are divided by the priors: a prior that is not a positive number (custom `Params`)
    // would make every score `inf` or NaN, so there is no search.
    if !priors.iter().all(|&p| p > 0.0 && p.is_finite()) {
        return None;
    }
    // Per window and meter, the best phase and its score.
    let nm = CATALOG.len();
    let mut score = vec![vec![f64::NEG_INFINITY; nm]; windows.len()];
    let mut acc_engine = AcfEngine::new();
    let mut acc_row = vec![];
    for (wi, &(lo, hi)) in windows.iter().enumerate() {
        let centre = (grid[lo] + grid[hi - 1]) / 2.0;
        let acf = acfs
            .iter()
            .min_by(|a, b| {
                (a.centre - centre)
                    .abs()
                    .total_cmp(&(b.centre - centre).abs())
            })
            .expect("there is a window");
        // Method 2: the autocorrelation of the accents themselves, at each bar's length.
        let max_lag = CATALOG.iter().map(|m| m.eighths).max().unwrap_or(1);
        acc_engine.run(
            &d[lo..hi],
            max_lag + 1,
            AcfNorm::Unbiased,
            PadMode::PowerOfTwo,
            &mut acc_row,
        );
        let min_lag = CATALOG.iter().map(|m| m.eighths).min().unwrap_or(1);
        let strongest = (min_lag..acc_row.len().min(max_lag + 1))
            .map(|l| acc_row[l])
            .fold(f64::MIN, f64::max);
        // A meter that `back::rhythm` does not choose is a candidate where both methods find its
        // bar's period; 3/4 and 4/4, the null hypotheses, are always there.
        let supported: Vec<bool> = CATALOG
            .iter()
            .enumerate()
            .map(|(mi, m)| {
                let acc = if strongest > 0.0 && m.eighths < acc_row.len() {
                    (acc_row[m.eighths] / strongest).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                m.baseline
                    || (acf.support[mi] >= params.odd_support_ratio
                        && acc >= params.odd_support_ratio)
            })
            .collect();
        for (mi, m) in CATALOG.iter().enumerate() {
            if !supported[mi] {
                continue;
            }
            let best = (0..m.eighths)
                .map(|p| fit(m, &d, &e, lo, hi, p))
                .fold(f64::MIN, f64::max);
            if !m.baseline && best < params.odd_min_contrast {
                continue;
            }
            score[wi][mi] = best * priors[mi];
        }
    }
    // A change of meter has a price; the baseline meters are the favourites.
    // The price grows with the bar: a longer bar fits the noise of a window better.
    let favour = |mi: usize| {
        if CATALOG[mi].baseline {
            0.0
        } else {
            params.odd_margin * CATALOG[mi].eighths as f64 / 8.0
        }
    };
    let (mut cost, mut from) = (
        vec![vec![f64::NEG_INFINITY; nm]; windows.len()],
        vec![vec![0usize; nm]; windows.len()],
    );
    for mi in 0..nm {
        cost[0][mi] = score[0][mi] - favour(mi);
    }
    for wi in 1..windows.len() {
        for mi in 0..nm {
            let (mut best, mut arg) = (f64::NEG_INFINITY, 0);
            for (pj, &prev) in cost[wi - 1].iter().enumerate() {
                let c = prev
                    - if pj == mi {
                        0.0
                    } else {
                        params.odd_switch_penalty
                    };
                if c > best {
                    (best, arg) = (c, pj);
                }
            }
            cost[wi][mi] = best + score[wi][mi] - favour(mi);
            from[wi][mi] = arg;
        }
    }
    let last = windows.len() - 1;
    let mut path = vec![0usize; windows.len()];
    path[last] = (0..nm)
        .max_by(|&a, &b| cost[last][a].total_cmp(&cost[last][b]))
        .unwrap_or(0);
    for wi in (1..windows.len()).rev() {
        path[wi - 1] = from[wi][path[wi]];
    }
    // The path's own fit: the contrast of the meter it holds at each window (before the favourites'
    // priors and the prices of the odd meters, which are the same on either pulse) less the price of
    // each change, per window.
    let switches = path.windows(2).filter(|w| w[0] != w[1]).count();
    let path_score = (path
        .iter()
        .enumerate()
        .map(|(wi, &mi)| score[wi][mi] / priors[mi])
        .sum::<f64>()
        - switches as f64 * params.odd_switch_penalty)
        / windows.len() as f64;
    Some(Search {
        grid,
        d,
        windows,
        score,
        path,
        path_score,
        third,
    })
}

/// The meter search: see the module's text. `None` when the song keeps `back::rhythm`'s beats,
/// meter and tempo (it has too few beats, is too short, or stays in 3/4 or 4/4 all through).
/// `duration` (s) is the song's length: the last segment ends there.
pub fn plan(f: &Front, nc: usize, r: &Rhythm, params: &Params, duration: f64) -> Option<Plan> {
    if r.beats_t.len() < ACCENT_WINDOW_BEATS || r.tempo.bpm <= 0.0 {
        return None;
    }
    // The margin divides the contrast of each window: one that is not a positive number makes
    // every confidence NaN.
    if !(params.meter_margin > 0.0 && params.meter_margin.is_finite()) {
        return None;
    }
    let beat = search(f, nc, r, params, 1.0)?;
    // The tempo may be a third too slow: a pulse 3/2 as fast is looked at when its period has
    // the support in the audio and a tempo in range, and it takes over when it fits the meters
    // better.
    let mut chosen = (beat, false);
    let faster = 1.5 * r.tempo.bpm;
    if faster >= params.min_bpm
        && faster <= params.max_bpm
        && chosen.0.third >= params.odd_triplet_acf_ratio
        && let Some(fast) = search(f, nc, r, params, 1.5)
        && fast.path_score - chosen.0.path_score >= params.odd_triplet_margin
    {
        chosen = (fast, true);
    }
    let (s, scaled) = chosen;
    // One baseline meter all through, at the beats' own tempo: `back::rhythm`'s reading stands.
    let constant = s
        .path
        .first()
        .is_some_and(|&m0| CATALOG[m0].baseline && s.path.iter().all(|&mi| mi == m0));
    if !scaled && constant {
        return None;
    }
    let mut plan = build(&s, r, params, scaled, duration)?;
    // The flag says the quarter note's tempo was moved by 3/2, not that a meter counts in threes.
    plan.scaled_3_over_2 = scaled && (plan.bpm / r.tempo.bpm - 1.5).abs() < 0.1;
    Some(plan)
}

fn build(s: &Search, r: &Rhythm, params: &Params, scaled: bool, duration: f64) -> Option<Plan> {
    let Search {
        grid,
        d,
        windows,
        score,
        path,
        ..
    } = s;
    let ng = grid.len();
    let nm = CATALOG.len();
    // The stretches of the path as grid spans, and each one's meter.
    let mut stretches: Vec<(usize, usize)> = vec![]; // (meter index, first window)
    for (wi, &mi) in path.iter().enumerate() {
        if stretches.last().is_none_or(|&(m, _)| m != mi) {
            stretches.push((mi, wi));
        }
    }
    let rough_cut = |k: usize| -> usize {
        // Between the last window of the stretch before and the first of this one.
        let (a, b) = (windows[stretches[k].1 - 1], windows[stretches[k].1]);
        ((a.0 + a.1) / 2 + (b.0 + b.1) / 2) / 2
    };
    let mut starts: Vec<usize> = vec![];
    let end_of = |k: usize| -> usize {
        if k + 1 < stretches.len() {
            rough_cut(k + 1)
        } else {
            ng
        }
    };
    for k in 0..stretches.len() {
        let m = &CATALOG[stretches[k].0];
        let l = m.eighths;
        let hi = end_of(k);
        if k == 0 {
            let p = (0..l)
                .max_by(|&a, &b| contrast(d, 0, hi, l, a).total_cmp(&contrast(d, 0, hi, l, b)))
                .unwrap_or(0);
            starts.push(p);
        } else {
            // The cut is a downbeat of the meter before, near where the windows change.
            let prev = &CATALOG[stretches[k - 1].0];
            let (pl, pstart) = (prev.eighths, starts[k - 1]);
            let c0 = rough_cut(k);
            let radius = 2 * CUT_RADIUS_BEATS;
            let lo_c = c0.saturating_sub(radius).max(pstart + pl);
            let hi_c = (c0 + radius).min(ng.saturating_sub(l));
            let mut best = (f64::NEG_INFINITY, None);
            let mut c = pstart + pl * (lo_c.saturating_sub(pstart).div_ceil(pl));
            while c <= hi_c {
                let before: f64 = (pstart..c).map(|j| point_fit(d[j], j, pl, pstart)).sum();
                let after: f64 = (c..hi.max(c + l).min(ng))
                    .map(|j| point_fit(d[j], j, l, c))
                    .sum();
                if before + after > best.0 {
                    best = (before + after, Some(c));
                }
                c += pl;
            }
            // No room for a whole bar of the meter before: the search gives up.
            starts.push(best.1?);
        }
    }
    // The bars and the beats.
    struct Placed {
        grid: usize,
        bar: i64,
        pos: i64,
        seg: usize,
    }
    let mut placed: Vec<Placed> = vec![];
    let first = &CATALOG[stretches[0].0];
    // Pickup: beats before the first downbeat, on its lattice.
    {
        let mut idx = starts[0] as i64 - first.step as i64;
        let mut pos = i64::from(first.beats) - 1;
        let mut pre = vec![];
        while idx >= 0 && pos >= 0 {
            pre.push(Placed {
                grid: idx as usize,
                bar: -1,
                pos,
                seg: 0,
            });
            idx -= first.step as i64;
            pos -= 1;
        }
        pre.reverse();
        placed.extend(pre);
    }
    let mut bar = 0i64;
    for (k, &(mi, _)) in stretches.iter().enumerate() {
        let m = &CATALOG[mi];
        let end = if k + 1 < stretches.len() {
            starts[k + 1]
        } else {
            ng
        };
        let mut bar_start = starts[k];
        while bar_start < end {
            for b in 0..m.beats as usize {
                let g = bar_start + b * m.step;
                if g >= end {
                    break;
                }
                placed.push(Placed {
                    grid: g,
                    bar,
                    pos: b as i64,
                    seg: k,
                });
            }
            bar += 1;
            bar_start += m.eighths;
        }
    }
    let beats: Vec<Beat> = placed
        .iter()
        .map(|p| {
            let t = grid[p.grid];
            Beat {
                t: round_to(t, 3),
                bar: p.bar,
                pos: p.pos,
                strength: round_to(
                    crate::back::beat_strength(
                        r.odf[((t * FPS).round() as usize).min(r.odf.len() - 1)],
                        params,
                    ),
                    2,
                ),
                confidence: round_to(interp(t, &r.ccenters, &r.conf_w), 2),
            }
        })
        .collect();
    let beats_t: Vec<f64> = placed.iter().map(|p| grid[p.grid]).collect();
    let quarters: Vec<f64> = placed
        .iter()
        .map(|p| CATALOG[stretches[p.seg].0].beat_quarters())
        .collect();
    let bpm = round_to(
        quarter_bpm(&beats_t, &quarters, r.tempo.bpm, params.bpm_span),
        2,
    );
    // The segments: the first from 0, each later from its first downbeat.
    let seg_start: Vec<f64> = (0..stretches.len())
        .map(|k| {
            if k == 0 {
                0.0
            } else {
                round_to(grid[starts[k]], 3)
            }
        })
        .collect();
    let mut segments = vec![];
    for (k, &(mi, w0)) in stretches.iter().enumerate() {
        let m = &CATALOG[mi];
        let w1 = stretches.get(k + 1).map_or(windows.len(), |s| s.1);
        let margin: Vec<f64> = (w0..w1)
            .map(|wi| {
                let rival = (0..nm)
                    .filter(|&j| j != mi)
                    .map(|j| score[wi][j])
                    .fold(f64::NEG_INFINITY, f64::max);
                ((score[wi][mi] - rival.max(0.0)) / params.meter_margin).clamp(0.0, 1.0)
            })
            .collect();
        segments.push(MeterSegment {
            start: seg_start[k],
            // The last stretch runs to the end of the song.
            end: seg_start
                .get(k + 1)
                .copied()
                .unwrap_or_else(|| round_to(duration, 3)),
            numerator: m.numerator,
            denominator: m.denominator,
            beats_per_bar: m.beats,
            beat_quarter_num: m.quarter.0,
            beat_quarter_den: m.quarter.1,
            confidence: round_to(mean(&margin), 2),
        });
    }
    // The meter of the song is the one that holds longest.
    let held: Vec<usize> = (0..segments.len())
        .map(|k| {
            let a = if k == 0 { 0 } else { starts[k] };
            let b = starts.get(k + 1).copied().unwrap_or(ng);
            b - a
        })
        .collect();
    let dom = (0..segments.len()).max_by_key(|&k| held[k]).unwrap_or(0);
    let m = &segments[dom];
    Some(Plan {
        beats,
        beats_t,
        meter: Meter {
            beats_per_bar: m.beats_per_bar,
            confidence: m.confidence,
        },
        denominator: m.denominator,
        segments,
        bpm,
        scaled_3_over_2: scaled,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::back::rhythm;
    use crate::front::{SR, front_with};
    use std::f64::consts::TAU;

    /// 8 s of a kick every half second, analysed: the front end, its frame counts and the rhythm.
    fn rig() -> (Front, usize, Rhythm, Params) {
        let params = Params::default();
        let mut x = vec![0.0f32; SR * 8];
        for k in 0..16 {
            let start = k * SR / 2;
            for i in 0..SR / 10 {
                let t = i as f64 / SR as f64;
                x[start + i] = ((TAU * 70.0 * t).sin() * (-t / 0.05).exp() * 0.5) as f32;
            }
        }
        let f = front_with(&x, &params);
        let (nf, nc) = (f.flux.len(), f.loud.len());
        let r = rhythm(&f, nf, nc, &params);
        (f, nc, r, params)
    }

    #[test]
    fn accents_of_nothing_to_read_are_zeros_of_the_grid() {
        let (f, nc, mut r, params) = rig();
        let grid: Vec<f64> = (0..16).map(|i| i as f64 * 0.25).collect();
        let full = accents(&f, nc, &r, &grid, &params);
        assert_eq!(full.len(), grid.len());
        // No coarse frame times, no coarse frames, no grid.
        let times = std::mem::take(&mut r.ctimes);
        assert_eq!(accents(&f, nc, &r, &grid, &params), vec![0.0; grid.len()]);
        r.ctimes = times;
        assert_eq!(accents(&f, 0, &r, &grid, &params), vec![0.0; grid.len()]);
        assert!(accents(&f, nc, &r, &[], &params).is_empty());
        // Fewer frames than times, and more frames than there are: no slice past the end.
        for short in [1, 2, nc / 2] {
            assert_eq!(accents(&f, short, &r, &grid, &params).len(), grid.len());
        }
        assert_eq!(accents(&f, nc + 50, &r, &grid, &params).len(), grid.len());
        r.ctimes.truncate(3);
        assert_eq!(accents(&f, nc, &r, &grid, &params).len(), grid.len());
        // A loudness shorter than the times and the chroma: no index past its end.
        let loud = std::mem::take(&mut r.loud01);
        assert_eq!(accents(&f, nc, &r, &grid, &params), vec![0.0; grid.len()]);
        r.loud01 = loud;
        r.loud01.truncate(2);
        assert_eq!(accents(&f, nc, &r, &grid, &params).len(), grid.len());
    }
}
