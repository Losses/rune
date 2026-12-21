//! Pure-Rust `187-D` / `285-D` Semantic Tone feature bank assembler and `f32` operator primitives.
//!
//! Layout:
//! - `[0..61]`: Rune `analysis/` 61-D vector
//! - `[61..71]`: 10 `chart-analyzer/` rhythm, HPSS, and chroma summary scalars
//! - `[71..127]`: 8 curves × 7 temporal stats (`[mean, std, p10, p50, p90, iqr, delta]`)
//! - `[127..175]`: 12 coarse chroma mean + 12 std + 12 coarse timbre mean + 12 std
//! - `[175..187]`: 12 `f32` Semantic Tone operator-chain descriptors

use std::f64::consts::PI;

pub const SEMANTIC_TONE_FEATURE_DIM: usize = 187;
pub const SEMANTIC_TONE_V2_FEATURE_DIM: usize = 285;
const EPS: f64 = 1e-8;
const EPS32: f32 = 1e-8;
const CHART_SR: f64 = 22050.0;
const CHART_CN: usize = 4096;
const CHART_FPS: f64 = 22050.0 / 220.0;

/// Krumhansl-Schmuckler C-based Major key profile (12 pitch classes).
const KS_MAJOR: [f64; 12] = [
    6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88,
];

/// Krumhansl-Schmuckler C-based Minor key profile (12 pitch classes).
const KS_MINOR: [f64; 12] = [
    6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17,
];

/// 7 octave-like spectral contrast band edges (Hz).
const CONTRAST_EDGES_HZ: [f64; 8] = [20.0, 100.0, 200.0, 400.0, 800.0, 1600.0, 3200.0, 11025.0];

// ---------------------------------------------------------------------------
// Clean float32 Semantic Tone Operator Primitives
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NormalizeMode {
    Max,
    L2,
}

/// Scale `f32` vector to unit max-abs (`Max`) or unit L2 (`L2`).
pub fn op_normalize(x: &[f32], mode: NormalizeMode) -> Vec<f32> {
    if x.is_empty() {
        return Vec::new();
    }
    let scale = match mode {
        NormalizeMode::Max => x.iter().map(|v| v.abs()).fold(0.0f32, f32::max),
        NormalizeMode::L2 => x
            .iter()
            .map(|&v| (v as f64) * (v as f64))
            .sum::<f64>()
            .sqrt() as f32,
    };
    if scale <= EPS32 {
        return vec![0.0; x.len()];
    }
    x.iter().map(|&v| v / scale).collect()
}

/// Zero-mean, unit-variance standardization in `f32` (mirrors `op_standardize`).
pub fn op_standardize(x: &[f32]) -> Vec<f32> {
    if x.is_empty() {
        return Vec::new();
    }
    let n = x.len() as f64;
    let mean = x.iter().map(|&v| v as f64).sum::<f64>() / n;
    let var = x
        .iter()
        .map(|&v| {
            let d = (v as f64) - mean;
            d * d
        })
        .sum::<f64>()
        / n;
    let std = var.sqrt();
    if std <= EPS {
        return vec![0.0; x.len()];
    }
    let mean32 = mean as f32;
    let std32 = std as f32;
    x.iter().map(|&v| (v - mean32) / std32).collect()
}

/// First-order IIR low-pass filter `y[t] = alpha * x[t] + (1 - alpha) * y[t-1]`.
pub fn op_lpf_1(x: &[f32], alpha: f32) -> Vec<f32> {
    if x.is_empty() {
        return Vec::new();
    }
    let a = (alpha as f64).clamp(0.0, 1.0);
    let one_minus_a = 1.0 - a;
    let mut out = Vec::with_capacity(x.len());
    let mut acc = x[0] as f64;
    out.push(acc as f32);
    for &v in &x[1..] {
        acc = a * (v as f64) + one_minus_a * acc;
        out.push(acc as f32);
    }
    out
}

/// Resample a 1-D vector onto a log-spaced axis of `num_bins` points (mirrors `op_log_axis`).
pub fn op_log_axis(x: &[f32], num_bins: usize) -> Vec<f32> {
    if num_bins == 0 {
        return Vec::new();
    }
    if x.is_empty() {
        return vec![0.0; num_bins];
    }
    if x.len() == 1 {
        return vec![x[0]; num_bins];
    }
    let len_f = x.len() as f64;
    let mut out = Vec::with_capacity(num_bins);
    for k in 0..num_bins {
        let pos = if num_bins == 1 {
            0.0
        } else {
            let t = (k as f64) / ((num_bins - 1) as f64);
            len_f.powf(t) - 1.0
        };
        let pos = pos.clamp(0.0, (x.len() - 1) as f64);
        let lo = pos.floor() as usize;
        let hi = (lo + 1).min(x.len() - 1);
        let frac = pos - (lo as f64);
        let val = (x[lo] as f64) * (1.0 - frac) + (x[hi] as f64) * frac;
        out.push(val as f32);
    }
    out
}

/// Index of maximum element, optionally normalized to `[0, 1]` (mirrors `op_max_index`).
pub fn op_max_index(x: &[f32], normalized: bool) -> f32 {
    if x.is_empty() {
        return 0.0;
    }
    let mut best_i = 0usize;
    let mut best_v = x[0];
    for (i, &v) in x.iter().enumerate().skip(1) {
        if v > best_v {
            best_v = v;
            best_i = i;
        }
    }
    if !normalized || x.len() == 1 {
        best_i as f32
    } else {
        (best_i as f32) / ((x.len() - 1) as f32)
    }
}

/// First-order lagged difference `x[lag..] - x[..len-lag]`.
pub fn op_difference(x: &[f32], lag: usize) -> Vec<f32> {
    if lag == 0 || x.len() <= lag {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(x.len() - lag);
    for i in lag..x.len() {
        out.push(x[i] - x[i - lag]);
    }
    out
}

/// Linear-interpolated quantile order statistic in `[0, 1]` (exact match for `np.quantile`).
pub fn op_quantile_order(x: &[f32], q: f64) -> f32 {
    if x.is_empty() {
        return 0.0;
    }
    let mut sorted: Vec<f64> = x.iter().map(|&v| v as f64).collect();
    sorted.sort_by(|a, b| a.total_cmp(b));
    quantile_sorted_f64(&sorted, q) as f32
}

fn quantile_sorted_f64(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let qc = q.clamp(0.0, 1.0);
    let idx = qc * ((sorted.len() - 1) as f64);
    let lo = idx.floor() as usize;
    let hi = (lo + 1).min(sorted.len() - 1);
    let frac = idx - (lo as f64);
    sorted[lo] * (1.0 - frac) + sorted[hi] * frac
}

// ---------------------------------------------------------------------------
// Temporal Summary Statistics & 187-D Feature Bank Assembly
// ---------------------------------------------------------------------------

/// Compute 7 temporal summary statistics `[mean, std, p10, p50, p90, iqr, delta]` in `f32`,
/// reusing `scratch` to avoid per-curve sort buffer allocations.
pub fn summarize_curve_with_scratch(x: &[f64], scratch: &mut Vec<f64>) -> [f32; 7] {
    if x.is_empty() {
        return [0.0; 7];
    }
    let n = x.len() as f64;
    let mean_v = x.iter().sum::<f64>() / n;
    let var_v = x
        .iter()
        .map(|&v| {
            let d = v - mean_v;
            d * d
        })
        .sum::<f64>()
        / n;
    let std_v = var_v.sqrt();

    scratch.clear();
    scratch.extend_from_slice(x);
    scratch.sort_by(|a, b| a.total_cmp(b));
    let p10 = quantile_sorted_f64(scratch, 0.10);
    let p25 = quantile_sorted_f64(scratch, 0.25);
    let p50 = quantile_sorted_f64(scratch, 0.50);
    let p75 = quantile_sorted_f64(scratch, 0.75);
    let p90 = quantile_sorted_f64(scratch, 0.90);
    let iqr = p75 - p25;

    let delta = if x.len() > 1 {
        x.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f64>() / ((x.len() - 1) as f64)
    } else {
        0.0
    };

    [
        mean_v as f32,
        std_v as f32,
        p10 as f32,
        p50 as f32,
        p90 as f32,
        iqr as f32,
        delta as f32,
    ]
}

/// Compute 7 temporal summary statistics `[mean, std, p10, p50, p90, iqr, delta]` in `f32`.
pub fn summarize_curve(x: &[f64]) -> [f32; 7] {
    let mut scratch = Vec::with_capacity(x.len());
    summarize_curve_with_scratch(x, &mut scratch)
}

/// Borrowed `chart-analyzer` curves & tempo fields required to assemble the 187-D feature bank.
#[derive(Debug, Clone, Copy)]
pub struct ChartFeatureInputs<'a> {
    pub bpm: f64,
    pub bpm_confidence: f64,
    pub feel_hz: f64,
    pub energy_p: &'a [f64],
    pub energy_h: &'a [f64],
    pub share_low: &'a [f64],
    pub share_mid: &'a [f64],
    pub share_high: &'a [f64],
    pub loudness_db: &'a [f64],
    pub centroid_hz: &'a [f64],
    pub flux: &'a [f64],
    pub onset_strength: &'a [f64],
    pub raw_low: &'a [f64],
    pub raw_mid: &'a [f64],
    pub raw_high: &'a [f64],
    pub raw_harmonic: &'a [f64],
    pub chroma: &'a [[f64; 12]],
    pub timbre: &'a [[f64; 12]],
}

/// Assemble the exact `187-D` `SemanticToneFeatureBank` vector matching `semantic_tone_features.py`.
pub fn assemble_semantic_tone_187(
    rune_61: &[f32; 61],
    chart: &ChartFeatureInputs<'_>,
) -> [f32; SEMANTIC_TONE_FEATURE_DIM] {
    let mut out = [0.0f32; SEMANTIC_TONE_FEATURE_DIM];

    // [0..61]: Exact Rune 61-D vector
    out[..61].copy_from_slice(rune_61);

    // [61..71]: 10 chart rhythm / HPSS / chroma scalars
    let ep_sum: f64 = chart.energy_p.iter().sum();
    let eh_sum: f64 = chart.energy_h.iter().sum();
    let total_hp = ep_sum + eh_sum + EPS;
    let perc_ratio = ep_sum / total_hp;
    let harm_ratio = eh_sum / total_hp;

    let sl_sum: f64 = chart.share_low.iter().sum();
    let sm_sum: f64 = chart.share_mid.iter().sum();
    let sh_sum: f64 = chart.share_high.iter().sum();
    let p_band_sum = sl_sum + sm_sum + sh_sum + EPS;

    let rune_chroma = &rune_61[10..22];
    let chroma_max_idx = op_max_index(rune_chroma, true) as f64;
    let chroma_sum: f64 = rune_chroma.iter().map(|&v| v as f64).sum();
    let chroma_entropy = if chroma_sum > EPS {
        let h: f64 = rune_chroma
            .iter()
            .map(|&v| {
                let p = (v as f64) / chroma_sum;
                -p * p.max(EPS).ln()
            })
            .sum();
        h / 12.0f64.ln()
    } else {
        0.0
    };

    let chart_scalars: [f32; 10] = [
        chart.bpm as f32,
        chart.bpm_confidence as f32,
        chart.feel_hz as f32,
        perc_ratio as f32,
        harm_ratio as f32,
        (sl_sum / p_band_sum) as f32,
        (sm_sum / p_band_sum) as f32,
        (sh_sum / p_band_sum) as f32,
        chroma_max_idx as f32,
        chroma_entropy as f32,
    ];
    out[61..71].copy_from_slice(&chart_scalars);

    // [71..127]: 8 x 7 = 56 temporal curve summaries
    let curves: [&[f64]; 8] = [
        chart.loudness_db,
        chart.centroid_hz,
        chart.flux,
        chart.onset_strength,
        chart.raw_low,
        chart.raw_mid,
        chart.raw_high,
        chart.raw_harmonic,
    ];
    let mut curve_scratch = Vec::new();
    for (idx, curve) in curves.iter().enumerate() {
        let stats = summarize_curve_with_scratch(curve, &mut curve_scratch);
        let start = 71 + idx * 7;
        out[start..start + 7].copy_from_slice(&stats);
    }

    // [127..175]: 12 coarse chroma mean + 12 std + 12 coarse timbre mean + 12 std
    if !chart.chroma.is_empty() {
        let (c_mean, c_std) = mean_std_12(chart.chroma);
        out[127..139].copy_from_slice(&c_mean);
        out[139..151].copy_from_slice(&c_std);
    }
    if !chart.timbre.is_empty() {
        let (t_mean, t_std) = mean_std_12(chart.timbre);
        out[151..163].copy_from_slice(&t_mean);
        out[163..175].copy_from_slice(&t_std);
    }

    // [175..187]: 12 Semantic Tone operator-chain descriptors
    let onset_f32: Vec<f32> = chart.onset_strength.iter().map(|&v| v as f32).collect();
    let onset_lpf = op_lpf_1(&onset_f32, 0.2);
    let onset_lpf_std = std_f32(&onset_lpf);
    let onset_lpf_p90 = op_quantile_order(&onset_lpf, 0.90);

    let loud_f32: Vec<f32> = chart.loudness_db.iter().map(|&v| v as f32).collect();
    let loud_diff = op_difference(&loud_f32, 1);
    let abs_loud_diff: Vec<f32> = loud_diff.iter().map(|v| v.abs()).collect();
    let loud_diff_p90 = op_quantile_order(&abs_loud_diff, 0.90);
    let loud_diff_mean_abs = mean_f32(&abs_loud_diff);

    let flux_f32: Vec<f32> = chart.flux.iter().map(|&v| v as f32).collect();
    let flux_norm = op_normalize(&flux_f32, NormalizeMode::Max);
    let flux_logaxis = op_log_axis(&flux_norm, 12);

    let mut frame_perc_ratio_sorted: Vec<f64> = chart
        .energy_p
        .iter()
        .zip(chart.energy_h.iter())
        .map(|(&ep, &eh)| ((ep / (ep + eh + EPS)) as f32) as f64)
        .collect();
    frame_perc_ratio_sorted.sort_by(f64::total_cmp);

    let chroma_std_z = op_standardize(rune_chroma);
    let chroma_peakiness = chroma_std_z
        .iter()
        .copied()
        .fold(f32::NEG_INFINITY, f32::max);
    let chroma_peakiness = if chroma_peakiness.is_finite() {
        chroma_peakiness
    } else {
        0.0
    };

    let timbre_delta_norm = if chart.timbre.len() > 1 {
        let sum_norm: f64 = chart
            .timbre
            .windows(2)
            .map(|w| {
                let sq: f64 = w[1]
                    .iter()
                    .zip(w[0].iter())
                    .map(|(&b, &a)| {
                        let d = b - a;
                        d * d
                    })
                    .sum();
                sq.sqrt()
            })
            .sum();
        (sum_norm / ((chart.timbre.len() - 1) as f64)) as f32
    } else {
        0.0
    };

    let op_features: [f32; 12] = [
        onset_lpf_std,
        onset_lpf_p90,
        loud_diff_p90,
        loud_diff_mean_abs,
        mean_f32(&flux_logaxis[0..4]),
        mean_f32(&flux_logaxis[4..8]),
        mean_f32(&flux_logaxis[8..12]),
        quantile_sorted_f64(&frame_perc_ratio_sorted, 0.25) as f32,
        quantile_sorted_f64(&frame_perc_ratio_sorted, 0.75) as f32,
        quantile_sorted_f64(&frame_perc_ratio_sorted, 0.95) as f32,
        chroma_peakiness,
        timbre_delta_norm,
    ];
    out[175..187].copy_from_slice(&op_features);

    out
}

pub fn is_finite_187(vec: &[f32; SEMANTIC_TONE_FEATURE_DIM]) -> bool {
    vec.iter().all(|v| v.is_finite())
}

// ---------------------------------------------------------------------------
// Extended 285-D Pure-DSP Feature Bank v2 (187-D v1 prefix + 98-D MIR delta)
// ---------------------------------------------------------------------------

/// Additional inputs required to assemble the `98-D` Feature Bank v2 delta on top of `187-D`.
///
/// Reuses `chart-analyzer`'s 22,050 Hz PCM, coarse STFT magnitudes (`CN=4096`),
/// and sub-band HPSS energy sums without duplicating any STFT or neural inference.
#[derive(Debug, Clone, Copy)]
pub struct ChartFeatureInputsV2<'a> {
    pub v1: ChartFeatureInputs<'a>,
    /// Mono 22,050 Hz PCM (for peak amplitude and crest factor).
    pub pcm_22k: &'a [f32],
    /// Coarse STFT magnitude frames (`CN=4096`, each row has `2049` bins).
    pub coarse_mag: &'a [&'a [f32]],
    /// Total percussive energy sums in low (`<160 Hz`), mid (`160..4000 Hz`), high (`>=5000 Hz`).
    pub perc_band_sums: [f64; 3],
    /// Total harmonic energy sums in low (`<160 Hz`), mid (`160..4000 Hz`), high (`>=5000 Hz`).
    pub harm_band_sums: [f64; 3],
}

/// Streaming accumulator for `ChartFeatureInputsV2` PCM dynamics and 7-band spectral contrast.
///
/// Accumulates PCM `peak_abs`, `sum_sq`, and `sample_count` in O(1) memory and reduces each
/// 2,049-bin coarse STFT frame immediately to its 7 per-band contrast dB values (`[f64; 7]`),
/// eliminating the ~900+ MB per-hour allocation spike while preserving exact parity with
/// [`assemble_semantic_tone_285`].
#[derive(Debug, Clone, Default)]
pub struct StreamingV2Accumulator {
    peak_abs: f64,
    sum_sq: f64,
    sample_count: u64,
    contrast_frames: Vec<[f64; 7]>,
    scratch: Vec<f64>,
    contrast_invalid: bool,
}

impl StreamingV2Accumulator {
    /// Create an empty streaming accumulator.
    pub fn new() -> Self {
        Self::default()
    }

    /// Accumulate a chunk of mono 22,050 Hz PCM samples.
    pub fn push_pcm_22k(&mut self, samples: &[f32]) {
        for &v in samples {
            let vf = v as f64;
            let abs = vf.abs();
            if abs > self.peak_abs {
                self.peak_abs = abs;
            }
            self.sum_sq += vf * vf;
        }
        self.sample_count = self.sample_count.saturating_add(samples.len() as u64);
    }

    /// Reduce one coarse STFT magnitude frame (`CN=4096`, `2049` bins) into 7-band contrast values.
    pub fn push_coarse_frame(&mut self, frame: &[f32]) {
        if self.contrast_invalid {
            return;
        }
        if self.contrast_frames.is_empty() && frame.len() < 3 {
            self.contrast_invalid = true;
            return;
        }
        if frame.len() < 3 {
            return;
        }
        let bands = compute_spectral_contrast_frame(frame, &mut self.scratch);
        self.contrast_frames.push(bands);
    }

    /// Total number of 22,050 Hz PCM samples accumulated so far.
    pub fn sample_count(&self) -> u64 {
        self.sample_count
    }

    /// Finalize accumulated PCM peak amplitude and RMS.
    pub fn pcm_peak_and_rms(&self) -> (f64, f64) {
        let rms = if self.sample_count == 0 {
            0.0
        } else {
            (self.sum_sq / (self.sample_count as f64)).sqrt()
        };
        (self.peak_abs, rms)
    }

    /// Finalize 14-D spectral contrast summary (`7 mean + 7 std` in dB).
    pub fn spectral_contrast_14(&self) -> [f32; 14] {
        if self.contrast_invalid {
            return [0.0f32; 14];
        }
        finalize_spectral_contrast(&self.contrast_frames)
    }
}

/// Streaming variant of [`ChartFeatureInputsV2`] backed by [`StreamingV2Accumulator`].
#[derive(Debug, Clone, Copy)]
pub struct ChartFeatureInputsV2Streaming<'a> {
    pub v1: ChartFeatureInputs<'a>,
    pub streaming: &'a StreamingV2Accumulator,
    /// Total percussive energy sums in low (`<160 Hz`), mid (`160..4000 Hz`), high (`>=5000 Hz`).
    pub perc_band_sums: [f64; 3],
    /// Total harmonic energy sums in low (`<160 Hz`), mid (`160..4000 Hz`), high (`>=5000 Hz`).
    pub harm_band_sums: [f64; 3],
}

/// Output of `assemble_semantic_tone_285`: exact `285-D` vector + estimated key/mode.
#[derive(Debug, Clone)]
pub struct SemanticToneV2Output {
    pub vector: [f32; SEMANTIC_TONE_V2_FEATURE_DIM],
    /// Estimated pitch class `0..11` (`C..B`).
    pub estimated_key_index: usize,
    /// `"major"` or `"minor"`.
    pub estimated_mode: &'static str,
}

fn assemble_semantic_tone_285_inner(
    rune_61: &[f32; 61],
    v1: &ChartFeatureInputs<'_>,
    contrast_14: [f32; 14],
    perc_band_sums: [f64; 3],
    harm_band_sums: [f64; 3],
    peak_abs: f64,
    rms_val: f64,
) -> SemanticToneV2Output {
    let mut out = [0.0f32; SEMANTIC_TONE_V2_FEATURE_DIM];

    // [0..187]: Exact v1 187-D prefix
    let v1_vec = assemble_semantic_tone_187(rune_61, v1);
    out[..187].copy_from_slice(&v1_vec);

    // [187..201]: 7-band Spectral Contrast (7 mean + 7 std in dB = 14 dims)
    out[187..201].copy_from_slice(&contrast_14);

    // [201..207]: Sub-band HPSS Energy Ratios (6 dims)
    let hpss_6 = compute_subband_hpss_ratios(perc_band_sums, harm_band_sums);
    out[201..207].copy_from_slice(&hpss_6);

    // [207..223]: Krumhansl-Schmuckler 24 Key Profile (4) + 6-D Tonnetz mean/std (12) = 16 dims
    let (key_tonnetz_16, key_idx, mode) = compute_key_and_tonnetz(v1.chroma);
    out[207..223].copy_from_slice(&key_tonnetz_16);

    // [223..271]: Delta & Delta-Delta Coarse Timbre (36) + Chroma Velocity (12) = 48 dims
    let deltas_48 = compute_temporal_deltas(v1.timbre, v1.chroma);
    out[223..271].copy_from_slice(&deltas_48);

    // [271..277]: Dynamic Range / Crest Factor / Loudness Range p95-p10 (6 dims)
    let dyn_6 = compute_dynamics_from_stats(peak_abs, rms_val, v1.loudness_db, v1.onset_strength);
    out[271..277].copy_from_slice(&dyn_6);

    // [277..285]: Modulation Spectrum Envelope (8 log-spaced bins in 0.5..12.0 Hz)
    let mod_8 = compute_modulation_envelope(v1.flux);
    out[277..285].copy_from_slice(&mod_8);

    SemanticToneV2Output {
        vector: out,
        estimated_key_index: key_idx,
        estimated_mode: mode,
    }
}

/// Assemble the exact `285-D` pure-DSP Feature Bank v2 matching `semantic_tone_features_v2.py` 1:1.
pub fn assemble_semantic_tone_285(
    rune_61: &[f32; 61],
    inputs: &ChartFeatureInputsV2<'_>,
) -> SemanticToneV2Output {
    let contrast_14 = compute_spectral_contrast(inputs.coarse_mag);
    let peak_abs = inputs
        .pcm_22k
        .iter()
        .map(|v| v.abs() as f64)
        .fold(0.0f64, f64::max);
    let rms_val = if inputs.pcm_22k.is_empty() {
        0.0
    } else {
        (inputs
            .pcm_22k
            .iter()
            .map(|&v| (v as f64) * (v as f64))
            .sum::<f64>()
            / (inputs.pcm_22k.len() as f64))
            .sqrt()
    };
    assemble_semantic_tone_285_inner(
        rune_61,
        &inputs.v1,
        contrast_14,
        inputs.perc_band_sums,
        inputs.harm_band_sums,
        peak_abs,
        rms_val,
    )
}

/// Assemble the exact `285-D` pure-DSP Feature Bank v2 from a [`StreamingV2Accumulator`].
pub fn assemble_semantic_tone_285_streaming(
    rune_61: &[f32; 61],
    inputs: &ChartFeatureInputsV2Streaming<'_>,
) -> SemanticToneV2Output {
    let contrast_14 = inputs.streaming.spectral_contrast_14();
    let (peak_abs, rms_val) = inputs.streaming.pcm_peak_and_rms();
    assemble_semantic_tone_285_inner(
        rune_61,
        &inputs.v1,
        contrast_14,
        inputs.perc_band_sums,
        inputs.harm_band_sums,
        peak_abs,
        rms_val,
    )
}

pub fn is_finite_285(vec: &[f32; SEMANTIC_TONE_V2_FEATURE_DIM]) -> bool {
    vec.iter().all(|v| v.is_finite())
}

fn hz_bin_cn(freq_hz: f64) -> usize {
    // Round-half-to-even matching Python's `round(freq * CN / SR)`
    let x = freq_hz * (CHART_CN as f64) / CHART_SR;
    let floored = x.floor();
    let frac = x - floored;
    if frac < 0.5 {
        floored as usize
    } else if frac > 0.5 {
        (floored + 1.0) as usize
    } else if (floored as i64) % 2 == 0 {
        floored as usize
    } else {
        (floored + 1.0) as usize
    }
}

fn compute_spectral_contrast_frame(frame: &[f32], scratch: &mut Vec<f64>) -> [f64; 7] {
    let n_bins = frame.len();
    let mut bands = [0.0f64; 7];
    for (b, slot) in bands.iter_mut().enumerate() {
        let lo = hz_bin_cn(CONTRAST_EDGES_HZ[b]).clamp(1, n_bins - 2);
        let hi = hz_bin_cn(CONTRAST_EDGES_HZ[b + 1]).clamp(lo + 2, n_bins);
        let width = hi - lo;
        let k = ((0.2 * (width as f64)).ceil() as usize).max(1);

        scratch.clear();
        scratch.reserve(width.saturating_sub(scratch.capacity()));
        for &v in &frame[lo..hi] {
            scratch.push(v as f64);
        }
        scratch.select_nth_unstable_by(k - 1, f64::total_cmp);
        let valley: f64 = scratch[..k].iter().sum::<f64>() / (k as f64);
        scratch[k..].select_nth_unstable_by(width - 2 * k, f64::total_cmp);
        let peak: f64 = scratch[width - k..].iter().sum::<f64>() / (k as f64);
        *slot = 20.0 * ((peak + 1e-6) / (valley + 1e-6)).log10();
    }
    bands
}

fn finalize_spectral_contrast(frames: &[[f64; 7]]) -> [f32; 14] {
    let mut out = [0.0f32; 14];
    if frames.is_empty() {
        return out;
    }
    let n_frames = frames.len() as f64;
    for b in 0..7 {
        let mean = frames.iter().map(|f| f[b]).sum::<f64>() / n_frames;
        let var = frames
            .iter()
            .map(|f| {
                let d = f[b] - mean;
                d * d
            })
            .sum::<f64>()
            / n_frames;
        out[b] = mean as f32;
        out[7 + b] = var.sqrt() as f32;
    }
    out
}

fn compute_spectral_contrast(coarse_mag: &[&[f32]]) -> [f32; 14] {
    if coarse_mag.is_empty() || coarse_mag[0].len() < 3 {
        return [0.0f32; 14];
    }
    let mut scratch = Vec::new();
    let mut frames = Vec::with_capacity(coarse_mag.len());
    for frame in coarse_mag {
        frames.push(compute_spectral_contrast_frame(frame, &mut scratch));
    }
    finalize_spectral_contrast(&frames)
}

fn compute_subband_hpss_ratios(perc: [f64; 3], harm: [f64; 3]) -> [f32; 6] {
    let h_tot = harm[0] + harm[1] + harm[2] + EPS;
    [
        (perc[0] / (perc[0] + harm[0] + EPS)) as f32,
        (perc[1] / (perc[1] + harm[1] + EPS)) as f32,
        (perc[2] / (perc[2] + harm[2] + EPS)) as f32,
        (harm[0] / h_tot) as f32,
        (harm[1] / h_tot) as f32,
        (harm[2] / h_tot) as f32,
    ]
}

fn pearson_12(a: &[f64; 12], b: &[f64; 12]) -> f64 {
    let ma = a.iter().sum::<f64>() / 12.0;
    let mb = b.iter().sum::<f64>() / 12.0;
    let mut dot = 0.0f64;
    let mut na = 0.0f64;
    let mut nb = 0.0f64;
    for i in 0..12 {
        let da = a[i] - ma;
        let db = b[i] - mb;
        dot += da * db;
        na += da * da;
        nb += db * db;
    }
    let denom = na.sqrt() * nb.sqrt();
    if denom <= EPS { 0.0 } else { dot / denom }
}

/// Estimate musical key pitch class (`0..12`) and mode (`"major"` / `"minor"`) from a
/// 12-bin chroma summary using Krumhansl-Schmuckler correlation.
pub fn estimate_key_from_chroma(chroma: &[f32; 12]) -> (usize, &'static str) {
    let mean_chroma: [f64; 12] = std::array::from_fn(|i| {
        let v = chroma[i] as f64;
        if v.is_finite() { v } else { 0.0 }
    });
    let mut best_maj_idx = 0usize;
    let mut best_min_idx = 0usize;
    let mut best_maj = f64::NEG_INFINITY;
    let mut best_min = f64::NEG_INFINITY;
    for shift in 0..12 {
        let mut rolled_maj = [0.0f64; 12];
        let mut rolled_min = [0.0f64; 12];
        for i in 0..12 {
            let src = (i + 12 - shift) % 12;
            rolled_maj[i] = KS_MAJOR[src];
            rolled_min[i] = KS_MINOR[src];
        }
        let maj = pearson_12(&mean_chroma, &rolled_maj);
        let min = pearson_12(&mean_chroma, &rolled_min);
        if maj > best_maj {
            best_maj = maj;
            best_maj_idx = shift;
        }
        if min > best_min {
            best_min = min;
            best_min_idx = shift;
        }
    }
    if best_maj >= best_min {
        (best_maj_idx, "major")
    } else {
        (best_min_idx, "minor")
    }
}

fn compute_key_and_tonnetz(coarse_chroma: &[[f64; 12]]) -> ([f32; 16], usize, &'static str) {
    let mut out = [0.0f32; 16];
    if coarse_chroma.is_empty() {
        return (out, 0, "major");
    }
    let n = coarse_chroma.len() as f64;
    let mut mean_chroma = [0.0f64; 12];
    for row in coarse_chroma {
        for j in 0..12 {
            mean_chroma[j] += row[j];
        }
    }
    for v in &mut mean_chroma {
        *v /= n;
    }

    let mut maj_corrs = [0.0f64; 12];
    let mut min_corrs = [0.0f64; 12];
    for shift in 0..12 {
        let mut rolled_maj = [0.0f64; 12];
        let mut rolled_min = [0.0f64; 12];
        for i in 0..12 {
            let src = (i + 12 - shift) % 12;
            rolled_maj[i] = KS_MAJOR[src];
            rolled_min[i] = KS_MINOR[src];
        }
        maj_corrs[shift] = pearson_12(&mean_chroma, &rolled_maj);
        min_corrs[shift] = pearson_12(&mean_chroma, &rolled_min);
    }

    let mut best_maj_idx = 0usize;
    let mut best_min_idx = 0usize;
    for i in 1..12 {
        if maj_corrs[i] > maj_corrs[best_maj_idx] {
            best_maj_idx = i;
        }
        if min_corrs[i] > min_corrs[best_min_idx] {
            best_min_idx = i;
        }
    }
    let best_maj = maj_corrs[best_maj_idx];
    let best_min = min_corrs[best_min_idx];
    let margin = best_maj - best_min;

    let mut all24 = [0.0f64; 24];
    all24[..12].copy_from_slice(&maj_corrs);
    all24[12..].copy_from_slice(&min_corrs);
    all24.sort_by(|a, b| a.total_cmp(b));
    let clarity = all24[23] - all24[22];

    let (key_idx, mode) = if best_maj >= best_min {
        (best_maj_idx, "major")
    } else {
        (best_min_idx, "minor")
    };

    // Harte et al. (2006) 6-D Tonnetz projection on L1-normalized chroma frames
    let pi = PI;
    let tonnetz_mat: [[f64; 12]; 6] = [
        std::array::from_fn(|pc| ((pc as f64) * 7.0 * pi / 6.0).sin()),
        std::array::from_fn(|pc| ((pc as f64) * 7.0 * pi / 6.0).cos()),
        std::array::from_fn(|pc| ((pc as f64) * 3.0 * pi / 2.0).sin()),
        std::array::from_fn(|pc| ((pc as f64) * 3.0 * pi / 2.0).cos()),
        std::array::from_fn(|pc| 0.5 * ((pc as f64) * 2.0 * pi / 3.0).sin()),
        std::array::from_fn(|pc| 0.5 * ((pc as f64) * 2.0 * pi / 3.0).cos()),
    ];

    let mut t_frames: Vec<[f64; 6]> = Vec::with_capacity(coarse_chroma.len());
    let mut t_mean = [0.0f64; 6];
    for row in coarse_chroma {
        let r_sum = row.iter().sum::<f64>() + EPS;
        let mut t = [0.0f64; 6];
        for d in 0..6 {
            let mut acc = 0.0f64;
            for pc in 0..12 {
                acc += (row[pc] / r_sum) * tonnetz_mat[d][pc];
            }
            t[d] = acc;
            t_mean[d] += acc;
        }
        t_frames.push(t);
    }
    for m in &mut t_mean {
        *m /= n;
    }
    let mut t_var = [0.0f64; 6];
    for t in &t_frames {
        for d in 0..6 {
            let diff = t[d] - t_mean[d];
            t_var[d] += diff * diff;
        }
    }

    out[0] = best_maj as f32;
    out[1] = best_min as f32;
    out[2] = margin as f32;
    out[3] = clarity as f32;
    for d in 0..6 {
        out[4 + d] = t_mean[d] as f32;
        out[10 + d] = (t_var[d] / n).sqrt() as f32;
    }
    (out, key_idx, mode)
}

fn compute_temporal_deltas(coarse_timbre: &[[f64; 12]], coarse_chroma: &[[f64; 12]]) -> [f32; 48] {
    let mut out = [0.0f32; 48];
    if coarse_timbre.len() > 1 {
        let m = (coarse_timbre.len() - 1) as f64;
        let mut dt_mean = [0.0f64; 12];
        let mut dt_abs = [0.0f64; 12];
        for w in coarse_timbre.windows(2) {
            for j in 0..12 {
                let d = w[1][j] - w[0][j];
                dt_mean[j] += d;
                dt_abs[j] += d.abs();
            }
        }
        for j in 0..12 {
            dt_mean[j] /= m;
            out[j] = (dt_abs[j] / m) as f32;
        }
        let mut dt_var = [0.0f64; 12];
        for w in coarse_timbre.windows(2) {
            for j in 0..12 {
                let d = (w[1][j] - w[0][j]) - dt_mean[j];
                dt_var[j] += d * d;
            }
        }
        for j in 0..12 {
            out[12 + j] = (dt_var[j] / m).sqrt() as f32;
        }
    }

    if coarse_timbre.len() > 2 {
        let m2 = (coarse_timbre.len() - 2) as f64;
        let mut dt2_abs = [0.0f64; 12];
        for w in coarse_timbre.windows(3) {
            for j in 0..12 {
                let d2 = w[2][j] - 2.0 * w[1][j] + w[0][j];
                dt2_abs[j] += d2.abs();
            }
        }
        for j in 0..12 {
            out[24 + j] = (dt2_abs[j] / m2) as f32;
        }
    }

    if coarse_chroma.len() > 1 {
        let mc = (coarse_chroma.len() - 1) as f64;
        let mut dc_abs = [0.0f64; 12];
        for w in coarse_chroma.windows(2) {
            for j in 0..12 {
                dc_abs[j] += (w[1][j] - w[0][j]).abs();
            }
        }
        for j in 0..12 {
            out[36 + j] = (dc_abs[j] / mc) as f32;
        }
    }
    out
}

fn compute_dynamics_from_stats(
    peak_abs: f64,
    rms_val: f64,
    loudness_db: &[f64],
    onset_strength: &[f64],
) -> [f32; 6] {
    let crest_db = 20.0 * ((peak_abs + 1e-6) / (rms_val + 1e-6)).log10();

    let (lra, l_skew, silence_ratio) = if loudness_db.is_empty() {
        (0.0, 0.0, 0.0)
    } else {
        let mut sorted = loudness_db.to_vec();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let p10 = quantile_sorted_f64(&sorted, 0.10);
        let p95 = quantile_sorted_f64(&sorted, 0.95);
        let lra = p95 - p10;

        let n = loudness_db.len() as f64;
        let l_mean = loudness_db.iter().sum::<f64>() / n;
        let l_var = loudness_db
            .iter()
            .map(|&v| {
                let d = v - l_mean;
                d * d
            })
            .sum::<f64>()
            / n;
        let l_std = l_var.sqrt();
        let l_skew = if l_std > EPS {
            loudness_db
                .iter()
                .map(|&v| ((v - l_mean) / l_std).powi(3))
                .sum::<f64>()
                / n
        } else {
            0.0
        };
        let l_max = sorted[sorted.len() - 1];
        let sil_count = loudness_db.iter().filter(|&&v| v < (l_max - 30.0)).count();
        (lra, l_skew, (sil_count as f64) / n)
    };

    let odf_crest = if onset_strength.is_empty() {
        0.0
    } else {
        let odf_max = onset_strength
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max);
        let odf_mean = onset_strength.iter().sum::<f64>() / (onset_strength.len() as f64);
        odf_max / (odf_mean + EPS)
    };

    [
        peak_abs as f32,
        crest_db as f32,
        lra as f32,
        l_skew as f32,
        silence_ratio as f32,
        odf_crest as f32,
    ]
}

/// In-place radix-2 Cooley-Tukey FFT (`buf.len()` must be a power of two).
fn fft_radix2(buf: &mut [(f64, f64)], inverse: bool) {
    let n = buf.len();
    debug_assert!(n.is_power_of_two());
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while (j & bit) != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            buf.swap(i, j);
        }
    }

    let sign = if inverse { 1.0 } else { -1.0 };
    let mut twiddles = Vec::with_capacity(n >> 1);
    let mut len = 2usize;
    while len <= n {
        let half = len >> 1;
        let step = sign * 2.0 * PI / (len as f64);
        twiddles.clear();
        for k in 0..half {
            let (s, c) = (step * (k as f64)).sin_cos();
            twiddles.push((c, s));
        }
        for chunk in buf.chunks_exact_mut(len) {
            let (left, right) = chunk.split_at_mut(half);
            for k in 0..half {
                let (wr, wi) = twiddles[k];
                let (ur, ui) = left[k];
                let (vr, vi) = right[k];
                let tr = vr * wr - vi * wi;
                let ti = vr * wi + vi * wr;
                left[k] = (ur + tr, ui + ti);
                right[k] = (ur - tr, ui - ti);
            }
        }
        len <<= 1;
    }

    if inverse {
        let inv_n = 1.0 / (n as f64);
        for (re, im) in buf.iter_mut() {
            *re *= inv_n;
            *im *= inv_n;
        }
    }
}

/// Exact-length `n` real-input DFT via Bluestein's chirp-z algorithm in `O(n log n)`.
fn dft_real_exact(input: &[f64]) -> Vec<(f64, f64)> {
    let n = input.len();
    if n == 0 {
        return Vec::new();
    }
    if n.is_power_of_two() {
        let mut buf: Vec<(f64, f64)> = input.iter().map(|&x| (x, 0.0)).collect();
        fft_radix2(&mut buf, false);
        return buf;
    }

    let m = (2 * n - 1).next_power_of_two();
    let n2 = 2 * (n as u64);
    let nf = n as f64;
    let mut chirp = Vec::with_capacity(n);
    for t in 0..n {
        let sq = ((t as u64) * (t as u64)) % n2;
        let (s, c) = (PI * (sq as f64) / nf).sin_cos();
        chirp.push((c, -s));
    }

    let mut a = vec![(0.0f64, 0.0f64); m];
    let mut b = vec![(0.0f64, 0.0f64); m];
    for t in 0..n {
        let (cr, ci) = chirp[t];
        a[t] = (input[t] * cr, input[t] * ci);
    }
    b[0] = (1.0, 0.0);
    for t in 1..n {
        let conj = (chirp[t].0, -chirp[t].1);
        b[t] = conj;
        b[m - t] = conj;
    }

    fft_radix2(&mut a, false);
    fft_radix2(&mut b, false);
    for (av, bv) in a.iter_mut().zip(&b) {
        let (ar, ai) = *av;
        let (br, bi) = *bv;
        *av = (ar * br - ai * bi, ar * bi + ai * br);
    }
    fft_radix2(&mut a, true);

    let mut out = Vec::with_capacity(n);
    for k in 0..n {
        let (cr, ci) = chirp[k];
        let (ar, ai) = a[k];
        out.push((ar * cr - ai * ci, ar * ci + ai * cr));
    }
    out
}

fn compute_modulation_envelope(flux: &[f64]) -> [f32; 8] {
    let mut out = [0.0f32; 8];
    let n = flux.len();
    if n < 8 {
        return out;
    }
    let nf = n as f64;
    let mean = flux.iter().sum::<f64>() / nf;
    let two_pi = 2.0 * PI;

    // Periodic Hann window matching `periodic_hann(n)`
    let windowed: Vec<f64> = flux
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            let w = 0.5 - 0.5 * (two_pi * (i as f64) / nf).cos();
            (v - mean) * w
        })
        .collect();

    // 8 log-spaced edges in [0.5, 12.0] Hz
    let mut edges = [0.0f64; 9];
    for (b, edge) in edges.iter_mut().enumerate() {
        *edge = 0.5 * (24.0f64).powf((b as f64) / 8.0);
    }

    let df = CHART_FPS / nf;
    let k_lo = (0.5 / df).floor().max(1.0) as usize;
    let k_hi = (12.0 / df).ceil().min((n / 2) as f64) as usize;

    // Exact-length n DFT via O(n log n) Bluestein chirp-z FFT — preserves 1:1 numerical parity
    // with offline 285-D training feature extraction.
    let spectrum = dft_real_exact(&windowed);

    let mut bins = [0.0f64; 8];
    for (k, &(re, im)) in spectrum.iter().enumerate().take(k_hi + 1).skip(k_lo) {
        let freq = (k as f64) * df;
        if freq < 0.5 || freq >= 12.0 {
            continue;
        }
        let power = re * re + im * im;
        for b in 0..8 {
            if freq >= edges[b] && freq < edges[b + 1] {
                bins[b] += power;
                break;
            }
        }
    }

    let total: f64 = bins.iter().sum();
    if total > EPS {
        for b in 0..8 {
            out[b] = (bins[b] / total) as f32;
        }
    }
    out
}

fn mean_std_12(rows: &[[f64; 12]]) -> ([f32; 12], [f32; 12]) {
    let n = rows.len() as f64;
    let mut mean = [0.0f64; 12];
    for r in rows {
        for j in 0..12 {
            mean[j] += r[j];
        }
    }
    for m in &mut mean {
        *m /= n;
    }
    let mut var = [0.0f64; 12];
    for r in rows {
        for j in 0..12 {
            let d = r[j] - mean[j];
            var[j] += d * d;
        }
    }
    let mut m32 = [0.0f32; 12];
    let mut s32 = [0.0f32; 12];
    for j in 0..12 {
        m32[j] = mean[j] as f32;
        s32[j] = (var[j] / n).sqrt() as f32;
    }
    (m32, s32)
}

fn mean_f32(x: &[f32]) -> f32 {
    if x.is_empty() {
        return 0.0;
    }
    (x.iter().map(|&v| v as f64).sum::<f64>() / (x.len() as f64)) as f32
}

fn std_f32(x: &[f32]) -> f32 {
    if x.is_empty() {
        return 0.0;
    }
    let n = x.len() as f64;
    let m = x.iter().map(|&v| v as f64).sum::<f64>() / n;
    let v = x
        .iter()
        .map(|&val| {
            let d = (val as f64) - m;
            d * d
        })
        .sum::<f64>()
        / n;
    v.sqrt() as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operator_primitives_match_python_reference() {
        let x = [1.0f32, 2.0, 5.0, 3.0, 4.0];
        let norm = op_normalize(&x, NormalizeMode::Max);
        assert!((norm[2] - 1.0).abs() < 1e-6);

        let z = op_standardize(&x);
        assert!(mean_f32(&z).abs() < 1e-5);
        assert!((std_f32(&z) - 1.0).abs() < 1e-5);

        let lpf = op_lpf_1(&[0.0, 1.0, 1.0, 1.0], 0.5);
        assert!((lpf[0] - 0.0).abs() < 1e-6);
        assert!((lpf[1] - 0.5).abs() < 1e-6);
        assert!((lpf[2] - 0.75).abs() < 1e-6);
        assert!((lpf[3] - 0.875).abs() < 1e-6);

        let la = op_log_axis(
            &(0..32)
                .map(|i| i as f32 * (10.0 / 31.0))
                .collect::<Vec<_>>(),
            8,
        );
        assert_eq!(la.len(), 8);
        assert!(la[0].abs() < 1e-5);
        assert!((la[7] - 10.0).abs() < 1e-5);

        assert!((op_max_index(&x, true) - 0.5).abs() < 1e-6);
        assert!((op_max_index(&x, false) - 2.0).abs() < 1e-6);
        assert_eq!(op_difference(&x, 1), vec![1.0, 3.0, -2.0, 1.0]);
        assert!((op_quantile_order(&x, 0.5) - 3.0).abs() < 1e-6);
    }

    #[test]
    fn assemble_187_is_finite_and_preserves_rune_61_prefix() {
        let mut rune_61 = [0.0f32; 61];
        for (i, slot) in rune_61.iter_mut().enumerate() {
            *slot = (i as f32) * 0.01;
        }
        let curve = [1.0, 2.0, 3.0, 4.0, 5.0];
        let chroma = [[0.25; 12]; 4];
        let timbre = [[0.5; 12]; 4];
        let chart = ChartFeatureInputs {
            bpm: 124.0,
            bpm_confidence: 0.9,
            feel_hz: 5.2,
            energy_p: &curve,
            energy_h: &curve,
            share_low: &curve,
            share_mid: &curve,
            share_high: &curve,
            loudness_db: &[-20.0, -18.0, -16.0, -19.0, -17.0],
            centroid_hz: &[1200.0, 1400.0, 1600.0, 1500.0, 1300.0],
            flux: &curve,
            onset_strength: &curve,
            raw_low: &curve,
            raw_mid: &curve,
            raw_high: &curve,
            raw_harmonic: &curve,
            chroma: &chroma,
            timbre: &timbre,
        };
        let vec187 = assemble_semantic_tone_187(&rune_61, &chart);
        assert!(is_finite_187(&vec187));
        assert_eq!(&vec187[..61], &rune_61[..]);
        assert!((vec187[61] - 124.0).abs() < 1e-5);

        // Also test 285-D v2 assembly preserves exact 187-D prefix and produces finite key/contrast/mod
        let coarse_row = vec![0.1f32; 2049];
        let coarse_refs: Vec<&[f32]> = vec![&coarse_row[..]; 4];
        let pcm = vec![0.25f32; 22050];
        let v2_in = ChartFeatureInputsV2 {
            v1: chart,
            pcm_22k: &pcm,
            coarse_mag: &coarse_refs,
            perc_band_sums: [10.0, 20.0, 5.0],
            harm_band_sums: [30.0, 40.0, 15.0],
        };
        let v2_out = assemble_semantic_tone_285(&rune_61, &v2_in);
        assert!(is_finite_285(&v2_out.vector));
        assert_eq!(&v2_out.vector[..187], &vec187[..]);
        assert!(v2_out.estimated_key_index < 12);
        assert!(v2_out.estimated_mode == "major" || v2_out.estimated_mode == "minor");
    }

    #[test]
    fn streaming_285_matches_batch_assemble_within_1e_6() {
        let rune_61: [f32; 61] = std::array::from_fn(|i| ((i as f32) * 0.13).sin());
        let curve: Vec<f64> = (0..32)
            .map(|i| 1.0 + 0.5 * ((i as f64) * 0.27).sin() + 0.2 * ((i as f64) * 0.11).cos())
            .collect();
        let loudness: Vec<f64> = (0..32)
            .map(|i| -24.0 + 8.0 * ((i as f64) * 0.19).sin())
            .collect();
        let centroid: Vec<f64> = (0..32)
            .map(|i| 900.0 + 400.0 * ((i as f64) * 0.31).cos())
            .collect();
        let chroma: Vec<[f64; 12]> = (0..16)
            .map(|t| std::array::from_fn(|c| 0.1 + 0.4 * ((t + c) as f64 * 0.37).sin().abs()))
            .collect();
        let timbre: Vec<[f64; 12]> = (0..16)
            .map(|t| std::array::from_fn(|c| ((t * 3 + c) as f64 * 0.23).cos()))
            .collect();

        let chart = ChartFeatureInputs {
            bpm: 118.5,
            bpm_confidence: 0.87,
            feel_hz: 4.9,
            energy_p: &curve,
            energy_h: &curve,
            share_low: &curve,
            share_mid: &curve,
            share_high: &curve,
            loudness_db: &loudness,
            centroid_hz: &centroid,
            flux: &curve,
            onset_strength: &curve,
            raw_low: &curve,
            raw_mid: &curve,
            raw_high: &curve,
            raw_harmonic: &curve,
            chroma: &chroma,
            timbre: &timbre,
        };

        let coarse_owned: Vec<Vec<f32>> = (0..12)
            .map(|f| {
                (0..2049)
                    .map(|b| {
                        let x = (f * 37 + b) as f32 * 0.017;
                        (x.sin().abs() + 0.05) * (1.0 + (b % 13) as f32 * 0.1)
                    })
                    .collect()
            })
            .collect();
        let coarse_refs: Vec<&[f32]> = coarse_owned.iter().map(Vec::as_slice).collect();
        let pcm: Vec<f32> = (0..44_100)
            .map(|i| 0.72 * ((i as f32) * 0.031).sin() + 0.18 * ((i as f32) * 0.113).cos())
            .collect();

        let batch_out = assemble_semantic_tone_285(
            &rune_61,
            &ChartFeatureInputsV2 {
                v1: chart,
                pcm_22k: &pcm,
                coarse_mag: &coarse_refs,
                perc_band_sums: [12.5, 25.0, 8.25],
                harm_band_sums: [31.0, 42.5, 14.75],
            },
        );

        let mut acc = StreamingV2Accumulator::new();
        for chunk in pcm.chunks(4096) {
            acc.push_pcm_22k(chunk);
        }
        for frame in &coarse_owned {
            acc.push_coarse_frame(frame);
        }
        assert_eq!(acc.sample_count(), pcm.len() as u64);

        let stream_out = assemble_semantic_tone_285_streaming(
            &rune_61,
            &ChartFeatureInputsV2Streaming {
                v1: chart,
                streaming: &acc,
                perc_band_sums: [12.5, 25.0, 8.25],
                harm_band_sums: [31.0, 42.5, 14.75],
            },
        );

        assert_eq!(
            stream_out.estimated_key_index,
            batch_out.estimated_key_index
        );
        assert_eq!(stream_out.estimated_mode, batch_out.estimated_mode);
        let max_diff = stream_out
            .vector
            .iter()
            .zip(batch_out.vector.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_diff < 1e-6,
            "streaming 285-D diverged from batch by {max_diff:e}"
        );
    }

    #[test]
    fn estimate_key_from_chroma_is_deterministic_on_zero_and_nan_inputs() {
        assert_eq!(estimate_key_from_chroma(&[0.0f32; 12]), (0, "major"));
        assert_eq!(estimate_key_from_chroma(&[f32::NAN; 12]), (0, "major"));

        let mut mixed = [0.0f32; 12];
        mixed[0] = f32::NAN;
        mixed[5] = f32::INFINITY;
        mixed[9] = f32::NEG_INFINITY;
        assert_eq!(estimate_key_from_chroma(&mixed), (0, "major"));
    }

    #[test]
    fn dft_real_exact_matches_naive_dft_for_even_and_odd_lengths() {
        for n in [64usize, 73, 100, 127, 250, 313] {
            let input: Vec<f64> = (0..n)
                .map(|i| {
                    let x = i as f64;
                    (0.17 * x).sin() + 0.5 * (0.41 * x + 0.3).cos() - 0.25 * (0.03 * x)
                })
                .collect();
            let got = dft_real_exact(&input);
            assert_eq!(got.len(), n);

            let nf = n as f64;
            let two_pi = 2.0 * PI;
            let mut max_err = 0.0f64;
            for (k, &(gr, gi)) in got.iter().enumerate().take(n / 2 + 1) {
                let angle_step = two_pi * (k as f64) / nf;
                let mut re = 0.0f64;
                let mut im = 0.0f64;
                for (t, &x) in input.iter().enumerate() {
                    let theta = angle_step * (t as f64);
                    re += x * theta.cos();
                    im -= x * theta.sin();
                }
                max_err = max_err.max((gr - re).abs()).max((gi - im).abs());
            }
            assert!(
                max_err < 1e-11,
                "n={n}: Bluestein DFT diverged from naive DFT by {max_err:e}"
            );
        }
    }

    #[test]
    fn summarize_curve_with_scratch_matches_summarize_curve() {
        let mut scratch = Vec::new();
        let curves: [&[f64]; 4] = [
            &[],
            &[42.5],
            &[3.0, 1.0, 4.0, 1.0, 5.0, 9.0, 2.0],
            &[-12.5, -3.25, 0.0, 7.75, 2.5, -1.0, 100.0, 50.0, -25.0],
        ];
        for curve in curves {
            let expected = summarize_curve(curve);
            let actual = summarize_curve_with_scratch(curve, &mut scratch);
            assert_eq!(actual, expected);
        }
    }
}
