//! Layer 2 of the analysis: pure operators over curves. Each takes slices and numbers and returns
//! new values; none reads a `Front` or a `Params`, so each can be tested alone and composed by
//! the layers above (`bundle`, `back`).
//!
//! The older stages keep their arithmetic: `tempo::window_acfs`, `streams::pick` and
//! `loudness::loudness_range` call the operators below and give the numbers they always gave, to
//! the last bit (`compat_v1` has its own frozen copies and calls none of these).

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use realfft::num_complex::Complex;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};
use serde::{Deserialize, Serialize};

use crate::curves::{TONAL_ANGLES, TONAL_RADII};
use crate::front::{CFPS, CHOP, EPS, EPS32, NO_PITCH, SR};
use crate::loudness::{FLOOR_LUFS, LRA_HIGH_PERCENTILE, LRA_LOW_PERCENTILE, LRA_RELATIVE_GATE_LU};
use crate::ndimage::{
    gaussian_filter1d, gaussian_filter1d_with_kernel, gaussian_kernel, maximum_filter1d,
    uniform_filter1d,
};
use crate::np::{mean, percentile_in_place, std};

/// The profile of a major key and of a minor one, probe-tone ratings per semitone above the
/// tonic: Krumhansl and Kessler 1982, as printed in Krumhansl 1990, table 2.1 (not a tuned value).
pub const KRUMHANSL_MAJOR: [f64; 12] = [
    6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88,
];
pub const KRUMHANSL_MINOR: [f64; 12] = [
    6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17,
];
/// The states `interval_diversity` counts: an interval of 1 to 11 semitones, the earlier pitch
/// class, the octave and the earlier octave.
pub const INTERVAL_STATES: f64 = 11.0 * 12.0 * 2.0 * 2.0;

/// `scipy.ndimage.gaussian_filter1d(x, sigma)` with scipy's reflect boundary.
pub fn gaussian_smooth(x: &[f64], sigma: f64) -> Vec<f64> {
    gaussian_filter1d(x, sigma)
}

/// A one-pole low-pass filter: `y[t] = alpha * x[t] + (1 - alpha) * y[t - 1]`, started at
/// `y[0] = alpha * x[0]` (the filter at rest before the first sample). `alpha` is in `(0, 1]`; 1
/// returns `x`.
pub fn lpf_1(x: &[f64], alpha: f64) -> Vec<f64> {
    let mut y = Vec::with_capacity(x.len());
    let mut prev = 0.0;
    for &v in x {
        prev = alpha * v + (1.0 - alpha) * prev;
        y.push(prev);
    }
    y
}

/// `x` mapped linearly from its `lo_q`-th to its `hi_q`-th percentile (numpy's, 0 to 100) onto 0
/// to 1, clamped. All zeros when the two percentiles are within `EPS` of each other (a flat
/// curve has no range to map).
pub fn percentile_norm(x: &[f64], lo_q: f64, hi_q: f64) -> Vec<f64> {
    if x.is_empty() {
        return Vec::new();
    }
    let mut buf = x.to_vec();
    let lo = percentile_in_place(&mut buf, lo_q);
    let hi = percentile_in_place(&mut buf, hi_q);
    if hi <= lo + EPS {
        return vec![0.0; x.len()];
    }
    x.iter()
        .map(|&v| ((v - lo) / (hi - lo)).clamp(0.0, 1.0))
        .collect()
}

/// `x` minus its mean, over its standard deviation plus `EPS`.
pub fn zscore(x: &[f64]) -> Vec<f64> {
    let (m, s) = (mean(x), std(x) + EPS);
    x.iter().map(|v| (v - m) / s).collect()
}

/// How `windowed_acf` normalises: `Biased` divides by the energy at lag 0 only (the sum over the
/// overlap, shrinking with the lag: the tempo's autocorrelation); `Unbiased` divides each lag by
/// the length of its overlap first, so that a signal that repeats keeps its height at long lags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcfNorm {
    Biased,
    Unbiased,
}

/// How `windowed_acf` pads a segment of `len` samples for the FFT: to exactly `2 len`, or to the
/// next power of two from it. Both are enough for a linear (not circular) autocorrelation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadMode {
    ExactDouble,
    PowerOfTwo,
}

type Forward = Arc<dyn RealToComplex<f64>>;
type Plans = (Forward, Arc<dyn ComplexToReal<f64>>);

fn cached_plans(n: usize) -> Plans {
    static PLANS: OnceLock<RwLock<HashMap<usize, Plans>>> = OnceLock::new();
    let cache = PLANS.get_or_init(|| RwLock::new(HashMap::new()));
    if let Some((fwd, inv)) = cache.read().unwrap_or_else(PoisonError::into_inner).get(&n) {
        return (Arc::clone(fwd), Arc::clone(inv));
    }
    let mut planner = RealFftPlanner::<f64>::new();
    let pair = (planner.plan_fft_forward(n), planner.plan_fft_inverse(n));
    let mut guard = cache.write().unwrap_or_else(PoisonError::into_inner);
    if guard.len() >= crate::MAX_FFT_PLANS && !guard.contains_key(&n) {
        return pair;
    }
    let entry = guard.entry(n).or_insert(pair);
    (Arc::clone(&entry.0), Arc::clone(&entry.1))
}

/// The buffers and plans of a run of autocorrelations over segments of the same length: the
/// plan is looked up again only when the padded length changes.
#[derive(Default)]
pub struct AcfEngine {
    n: usize,
    plans: Option<Plans>,
    input: Vec<f64>,
    spectrum: Vec<Complex<f64>>,
    power: Vec<Complex<f64>>,
    ac: Vec<f64>,
    fwd_scratch: Vec<Complex<f64>>,
    inv_scratch: Vec<Complex<f64>>,
}

impl AcfEngine {
    pub fn new() -> AcfEngine {
        AcfEngine::default()
    }

    /// The autocorrelation of `seg` (its mean taken off) at the lags `0..=max_lag`, normalised
    /// as `norm` says, into `row` (zeros past the lags it has: past `max_lag`, past the padded
    /// length, and from `seg.len()` on for both norms, where nothing overlaps). Returns the
    /// segment's activity, the standard deviation of what is left of it. All zeros for a
    /// segment with no energy.
    pub fn run(
        &mut self,
        seg: &[f64],
        max_lag: usize,
        norm: AcfNorm,
        pad: PadMode,
        row: &mut Vec<f64>,
    ) -> f64 {
        row.clear();
        row.resize(max_lag + 1, 0.0);
        if seg.is_empty() {
            return 0.0;
        }
        let m = mean(seg);
        let n = match pad {
            PadMode::ExactDouble => 2 * seg.len(),
            PadMode::PowerOfTwo => (2 * seg.len()).next_power_of_two(),
        };
        if n != self.n || self.plans.is_none() {
            let (fwd, inv) = cached_plans(n);
            self.spectrum
                .resize(fwd.complex_len(), Complex::new(0.0, 0.0));
            self.power.resize(fwd.complex_len(), Complex::new(0.0, 0.0));
            self.fwd_scratch
                .resize(fwd.get_scratch_len(), Complex::new(0.0, 0.0));
            self.inv_scratch
                .resize(inv.get_scratch_len(), Complex::new(0.0, 0.0));
            self.plans = Some((fwd, inv));
            self.n = n;
        }
        let (forward, inverse) = self.plans.as_ref().unwrap();
        self.input.clear();
        self.input.extend(seg.iter().map(|v| v - m));
        self.input.resize(n, 0.0);
        let act = std(&self.input[..seg.len()]);
        forward
            .process_with_scratch(&mut self.input, &mut self.spectrum, &mut self.fwd_scratch)
            .unwrap_or_default();
        // The power spectrum, whose inverse is the autocorrelation.
        for (dst, c) in self.power.iter_mut().zip(&self.spectrum) {
            *dst = Complex::new(c.norm_sqr(), 0.0);
        }
        self.ac.resize(n, 0.0);
        inverse
            .process_with_scratch(&mut self.power, &mut self.ac, &mut self.inv_scratch)
            .unwrap_or_default();
        // Divided, not multiplied by `1 / n`: the tempo keeps its numbers to the last bit.
        self.ac.iter_mut().for_each(|v| *v /= n as f64);
        let zero = self.ac.first().copied().unwrap_or(0.0);
        if zero > EPS {
            match norm {
                AcfNorm::Biased => {
                    let denom = zero + EPS;
                    // Cut at the segment's length like `Unbiased`: past it nothing overlaps, and
                    // the real inverse FFT's tail only mirrors the negative lags.
                    for (dst, &v) in row.iter_mut().zip(&self.ac).take(seg.len()) {
                        *dst = v / denom;
                    }
                }
                AcfNorm::Unbiased => {
                    let len = seg.len();
                    let denom = zero / len as f64 + EPS;
                    for (lag, (dst, &v)) in row.iter_mut().zip(&self.ac).enumerate() {
                        if lag >= len {
                            break;
                        }
                        *dst = v / (len - lag) as f64 / denom;
                    }
                }
            }
        }
        act
    }
}

/// The autocorrelation of one segment (see [`AcfEngine::run`]), made with a fresh engine; use
/// the engine for many segments.
pub fn windowed_acf(seg: &[f64], max_lag: usize, norm: AcfNorm, pad: PadMode) -> Vec<f64> {
    let mut row = Vec::new();
    AcfEngine::new().run(seg, max_lag, norm, pad, &mut row);
    row
}

/// The peaks of an onset curve `odf` (its values `f32`s held in `f64`s): the frames that are the
/// maximum within `wait` frames either side (a maximum filter of `2 wait + 1`), at least `delta`
/// above the mean of the curve over `average_size` frames around them and at least `floor`, with
/// more than `wait` frames after the one before (librosa's `peak_pick` `wait`, so that a plateau
/// of equal values gives one peak, at its first frame). The thresholds are compared in `f32`, as
/// numpy does with a `float32` curve.
pub fn peak_pick(
    odf: &[f64],
    wait: usize,
    average_size: usize,
    delta: f32,
    floor: f32,
) -> Vec<usize> {
    let (mut buf, mut mx) = (Vec::new(), vec![0.0; odf.len()]);
    maximum_filter1d(odf, 2 * wait + 1, &mut buf, &mut mx);
    let mean = uniform_filter1d(odf, average_size);
    let mut last: Option<usize> = None;
    (0..odf.len())
        .filter(|&i| {
            let v = odf[i] as f32;
            let peak = odf[i] == mx[i] && v >= mean[i] as f32 + delta && v >= floor;
            let waited = last.is_none_or(|l| i - l > wait);
            if peak && waited {
                last = Some(i);
            }
            peak && waited
        })
        .collect()
}

/// The tonal centroid (Harte et al. 2006, equation 1) of a chroma vector: the vector over its L1
/// norm, mapped to the six dimensions. 0 where the chroma is empty.
#[cfg(test)]
pub(crate) fn tonal_centroid(chroma: &[f64; 12]) -> [f64; 6] {
    tonal_centroid_with(chroma, f64::from(EPS32))
}

/// [`tonal_centroid`] with the norm under which a chroma is empty given: the guard against 0/0 of
/// equation 1 (the dev replay moves it to a tenth and ten times `EPS32`, see `probe`).
pub(crate) fn tonal_centroid_with(chroma: &[f64; 12], empty_below: f64) -> [f64; 6] {
    let norm: f64 = chroma.iter().map(|v| v.abs()).sum();
    let mut zeta = [0.0; 6];
    #[cfg(test)]
    crate::probe::seen("HCDF silence guard", norm < empty_below);
    if norm < empty_below {
        return zeta;
    }
    for (l, &c) in chroma.iter().enumerate() {
        for k in 0..3 {
            let angle = l as f64 * TONAL_ANGLES[k];
            zeta[2 * k] += TONAL_RADII[k] * angle.sin() * c / norm;
            zeta[2 * k + 1] += TONAL_RADII[k] * angle.cos() * c / norm;
        }
    }
    zeta
}

/// The harmonic change detection function (Harte et al. 2006): the tonal centroid of each coarse
/// chroma frame, each of its six dimensions smoothed by a Gaussian of the paper's σ (8 frames of
/// 93 ms, so 0.744 s), then the Euclidean distance between the frames either side of each frame
/// per second (equation 4, over the time between them, so that it does not depend on the hop). At
/// the two ends the neighbour is the frame itself.
pub fn tonal_centroid_hcdf(chroma: &[[f64; 12]], k_power: &[f64]) -> Vec<f64> {
    tonal_centroid_hcdf_with(chroma, k_power, f64::from(EPS32))
}

/// [`tonal_centroid_hcdf`] with the guard of [`tonal_centroid_with`] given.
pub(crate) fn tonal_centroid_hcdf_with(
    chroma: &[[f64; 12]],
    k_power: &[f64],
    empty_below: f64,
) -> Vec<f64> {
    use crate::curves::{HCDF_FRAME_S, HCDF_SIGMA_FRAMES};
    let n = chroma.len();
    // A frame under the absolute gate of BS.1770-5 (-70 LUFS, read off the K-weighted mean square
    // before it is made a loudness, which floors it) has no sound to have a centroid of.
    let silent = crate::loudness::silent_power();
    let mut dims: [Vec<f64>; 6] = std::array::from_fn(|_| Vec::with_capacity(n));
    for (i, c) in chroma.iter().enumerate() {
        let zeta = if k_power.get(i).is_some_and(|&p| p < silent) {
            [0.0; 6]
        } else {
            tonal_centroid_with(c, empty_below)
        };
        for d in 0..6 {
            dims[d].push(zeta[d]);
        }
    }
    let sigma = HCDF_SIGMA_FRAMES * HCDF_FRAME_S * CFPS;
    let kernel = gaussian_kernel(sigma);
    let mut pad_buf = Vec::new();
    let mut smooth: [Vec<f64>; 6] = std::array::from_fn(|_| Vec::with_capacity(n));
    for d in 0..6 {
        gaussian_filter1d_with_kernel(&dims[d], &kernel, &mut pad_buf, &mut smooth[d]);
    }
    let hop = CHOP as f64 / SR as f64;
    (0..n)
        .map(|i| {
            let (lo, hi) = (i.saturating_sub(1), (i + 1).min(n - 1));
            if hi == lo {
                return 0.0;
            }
            let d2: f64 = smooth.iter().map(|s| (s[hi] - s[lo]).powi(2)).sum();
            d2.sqrt() / ((hi - lo) as f64 * hop)
        })
        .collect()
}

/// How concentrated the pitch classes of a song are, 0 to 1: one minus the entropy of their
/// histogram over the frames that have a pitch, over the entropy of a flat one (`ln 12`). 1 for a
/// single pitch class, 0 for all twelve alike and for a song with no pitch at all.
pub fn pitch_concentration(dominant_pitch: &[u8]) -> f64 {
    let mut hist = [0usize; 12];
    for &p in dominant_pitch {
        if let Some(h) = hist.get_mut(p as usize) {
            *h += 1;
        }
    }
    let total: usize = hist.iter().sum();
    if total == 0 {
        return 0.0;
    }
    let entropy: f64 = hist
        .iter()
        .filter(|&&c| c > 0)
        .map(|&c| {
            let p = c as f64 / total as f64;
            -p * p.ln()
        })
        .sum();
    (1.0 - entropy / 12f64.ln()).clamp(0.0, 1.0)
}

/// How many different melodic steps the song takes, 0 to 1: the distinct (interval, earlier
/// pitch class, octave, earlier octave) of the changes of pitch class between neighbouring coarse
/// frames, over the `INTERVAL_STATES` there are. A pair with a frame without a pitch is left out,
/// and so is a frame that keeps its pitch class.
pub fn interval_diversity(dominant_pitch: &[u8], dominant_octave: &[u8]) -> f64 {
    let mut seen = [false; INTERVAL_STATES as usize];
    let frames = dominant_pitch.iter().zip(dominant_octave);
    for (prev, cur) in frames.clone().zip(frames.skip(1)) {
        let ((&pp, &po), (&cp, &co)) = (prev, cur);
        if pp == NO_PITCH || cp == NO_PITCH || pp > 11 || cp > 11 || po > 1 || co > 1 {
            continue;
        }
        let rel = (usize::from(cp) + 12 - usize::from(pp)) % 12;
        if rel == 0 {
            continue;
        }
        let at = (((rel - 1) * 12 + usize::from(pp)) * 2 + usize::from(co)) * 2 + usize::from(po);
        seen[at] = true;
    }
    seen.iter().filter(|&&s| s).count() as f64 / INTERVAL_STATES
}

/// The key of a song: the tonic (0 to 11, C = 0), whether it is minor, how sure (0 to 1) and
/// whether a prior gave it rather than the audio.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct KeyEstimate {
    pub tonic: u8,
    pub is_minor: bool,
    pub confidence: f64,
    #[serde(default)]
    pub from_prior: bool,
}

impl KeyEstimate {
    /// The key of a song with no pitch: C major, no confidence.
    pub fn none() -> KeyEstimate {
        KeyEstimate {
            tonic: 0,
            is_minor: false,
            confidence: 0.0,
            from_prior: false,
        }
    }
}

/// Pearson's r of two vectors of 12; 0 where either has no spread.
fn pearson(a: &[f64; 12], b: &[f64; 12]) -> f64 {
    let (ma, mb) = (a.iter().sum::<f64>() / 12.0, b.iter().sum::<f64>() / 12.0);
    let (mut cov, mut va, mut vb) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        cov += (x - ma) * (y - mb);
        va += (x - ma).powi(2);
        vb += (y - mb).powi(2);
    }
    if va <= EPS || vb <= EPS {
        0.0
    } else {
        cov / (va * vb).sqrt()
    }
}

/// The key that the mean chroma of the frames with a pitch correlates best with among the 24
/// of Krumhansl and Kessler's profiles (Krumhansl 1990, chapter 4). The confidence is the best
/// correlation (at least 0) times how far it leads the second best, over itself. C major with no
/// confidence where no frame has a pitch.
pub fn ks_key_estimate(chroma: &[[f64; 12]], dominant_pitch: &[u8]) -> KeyEstimate {
    let mut sum = [0.0; 12];
    let mut frames = 0usize;
    for (c, &p) in chroma.iter().zip(dominant_pitch) {
        if p != NO_PITCH {
            sum.iter_mut().zip(c).for_each(|(s, v)| *s += v);
            frames += 1;
        }
    }
    if frames == 0 {
        return KeyEstimate::none();
    }
    let mean_chroma = sum.map(|s| s / frames as f64);
    let mut best: Option<(f64, u8, bool)> = None;
    let mut second: Option<f64> = None;
    for tonic in 0..12usize {
        for (profile, minor) in [(&KRUMHANSL_MAJOR, false), (&KRUMHANSL_MINOR, true)] {
            let rotated: [f64; 12] = std::array::from_fn(|pc| profile[(pc + 12 - tonic) % 12]);
            let score = pearson(&mean_chroma, &rotated);
            if best.is_none_or(|b| score.total_cmp(&b.0).is_gt()) {
                if let Some(prev) = best {
                    second = Some(prev.0);
                }
                best = Some((score, tonic as u8, minor));
            } else if second.is_none_or(|s| score.total_cmp(&s).is_gt()) {
                second = Some(score);
            }
        }
    }
    let (best_score, tonic, is_minor) = best.unwrap_or((0.0, 0, false));
    let second_score = second.unwrap_or(best_score);
    let confidence = (best_score.max(0.0)
        * ((best_score - second_score).max(0.0) / best_score.max(EPS)))
    .clamp(0.0, 1.0);
    KeyEstimate {
        tonic,
        is_minor,
        confidence,
        from_prior: false,
    }
}

/// The short-term loudness `st_lufs` of Tech 3342's range, gated: the frames above the absolute gate
/// (`FLOOR_LUFS`) and at most `relative_gate_lu` below their power mean. Returns that mean less
/// the relative gate (the lowest loudness the gate keeps, in LUFS) and the kept frames. `None`
/// where no frame is above the absolute gate.
pub fn ebu_gated(st_lufs: &[f64], relative_gate_lu: f64) -> Option<(f64, Vec<f64>)> {
    let mut power_sum = 0.0;
    let mut count = 0usize;
    for &l in st_lufs {
        if l > FLOOR_LUFS {
            power_sum += 10f64.powf(l / 10.0);
            count += 1;
        }
    }
    if count == 0 {
        return None;
    }
    let power = power_sum / count as f64;
    let gate = 10.0 * power.log10() - relative_gate_lu;
    let kept: Vec<f64> = st_lufs
        .iter()
        .copied()
        .filter(|&l| l > FLOOR_LUFS && l >= gate)
        .collect();
    Some((gate, kept))
}

/// The loudness range of the short-term loudness `st_lufs` (EBU Tech 3342) and its 10th, 50th and
/// 95th percentiles, of the same frames: those above the absolute gate (`FLOOR_LUFS`) and at most
/// `LRA_RELATIVE_GATE_LU` below their power mean. The range is the 95th minus the 10th. Where no
/// frame is above the gate there is no loudness to range over: `(0.0, [FLOOR_LUFS; 3])`.
pub fn ebu_lra_and_percentiles(st_lufs: &[f64]) -> (f64, [f64; 3]) {
    let Some((_, mut kept)) = ebu_gated(st_lufs, -LRA_RELATIVE_GATE_LU) else {
        return (0.0, [FLOOR_LUFS; 3]);
    };
    let low = percentile_in_place(&mut kept, LRA_LOW_PERCENTILE);
    let mid = percentile_in_place(&mut kept, 50.0);
    let high = percentile_in_place(&mut kept, LRA_HIGH_PERCENTILE);
    ((high - low).max(0.0), [low, mid, high])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    fn near(a: f64, b: f64, eps: f64) {
        assert!((a - b).abs() <= eps, "{a} against {b}");
    }

    #[test]
    fn the_biased_autocorrelation_stops_at_the_segment_length() {
        let len = 200;
        let x: Vec<f64> = (0..len)
            .map(|i| (i as f64 * 0.37).sin() + 0.3 * (i as f64 * 0.11).cos())
            .collect();
        let acf = windowed_acf(&x, 2 * len, AcfNorm::Biased, PadMode::ExactDouble);
        assert_eq!(acf.len(), 2 * len + 1);
        // Against the direct linear correlation of the mean-free segment.
        let m = x.iter().sum::<f64>() / len as f64;
        let c: Vec<f64> = x.iter().map(|v| v - m).collect();
        let zero: f64 = c.iter().map(|v| v * v).sum();
        for lag in 0..len {
            let direct: f64 = (0..len - lag).map(|i| c[i] * c[i + lag]).sum();
            near(acf[lag], direct / (zero + EPS), 1e-9);
        }
        // Past the segment nothing overlaps: no mirrored negative lags.
        assert!(acf[len..].iter().all(|&v| v == 0.0));
    }

    #[test]
    fn lpf_1_is_the_one_pole_filter() {
        let y = lpf_1(&[1.0, 1.0, 1.0, 1.0], 0.5);
        assert_eq!(y, vec![0.5, 0.75, 0.875, 0.9375]);
        assert_eq!(lpf_1(&[3.0, -1.0, 2.0], 1.0), vec![3.0, -1.0, 2.0]);
        assert!(lpf_1(&[], 0.3).is_empty());
        // The DC gain is 1 and a step settles on its level.
        let step = lpf_1(&vec![2.0; 200], 0.1);
        near(step[199], 2.0, 1e-6);
        // Each output is the recurrence on the one before.
        let x = [0.3, -2.0, 5.0, 1.5];
        let y = lpf_1(&x, 0.25);
        for t in 1..x.len() {
            near(y[t], 0.25 * x[t] + 0.75 * y[t - 1], 1e-15);
        }
    }

    #[test]
    fn percentile_norm_maps_the_two_percentiles_onto_zero_and_one() {
        let x: Vec<f64> = (0..=100).map(f64::from).collect();
        let n = percentile_norm(&x, 10.0, 90.0);
        near(n[10], 0.0, 1e-12);
        near(n[90], 1.0, 1e-12);
        near(n[50], 0.5, 1e-12);
        assert_eq!((n[0], n[100]), (0.0, 1.0));
        assert!(n.iter().all(|v| (0.0..=1.0).contains(v)));
        // A flat curve and an empty one have no range.
        assert_eq!(percentile_norm(&[0.7; 9], 5.0, 95.0), vec![0.0; 9]);
        assert!(percentile_norm(&[], 5.0, 95.0).is_empty());
    }

    #[test]
    fn zscore_has_zero_mean_and_unit_spread_and_survives_a_flat_curve() {
        let z = zscore(&[1.0, 2.0, 3.0, 4.0, 10.0]);
        near(mean(&z), 0.0, 1e-12);
        near(std(&z), 1.0, 1e-6);
        assert!(zscore(&[5.0; 4]).iter().all(|&v| v == 0.0));
        assert!(zscore(&[]).is_empty());
    }

    fn sine(period: usize, len: usize) -> Vec<f64> {
        (0..len)
            .map(|i| (TAU * i as f64 / period as f64).sin())
            .collect()
    }

    #[test]
    fn the_biased_acf_shrinks_with_the_overlap_and_the_unbiased_one_does_not() {
        let x = sine(20, 200);
        let b = windowed_acf(&x, 150, AcfNorm::Biased, PadMode::ExactDouble);
        let u = windowed_acf(&x, 150, AcfNorm::Unbiased, PadMode::ExactDouble);
        near(b[0], 1.0, 1e-6);
        near(u[0], 1.0, 1e-6);
        // At lag 100 (5 periods) half the segment overlaps.
        near(b[100], 0.5, 0.03);
        near(u[100], 1.0, 0.03);
        // Half a period out of phase.
        near(u[10], -1.0, 0.03);
        // Nothing overlaps from the segment's length on, and the row is as long as asked.
        let long = windowed_acf(&x, 400, AcfNorm::Unbiased, PadMode::ExactDouble);
        assert_eq!(long.len(), 401);
        assert!(long[200..].iter().all(|&v| v == 0.0));
        // No division by a small overlap: the last lags stay bounded by the signal.
        assert!(long[..200].iter().all(|v| v.is_finite() && v.abs() < 5.0));
    }

    #[test]
    fn both_paddings_give_the_same_autocorrelation() {
        let x = sine(17, 150);
        let a = windowed_acf(&x, 100, AcfNorm::Biased, PadMode::ExactDouble);
        let b = windowed_acf(&x, 100, AcfNorm::Biased, PadMode::PowerOfTwo);
        for (p, q) in a.iter().zip(&b) {
            near(*p, *q, 1e-9);
        }
        // Silence has no energy: all zeros, no NaN.
        let z = windowed_acf(&[0.0; 64], 20, AcfNorm::Unbiased, PadMode::PowerOfTwo);
        assert_eq!(z, vec![0.0; 21]);
        assert_eq!(
            windowed_acf(&[], 3, AcfNorm::Biased, PadMode::ExactDouble),
            vec![0.0; 4]
        );
    }

    #[test]
    fn peak_pick_takes_the_first_frame_of_a_plateau_and_waits() {
        let mut odf = vec![0.0; 100];
        odf[20] = 1.0;
        odf[21] = 1.0; // a plateau: one peak, at its first frame
        odf[30] = 0.9;
        odf[50] = 0.8;
        let peaks = peak_pick(&odf, 5, 15, 0.12, 0.2);
        assert_eq!(peaks, vec![20, 30, 50]);
        // Within the wait of the one before, the lower one is dropped.
        odf[24] = 0.6;
        assert!(!peak_pick(&odf, 5, 15, 0.12, 0.2).contains(&24));
        // Under the floor it is no peak.
        assert!(peak_pick(&[0.0, 0.1, 0.0], 1, 3, 0.0, 0.2).is_empty());
    }

    #[test]
    fn the_centroid_of_a_fifth_is_nearer_than_that_of_a_tritone() {
        let pitch = |classes: &[usize]| {
            let mut c = [0.0; 12];
            classes.iter().for_each(|&k| c[k] = 1.0);
            c
        };
        let d = |a: usize, b: usize| {
            let (x, y) = (tonal_centroid(&pitch(&[a])), tonal_centroid(&pitch(&[b])));
            x.iter()
                .zip(&y)
                .map(|(p, q)| (p - q).powi(2))
                .sum::<f64>()
                .sqrt()
        };
        assert!(d(0, 7) < d(0, 4) && d(0, 4) < d(0, 3) && d(0, 3) < d(0, 6));
        assert_eq!(tonal_centroid(&[0.0; 12]), [0.0; 6]);
        assert!(
            tonal_centroid_hcdf(&[[0.0; 12]; 40], &[1.0; 40])
                .iter()
                .all(|&v| v == 0.0)
        );
    }

    #[test]
    fn concentration_is_one_for_one_class_zero_for_a_flat_one_and_ignores_no_pitch() {
        assert_eq!(pitch_concentration(&[]), 0.0);
        assert_eq!(pitch_concentration(&[NO_PITCH; 10]), 0.0);
        near(pitch_concentration(&[4; 10]), 1.0, 1e-12);
        near(pitch_concentration(&[4, 4, 255, 255, 255]), 1.0, 1e-12);
        let flat: Vec<u8> = (0..12).collect();
        near(pitch_concentration(&flat), 0.0, 1e-12);
        let two = pitch_concentration(&[0, 7, 0, 7]);
        assert!(two > 0.0 && two < 1.0);
        near(two, 1.0 - 2f64.ln() / 12f64.ln(), 1e-12);
    }

    #[test]
    fn diversity_counts_distinct_changes_and_skips_no_pitch_and_repeats() {
        let oct = |n: usize| vec![1u8; n];
        // A held note, or a repeated one: no change.
        assert_eq!(interval_diversity(&[5, 5, 5, 5], &oct(4)), 0.0);
        // C to G, G to C and C to G again: two distinct changes, so two states.
        let p = [0, 7, 0, 7];
        near(
            interval_diversity(&p, &oct(4)),
            2.0 / INTERVAL_STATES,
            1e-12,
        );
        // 255 frames cut the pair on both sides: no pair is left.
        assert_eq!(interval_diversity(&[0, 255, 7, 255, 0], &oct(5)), 0.0);
        // Static repeats between do not break the change after them.
        near(
            interval_diversity(&[0, 0, 0, 7, 7], &oct(5)),
            1.0 / INTERVAL_STATES,
            1e-12,
        );
        // The octave is part of the state.
        let a = interval_diversity(&[0, 7, 0, 7], &[0, 0, 1, 1]);
        assert!(a > 2.0 / INTERVAL_STATES);
        let all: Vec<u8> = (0..12).chain(0..12).collect();
        assert!(interval_diversity(&all, &oct(24)) <= 1.0);
        assert_eq!(INTERVAL_STATES, 528.0);
    }

    fn chroma_of(profile: &[f64; 12], tonic: usize) -> [f64; 12] {
        std::array::from_fn(|pc| profile[(pc + 12 - tonic) % 12])
    }

    #[test]
    fn the_key_of_a_major_and_a_minor_profile_is_found_and_silence_has_none() {
        let c_major = chroma_of(&KRUMHANSL_MAJOR, 0);
        let k = ks_key_estimate(&vec![c_major; 20], &[0; 20]);
        assert_eq!((k.tonic, k.is_minor, k.from_prior), (0, false, false));
        assert!(
            k.confidence > 0.1 && k.confidence <= 1.0,
            "{}",
            k.confidence
        );
        let a_minor = chroma_of(&KRUMHANSL_MINOR, 9);
        let k = ks_key_estimate(&vec![a_minor; 20], &[9; 20]);
        assert_eq!((k.tonic, k.is_minor), (9, true));
        // Frames without a pitch do not vote: a C major song with a loud A minor silence.
        let mut frames = vec![c_major; 10];
        frames.extend(vec![a_minor; 30]);
        let mut pitch = vec![0u8; 10];
        pitch.extend(vec![NO_PITCH; 30]);
        let k = ks_key_estimate(&frames, &pitch);
        assert_eq!((k.tonic, k.is_minor), (0, false));
        // Nothing with a pitch: C major, no confidence.
        let k = ks_key_estimate(&frames, &[NO_PITCH; 40]);
        assert_eq!(k, KeyEstimate::none());
        assert_eq!(ks_key_estimate(&[], &[]), KeyEstimate::none());
        // A flat chroma has no key to correlate with.
        let flat = ks_key_estimate(&[[1.0; 12]; 5], &[0; 5]);
        assert_eq!(flat.confidence, 0.0);
    }

    #[test]
    fn the_range_and_percentiles_follow_the_gates() {
        // Nothing above the gate: no range, every percentile at the floor.
        assert_eq!(ebu_lra_and_percentiles(&[]), (0.0, [FLOOR_LUFS; 3]));
        assert_eq!(
            ebu_lra_and_percentiles(&[FLOOR_LUFS; 30]),
            (0.0, [FLOOR_LUFS; 3])
        );
        // A quiet tail more than 20 LU under the power mean is gated out.
        let mut ls = vec![-23.0; 200];
        ls.extend(vec![-60.0; 200]);
        let (lra, p) = ebu_lra_and_percentiles(&ls);
        assert!(lra < 1e-9);
        assert_eq!(p, [-23.0; 3]);
        // Inside the gate: 17 LU between the 10th and 95th percentile.
        let mut ls = vec![-23.0; 200];
        ls.extend(vec![-40.0; 200]);
        let (lra, p) = ebu_lra_and_percentiles(&ls);
        near(lra, 17.0, 1e-9);
        near(p[2] - p[0], lra, 1e-12);
        assert!(p[0] <= p[1] && p[1] <= p[2]);
        // One sounding frame is a real, finite loudness.
        let (lra, p) = ebu_lra_and_percentiles(&[-12.5]);
        assert_eq!((lra, p), (0.0, [-12.5; 3]));
    }
}
