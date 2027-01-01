//! Tempo and beats, ported from the "tempo", "how fast it sounds" and "beats" sections of
//! the prototype: the autocorrelation of the onset strength over 8 s windows, scored with the
//! lag's multiples and a prior; how fast the music sounds; the tempo path through the song
//! (Viterbi); and the beats by dynamic programming (Ellis 2007).

use realfft::{RealFftPlanner, RealToComplex};
use std::collections::HashMap;
use std::mem;
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use crate::front::{EPS, FPS};
use crate::np::{argmax, hanning, mean, round_half_even, std};
use crate::operators::{AcfEngine, AcfNorm, PadMode};
use crate::params::Params;
use crate::prior::SanitizedPrior;

/// The share of `m - 1` that a search around the multiple `m` of a period reaches each side.
const MULTIPLE_SEARCH_HALF_WIDTH: f64 = 0.5;
/// Frames each side of a lag, and of its half and its double, in which the clarity looks for a peak.
const CLARITY_PEAK_HALF_WIDTH: usize = 2;
/// Periods at the end of the song in which the beat path may end.
const BEAT_TAIL: f64 = 2.0;

/// The windows of `window_acfs`: the normalised autocorrelation of each, its centre time and its activity (the standard deviation there).
pub struct Windows {
    pub acfs: Vec<Vec<f64>>,
    pub centers: Vec<f64>,
    pub act: Vec<f64>,
}

/// The number of samples in the tempo window.
pub fn tempo_window(p: &Params) -> usize {
    (p.tempo_win * FPS) as usize
}

type RealFftForward = Arc<dyn RealToComplex<f64>>;
fn cached_r2c_plan(n: usize) -> RealFftForward {
    static PLANS: OnceLock<RwLock<HashMap<usize, RealFftForward>>> = OnceLock::new();
    let cache = PLANS.get_or_init(|| RwLock::new(HashMap::new()));
    if let Some(plan) = cache.read().unwrap_or_else(PoisonError::into_inner).get(&n) {
        return Arc::clone(plan);
    }
    let plan = RealFftPlanner::<f64>::new().plan_fft_forward(n);
    let mut guard = cache.write().unwrap_or_else(PoisonError::into_inner);
    // A cache that is full takes no new size: the plan is made for this call alone.
    if guard.len() >= crate::MAX_FFT_PLANS && !guard.contains_key(&n) {
        return plan;
    }
    Arc::clone(guard.entry(n).or_insert(plan))
}

/// The longest lag (in frames) `window_acfs` keeps: the furthest one the readers of the rows
/// read, and no more. `tempo_scores` reads each multiple `m` of the slowest lag up to
/// `round(m * lag_max)` and its radius `int(0.5 (m - 1))` further; the clarity of
/// `tempo_diag_with_prior` reads the double of the slowest lag and `peak` frames past it (the
/// reach `2 * lag_max + 2`). With the default `Params` that is 481 lags (a test pins it, and that a
/// shorter row gives the same scores, to the bit). A reach past the segment's own length overlaps
/// nothing, so it stops there; the clamp is made on the float, so a huge multiple neither
/// overflows nor asks for a huge row.
fn acf_lags(p: &Params) -> usize {
    let lag_max = (60.0 / p.min_bpm * FPS) as usize;
    let clarity = (2 * lag_max + 2) as f64;
    let reach = p.multiples.iter().fold(clarity, |reach, &(m, _)| {
        let radius = if m > 1.0 {
            MULTIPLE_SEARCH_HALF_WIDTH * (m - 1.0)
        } else {
            0.0
        };
        reach.max(round_half_even(m * lag_max as f64) + radius.trunc())
    });
    let cap = tempo_window(p).saturating_sub(1) as f64;
    reach.min(cap.max(clarity)) as usize
}

/// `window_acfs(odf)`: the autocorrelation of the onset strength over 8 s windows a second
/// apart, up to four beats of the slowest tempo.
pub fn window_acfs(odf: &[f64], p: &Params) -> Windows {
    let (w, step) = (tempo_window(p), (p.tempo_step * FPS) as usize);
    let max_lag = acf_lags(p);
    let last_start = odf.len().saturating_sub(w) + 1;
    let n_win = last_start.max(1).div_ceil(step);
    let mut out = Windows {
        acfs: Vec::with_capacity(n_win),
        centers: Vec::with_capacity(n_win),
        act: Vec::with_capacity(n_win),
    };
    let mut engine = AcfEngine::new();
    for s in (0..last_start.max(1)).step_by(step) {
        let seg = &odf[s..(s + w).min(odf.len())];
        let mut row = Vec::new();
        let act = engine.run(
            seg,
            max_lag,
            AcfNorm::Biased,
            PadMode::ExactDouble,
            &mut row,
        );
        out.acfs.push(row);
        out.centers.push((s as f64 + seg.len() as f64 / 2.0) / FPS);
        out.act.push(act);
    }
    out
}

/// The lags (in frames) the tempo is searched over.
fn tempo_lags(p: &Params) -> Vec<usize> {
    ((60.0 / p.max_bpm * FPS) as usize..=(60.0 / p.min_bpm * FPS) as usize).collect()
}

/// `tempo_scores(acfs)`: for every window and every lag, the autocorrelation at the lag and its
/// multiples, each the strongest within a few frames (the longer the multiple the wider). The
/// lags are returned with the scores.
pub fn tempo_scores(acfs: &[Vec<f64>], p: &Params) -> (Vec<usize>, Vec<Vec<f64>>) {
    let lags = tempo_lags(p);
    let n_lags = lags.len();
    let mut out = vec![vec![0.0; n_lags]; acfs.len()];
    // Precompute the float search bounds per `(multiple, lag)` once so the window loop stays
    // cache-local while preserving the exact per-lag summation order over `p.multiples`.
    let mut bounds = Vec::with_capacity(p.multiples.len() * n_lags);
    for &(m, _) in &p.multiples {
        let s_trunc = if m > 1.0 {
            (MULTIPLE_SEARCH_HALF_WIDTH * (m - 1.0)).trunc()
        } else {
            0.0
        };
        for &lag in &lags {
            let c = round_half_even(m * lag as f64);
            bounds.push(((c - s_trunc).max(0.0), c + s_trunc + 1.0));
        }
    }
    for (row, acf) in out.iter_mut().zip(acfs) {
        let end = acf.len() as f64;
        for (mi, &(_, wgt)) in p.multiples.iter().enumerate() {
            let m_bounds = &bounds[mi * n_lags..(mi + 1) * n_lags];
            for (score, &(lo_f, hi_raw)) in row.iter_mut().zip(m_bounds) {
                // A multiple past the end of the autocorrelation has no evidence (and no panic);
                // the range is checked on the float so a huge one is skipped, not saturated.
                let hi_f = hi_raw.min(end);
                if lo_f < hi_f {
                    let (lo, hi) = (lo_f as usize, hi_f as usize);
                    let peak = if hi == lo + 1 {
                        acf[lo]
                    } else {
                        acf[lo..hi]
                            .iter()
                            .copied()
                            .fold(f64::NEG_INFINITY, f64::max)
                    };
                    *score += wgt * peak;
                }
            }
        }
    }
    (lags, out)
}

/// How fast the music sounds per window, the windows' centres and their activity.
pub struct Feel {
    pub values: Vec<f64>,
    pub centers: Vec<f64>,
    pub act: Vec<f64>,
}

/// `feel(flux)`. How fast the music sounds, every `feel_step` seconds: the log-frequency
/// centroid (Hz) of the modulation spectrum (0.5 to 12 Hz) of the spectrum's raw change over
/// `feel_win` seconds. Sparse, slow music changes once or twice a second, dense fast music five
/// to seven times; unlike a tempo it has no octave to get wrong. Measured on the songs of the
/// visualizer's playlist: ballads and classical 3 to 4, pop about 5.3, drum and bass, dubstep,
/// hardcore and metal 6 to 7.4.
pub fn feel(flux: &[f64], p: &Params) -> Feel {
    let w = (p.feel_win * FPS) as usize;
    let step = (p.feel_step * FPS) as usize;
    // np.fft.rfftfreq(w, 1 / FPS)
    let val = 1.0 / (w as f64 * (1.0 / FPS));
    let freqs: Vec<(usize, f64)> = (0..=w / 2)
        .map(|k| (k, k as f64 * val))
        .filter(|&(_, f)| f >= p.feel_band.0 && f <= p.feel_band.1)
        .map(|(k, f)| (k, f.ln()))
        .collect();
    let win = hanning(w);
    let fft = cached_r2c_plan(w);
    let mut input = vec![0.0; w];
    let mut spectrum = fft.make_output_vec();
    let mut scratch = fft.make_scratch_vec();
    let last_start = (flux.len().saturating_sub(w) + 1).max(1);
    let n_win = last_start.div_ceil(step);
    let half_w = w as f64 / 2.0;
    let mut out = Feel {
        values: Vec::with_capacity(n_win),
        centers: Vec::with_capacity(n_win),
        act: Vec::with_capacity(n_win),
    };
    for s0 in (0..last_start).step_by(step) {
        let take = (s0 + w).min(flux.len()) - s0;
        input[..take].copy_from_slice(&flux[s0..s0 + take]);
        input[take..].fill(0.0);
        let m = mean(&input);
        input
            .iter_mut()
            .zip(&win)
            .for_each(|(v, h)| *v = (*v - m) * h);
        // Compute activity before the FFT mutates `input` in place.
        let act = std(&input);
        fft.process_with_scratch(&mut input, &mut spectrum, &mut scratch)
            .unwrap_or_default();
        let (mut weighted, mut total) = (0.0, 0.0);
        for &(k, ln_f) in &freqs {
            let p = spectrum[k].norm_sqr();
            weighted += p * ln_f;
            total += p;
        }
        out.values.push((weighted / (total + EPS)).exp());
        out.centers.push((s0 as f64 + half_w) / FPS);
        out.act.push(act);
    }
    out
}

/// The beat period of every window, the windows' centres and their pulse clarity.
pub struct Tempo {
    pub periods: Vec<usize>,
    pub clarity: Vec<f64>,
    pub centers: Vec<f64>,
    /// The beat period of every window along the slow candidate's path (the octave below the
    /// song's choice, no tempo prior), when the candidate is valid and its whole-song score is at
    /// least `1 + w_song` times the choice's (see [`slow_candidate`]); `None` otherwise.
    pub slow_periods: Option<Vec<usize>>,
    /// The pulse clarity of every window at the periods of `slow_periods`.
    pub slow_clarity: Option<Vec<f64>>,
}

/// What decided the octave of the song's tempo: the diagnostics' record (see
/// [`crate::diag`]); nothing reads it to decide anything.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct OctaveEvidence {
    /// The bpm of every candidate lag and the whole song's score at it (`total`, before the
    /// prior).
    pub bpm: Vec<f64>,
    pub total: Vec<f64>,
    /// The lag index the prior picks (before `feel_fast`), the one it ends with (today's choice:
    /// the chart's tempo octave) and the one without the prior (`argmax(total)`).
    pub j_prior: usize,
    pub j_final: usize,
    pub j_flat: usize,
    /// Whether the `feel_fast` rule moved the choice to the double.
    pub feel_fast_fired: bool,
    /// Whether the slow grid replaced the fast one (set by `back::rhythm`; `j_final` stays
    /// today's choice).
    pub slow_taken: bool,
    /// Whether the semantic prior's tempo hint moved the choice to an octave of the song's own
    /// (`prior_challenger`): the whole path is then anchored on the new choice.
    pub prior_shifted: bool,
    pub song_feel: f64,
    /// The lag index nearest to twice and to half the period of `j_final`, their bpm and whether
    /// each exists: the lag twice or half the choice's is within half a frame of the lags searched
    /// (`octave_lag_exists`), which a lag at the end of the range may not be.
    pub j_slow: usize,
    pub j_fast: usize,
    pub slow_valid: bool,
    pub fast_valid: bool,
    /// `total[j_slow] / total[j_final]` and `total[j_fast] / total[j_final]`.
    pub r_slow: f64,
    pub r_fast: f64,
}

/// Whether the slow octave is a candidate: it is a valid octave of the song's choice and its
/// whole-song score is at least `1 + w_song` times the choice's: a tie where the song has no
/// drums, twice the score where it has them (a drum track's tempo is the faster one far more
/// often than not). The numbers are not tuned: 1 is a tie, and `w_song` is the weight of the
/// drums (class C, no new constant).
pub fn slow_candidate(e: &OctaveEvidence, w_song: f64) -> bool {
    e.slow_valid && e.r_slow >= 1.0 + w_song
}

/// Whether the slow octave is a candidate on the second count: a valid octave of the choice that
/// scores at least `1 + slow_tie_margin` times it (a tie within the margin or better), while the
/// parity candidate is on (`slow_parity_ratio` is not infinite). It is only a candidate for the
/// grid when the beats of the fast grid also alternate in strength (`back::km_parity`).
pub fn slow_parity_candidate(e: &OctaveEvidence, p: &Params) -> bool {
    e.slow_valid && e.r_slow >= 1.0 + p.slow_tie_margin && p.slow_parity_ratio.is_finite()
}

/// Whether the slow path is made at all: `slow_candidate`, or `slow_parity_candidate` (which the
/// strength of the beats then has to confirm).
fn slow_wanted(e: &OctaveEvidence, w_song: f64, p: &Params) -> bool {
    slow_candidate(e, w_song) || slow_parity_candidate(e, p)
}

/// `tempo(odf, song_feel, w_song)`. The beat period of every 8 s window (a second apart), the windows'
/// centres and their pulse clarity. The periods are the best path through the windows' tempo
/// scores (Viterbi), so the tempo may change through the song. `song_feel` is how fast the song
/// sounds, `w_song` how much it has drums (see `drum`).
pub fn tempo(odf: &[f64], song_feel: f64, w_song: f64, p: &Params) -> Tempo {
    tempo_diag(odf, song_feel, w_song, p).0
}

/// [`tempo`] and the evidence of its octave choice.
pub fn tempo_diag(odf: &[f64], song_feel: f64, w_song: f64, p: &Params) -> (Tempo, OctaveEvidence) {
    tempo_diag_with_prior(odf, song_feel, w_song, None, p)
}

/// Index of the lag nearest to `target`, matching `argmin(|l - target|)` without allocating.
fn nearest_lag_index(lags: &[usize], target: f64) -> usize {
    if lags.is_empty() {
        return 0;
    }
    let mut best_i = 0;
    let mut best_d = (lags[0] as f64 - target).abs();
    for (i, &l) in lags.iter().enumerate().skip(1) {
        let d = (l as f64 - target).abs();
        if d < best_d {
            best_d = d;
            best_i = i;
        }
    }
    best_i
}

/// The octave `challenger` of the song's choice `j` that a tempo hint `(bpm, confidence)` moves the
/// choice to, with the centre of the prior it was chosen with (log2 bpm); `None` when the choice
/// stays. Only an octave (twice or half the tempo, a lag the search has: `octave_lag_exists`) whose whole-song
/// `total` is within `prior_tempo_tie_delta` of the song's strongest (`total[j_flat] / (1 + delta)` or
/// more) is a challenger; the choice and the challenger are re-ranked by `total` times a
/// Gaussian (`prior_tempo_sigma_oct` wide) around the prior centre `log2(prior_bpm)` pulled towards
/// the hint by `prior_tempo_alpha * confidence` octaves per octave, at most
/// `prior_tempo_max_shift_oct`. A song with no evidence (`total[j] <= EPS`) keeps its choice.
fn prior_challenger(
    lags: &[usize],
    bpm: &[f64],
    total: &[f64],
    j: usize,
    j_flat: usize,
    hint: (f64, f64),
    p: &Params,
) -> Option<(usize, f64)> {
    // The tie is read against the strongest raw evidence in the song, not against the choice the
    // tempo prior made: an octave the audio supports as well as its best reading is a tie, one
    // that scores clearly under it is not.
    let top = total[j_flat];
    if top <= EPS {
        return None;
    }
    let slow = slow_peak(lags, total, lags[j]);
    let fast = nearest_lag_index(lags, lags[j] as f64 / 2.0);
    // The slow candidate exists where `slow_peak` found a lag within a frame of twice the lag
    // (the range test of `octave_lag_exists` would drop a peak one frame past the end).
    let slow_exists = (lags[slow] as f64 - 2.0 * lags[j] as f64).abs() <= 1.0;
    let candidates = [
        slow_exists.then_some(slow),
        octave_lag_exists(lags, lags[j] as f64 / 2.0).then_some(fast),
    ];
    let (hint_bpm, conf) = hint;
    let centre = p.prior_bpm.log2();
    let eff = centre
        + (p.prior_tempo_alpha * conf * (hint_bpm.log2() - centre))
            .clamp(-p.prior_tempo_max_shift_oct, p.prior_tempo_max_shift_oct);
    let score = |k: usize| {
        total[k] * (-0.5 * ((bpm[k].log2() - eff) / p.prior_tempo_sigma_oct).powi(2)).exp()
    };
    let floor = top / (1.0 + p.prior_tempo_tie_delta);
    let mut best = (j, score(j));
    for c in candidates.into_iter().flatten() {
        if total[c] >= floor && score(c) > best.1 {
            best = (c, score(c));
        }
    }
    (best.0 != j).then_some((best.0, eff))
}

/// [`tempo_diag`] with a semantic prior: its tempo hint may move the song's choice to a close
/// octave (see `prior_challenger`). `w_song` is the signal's own drum weight, never the prior's
/// (the slow candidate reads it). With no hint, or a hint that does not move the choice, nothing
/// differs from `tempo_diag`: the same path, to the bit.
pub fn tempo_diag_with_prior(
    odf: &[f64],
    song_feel: f64,
    w_song: f64,
    sem: Option<&SanitizedPrior>,
    p: &Params,
) -> (Tempo, OctaveEvidence) {
    let Windows { acfs, centers, act } = window_acfs(odf, p);
    let (lags, scores) = tempo_scores(&acfs, p);
    let bpm: Vec<f64> = lags.iter().map(|&l| 60.0 * FPS / l as f64).collect();
    let prior: Vec<f64> = bpm
        .iter()
        .map(|b| (-0.5 * (b / p.prior_bpm).log2().powi(2)).exp())
        .collect();
    // The whole song decides which octave the tempo lives in (summing every window's scores, so
    // the faster reading wins when it fits about as well, see `prior_bpm`); the path may wander
    // from it, a real change of tempo (134 to 100 bpm is 0.42 octave) easily, a whole octave
    // hardly.
    let act_sum: f64 = act.iter().sum();
    let total: Vec<f64> = (0..lags.len())
        .map(|j| {
            scores
                .iter()
                .zip(&act)
                .map(|(row, a)| row[j] * a)
                .sum::<f64>()
                / (act_sum + EPS)
        })
        .collect();
    let weighted: Vec<f64> = total.iter().zip(&prior).map(|(t, p)| t * p).collect();
    let mut j = argmax(&weighted);
    let (j_prior, j_flat) = (j, argmax(&total));
    // The semantic prior's tempo hint, at the choice of the song's octave: it can only trade the
    // choice for a close octave, and then the path follows the new centre.
    let mut shifted_prior: Option<Vec<f64>> = None;
    let mut prior_shifted = false;
    if let Some(hint) = sem.and_then(|s| s.tempo_hint_bpm)
        && let Some((c, eff)) = prior_challenger(&lags, &bpm, &total, j, j_flat, hint, p)
    {
        j = c;
        prior_shifted = true;
        shifted_prior = Some(
            bpm.iter()
                .map(|b| (-0.5 * ((b.log2() - eff) / p.prior_tempo_sigma_oct).powi(2)).exp())
                .collect(),
        );
    }
    let mut feel_fast_fired = false;
    if song_feel >= p.feel_fast && bpm[j] < p.fast_below {
        let half = lags[j] as f64 / 2.0;
        let double = nearest_lag_index(&lags, half);
        if octave_lag_exists(&lags, half) {
            j = double;
            feel_fast_fired = true;
        }
    }
    // `feel_fast` took the choice back to the tempo prior's own: nothing of the hint is left.
    if prior_shifted && j == j_prior {
        prior_shifted = false;
        shifted_prior = None;
    }
    let mut octave = octave_evidence(
        &lags,
        &bpm,
        &total,
        [j_prior, j, j_flat],
        feel_fast_fired,
        song_feel,
    );
    octave.prior_shifted = prior_shifted;
    let path_prior = shifted_prior.as_deref().unwrap_or(&prior);
    let path = tempo_path(&scores, &act, &bpm, Some(path_prior), j, p);
    // The slow candidate's path leaves the prior out: it acted in the song-level choice (it is
    // centred above 120 bpm so that the faster reading wins a tie), and applied again per window
    // it would undo a choice that went against it.
    let slow_periods = slow_wanted(&octave, w_song, p).then(|| {
        tempo_path(&scores, &act, &bpm, None, octave.j_slow, p)
            .iter()
            .map(|&q| lags[q])
            .collect()
    });
    let periods: Vec<usize> = path.iter().map(|&p| lags[p]).collect();
    // Pulse clarity per window: how strongly the onsets repeat at its period, its half or its
    // double (swung or sparse beats repeat best at one of them).
    let at = |a: &[f64], l: usize| {
        a[l.saturating_sub(CLARITY_PEAK_HALF_WIDTH).min(a.len())
            ..(l + CLARITY_PEAK_HALF_WIDTH + 1).min(a.len())]
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max)
    };
    let clarity_at = |periods: &[usize]| -> Vec<f64> {
        acfs.iter()
            .zip(periods)
            .map(|(a, &l)| at(a, l / 2).max(at(a, l)).max(at(a, 2 * l)))
            .collect()
    };
    let clarity = clarity_at(&periods);
    let slow_clarity = slow_periods.as_deref().map(clarity_at);
    (
        Tempo {
            periods,
            clarity,
            centers,
            slow_periods,
            slow_clarity,
        },
        octave,
    )
}

/// The tempo path through the windows: the best path (Viterbi) through their evidence about the
/// lags, anchored to the octave of `home` (a lag index). A window's evidence of a lag is its score
/// times the anchor, and times the tempo prior when there is one. The anchor is how the path
/// stays in the octave.
fn tempo_path(
    scores: &[Vec<f64>],
    act: &[f64],
    bpm: &[f64],
    prior: Option<&[f64]>,
    home: usize,
    p: &Params,
) -> Vec<usize> {
    let n_win = scores.len();
    let n_lags = bpm.len();
    let log_bpm: Vec<f64> = bpm.iter().map(|b| b.log2()).collect();
    let home = log_bpm[home];
    let anchor: Vec<f64> = log_bpm
        .iter()
        .map(|&lb| (-0.5 * ((lb - home) / p.anchor_width).powi(2)).exp())
        .collect();
    // Each window's evidence as log-probabilities over the lags; quiet windows say less.
    let act_max = act.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let mut emit = Vec::with_capacity(n_win * n_lags);
    let mut ev = vec![0.0; n_lags];
    for (row, &a) in scores.iter().zip(act) {
        let mut top = f64::NEG_INFINITY;
        for (j, slot) in ev.iter_mut().enumerate() {
            let v = row[j] * prior.map_or(1.0, |q| q[j]) * anchor[j];
            *slot = v;
            if v > top {
                top = v;
            }
        }
        let weight = a / (act_max + EPS);
        let denom = top + EPS;
        for &e in &ev {
            emit.push((e / denom).max(p.evidence_floor).ln() * weight);
        }
    }
    // The windows are `tempo_step` apart, which `viterbi_dt_flat` reads from `p` (the path is
    // found in continuous time, see `viterbi_dt`; a default step is a unit window and changes no
    // bit).
    viterbi_dt_flat(&emit, n_win, &log_bpm, p.tempo_change, window_dt(p))
}

/// Whether a lag of `target` frames (twice or half a lag of the search) is one the search has:
/// it is within half a frame of the range, `[lag_min - 0.5, lag_max + 0.5]`, so that the nearest
/// whole lag is one of `lags` (which are consecutive). Closed: half a frame past the end still
/// rounds to the end.
fn octave_lag_exists(lags: &[usize], target: f64) -> bool {
    match (lags.first(), lags.last()) {
        (Some(&lo), Some(&hi)) => target >= lo as f64 - 0.5 && target <= hi as f64 + 0.5,
        _ => false,
    }
}

/// The octave record of `tempo_diag`: `js` are the lag indices of the prior's choice, the final
/// one and the one without the prior.
fn octave_evidence(
    lags: &[usize],
    bpm: &[f64],
    total: &[f64],
    js: [usize; 3],
    feel_fast_fired: bool,
    song_feel: f64,
) -> OctaveEvidence {
    let [j_prior, j_final, j_flat] = js;
    let j_slow = slow_peak(lags, total, lags[j_final]);
    let j_fast = nearest_lag_index(lags, lags[j_final] as f64 / 2.0);
    let ratio = |j: usize| total[j] / (total[j_final] + EPS);
    OctaveEvidence {
        bpm: bpm.to_vec(),
        total: total.to_vec(),
        j_prior,
        j_final,
        j_flat,
        feel_fast_fired,
        slow_taken: false,
        prior_shifted: false,
        song_feel,
        j_slow,
        j_fast,
        slow_valid: octave_lag_exists(lags, 2.0 * lags[j_final] as f64),
        fast_valid: octave_lag_exists(lags, lags[j_final] as f64 / 2.0),
        r_slow: ratio(j_slow),
        r_fast: ratio(j_fast),
    }
}

/// The length of a window step in the units of the default step: the windows' actual hop in
/// whole frames over the default hop's. 1 for the default `tempo_step`.
fn window_dt(p: &Params) -> f64 {
    ((p.tempo_step * FPS) as usize) as f64 / ((Params::default().tempo_step * FPS) as usize) as f64
}

/// The best path through the windows' `emit` log-probabilities (windows by lags), paying
/// `tempo_change` per octave squared of change between consecutive windows; `log_bpm` is the
/// octave of every lag. The windows are `window_dt(p)` apart.
#[cfg(test)]
fn viterbi_dt(emit: &[Vec<f64>], log_bpm: &[f64], tempo_change: f64, dt: f64) -> Vec<usize> {
    let n = log_bpm.len();
    let mut flat = Vec::with_capacity(emit.len() * n);
    for row in emit {
        flat.extend_from_slice(row);
    }
    viterbi_dt_flat(&flat, emit.len(), log_bpm, tempo_change, dt)
}

/// [`viterbi_dt`] over a flat row-major `emit` matrix (`n_win` by `log_bpm.len()`): the octave of
/// the tempo is a random walk whose variance grows with time, so a window `dt` long holds `dt`
/// times the evidence of a unit window, and a change of `d` octaves in it costs
/// `tempo_change d^2 / dt` (a tempo that goes the same way over twice the time pays half; a ramp
/// of any number of steps pays the same). With `dt` of exactly 1 the two factors are IEEE
/// identities (`x * 1.0` and `x / 1.0` are `x`), so the path of a unit step is the discrete one to
/// the bit.
fn viterbi_dt_flat(
    emit: &[f64],
    n_win: usize,
    log_bpm: &[f64],
    tempo_change: f64,
    dt: f64,
) -> Vec<usize> {
    let n = log_bpm.len();
    // Precompute the loop-invariant transition penalty matrix in row-major `[to][from]` order
    // using the exact expression from the original inner loop for bit-exact parity.
    let mut cost = vec![0.0; n * n];
    for (to, &lb_to) in log_bpm.iter().enumerate() {
        let row = &mut cost[to * n..(to + 1) * n];
        for (dst, &lb_from) in row.iter_mut().zip(log_bpm) {
            *dst = tempo_change * (lb_from - lb_to).powi(2) / dt;
        }
    }
    let mut best: Vec<f64> = emit[..n].iter().map(|e| e * dt).collect();
    let mut back = vec![0usize; n_win * n];
    let mut next = vec![0.0; n];
    for w in 1..n_win {
        let emit_row = &emit[w * n..(w + 1) * n];
        let back_row = &mut back[w * n..(w + 1) * n];
        for to in 0..n {
            let row_cost = &cost[to * n..(to + 1) * n];
            // The first of the equal best predecessors, as np.argmax.
            let (mut arg, mut top) = (0, f64::NEG_INFINITY);
            for (from, (&b, &c)) in best.iter().zip(row_cost).enumerate() {
                let cand = b - c;
                if cand > top {
                    (arg, top) = (from, cand);
                }
            }
            back_row[to] = arg;
            next[to] = top + emit_row[to] * dt;
        }
        mem::swap(&mut best, &mut next);
    }
    let mut path = vec![0; n_win];
    path[n_win - 1] = argmax(&best);
    for w in (1..n_win).rev() {
        path[w - 1] = back[w * n + path[w]];
    }
    path
}

/// `dp_beats(odf, period)`: beats (frame numbers) by Ellis's dynamic programming; `period` is
/// the beat period at every frame.
pub fn dp_beats(odf: &[f64], period: &[f64], tightness: f64) -> Vec<usize> {
    let n = odf.len();
    let mut score = odf.to_vec();
    let mut back = vec![usize::MAX; n];
    // Run-gated penalty cache: only populates when consecutive frames share the exact same `p`,
    // eliminating repeated `ln()` calls on constant/piecewise-constant tempo with zero overhead on
    // continuously varying tempo.
    let mut prev_p_bits: Option<u64> = None;
    let mut penalties: Vec<f64> = Vec::new();
    let mut cached_lo = 0usize;
    let mut cached_hi = 0usize;
    let mut cache_active = false;
    for t in 0..n {
        let p = period[t];
        let lo = round_half_even(p / 2.0) as usize;
        if t < lo {
            continue;
        }
        let hi = (round_half_even(2.0 * p) as usize).min(t);
        let p_bits = p.to_bits();
        let (mut best, mut best_cand) = (f64::NEG_INFINITY, 0);
        if prev_p_bits == Some(p_bits) {
            if !cache_active || lo < cached_lo || hi > cached_hi {
                if penalties.len() <= hi {
                    penalties.resize(hi + 1, 0.0);
                }
                for (i, slot) in penalties[lo..=hi].iter_mut().enumerate() {
                    let off = lo + i;
                    *slot = tightness * (off as f64 / p).ln().powi(2);
                }
                cached_lo = lo;
                cached_hi = hi;
                cache_active = true;
            }
            for (i, &pen) in penalties[lo..=hi].iter().enumerate() {
                let off = lo + i;
                let cand = t - off;
                let v = score[cand] - pen;
                if v > best {
                    (best, best_cand) = (v, cand);
                }
            }
        } else {
            prev_p_bits = Some(p_bits);
            cache_active = false;
            for off in lo..=hi {
                let cand = t - off;
                let v = score[cand] - tightness * (off as f64 / p).ln().powi(2);
                if v > best {
                    (best, best_cand) = (v, cand);
                }
            }
        }
        if best > 0.0 {
            score[t] += best;
            back[t] = best_cand;
        }
    }
    let tail = n.saturating_sub((BEAT_TAIL * period[n - 1]) as usize);
    let mut t = tail + argmax(&score[tail..]);
    let mut beats = vec![t];
    while back[t] != usize::MAX {
        t = back[t];
        beats.push(t);
    }
    beats.reverse();
    beats
}

/// `near_max(x, idx, r)`: the largest value of `x` within `r` frames of each index.
pub fn near_max(x: &[f64], idx: &[usize], r: usize) -> Vec<f64> {
    if x.is_empty() || idx.is_empty() {
        return Vec::new();
    }
    idx.iter()
        .map(|&i| {
            let i = i.min(x.len() - 1);
            x[i.saturating_sub(r)..(i + r + 1).min(x.len())]
                .iter()
                .copied()
                .fold(f64::NEG_INFINITY, f64::max)
        })
        .collect()
}

impl Feel {
    /// Mean modulation frequency, weighted by window activity: the sum, in the same order, that
    /// `back::rhythm` writes inline (`Rhythm::song_feel`). For `meter_tree`.
    pub(crate) fn song_feel(&self) -> f64 {
        self.values
            .iter()
            .zip(&self.act)
            .map(|(frequency, activity)| frequency * activity)
            .sum::<f64>()
            / (self.act.iter().sum::<f64>() + EPS)
    }
}

/// The lag index of the slow octave of the lag `lag`: of the lags within one frame of twice it,
/// the one whose whole-song score `total` is the highest (the nearest to twice it on a tie, then
/// the shorter). A lag is a whole frame, so the true period is within half a frame of it and twice
/// it within one: the lag at exactly twice it can miss the peak of the slow octave by a frame, and
/// the peak is sharp (class C, no new constant: the radius of one frame comes from the rounding).
fn slow_peak(lags: &[usize], total: &[f64], lag: usize) -> usize {
    let target = 2.0 * lag as f64;
    let mut best: Option<usize> = None;
    for (k, &l) in lags.iter().enumerate() {
        let distance = (l as f64 - target).abs();
        if distance > 1.0 {
            continue;
        }
        let better = best.is_none_or(|b| {
            let held = (lags[b] as f64 - target).abs();
            total[k] > total[b] || (total[k] == total[b] && distance < held)
        });
        if better {
            best = Some(k);
        }
    }
    // Nothing within a frame (twice the lag is past the range): the nearest lag, as before.
    best.unwrap_or_else(|| nearest_lag_index(lags, target))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_multiple_above_four_sizes_the_autocorrelation_and_does_not_panic() {
        // The default keeps the reach of the readers (481 lags, where it kept 485 before).
        assert_eq!(acf_lags(&Params::default()), 481);
        let long = Params {
            multiples: vec![(1.0, 1.0), (5.0, 1.0)],
            ..Params::default()
        };
        assert!(acf_lags(&long) > 481 + 100);
        assert_eq!(long.validate(), Ok(()));
        // Ten seconds of clicks at 120 bpm.
        let x: Vec<f32> = (0..10 * crate::front::SR)
            .map(|i| if i % 11025 < 60 { 0.8 } else { 0.0 })
            .collect();
        for multiples in [
            vec![(5.0, 1.0)],
            vec![(1.0, 1.0), (7.5, 0.5)],
            vec![(40.0, 1.0)],
        ] {
            let p = Params {
                multiples,
                ..Params::default()
            };
            let chart = crate::analyze_with(&x, &p).expect("valid params");
            assert!(chart.tempo.bpm.is_finite() && chart.tempo.confidence.is_finite());
            assert!(chart.curves.loudness.iter().all(|v| v.is_finite()));
        }
    }

    fn scores_with(multiples: Vec<(f64, f64)>) -> Vec<Vec<f64>> {
        let p = Params {
            multiples,
            ..Params::default()
        };
        let x: Vec<f64> = (0..p.tempo_win as usize * 2 * FPS as usize)
            .map(|i| if i % 43 < 3 { 1.0 } else { 0.1 })
            .collect();
        let w = window_acfs(&x, &p);
        assert!(!w.acfs.is_empty());
        let longest = w.acfs.iter().map(Vec::len).max().unwrap();
        assert!(
            longest <= tempo_window(&p).max(acf_lags(&p)) + 1,
            "{longest}"
        );
        tempo_scores(&w.acfs, &p).1
    }

    #[test]
    fn a_multiple_past_the_overlap_adds_nothing_and_reads_no_mirror() {
        let base = scores_with(vec![(1.0, 1.0)]);
        // Lag 1200 at 40 x lag 30 is far past the 8 s window's overlap.
        assert_eq!(scores_with(vec![(1.0, 1.0), (40.0, 1.0)]), base);
    }

    #[test]
    fn extreme_finite_multiples_are_skipped_not_overflowed() {
        let base = scores_with(vec![(1.0, 1.0)]);
        for m in [1e6, 1e18, 1e300] {
            assert_eq!(scores_with(vec![(1.0, 1.0), (m, 1.0)]), base, "{m}");
        }
    }

    /// The octave evidence of a song whose candidates are `lags` (frames), whose whole-song scores
    /// are `total` and whose choice is the lag index 0.
    fn evidence(lags: &[usize], total: &[f64]) -> OctaveEvidence {
        let bpm: Vec<f64> = lags.iter().map(|&l| 60.0 * FPS / l as f64).collect();
        octave_evidence(lags, &bpm, total, [0, 0, 0], false, 5.0)
    }

    #[test]
    fn the_slow_octave_is_a_candidate_from_one_plus_the_drum_weight() {
        // Lags of 120, 100, 75 and 60 bpm: 120 is the choice, 60 its slow octave.
        let lags = [50, 60, 80, 100];
        let at = |r_slow: f64| evidence(&lags, &[1.0, 0.5, 0.4, r_slow]);
        // No drums: a tie takes it, a worse score does not.
        assert!(slow_candidate(&at(1.001), 0.0));
        assert!(!slow_candidate(&at(0.99), 0.0));
        // Drums: it has to score twice the choice.
        assert!(!slow_candidate(&at(1.9), 1.0));
        assert!(slow_candidate(&at(2.001), 1.0));
        assert!(!slow_candidate(&at(1.4), 0.5));
        assert!(slow_candidate(&at(1.501), 0.5));
        // The octave has to be there: with no candidate at half the tempo it is not valid.
        let e = evidence(&[50, 60, 80, 90], &[1.0, 0.5, 0.4, 9.0]);
        assert!(!slow_candidate(&e, 0.0));
    }

    /// The lags and bpm of every whole lag of the default range, and a `total` that is 0 but at
    /// the `(lag, value)` pairs given.
    fn field(points: &[(usize, f64)]) -> (Vec<usize>, Vec<f64>, Vec<f64>, Params) {
        let p = Params::default();
        let lags = tempo_lags(&p);
        let bpm: Vec<f64> = lags.iter().map(|&l| 60.0 * FPS / l as f64).collect();
        let mut total = vec![0.0; lags.len()];
        for &(lag, v) in points {
            total[lags.iter().position(|&l| l == lag).unwrap()] = v;
        }
        (lags, bpm, total, p)
    }

    fn at(lags: &[usize], lag: usize) -> usize {
        lags.iter().position(|&l| l == lag).unwrap()
    }

    #[test]
    fn the_slow_octave_is_read_at_its_peak_within_a_frame_of_twice_the_lag() {
        // A 156 bpm song: the fast lag is 39 (154.2 bpm), its true slow peak at 77 (78.1 bpm), not
        // at 2 x 39 = 78 (76.9 bpm), where the score has fallen to 0.766 of the choice's.
        let (lags, bpm, total, _) = field(&[(39, 1.0), (78, 0.766), (77, 1.161), (79, 0.9)]);
        let j = at(&lags, 39);
        let e = octave_evidence(&lags, &bpm, &total, [j, j, j], false, 5.0);
        assert_eq!(lags[e.j_slow], 77);
        assert!(
            e.slow_valid && e.r_slow > 1.16 && e.r_slow < 1.162,
            "{}",
            e.r_slow
        );
        assert!(slow_candidate(&e, 0.0));
        // Only the lags within a frame count: a higher score two frames off is not the peak.
        let (lags, bpm, total, _) = field(&[(39, 1.0), (78, 0.5), (76, 3.0)]);
        let j = at(&lags, 39);
        let e = octave_evidence(&lags, &bpm, &total, [j, j, j], false, 5.0);
        assert_eq!(lags[e.j_slow], 78);
        // On a tie the lag at exactly twice wins.
        let (lags, bpm, total, _) = field(&[(39, 1.0), (77, 0.7), (78, 0.7), (79, 0.7)]);
        let j = at(&lags, 39);
        let e = octave_evidence(&lags, &bpm, &total, [j, j, j], false, 5.0);
        assert_eq!(lags[e.j_slow], 78);
        // `prior_challenger` reads the same peak: the hint to 78 bpm moves the choice to lag 77.
        let (lags, bpm, total, p) = field(&[(39, 1.0), (77, 1.05)]);
        let j = at(&lags, 39);
        let (c, _) = challenge(&lags, &bpm, &total, j, (78.0, 1.0), &p).expect("flips to the peak");
        assert_eq!(c, at(&lags, 77));
    }

    /// `prior_challenger` with `j_flat` the argmax of `total`, as `tempo_diag_with_prior` has it.
    fn challenge(
        lags: &[usize],
        bpm: &[f64],
        total: &[f64],
        j: usize,
        hint: (f64, f64),
        p: &Params,
    ) -> Option<(usize, f64)> {
        prior_challenger(lags, bpm, total, j, argmax(total), hint, p)
    }

    #[test]
    fn the_slow_candidate_is_the_peak_within_a_frame_of_twice_the_lag() {
        // Twice lag 40 is 80; the slow peak at lag 79 is within a frame of it, though the lags
        // end before 80 - 0.5. The hint to 76 bpm moves the choice to it.
        let (lags, bpm, total, p) = field(&[(40, 1.0), (79, 1.05)]);
        let j = at(&lags, 40);
        let (c, _) = challenge(&lags, &bpm, &total, j, (76.0, 1.0), &p).expect("flips to the peak");
        assert_eq!(c, at(&lags, 79));
    }

    #[test]
    fn a_tempo_hint_breaks_a_tie_between_octaves() {
        // 100 bpm (lag 60) is the choice; 200 bpm (lag 30) scores 0.95 of it, within the tie.
        let (lags, bpm, total, p) = field(&[(60, 1.0), (30, 0.95)]);
        let j = at(&lags, 60);
        let (c, eff) = challenge(&lags, &bpm, &total, j, (200.0, 1.0), &p).expect("flips");
        assert_eq!(c, at(&lags, 30));
        // The centre moved up from `prior_bpm` by `alpha` of the way to the hint, not all of it.
        let centre = p.prior_bpm.log2();
        let want = centre + p.prior_tempo_alpha * (200f64.log2() - centre);
        assert!((eff - want).abs() < 1e-12 && eff < 200f64.log2());
        // A hint at the choice keeps it; so does one that is not sure.
        assert!(challenge(&lags, &bpm, &total, j, (100.0, 1.0), &p).is_none());
        assert!(challenge(&lags, &bpm, &total, j, (200.0, 0.0), &p).is_none());
    }

    #[test]
    fn a_challenger_outside_the_tie_does_not_flip() {
        // 0.85 is under 1 / 1.1 of the strongest: not a tie.
        let (lags, bpm, total, p) = field(&[(60, 1.0), (30, 0.85)]);
        assert!(challenge(&lags, &bpm, &total, at(&lags, 60), (200.0, 1.0), &p).is_none());
        // At the edge of the tie it is in.
        let (lags, bpm, total, p) = field(&[(60, 1.0), (30, 1.0 / (1.0 + 0.1) + 1e-9)]);
        assert!(challenge(&lags, &bpm, &total, at(&lags, 60), (200.0, 1.0), &p).is_some());
        // A song with no evidence keeps its choice.
        let (lags, bpm, total, p) = field(&[(60, 0.0), (30, 0.0)]);
        assert!(challenge(&lags, &bpm, &total, at(&lags, 60), (200.0, 1.0), &p).is_none());
    }

    #[test]
    fn the_tie_is_read_against_the_strongest_raw_score_not_the_choice() {
        // Non-tie case: lag 86 (70 bpm) is the strongest; the choice is lag 60 (0.75, the tempo
        // prior's), and lag 30 (0.73) is 3 % under the choice but far under 1 / 1.1 of the
        // strongest: not a tie, so the hint cannot flip it.
        let (lags, bpm, total, p) = field(&[(86, 1.0), (60, 0.75), (30, 0.73)]);
        assert!(challenge(&lags, &bpm, &total, at(&lags, 60), (200.0, 1.0), &p).is_none());
        // Tie case: the octave scores above the choice (the tempo prior picked the other
        // reading) and is the strongest: a tie, and the hint may flip it.
        let (lags, bpm, total, p) = field(&[(60, 0.95), (30, 1.0)]);
        let c = challenge(&lags, &bpm, &total, at(&lags, 60), (200.0, 1.0), &p);
        assert_eq!(c.map(|(c, _)| c), Some(at(&lags, 30)));
    }

    #[test]
    fn a_tempo_that_is_no_octave_is_no_challenger() {
        // 100 bpm and 150 bpm (lag 40): a fifth, not an octave.
        let (lags, bpm, total, p) = field(&[(60, 1.0), (40, 1.0)]);
        assert!(challenge(&lags, &bpm, &total, at(&lags, 60), (150.0, 1.0), &p).is_none());
    }

    /// An onset strength with a pulse every `period` frames (a train of short bumps), long enough
    /// for the tempo windows; with `half` the pulses of every second beat are `half` as strong.
    fn pulses(period: usize, half: f64) -> Vec<f64> {
        let n = (30.0 * FPS) as usize;
        let mut odf = vec![0.0; n];
        let mut k = 0;
        let mut i = 5;
        while i < n {
            let w = if k % 2 == 1 { half } else { 1.0 };
            for d in 0..3 {
                if i + d < n {
                    odf[i + d] = w * [0.6, 1.0, 0.6][d];
                }
            }
            i += period;
            k += 1;
        }
        odf
    }

    fn hinted(bpm: f64) -> SanitizedPrior {
        SanitizedPrior {
            tempo_hint_bpm: Some((bpm, 1.0)),
            ..Default::default()
        }
    }

    #[test]
    fn the_hint_moves_the_song_choice_and_the_path_follows() {
        // A pulse every 30 frames (200 bpm), every second one 0.9 as strong: the tempo prior picks
        // 100 bpm, and 200 bpm scores 0.956 of the strongest (tie).
        let p = Params::default();
        let odf = pulses(30, 0.9);
        let (base, ev_base) = tempo_diag(&odf, 0.0, 0.0, &p);
        assert!((ev_base.bpm[ev_base.j_final] - 100.0).abs() < 1.0);
        assert!(ev_base.total[ev_base.j_fast] / ev_base.total[ev_base.j_final] > 0.95);
        let (t, ev) = tempo_diag_with_prior(&odf, 0.0, 0.0, Some(&hinted(200.0)), &p);
        assert!(ev.prior_shifted);
        assert!((ev.bpm[ev.j_final] - 200.0).abs() < 2.0);
        let bpm = 60.0 * FPS / median_lag(&t);
        assert!((bpm / 200.0 - 1.0).abs() < 0.03, "{bpm}");
        assert_ne!(t.periods, base.periods);
        // A hint at the song's own tempo, or one that is not sure, leaves the periods as they are.
        for hint in [(100.0, 1.0), (200.0, 0.0)] {
            let prior = SanitizedPrior {
                tempo_hint_bpm: Some(hint),
                ..Default::default()
            };
            let (same, ev_same) = tempo_diag_with_prior(&odf, 0.0, 0.0, Some(&prior), &p);
            assert!(!ev_same.prior_shifted);
            assert_eq!(same.periods, base.periods);
        }
        // Just outside the tie (0.956 against 1 / (1 + 0.04) = 0.962) the choice stays, to the bit.
        let tight = Params {
            prior_tempo_tie_delta: 0.04,
            ..Params::default()
        };
        let (same, ev_same) = tempo_diag_with_prior(&odf, 0.0, 0.0, Some(&hinted(200.0)), &tight);
        assert!(!ev_same.prior_shifted);
        assert_eq!(same.periods, base.periods);
        assert_eq!(same.clarity, base.clarity);
    }

    fn median_lag(t: &Tempo) -> f64 {
        let mut v: Vec<usize> = t.periods.clone();
        v.sort_unstable();
        v[v.len() / 2] as f64
    }

    #[test]
    fn a_feel_fast_that_returns_to_the_baseline_drops_the_shift() {
        // A pulse every 32 frames (188 bpm): the tempo prior picks 188, the 94 bpm octave scores
        // higher (a tie the hint may break), and the hint of 94 moves the choice there ...
        let odf = pulses(32, 0.9);
        let p = Params::default();
        let (_, ev) = tempo_diag_with_prior(&odf, 0.0, 0.0, Some(&hinted(94.0)), &p);
        assert!(ev.prior_shifted && ev.j_final != ev.j_prior);
        // ... until a fast feel doubles it back to the choice the tempo prior made: nothing of the
        // hint is left, and the path is the one with no hint.
        let fast = Params {
            feel_fast: 0.0,
            fast_below: 1000.0,
            ..Params::default()
        };
        let (t, ev) = tempo_diag_with_prior(&odf, 10.0, 0.0, Some(&hinted(94.0)), &fast);
        assert!(ev.feel_fast_fired && ev.j_final == ev.j_prior);
        assert!(!ev.prior_shifted);
        // Its periods are those of the same song with the same choice and no hint (the feel_fast
        // of the baseline would double 188 to 376, out of range, so the baseline keeps j_prior).
        let (plain, ev_plain) = tempo_diag(&odf, 10.0, 0.0, &fast);
        assert_eq!(ev_plain.j_final, ev.j_final);
        assert_eq!(t.periods, plain.periods);
    }

    /// The path as `viterbi` made it before the continuous-time form: unit windows, no `dt`.
    fn viterbi_unit(emit: &[Vec<f64>], log_bpm: &[f64], tempo_change: f64) -> Vec<usize> {
        let n = log_bpm.len();
        let mut best = emit[0].clone();
        let mut back = vec![vec![0usize; n]; emit.len()];
        let mut next = vec![0.0; n];
        for w in 1..emit.len() {
            for to in 0..n {
                let (mut arg, mut top) = (0, f64::NEG_INFINITY);
                for from in 0..n {
                    let cand = best[from] - tempo_change * (log_bpm[from] - log_bpm[to]).powi(2);
                    if cand > top {
                        (arg, top) = (from, cand);
                    }
                }
                back[w][to] = arg;
                next[to] = top + emit[w][to];
            }
            mem::swap(&mut best, &mut next);
        }
        let mut path = vec![0; emit.len()];
        path[emit.len() - 1] = argmax(&best);
        for w in (1..emit.len()).rev() {
            path[w - 1] = back[w][path[w]];
        }
        path
    }

    fn pseudo(seed: &mut u64) -> f64 {
        *seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (*seed >> 11) as f64 / (1u64 << 53) as f64
    }

    #[test]
    fn a_unit_window_step_is_the_discrete_path_to_the_bit() {
        // The default step is one window of `dt` 1: `x * 1.0` and `x / 1.0` change nothing.
        assert_eq!(window_dt(&Params::default()), 1.0);
        let mut seed = 7;
        let log_bpm: Vec<f64> = (0..40).map(|j| (60.0 + 4.0 * j as f64).log2()).collect();
        for case in 0..30 {
            let windows = 3 + case % 11;
            let emit: Vec<Vec<f64>> = (0..windows)
                .map(|_| {
                    (0..40)
                        .map(|_| -3.0 * pseudo(&mut seed) * if case % 5 == 0 { 0.0 } else { 1.0 })
                        .collect()
                })
                .collect();
            for tempo_change in [0.0, 5.0, 30.0, 300.0] {
                assert_eq!(
                    viterbi_dt(&emit, &log_bpm, tempo_change, 1.0),
                    viterbi_unit(&emit, &log_bpm, tempo_change),
                    "case {case} change {tempo_change}"
                );
            }
        }
    }

    #[test]
    fn the_window_step_is_the_hop_in_whole_frames_over_the_default_hop() {
        let at = |step: f64| {
            window_dt(&Params {
                tempo_step: step,
                ..Params::default()
            })
        };
        assert_eq!(at(1.0), 1.0);
        assert_eq!(at(0.5), 50.0 / 100.0);
        assert_eq!(at(0.25), 25.0 / 100.0);
        assert_eq!(at(2.0), 2.0);
    }

    /// A tempo that ramps over the same time is tracked the same at any step: the cost of a ramp
    /// is `tempo_change (octaves)^2 / time`, however many windows it is cut into. (Charged per
    /// window it would grow with the number of windows.)
    #[test]
    fn a_ramp_costs_the_same_at_any_step() {
        let tempo_change = 30.0;
        let log_bpm: Vec<f64> = (0..81).map(|j| 0.0 + j as f64 * 0.0125).collect();
        let track = |windows: usize| -> Vec<f64> {
            // The truth goes from octave 0.2 to 0.8 over 16 time units: the evidence is a sharp
            // bump on it, `windows` windows of `16 / windows` each.
            let dt = 16.0 / windows as f64;
            let emit: Vec<Vec<f64>> = (0..windows)
                .map(|w| {
                    let truth = 0.2 + 0.6 * (w as f64 + 0.5) / windows as f64;
                    log_bpm
                        .iter()
                        .map(|l| -2.0 * ((l - truth) / 0.05).powi(2))
                        .collect()
                })
                .collect();
            let path = viterbi_dt(&emit, &log_bpm, tempo_change, dt);
            // The path at the tenths of the song, whichever windows hold them.
            (0..10)
                .map(|k| log_bpm[path[((k as f64 + 0.5) * windows as f64 / 10.0) as usize]])
                .collect()
        };
        let (coarse, fine) = (track(20), track(80));
        for (a, b) in coarse.iter().zip(&fine) {
            assert!((a - b).abs() <= 0.0125 * 3.0, "{coarse:?} vs {fine:?}");
        }
    }

    /// What reads the autocorrelation of a window, for the default multiples: `tempo_scores` up to
    /// `round(m lag_max) + trunc(half (m - 1))` and the clarity up to `2 lag_max + 2`. The default
    /// window of 485 lags holds both with room (the row is the lags 0..=485); a window of
    /// exactly the reach gives the same scores to the bit. The window is still `none`: the literal
    /// 4 is the longest default multiple, and a window made of the reach alone would differ from
    /// this one where the row is longer than the segment (`tempo_win` under about 5 s).
    #[test]
    fn the_default_window_holds_every_read_and_a_window_of_the_reach_reads_the_same() {
        let p = Params::default();
        let lag_max = tempo_lags(&p).last().copied().unwrap();
        let reach = p
            .multiples
            .iter()
            .map(|&(m, _)| {
                let s = if m > 1.0 { 0.5 * (m - 1.0) } else { 0.0 };
                round_half_even(m * lag_max as f64) as usize + s.trunc() as usize
            })
            .max()
            .unwrap()
            .max(2 * lag_max + 2);
        assert_eq!((lag_max, reach), (120, 481));
        // The window is the reach: no lag the readers do not read, none of theirs left out.
        assert_eq!(reach, acf_lags(&p), "{reach} vs {}", acf_lags(&p));
        assert_eq!(acf_lags(&p), 4 * lag_max + 1);
        let x: Vec<f64> = (0..p.tempo_win as usize * 3 * FPS as usize)
            .map(|i| {
                if i % 53 < 3 {
                    1.0
                } else {
                    ((i * 7919) % 13) as f64 / 40.0
                }
            })
            .collect();
        let full = window_acfs(&x, &p);
        let cut: Vec<Vec<f64>> = full.acfs.iter().map(|a| a[..=reach].to_vec()).collect();
        let (_, a) = tempo_scores(&full.acfs, &p);
        let (_, b) = tempo_scores(&cut, &p);
        assert!(
            a.iter()
                .flatten()
                .zip(b.iter().flatten())
                .all(|(u, v)| u.to_bits() == v.to_bits())
        );
    }

    /// An octave is a lag the search has: twice or half the choice's lag must be within half a
    /// frame of the range `min_bpm` and `max_bpm` give (`tempo_lags`), closed at both ends. This
    /// replaces a tolerance on the bpm ratio (0.1): at the default range the two differ where the
    /// nearest lag was a long way from the target, lags 52 (fast) and 61 to 63 (slow).
    #[test]
    fn an_octave_is_a_lag_the_search_has_within_half_a_frame_of_min_bpm_and_max_bpm() {
        let p = Params::default();
        let lags = tempo_lags(&p);
        let lag_min = (60.0 / p.max_bpm * FPS) as usize;
        let lag_max = (60.0 / p.min_bpm * FPS) as usize;
        assert_eq!((lag_min, lag_max), (27, 120));
        assert_eq!(
            (*lags.first().unwrap(), *lags.last().unwrap()),
            (lag_min, lag_max)
        );
        // Closed at the ends: half a frame past still rounds to the end, the next float does not.
        assert!(octave_lag_exists(&lags, lag_max as f64 + 0.5));
        assert!(!octave_lag_exists(&lags, (lag_max as f64 + 0.5).next_up()));
        assert!(octave_lag_exists(&lags, lag_min as f64 - 0.5));
        assert!(!octave_lag_exists(
            &lags,
            (lag_min as f64 - 0.5).next_down()
        ));
        let bpm: Vec<f64> = lags.iter().map(|&l| 60.0 * FPS / l as f64).collect();
        let at = |lag: usize| lags.iter().position(|&l| l == lag).unwrap();
        let total = vec![1.0; lags.len()];
        let valid = |lag: usize| {
            let e = octave_evidence(&lags, &bpm, &total, [at(lag); 3], false, 5.0);
            (e.slow_valid, e.fast_valid)
        };
        // 60 doubles to 120, the last lag; 61 doubles past the end (old: valid, 122 against 120).
        assert!(valid(60).0);
        assert!(!valid(61).0);
        assert!(!valid(63).0);
        // 54 halves to 27, the first lag; 53 to 26.5 (still rounds to 27); 52 to 26 (old: valid).
        assert!(valid(54).1);
        assert!(valid(53).1);
        assert!(!valid(52).1);
    }

    #[test]
    fn near_max_handles_empty_inputs_without_panicking() {
        assert!(near_max(&[], &[0, 5], 2).is_empty());
        assert!(near_max(&[1.0, 2.0], &[], 2).is_empty());
    }
}
