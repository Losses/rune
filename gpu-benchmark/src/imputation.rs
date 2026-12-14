//! MIDAS2 multiple imputation pipeline, log-z standardization, and 5-fold CV evaluation.

use std::collections::{BTreeMap, HashSet};

use anyhow::{Context, Result, bail};
use midas2::{Column, DataFrame, Dataset, FitOptions, Midas, MidasConfig, TransformOptions};
use rand::SeedableRng;
use rand::rngs::StdRng;
use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};

use crate::features::{GeekbenchBridge, PciArchIndex, collect_gb_scores_for_row, extract_features};
use crate::gbdt::{GbdtConfig, GbdtLoss, QuantileGbdtEnsemble};
use crate::matching::{CanonicalGpuRecord, Vendor, median};

const DEFAULT_MIN_TEST_COUNT: usize = 50;
const DETECT_GPU_TIERS: [f64; 4] = [0.0, 15.0, 30.0, 60.0];
const REF_1080P_PIXELS: f64 = 1920.0 * 1080.0;
const MIN_NEAR_1080P_PIXELS: f64 = 1_650_000.0;
const MAX_NEAR_1080P_PIXELS: f64 = 2_500_000.0;
const MAX_UNCAPPED_FPS: f64 = 58.0;
const MIN_CALIBRATOR_BUCKET_SAMPLES: usize = 15;
const CALIBRATOR_SHRINKAGE_PRIOR: f64 = 25.0;
const MIN_SAMPLE_WEIGHT: f64 = 0.75;
const MAX_SAMPLE_WEIGHT: f64 = 2.25;
const TIER_WEIGHT_EXPONENT: f64 = 0.35;
/// Blend weight for GBDT in the v2 MIDAS2 + GBDT log-FPS ensemble (tuned via 5-fold CV).
pub const DEFAULT_GBDT_ENSEMBLE_WEIGHT: f64 = 0.65;

/// Monotonic piecewise-linear calibration curve in `ln(FPS)` space fitted via Pool Adjacent
/// Violators (PAV) isotonic regression, with unit-slope boundary extrapolation so higher raw
/// predictions never map to lower calibrated predictions.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MonotonicLogCurve {
    /// Strictly increasing `(x_log_pred, y_log_actual)` knots with non-decreasing `y`.
    pub knots: Vec<(f64, f64)>,
    /// Number of training observations used to fit this curve (for hierarchical shrinkage).
    #[serde(default)]
    pub sample_count: usize,
}

impl MonotonicLogCurve {
    /// Fits a smooth monotonic non-decreasing curve from `(x_log_pred, y_log_actual)` pairs
    /// using quantile-binned Pool Adjacent Violators (PAV) isotonic regression.
    pub fn fit(pairs: &[(f64, f64)]) -> Self {
        let mut pts: Vec<(f64, f64)> = pairs
            .iter()
            .copied()
            .filter(|&(x, y)| x.is_finite() && y.is_finite())
            .collect();
        if pts.is_empty() {
            return Self::default();
        }
        pts.sort_by(|a, b| a.0.total_cmp(&b.0));

        // Coarsen into equal-count quantile bins (~12+ samples per bin, up to 8 bins) before
        // PAV to eliminate high-variance step-function overfitting on small vendor buckets.
        let n_pts = pts.len();
        let num_bins = if n_pts <= 4 {
            1
        } else {
            (n_pts / 12).clamp(2, 8)
        };
        let mut blocks: Vec<(f64, f64, usize)> = Vec::with_capacity(num_bins);
        for b in 0..num_bins {
            let start = b * n_pts / num_bins;
            let end = (b + 1) * n_pts / num_bins;
            if start >= end {
                continue;
            }
            let slice = &pts[start..end];
            let sx: f64 = slice.iter().map(|&(x, _)| x).sum();
            let sy: f64 = slice.iter().map(|&(_, y)| y).sum();
            blocks.push((sx, sy, slice.len()));

            while blocks.len() >= 2 {
                let n = blocks.len();
                let prev_y = blocks[n - 2].1 / blocks[n - 2].2 as f64;
                let curr_y = blocks[n - 1].1 / blocks[n - 1].2 as f64;
                if prev_y > curr_y {
                    let last = blocks.pop().unwrap();
                    let prev = blocks.last_mut().unwrap();
                    prev.0 += last.0;
                    prev.1 += last.1;
                    prev.2 += last.2;
                } else {
                    break;
                }
            }
        }

        let mut knots: Vec<(f64, f64)> = Vec::with_capacity(blocks.len());
        for (sx, sy, cnt) in blocks {
            let xm = sx / cnt as f64;
            let ym = sy / cnt as f64;
            if let Some(prev) = knots.last_mut()
                && xm <= prev.0 + 1e-12
            {
                prev.1 = prev.1.max(ym);
            } else {
                knots.push((xm, ym));
            }
        }
        Self {
            knots,
            sample_count: n_pts,
        }
    }

    /// Evaluates the monotonic curve in `ln(FPS)` space with unit-slope boundary extrapolation.
    #[inline]
    pub fn calibrate_log(&self, x: f64) -> f64 {
        if !x.is_finite() || self.knots.is_empty() {
            return x;
        }
        if self.knots.len() == 1 {
            let (x0, y0) = self.knots[0];
            return y0 + (x - x0);
        }
        let first = self.knots[0];
        if x <= first.0 {
            return first.1 + (x - first.0);
        }
        let last = self.knots[self.knots.len() - 1];
        if x >= last.0 {
            return last.1 + (x - last.0);
        }
        let idx = self
            .knots
            .partition_point(|&(kx, _)| kx <= x)
            .saturating_sub(1);
        let (x0, y0) = self.knots[idx];
        let (x1, y1) = self.knots[idx + 1];
        let t = ((x - x0) / (x1 - x0)).clamp(0.0, 1.0);
        y0 + t * (y1 - y0)
    }
}

/// Hierarchical per-`(vendor, is_mobile)` monotonic residual calibrator in `ln(FPS)` space,
/// with fallback `(vendor, is_mobile) -> is_mobile -> global`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LogResidualCalibrator {
    pub by_vendor_mobile: BTreeMap<String, MonotonicLogCurve>,
    pub mobile: Option<MonotonicLogCurve>,
    pub desktop: Option<MonotonicLogCurve>,
    pub global: Option<MonotonicLogCurve>,
}

impl LogResidualCalibrator {
    fn bucket_key(vendor: Vendor, is_mobile: bool) -> String {
        format!(
            "{}:{}",
            vendor.as_str(),
            if is_mobile { "mobile" } else { "desktop" }
        )
    }

    /// Fits hierarchical monotonic residual curves from `(vendor, is_mobile, pred_log, actual_log)`
    /// observations, requiring at least `min_samples` per specialized bucket before falling back.
    pub fn fit(points: &[(Vendor, Option<bool>, f64, f64)], min_samples: usize) -> Self {
        if points.is_empty() {
            return Self::default();
        }
        let mut all_pairs = Vec::with_capacity(points.len());
        let mut mob_pairs = Vec::new();
        let mut dsk_pairs = Vec::new();
        let mut vm_pairs: BTreeMap<String, Vec<(f64, f64)>> = BTreeMap::new();

        for &(vendor, is_mobile, pred_log, actual_log) in points {
            if !pred_log.is_finite() || !actual_log.is_finite() {
                continue;
            }
            all_pairs.push((pred_log, actual_log));
            if let Some(mob) = is_mobile {
                if mob {
                    mob_pairs.push((pred_log, actual_log));
                } else {
                    dsk_pairs.push((pred_log, actual_log));
                }
                vm_pairs
                    .entry(Self::bucket_key(vendor, mob))
                    .or_default()
                    .push((pred_log, actual_log));
            }
        }

        let global = (!all_pairs.is_empty()).then(|| MonotonicLogCurve::fit(&all_pairs));
        let mobile = (mob_pairs.len() >= min_samples).then(|| MonotonicLogCurve::fit(&mob_pairs));
        let desktop = (dsk_pairs.len() >= min_samples).then(|| MonotonicLogCurve::fit(&dsk_pairs));
        let mut by_vendor_mobile = BTreeMap::new();
        for (k, pairs) in vm_pairs {
            if pairs.len() >= min_samples {
                by_vendor_mobile.insert(k, MonotonicLogCurve::fit(&pairs));
            }
        }

        Self {
            by_vendor_mobile,
            mobile,
            desktop,
            global,
        }
    }

    /// Applies the hierarchical monotonic residual calibrator with empirical-Bayes shrinkage
    /// between `(vendor, is_mobile)` -> `is_mobile` -> `global` (convex combination of monotonic
    /// curves is guaranteed monotonic non-decreasing everywhere).
    #[inline]
    pub fn calibrate_fps(&self, fps: f64, vendor: Vendor, is_mobile: Option<bool>) -> f64 {
        if !fps.is_finite() || fps <= 0.0 {
            return 0.0;
        }
        let x = fps.ln();
        let mut y = self.global.as_ref().map_or(x, |c| c.calibrate_log(x));

        let mob_curve = match is_mobile {
            Some(true) => self.mobile.as_ref(),
            Some(false) => self.desktop.as_ref(),
            None => None,
        };
        if let Some(mc) = mob_curve {
            let n = mc.sample_count.max(MIN_CALIBRATOR_BUCKET_SAMPLES) as f64;
            let w = n / (n + CALIBRATOR_SHRINKAGE_PRIOR);
            y = w * mc.calibrate_log(x) + (1.0 - w) * y;
        }

        if let Some(mob) = is_mobile
            && let Some(vmc) = self.by_vendor_mobile.get(&Self::bucket_key(vendor, mob))
        {
            let n = vmc.sample_count.max(MIN_CALIBRATOR_BUCKET_SAMPLES) as f64;
            let w = n / (n + CALIBRATOR_SHRINKAGE_PRIOR);
            y = w * vmc.calibrate_log(x) + (1.0 - w) * y;
        }

        y.clamp(-10.0, 10.0).exp()
    }
}

/// Computes inverse-square-root tier-frequency row weights using ONLY observed `544`/`545` tiers
/// in `raw_values` (normalized to mean `1.0` over labeled rows, clamped to `[0.5, 3.5]`;
/// unlabeled rows receive weight `1.0`).
fn compute_tier_sample_weights(
    raw_values: &[Vec<Option<f64>>],
    is_mobile: &[Option<bool>],
    idx_544: usize,
    idx_545: Option<usize>,
    ft_calibrator: &FrameTimeCalibrator,
) -> Vec<f32> {
    let nrows = is_mobile.len();
    let mut row_tiers: Vec<Option<usize>> = Vec::with_capacity(nrows);
    let mut tier_counts = [0usize; 4];

    for (r, &mob) in is_mobile.iter().enumerate() {
        let obs_fps = idx_545
            .and_then(|i545| raw_values[i545][r])
            .map(|f545| ft_calibrator.calibrate(f545, mob))
            .or_else(|| raw_values[idx_544][r]);
        let tier = obs_fps.map(tier_for_fps);
        if let Some(t) = tier {
            tier_counts[t] += 1;
        }
        row_tiers.push(tier);
    }

    let labeled_count: usize = tier_counts.iter().sum();
    if labeled_count == 0 {
        return vec![1.0f32; nrows];
    }

    let mut raw_weights = vec![0.0f64; nrows];
    let mut sum_labeled = 0.0f64;
    for (r, &tier_opt) in row_tiers.iter().enumerate() {
        if let Some(t) = tier_opt {
            let w = 1.0 / (tier_counts[t] as f64).powf(TIER_WEIGHT_EXPONENT);
            raw_weights[r] = w;
            sum_labeled += w;
        }
    }
    let mean_labeled = (sum_labeled / labeled_count as f64).max(1e-9);

    row_tiers
        .iter()
        .enumerate()
        .map(|(r, &tier_opt)| {
            if tier_opt.is_some() {
                (raw_weights[r] / mean_labeled).clamp(MIN_SAMPLE_WEIGHT, MAX_SAMPLE_WEIGHT) as f32
            } else {
                1.0f32
            }
        })
        .collect()
}

/// Fits a [`LogResidualCalibrator`] on Geekbench-masked training rows mapping predicted uncapped
/// `545` FPS to observed uncapped `545` FPS in `ln(FPS)` space, strictly excluding masked CV rows.
#[allow(clippy::too_many_arguments)]
fn fit_residual_calibrator(
    vendors: &[Vendor],
    is_mobile: &[Option<bool>],
    numeric_cols: &[String],
    observed_raw: &[Vec<Option<f64>>],
    scalers: &[LogZScaler],
    idx_545: Option<usize>,
    model: &Midas,
    m_imputations: usize,
) -> Result<LogResidualCalibrator> {
    let Some(i545) = idx_545 else {
        return Ok(LogResidualCalibrator::default());
    };
    let gb_indices: Vec<usize> = numeric_cols
        .iter()
        .enumerate()
        .filter_map(|(i, c)| c.starts_with("gb").then_some(i))
        .collect();

    let calib_rows: Vec<(usize, f64)> = (0..vendors.len())
        .filter_map(|r| {
            let has_gb = gb_indices.iter().any(|&c| observed_raw[c][r].is_some());
            if !has_gb {
                return None;
            }
            observed_raw[i545][r]
                .filter(|&v| v > 0.0)
                .map(|actual_545| (r, actual_545))
        })
        .collect();
    if calib_rows.is_empty() {
        return Ok(LogResidualCalibrator::default());
    }

    // Build a compact Geekbench-only matrix for calibration rows (all GFXBench columns masked).
    let sub_vendors: Vec<Vendor> = calib_rows.iter().map(|&(r, _)| vendors[r]).collect();
    let sub_mobile: Vec<Option<bool>> = calib_rows.iter().map(|&(r, _)| is_mobile[r]).collect();
    let mut sub_raw: Vec<Vec<Option<f64>>> = vec![vec![None; calib_rows.len()]; numeric_cols.len()];
    for (local_r, &(orig_r, _)) in calib_rows.iter().enumerate() {
        for &c in &gb_indices {
            sub_raw[c][local_r] = observed_raw[c][orig_r];
        }
    }

    let calib_df =
        build_standardized_dataframe(&sub_vendors, &sub_mobile, numeric_cols, &sub_raw, scalers)?;
    let schema = model
        .schema
        .as_ref()
        .or_else(|| model.dataset.as_ref().map(|d| &d.schema))
        .context("missing fitted schema")?;
    let expand_offset = expanded_numeric_offset(&schema.col_types);
    let ncols = schema.col_names.len();
    let draws = model.transform_raw_matrices(Some(&calib_df), m_imputations, true)?;

    let col_pos = expand_offset + i545;
    let mut points = Vec::with_capacity(calib_rows.len());
    for (local_r, &(orig_r, actual_545)) in calib_rows.iter().enumerate() {
        let mob = is_mobile[orig_r];
        let samples: Vec<f64> = draws
            .iter()
            .map(|d| scalers[i545].inverse_transform(f64::from(d[local_r * ncols + col_pos])))
            .collect();
        let (geom_mean, _, _, _) = summarize_log_draws(&samples);
        if geom_mean > 0.0 && actual_545 > 0.0 {
            points.push((vendors[orig_r], mob, geom_mean.ln(), actual_545.ln()));
        }
    }

    Ok(LogResidualCalibrator::fit(
        &points,
        MIN_CALIBRATOR_BUCKET_SAMPLES,
    ))
}

fn default_gbdt_config(seed: u64) -> GbdtConfig {
    GbdtConfig {
        n_estimators: 260,
        learning_rate: 0.035,
        max_depth: 4,
        min_child_samples: 6,
        min_child_weight: 4.0,
        l2_reg: 5.0,
        col_subsample: 0.75,
        row_subsample: 0.85,
        max_bins: 64,
        seed,
        loss: GbdtLoss::Huber { delta: 0.50 },
    }
}

/// Boundary-focused GBDT sample weight emphasizing the 15 / 30 / 60 FPS tier transition
/// zones (`[5, 65]` FPS) over high-FPS tail noise (`> 120` FPS).
fn compute_gbdt_boundary_weight(fps_onscreen: f64) -> f64 {
    let fps = fps_onscreen.max(0.5);
    if fps < 5.0 {
        1.5
    } else if fps <= 65.0 {
        let log_fps = fps.ln();
        let boundary_bonus = [15.0f64, 30.0, 60.0]
            .iter()
            .map(|&b| (-((log_fps - b.ln()) / 0.25).powi(2)).exp())
            .fold(0.0f64, f64::max);
        1.5 + 0.6 * boundary_bonus
    } else if fps <= 120.0 {
        1.0
    } else {
        0.70
    }
}

/// Fits a [`QuantileGbdtEnsemble`] strictly on `allowed_rows` predicting `ln(fps_545)` from
/// inference-time Geekbench, hardware architecture, and cross-API features only.
fn fit_gbdt_ensemble_on_rows(
    mat: &BenchmarkMatrix,
    allowed_rows: &[usize],
    bridge: &GeekbenchBridge,
    pci_arch: Option<&PciArchIndex>,
    ft_calibrator: &FrameTimeCalibrator,
    seed: u64,
) -> QuantileGbdtEnsemble {
    let Some(i545) = mat.idx_545 else {
        return QuantileGbdtEnsemble::default();
    };
    let mut x = Vec::new();
    let mut y = Vec::new();
    let mut w = Vec::new();

    for &r in allowed_rows {
        let Some(actual_545) = mat.raw_values[i545][r].filter(|&v| v.is_finite() && v > 0.0) else {
            continue;
        };
        let gb_scores = collect_gb_scores_for_row(&mat.numeric_cols, &mat.raw_values, r);
        if gb_scores.is_empty() {
            continue;
        }
        let feats = extract_features(
            &mat.keys[r],
            mat.vendors[r],
            mat.is_mobile[r],
            &gb_scores,
            bridge,
            pci_arch,
        );
        let fps_on = ft_calibrator.calibrate(actual_545, mat.is_mobile[r]);
        x.push(feats);
        y.push(actual_545.ln());
        w.push(compute_gbdt_boundary_weight(fps_on));
    }

    if x.len() < 20 {
        return QuantileGbdtEnsemble::default();
    }
    let mean_w = (w.iter().sum::<f64>() / w.len() as f64).max(1e-9);
    for wi in &mut w {
        *wi /= mean_w;
    }

    QuantileGbdtEnsemble::fit(&x, &y, &w, &default_gbdt_config(seed))
}

/// Standard normal inverse CDF (Beasley-Springer-Moro approximation) for quantile draw mapping.
fn inv_normal_cdf(p: f64) -> f64 {
    let p = p.clamp(1e-6, 1.0 - 1e-6);
    const A: [f64; 4] = [
        2.50662823884,
        -18.61500062529,
        41.39119773534,
        -25.44106049637,
    ];
    const B: [f64; 4] = [
        -8.47351093090,
        23.08336743743,
        -21.06224101826,
        3.13082909833,
    ];
    const C: [f64; 9] = [
        0.3374754822726147,
        0.9761690190917186,
        0.1607979714918209,
        0.0276438810333863,
        0.0038405729373609,
        0.0003951896511919,
        0.0000321767881768,
        0.0000002888167364,
        0.0000003960315187,
    ];
    let y = p - 0.5;
    if y.abs() < 0.42 {
        let r = y * y;
        y * (((A[3] * r + A[2]) * r + A[1]) * r + A[0])
            / ((((B[3] * r + B[2]) * r + B[1]) * r + B[0]) * r + 1.0)
    } else {
        let r = if y > 0.0 { 1.0 - p } else { p };
        let r = (-r.ln()).ln();
        let mut x = C[8];
        for &ck in C[..8].iter().rev() {
            x = x * r + ck;
        }
        if y < 0.0 { -x } else { x }
    }
}

/// Converts GBDT `(mean, p25, p50, p75)` in `ln(FPS)` space into `m` ordered log-FPS draws
/// whose median matches `0.5 * (mean + p50)` and whose 25th/75th spreads match `p50-p25` / `p75-p50`.
fn gbdt_quantile_log_draws(
    mean_log: f64,
    p25_log: f64,
    p50_log: f64,
    p75_log: f64,
    m: usize,
) -> Vec<f64> {
    let m = m.max(1);
    let center = 0.5 * (mean_log + p50_log);
    let half_lo = (p50_log - p25_log).max(0.03);
    let half_hi = (p75_log - p50_log).max(0.03);
    const Z75: f64 = 0.6744897501960817;

    (0..m)
        .map(|k| {
            let u = (k as f64 + 0.5) / (m as f64);
            let z = inv_normal_cdf(u);
            if z < 0.0 {
                center + (z / Z75) * half_lo
            } else {
                center + (z / Z75) * half_hi
            }
        })
        .collect()
}

/// Blends MIDAS2 FPS draws with GBDT quantile log-FPS predictions in `ln(FPS)` space.
fn blend_midas_and_gbdt_draws(
    midas_fps_draws: &[f64],
    gbdt_quantiles_log: (f64, f64, f64, f64),
    w_gbdt: f64,
) -> Vec<f64> {
    let w = w_gbdt.clamp(0.0, 1.0);
    let mut midas_sorted = midas_fps_draws.to_vec();
    midas_sorted.sort_by(f64::total_cmp);
    let (mean_log, p25_log, p50_log, p75_log) = gbdt_quantiles_log;
    let gbdt_logs =
        gbdt_quantile_log_draws(mean_log, p25_log, p50_log, p75_log, midas_sorted.len());
    midas_sorted
        .iter()
        .zip(gbdt_logs.iter())
        .map(|(&mf, &gl)| {
            let ml = mf.max(1e-6).ln();
            ((1.0 - w) * ml + w * gl).clamp(-10.0, 10.0).exp()
        })
        .collect()
}

/// Monotonic additive frame-time calibrator converting uncapped offscreen `545` FPS to
/// equivalent 1080p onscreen `544` FPS: `fps_on = fps_off / (1 + dt * fps_off)` with `dt >= 0`,
/// guaranteeing `0 <= calibrated <= fps_545` everywhere (split by mobile/desktop).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct FrameTimeCalibrator {
    pub dt_global_secs: f64,
    pub dt_mobile_secs: f64,
    pub dt_desktop_secs: f64,
}

impl FrameTimeCalibrator {
    /// Fits non-negative additive frame-time overhead `dt` (seconds) on uncapped near-1080p
    /// pairs (`f544 < 58 && f545 < 58`).
    pub fn fit(
        raw_values: &[Vec<Option<f64>>],
        is_mobile: &[Option<bool>],
        idx_544: usize,
        idx_544_pixels: Option<usize>,
        idx_545: Option<usize>,
    ) -> Self {
        let (all_pairs, mob_pairs, dsk_pairs) =
            collect_uncapped_1080p_pairs(raw_values, is_mobile, idx_544, idx_544_pixels, idx_545);
        if all_pairs.is_empty() {
            return Self::default();
        }
        let dt_global_secs = fit_dt_grid(&all_pairs);
        let dt_mobile_secs = if mob_pairs.len() >= 10 {
            fit_dt_grid(&mob_pairs)
        } else {
            dt_global_secs
        };
        let dt_desktop_secs = if dsk_pairs.len() >= 10 {
            fit_dt_grid(&dsk_pairs)
        } else {
            dt_global_secs
        };
        Self {
            dt_global_secs,
            dt_mobile_secs,
            dt_desktop_secs,
        }
    }

    /// Converts uncapped 1080p offscreen `545` FPS to calibrated onscreen FPS (`<= fps_545`).
    #[inline]
    pub fn calibrate(&self, fps_545: f64, is_mobile: Option<bool>) -> f64 {
        if !fps_545.is_finite() || fps_545 <= 0.0 {
            return 0.0;
        }
        let dt = match is_mobile {
            Some(true) => self.dt_mobile_secs,
            Some(false) => self.dt_desktop_secs,
            None => self.dt_global_secs,
        }
        .max(0.0);
        fps_545 / (1.0 + dt * fps_545)
    }
}

type CalibPairGroups = (Vec<(f64, f64)>, Vec<(f64, f64)>, Vec<(f64, f64)>);

fn collect_uncapped_1080p_pairs(
    raw_values: &[Vec<Option<f64>>],
    is_mobile: &[Option<bool>],
    idx_544: usize,
    idx_544_pixels: Option<usize>,
    idx_545: Option<usize>,
) -> CalibPairGroups {
    let (Some(ipix), Some(i545)) = (idx_544_pixels, idx_545) else {
        return (Vec::new(), Vec::new(), Vec::new());
    };
    let mut all_pairs = Vec::new();
    let mut mob_pairs = Vec::new();
    let mut dsk_pairs = Vec::new();

    for (r, &mob_opt) in is_mobile.iter().enumerate() {
        let (Some(f544), Some(f545), Some(px)) = (
            raw_values[idx_544][r],
            raw_values[i545][r],
            raw_values[ipix][r],
        ) else {
            continue;
        };
        if !(MIN_NEAR_1080P_PIXELS..=MAX_NEAR_1080P_PIXELS).contains(&px) {
            continue;
        }
        if f544 <= 0.0 || f545 <= 0.0 || f544 >= MAX_UNCAPPED_FPS || f545 >= MAX_UNCAPPED_FPS {
            continue;
        }
        all_pairs.push((f544, f545));
        match mob_opt {
            Some(true) => mob_pairs.push((f544, f545)),
            Some(false) => dsk_pairs.push((f544, f545)),
            None => {}
        }
    }
    (all_pairs, mob_pairs, dsk_pairs)
}

fn fit_dt_grid(pairs: &[(f64, f64)]) -> f64 {
    let mut best_dt = 0.0;
    let mut best_loss = f64::INFINITY;
    for step in 0..=200 {
        let dt = f64::from(step) * 0.0001;
        let loss: f64 = pairs
            .iter()
            .map(|&(f544, f545)| {
                let pred = f545 / (1.0 + dt * f545);
                let d = pred.ln() - f544.ln();
                d * d
            })
            .sum();
        if loss < best_loss {
            best_loss = loss;
            best_dt = dt;
        }
    }
    best_dt
}

/// Selected feature matrix specification before scaling.
#[derive(Debug, Clone)]
pub struct BenchmarkMatrix {
    pub keys: Vec<String>,
    pub vendors: Vec<Vendor>,
    pub is_mobile: Vec<Option<bool>>,
    /// Ordered numeric feature column names (`gfx_*`, `cb_*`, `glb_*`, `gb*`).
    pub numeric_cols: Vec<String>,
    /// Per-column raw observed values (`nrows` entries per column).
    pub raw_values: Vec<Vec<Option<f64>>>,
    pub idx_544: usize,
    pub idx_544_pixels: Option<usize>,
    pub idx_545: Option<usize>,
}

/// Fitted log-space z-score scaler for one numeric benchmark column.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct LogZScaler {
    pub mean: f64,
    pub std: f64,
    pub observed_count: usize,
}

impl LogZScaler {
    pub fn fit(vals: &[Option<f64>]) -> Self {
        let logs: Vec<f64> = vals
            .iter()
            .filter_map(|&v| v.filter(|x| x.is_finite() && *x > 0.0).map(f64::ln))
            .collect();
        if logs.is_empty() {
            return Self {
                mean: 0.0,
                std: 1.0,
                observed_count: 0,
            };
        }
        let n = logs.len() as f64;
        let mean = logs.iter().sum::<f64>() / n;
        let var = logs.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n;
        let std = var.sqrt().max(1e-6);
        Self {
            mean,
            std,
            observed_count: logs.len(),
        }
    }

    #[inline]
    pub fn transform(&self, v: f64) -> f64 {
        (v.ln() - self.mean) / self.std
    }

    #[inline]
    pub fn inverse_transform(&self, z: f64) -> f64 {
        let clamped = z.clamp(-10.0, 10.0);
        (clamped * self.std + self.mean).exp()
    }
}

/// Per-tier cross-validation breakdown for one detect-gpu tier (`0..=3`).
#[derive(Debug, Clone, Serialize)]
pub struct TierCvMetrics {
    pub tier: usize,
    pub count: usize,
    pub mean_log_bias: f64,
    pub exact_accuracy: f64,
    pub upward_misclassification_rate: f64,
}

/// Cross-validation metrics for one evaluation target.
#[derive(Debug, Clone, Serialize)]
pub struct TargetCvMetrics {
    pub target_column: String,
    pub evaluated_gpus: usize,
    pub log_rmse: f64,
    pub log_mae: f64,
    pub mean_log_bias: f64,
    pub log_r2: f64,
    pub spearman_rho: f64,
    pub tier_exact_accuracy: f64,
    pub tier_within_one_accuracy: f64,
    pub ci95_coverage: f64,
    pub tier_confusion_matrix: [[usize; 4]; 4],
    pub per_tier: Vec<TierCvMetrics>,
}

/// Overall 5-fold cross-validation summary.
#[derive(Debug, Clone, Serialize)]
pub struct CvReport {
    pub folds: usize,
    pub epochs: usize,
    pub m_imputations: usize,
    pub hidden_layers: Vec<usize>,
    pub dropout_prob: f32,
    pub lr: f32,
    pub corrupt_rate: f32,
    pub targets: Vec<TargetCvMetrics>,
}

/// Shared hyperparameters for MIDAS2 CV evaluation and full imputation.
#[derive(Debug, Clone)]
pub struct ImputeHyperparams {
    pub epochs: usize,
    pub m_imputations: usize,
    pub hidden_layers: Vec<usize>,
    pub dropout_prob: f32,
    pub lr: f32,
    pub corrupt_rate: f32,
}

/// Final per-GPU imputed summary aligned to `pmndrs/detect-gpu`.
#[derive(Debug, Clone, Serialize)]
pub struct ImputedGpuRow {
    pub canonical_key: String,
    pub display_name: String,
    pub vendor: String,
    pub is_mobile: bool,
    pub aliases: Vec<String>,
    /// Primary `detect-gpu`-aligned Manhattan FPS: observed `544` when available, else
    /// MIDAS2-imputed uncapped `545` (`1080p Manhattan Offscreen`) matching `[0, 15, 30, 60]` tiers.
    pub detect_gpu_aligned_fps: f64,
    pub detect_gpu_is_imputed: bool,
    pub detect_gpu_fps_std: f64,
    pub detect_gpu_ci95_low: f64,
    pub detect_gpu_ci95_high: f64,
    pub detect_gpu_tier: usize,
    pub tier_confidence: f64,
    /// Onscreen `544` Manhattan FPS (observed or MIDAS2-imputed conditioned on `1920x1080`).
    pub manhattan_544_onscreen_fps: f64,
    pub manhattan_544_is_imputed: bool,
    /// Offscreen `545` 1080p Manhattan FPS (observed or MIDAS2-imputed).
    pub manhattan_545_offscreen_fps: Option<f64>,
    pub manhattan_545_is_imputed: bool,
    pub geekbench_scores: BTreeMap<String, f64>,
}

/// Builds the modeling matrix from canonical GPU records.
pub fn build_benchmark_matrix(
    records: &BTreeMap<String, CanonicalGpuRecord>,
) -> Result<BenchmarkMatrix> {
    let mut col_counts: BTreeMap<String, usize> = BTreeMap::new();
    for rec in records.values() {
        for col in rec.observations.keys() {
            *col_counts.entry(col.clone()).or_insert(0) += 1;
        }
    }

    let mut numeric_cols = Vec::new();
    if col_counts.get("gfx_544_manhattan").copied().unwrap_or(0) > 0 {
        numeric_cols.push("gfx_544_manhattan".to_owned());
    } else {
        bail!("No gfx_544_manhattan observations found.");
    }

    if col_counts
        .get("gfx_544_screen_pixels")
        .copied()
        .unwrap_or(0)
        > 0
    {
        numeric_cols.push("gfx_544_screen_pixels".to_owned());
    }

    if let Some(col_545) = col_counts
        .keys()
        .find(|k| k.starts_with("gfx_545_"))
        .cloned()
    {
        numeric_cols.push(col_545);
    }

    for (col, &count) in &col_counts {
        if numeric_cols.contains(col) {
            continue;
        }
        if col.starts_with("gb") || count >= DEFAULT_MIN_TEST_COUNT {
            numeric_cols.push(col.clone());
        }
    }

    let mut keys = Vec::new();
    let mut vendors = Vec::new();
    let mut is_mobile = Vec::new();
    let mut raw_values = vec![Vec::new(); numeric_cols.len()];

    for (key, rec) in records {
        let has_selected_obs = numeric_cols
            .iter()
            .any(|c| rec.observations.contains_key(c));
        if !has_selected_obs {
            continue;
        }
        keys.push(key.clone());
        vendors.push(rec.vendor);
        is_mobile.push(rec.is_mobile);
        for (c_idx, col_name) in numeric_cols.iter().enumerate() {
            let val = rec.observations.get(col_name).and_then(|v| median(v));
            raw_values[c_idx].push(val);
        }
    }

    let idx_544_pixels = numeric_cols
        .iter()
        .position(|c| c == "gfx_544_screen_pixels");
    let idx_545 = numeric_cols.iter().position(|c| c.starts_with("gfx_545_"));
    Ok(BenchmarkMatrix {
        keys,
        vendors,
        is_mobile,
        numeric_cols,
        raw_values,
        idx_544: 0,
        idx_544_pixels,
        idx_545,
    })
}

/// Builds a [`BenchmarkMatrix`] strictly aligned to a pre-defined `numeric_cols` schema.
pub fn build_benchmark_matrix_with_columns(
    records: &BTreeMap<String, CanonicalGpuRecord>,
    numeric_cols: &[String],
    idx_544: usize,
    idx_544_pixels: Option<usize>,
    idx_545: Option<usize>,
) -> BenchmarkMatrix {
    let mut keys = Vec::new();
    let mut vendors = Vec::new();
    let mut is_mobile = Vec::new();
    let mut raw_values = vec![Vec::new(); numeric_cols.len()];

    for (key, rec) in records {
        let has_selected_obs = numeric_cols
            .iter()
            .any(|c| rec.observations.contains_key(c));
        if !has_selected_obs {
            continue;
        }
        keys.push(key.clone());
        vendors.push(rec.vendor);
        is_mobile.push(rec.is_mobile);
        for (c_idx, col_name) in numeric_cols.iter().enumerate() {
            let val = rec.observations.get(col_name).and_then(|v| median(v));
            raw_values[c_idx].push(val);
        }
    }

    BenchmarkMatrix {
        keys,
        vendors,
        is_mobile,
        numeric_cols: numeric_cols.to_vec(),
        raw_values,
        idx_544,
        idx_544_pixels,
        idx_545,
    }
}

type TargetPredList = Vec<(f64, Vec<f64>, usize)>;
struct FoldEvalOutput {
    f_545: TargetPredList,
    f_544_aligned: TargetPredList,
    f_544_ft_cal_midas: TargetPredList,
    f_544_ft_cal_gbdt: TargetPredList,
    f_544_ft_cal_ens: TargetPredList,
    f_544_ft_cal_ablation: Vec<(f64, TargetPredList)>,
    f_544_raw: TargetPredList,
}

/// Evaluates 5-fold cross-validation by masking ALL GFXBench/CompuBench columns on each
/// held-out fold of GPUs that have both Geekbench and GFXBench scores.
pub fn evaluate_cv(
    mat: &BenchmarkMatrix,
    params: &ImputeHyperparams,
    pci_arch: Option<&PciArchIndex>,
) -> Result<CvReport> {
    let nrows = mat.keys.len();
    let gb_indices: Vec<usize> = mat
        .numeric_cols
        .iter()
        .enumerate()
        .filter_map(|(i, c)| c.starts_with("gb").then_some(i))
        .collect();
    let gfx_indices: Vec<usize> = mat
        .numeric_cols
        .iter()
        .enumerate()
        .filter_map(|(i, c)| (!c.starts_with("gb")).then_some(i))
        .collect();

    let mut eval_rows: Vec<usize> = (0..nrows)
        .filter(|&r| {
            let has_gb = gb_indices.iter().any(|&c| mat.raw_values[c][r].is_some());
            let has_544 = mat.raw_values[mat.idx_544][r].is_some();
            let has_545 = mat.idx_545.is_some_and(|c| mat.raw_values[c][r].is_some());
            has_gb && (has_544 || has_545)
        })
        .collect();

    if eval_rows.len() < 10 {
        bail!(
            "Too few overlapping Geekbench + GFXBench GPUs ({}) for 5-fold CV.",
            eval_rows.len()
        );
    }

    let mut rng = StdRng::seed_from_u64(42);
    eval_rows.shuffle(&mut rng);

    let folds = 5usize;
    let eval_rows_ref = &eval_rows;
    let gb_indices_ref = &gb_indices;
    let gfx_indices_ref = &gfx_indices;
    let ablation_weights: [f64; 6] = [0.0, 0.50, 0.65, 0.75, 0.85, 1.0];

    let fold_outputs: Vec<Result<FoldEvalOutput>> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..folds)
            .map(|fold| {
                s.spawn(move || -> Result<FoldEvalOutput> {
                    let val_rows: HashSet<usize> = eval_rows_ref
                        .iter()
                        .enumerate()
                        .filter_map(|(idx, &r)| (idx % folds == fold).then_some(r))
                        .collect();
                    let train_rows: Vec<usize> =
                        (0..nrows).filter(|r| !val_rows.contains(r)).collect();

                    // Mask ALL GFXBench/CompuBench columns on val_rows to simulate pure Geekbench-only GPUs.
                    let mut masked_raw = mat.raw_values.clone();
                    for &r in &val_rows {
                        for &c in gfx_indices_ref {
                            masked_raw[c][r] = None;
                        }
                    }

                    let fold_calibrator = FrameTimeCalibrator::fit(
                        &masked_raw,
                        &mat.is_mobile,
                        mat.idx_544,
                        mat.idx_544_pixels,
                        mat.idx_545,
                    );
                    let fold_weights = compute_tier_sample_weights(
                        &masked_raw,
                        &mat.is_mobile,
                        mat.idx_544,
                        mat.idx_545,
                        &fold_calibrator,
                    );

                    // Fit fold-safe Geekbench bridge & v2 Quantile GBDT strictly on train_rows.
                    let fold_bridge =
                        GeekbenchBridge::fit(&mat.numeric_cols, &masked_raw, &train_rows);
                    let fold_gbdt = fit_gbdt_ensemble_on_rows(
                        mat,
                        &train_rows,
                        &fold_bridge,
                        pci_arch,
                        &fold_calibrator,
                        300 + fold as u64,
                    );

                    let scalers: Vec<LogZScaler> =
                        masked_raw.iter().map(|col| LogZScaler::fit(col)).collect();
                    let train_df = build_standardized_dataframe(
                        &mat.vendors,
                        &mat.is_mobile,
                        &mat.numeric_cols,
                        &masked_raw,
                        &scalers,
                    )?;

                    let gfx_block_cols = gfx_expanded_indices(&train_df, &mat.numeric_cols)?;
                    let mut model = Midas::new(MidasConfig {
                        hidden_layers: params.hidden_layers.clone(),
                        dropout_prob: params.dropout_prob,
                    });
                    model.fit(
                        &train_df,
                        FitOptions {
                            epochs: params.epochs,
                            batch_size: 64,
                            lr: params.lr,
                            corrupt_rate: params.corrupt_rate,
                            input_mask_indicators: true,
                            block_corrupt: Some((gfx_block_cols, 0.5)),
                            sample_weights: Some(fold_weights),
                            seed: Some(100 + fold as u64),
                            ..Default::default()
                        },
                    )?;

                    let fold_residual_cal = fit_residual_calibrator(
                        &mat.vendors,
                        &mat.is_mobile,
                        &mat.numeric_cols,
                        &masked_raw,
                        &scalers,
                        mat.idx_545,
                        &model,
                        params.m_imputations,
                    )?;

                    // When predicting onscreen 544 on val_rows, condition on each GPU's true target pixel count
                    // if available (so CV measures FPS prediction at the test screen resolution).
                    let mut val_conditioned_raw = masked_raw.clone();
                    if let Some(ipix) = mat.idx_544_pixels {
                        for &r in &val_rows {
                            val_conditioned_raw[ipix][r] = mat.raw_values[ipix][r];
                        }
                    }
                    let val_df = build_standardized_dataframe(
                        &mat.vendors,
                        &mat.is_mobile,
                        &mat.numeric_cols,
                        &val_conditioned_raw,
                        &scalers,
                    )?;

                    let ds = model.dataset.as_ref().context("missing fitted dataset")?;
                    let expand_offset = expanded_numeric_offset(&ds.schema.col_types);
                    let draws =
                        model.transform_raw_matrices(Some(&val_df), params.m_imputations, true)?;
                    let ncols = ds.ncols;

                    let mut f_545 = Vec::new();
                    let mut f_544_aligned = Vec::new();
                    let mut f_544_ft_cal_midas = Vec::new();
                    let mut f_544_ft_cal_gbdt = Vec::new();
                    let mut f_544_ft_cal_ens = Vec::new();
                    let mut f_544_ft_cal_ablation: Vec<(f64, TargetPredList)> =
                        ablation_weights.iter().map(|&w| (w, Vec::new())).collect();
                    let mut f_544_raw = Vec::new();

                    for &r in &val_rows {
                        let observed_gb_cols = gb_indices_ref
                            .iter()
                            .filter(|&&c| masked_raw[c][r].is_some())
                            .count();
                        if let Some(actual_544) = mat.raw_values[mat.idx_544][r] {
                            let col_pos = expand_offset + mat.idx_544;
                            let ests: Vec<f64> = draws
                                .iter()
                                .map(|d| {
                                    scalers[mat.idx_544]
                                        .inverse_transform(f64::from(d[r * ncols + col_pos]))
                                })
                                .collect();
                            f_544_raw.push((actual_544, ests, observed_gb_cols));
                        }
                        if let Some(i545) = mat.idx_545 {
                            let col_pos = expand_offset + i545;
                            let vendor = mat.vendors[r];
                            let mob_flag = mat.is_mobile[r];
                            let midas_ests_545: Vec<f64> = draws
                                .iter()
                                .map(|d| {
                                    let raw = scalers[i545]
                                        .inverse_transform(f64::from(d[r * ncols + col_pos]));
                                    fold_residual_cal.calibrate_fps(raw, vendor, mob_flag)
                                })
                                .collect();

                            let gb_scores =
                                collect_gb_scores_for_row(&mat.numeric_cols, &masked_raw, r);
                            let feats = extract_features(
                                &mat.keys[r],
                                vendor,
                                mob_flag,
                                &gb_scores,
                                &fold_bridge,
                                pci_arch,
                            );
                            let gbdt_q = fold_gbdt.predict_quantiles(&feats);
                            let gbdt_ests_545 =
                                blend_midas_and_gbdt_draws(&midas_ests_545, gbdt_q, 1.0);
                            let ens_ests_545 = blend_midas_and_gbdt_draws(
                                &midas_ests_545,
                                gbdt_q,
                                DEFAULT_GBDT_ENSEMBLE_WEIGHT,
                            );

                            if let Some(actual_545) = mat.raw_values[i545][r] {
                                f_545.push((actual_545, ens_ests_545.clone(), observed_gb_cols));
                            }
                            // Evaluate detect-gpu tier alignment on near-1080p native 544 devices (VSync-capped at 60 FPS).
                            if let Some(actual_544) = mat.raw_values[mat.idx_544][r] {
                                let near_1080p = mat
                                    .idx_544_pixels
                                    .and_then(|ipix| mat.raw_values[ipix][r])
                                    .is_some_and(|px| (1_650_000.0..=2_500_000.0).contains(&px));
                                if near_1080p {
                                    let actual_capped = actual_544.min(60.0);
                                    let capped_ests: Vec<f64> =
                                        ens_ests_545.iter().map(|&v| v.min(60.0)).collect();
                                    let ft_midas: Vec<f64> = midas_ests_545
                                        .iter()
                                        .map(|&v| fold_calibrator.calibrate(v, mob_flag).min(60.0))
                                        .collect();
                                    let ft_gbdt: Vec<f64> = gbdt_ests_545
                                        .iter()
                                        .map(|&v| fold_calibrator.calibrate(v, mob_flag).min(60.0))
                                        .collect();
                                    let ft_ens: Vec<f64> = ens_ests_545
                                        .iter()
                                        .map(|&v| fold_calibrator.calibrate(v, mob_flag).min(60.0))
                                        .collect();

                                    f_544_aligned.push((
                                        actual_capped,
                                        capped_ests,
                                        observed_gb_cols,
                                    ));
                                    f_544_ft_cal_midas.push((
                                        actual_capped,
                                        ft_midas,
                                        observed_gb_cols,
                                    ));
                                    f_544_ft_cal_gbdt.push((
                                        actual_capped,
                                        ft_gbdt,
                                        observed_gb_cols,
                                    ));
                                    f_544_ft_cal_ens.push((
                                        actual_capped,
                                        ft_ens,
                                        observed_gb_cols,
                                    ));

                                    for (w, list) in &mut f_544_ft_cal_ablation {
                                        let blended =
                                            blend_midas_and_gbdt_draws(&midas_ests_545, gbdt_q, *w);
                                        let ft_b: Vec<f64> = blended
                                            .iter()
                                            .map(|&v| {
                                                fold_calibrator.calibrate(v, mob_flag).min(60.0)
                                            })
                                            .collect();
                                        list.push((actual_capped, ft_b, observed_gb_cols));
                                    }
                                }
                            }
                        }
                    }
                    Ok(FoldEvalOutput {
                        f_545,
                        f_544_aligned,
                        f_544_ft_cal_midas,
                        f_544_ft_cal_gbdt,
                        f_544_ft_cal_ens,
                        f_544_ft_cal_ablation,
                        f_544_raw,
                    })
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });

    let mut preds_545: TargetPredList = Vec::new();
    let mut preds_544_aligned: TargetPredList = Vec::new();
    let mut preds_544_ft_midas: TargetPredList = Vec::new();
    let mut preds_544_ft_gbdt: TargetPredList = Vec::new();
    let mut preds_544_ft_ens: TargetPredList = Vec::new();
    let mut preds_ablation: Vec<(f64, TargetPredList)> =
        ablation_weights.iter().map(|&w| (w, Vec::new())).collect();
    let mut preds_544_raw: TargetPredList = Vec::new();
    for out in fold_outputs {
        let fo = out?;
        preds_545.extend(fo.f_545);
        preds_544_aligned.extend(fo.f_544_aligned);
        preds_544_ft_midas.extend(fo.f_544_ft_cal_midas);
        preds_544_ft_gbdt.extend(fo.f_544_ft_cal_gbdt);
        preds_544_ft_ens.extend(fo.f_544_ft_cal_ens);
        for ((_, dst), (_, src)) in preds_ablation.iter_mut().zip(fo.f_544_ft_cal_ablation) {
            dst.extend(src);
        }
        preds_544_raw.extend(fo.f_544_raw);
    }

    eprintln!(
        "\n=== BATCH 4 5-FOLD CV ENSEMBLE WEIGHT ABLATION (n={}) ===",
        preds_544_ft_ens.len()
    );
    for (w, list) in &preds_ablation {
        let m = compute_target_metrics("ablation", list, true);
        let t0 = &m.per_tier[0];
        let t1 = &m.per_tier[1];
        let t2 = &m.per_tier[2];
        let t3 = &m.per_tier[3];
        eprintln!(
            "  w_gbdt={:.2}: rmse={:.4} bias={:+.4} exact={:.2}% within1={:.2}% | T0={:.1}%(up {:.1}%) T1={:.1}%(up {:.1}%) T2={:.1}%(up {:.1}%) T3={:.1}%",
            w,
            m.log_rmse,
            m.mean_log_bias,
            m.tier_exact_accuracy * 100.0,
            m.tier_within_one_accuracy * 100.0,
            t0.exact_accuracy * 100.0,
            t0.upward_misclassification_rate * 100.0,
            t1.exact_accuracy * 100.0,
            t1.upward_misclassification_rate * 100.0,
            t2.exact_accuracy * 100.0,
            t2.upward_misclassification_rate * 100.0,
            t3.exact_accuracy * 100.0,
        );
    }

    let mut targets = Vec::new();
    if let Some(i545) = mat.idx_545 {
        targets.push(compute_target_metrics(
            &mat.numeric_cols[i545],
            &preds_545,
            false,
        ));
    }
    if !preds_544_aligned.is_empty() {
        targets.push(compute_target_metrics(
            "gfx_544_detect_gpu_aligned_1080p_from_545",
            &preds_544_aligned,
            false,
        ));
    }
    if !preds_544_ft_ens.is_empty() {
        targets.push(compute_target_metrics(
            "gfx_544_detect_gpu_aligned_1080p_frametime_calibrated",
            &preds_544_ft_ens,
            true,
        ));
    }
    if !preds_544_ft_gbdt.is_empty() {
        targets.push(compute_target_metrics(
            "gfx_544_detect_gpu_aligned_1080p_gbdt_only",
            &preds_544_ft_gbdt,
            true,
        ));
    }
    if !preds_544_ft_midas.is_empty() {
        targets.push(compute_target_metrics(
            "gfx_544_detect_gpu_aligned_1080p_midas2_only",
            &preds_544_ft_midas,
            true,
        ));
    }
    targets.push(compute_target_metrics(
        "gfx_544_manhattan_raw",
        &preds_544_raw,
        false,
    ));

    Ok(CvReport {
        folds,
        epochs: params.epochs,
        m_imputations: params.m_imputations,
        hidden_layers: params.hidden_layers.clone(),
        dropout_prob: params.dropout_prob,
        lr: params.lr,
        corrupt_rate: params.corrupt_rate,
        targets,
    })
}

/// Output from full MIDAS2 + v2 GBDT training and imputation, retaining fitted models & scalers.
pub struct TrainedImputation {
    pub rows: Vec<ImputedGpuRow>,
    pub losses: Vec<f32>,
    pub model: Midas,
    pub scalers: Vec<LogZScaler>,
    pub frame_time_calibrator: FrameTimeCalibrator,
    pub residual_calibrator: LogResidualCalibrator,
    pub geekbench_bridge: GeekbenchBridge,
    pub gbdt_ensemble: QuantileGbdtEnsemble,
    pub gbdt_weight: f64,
}

/// Optional v2 GBDT ensemble bundle passed into [`impute_with_model`].
#[derive(Debug, Clone, Copy)]
pub struct V2GbdtContext<'a> {
    pub bridge: &'a GeekbenchBridge,
    pub ensemble: &'a QuantileGbdtEnsemble,
    pub pci_arch: Option<&'a PciArchIndex>,
    pub weight: f64,
}

/// Fits MIDAS2 + v2 GBDT on the full dataset and generates `m_imputations` pooled GPU predictions.
pub fn train_and_impute(
    records: &BTreeMap<String, CanonicalGpuRecord>,
    mat: &BenchmarkMatrix,
    params: &ImputeHyperparams,
    pci_arch: Option<&PciArchIndex>,
) -> Result<TrainedImputation> {
    let frame_time_calibrator = FrameTimeCalibrator::fit(
        &mat.raw_values,
        &mat.is_mobile,
        mat.idx_544,
        mat.idx_544_pixels,
        mat.idx_545,
    );
    let sample_weights = compute_tier_sample_weights(
        &mat.raw_values,
        &mat.is_mobile,
        mat.idx_544,
        mat.idx_545,
        &frame_time_calibrator,
    );
    let all_rows: Vec<usize> = (0..mat.keys.len()).collect();
    let geekbench_bridge = GeekbenchBridge::fit(&mat.numeric_cols, &mat.raw_values, &all_rows);
    let gbdt_ensemble = fit_gbdt_ensemble_on_rows(
        mat,
        &all_rows,
        &geekbench_bridge,
        pci_arch,
        &frame_time_calibrator,
        2026,
    );

    let scalers: Vec<LogZScaler> = mat
        .raw_values
        .iter()
        .map(|col| LogZScaler::fit(col))
        .collect();
    let train_df = build_standardized_dataframe(
        &mat.vendors,
        &mat.is_mobile,
        &mat.numeric_cols,
        &mat.raw_values,
        &scalers,
    )?;

    let gfx_block_cols = gfx_expanded_indices(&train_df, &mat.numeric_cols)?;
    let mut model = Midas::new(MidasConfig {
        hidden_layers: params.hidden_layers.clone(),
        dropout_prob: params.dropout_prob,
    });
    let losses = model.fit(
        &train_df,
        FitOptions {
            epochs: params.epochs,
            batch_size: 64,
            lr: params.lr,
            corrupt_rate: params.corrupt_rate,
            input_mask_indicators: true,
            block_corrupt: Some((gfx_block_cols, 0.5)),
            sample_weights: Some(sample_weights),
            seed: Some(2026),
            ..Default::default()
        },
    )?;

    let residual_calibrator = fit_residual_calibrator(
        &mat.vendors,
        &mat.is_mobile,
        &mat.numeric_cols,
        &mat.raw_values,
        &scalers,
        mat.idx_545,
        &model,
        params.m_imputations,
    )?;
    let v2_ctx = gbdt_ensemble.is_fitted().then_some(V2GbdtContext {
        bridge: &geekbench_bridge,
        ensemble: &gbdt_ensemble,
        pci_arch,
        weight: DEFAULT_GBDT_ENSEMBLE_WEIGHT,
    });
    let rows = impute_with_model(
        records,
        mat,
        &model,
        &scalers,
        &frame_time_calibrator,
        &residual_calibrator,
        v2_ctx,
        params.m_imputations,
    )?;
    Ok(TrainedImputation {
        rows,
        losses,
        model,
        scalers,
        frame_time_calibrator,
        residual_calibrator,
        geekbench_bridge,
        gbdt_ensemble,
        gbdt_weight: DEFAULT_GBDT_ENSEMBLE_WEIGHT,
    })
}

/// Runs deterministic MC-Dropout + optional v2 GBDT ensemble imputation using an already-fitted
/// [`Midas`] model and [`LogZScaler`]s.
#[allow(clippy::too_many_arguments)]
pub fn impute_with_model(
    records: &BTreeMap<String, CanonicalGpuRecord>,
    mat: &BenchmarkMatrix,
    model: &Midas,
    scalers: &[LogZScaler],
    calibrator: &FrameTimeCalibrator,
    residual_calibrator: &LogResidualCalibrator,
    v2_gbdt: Option<V2GbdtContext<'_>>,
    m_imputations: usize,
) -> Result<Vec<ImputedGpuRow>> {
    // Condition missing gfx_544_manhattan rows on reference 1920x1080 screen pixel count.
    let mut impute_raw = mat.raw_values.clone();
    if let Some(ipix) = mat.idx_544_pixels {
        for (r, &obs_544) in mat.raw_values[mat.idx_544].iter().enumerate() {
            if obs_544.is_none() && impute_raw[ipix][r].is_none() {
                impute_raw[ipix][r] = Some(REF_1080P_PIXELS);
            }
        }
    }
    let impute_df = build_standardized_dataframe(
        &mat.vendors,
        &mat.is_mobile,
        &mat.numeric_cols,
        &impute_raw,
        scalers,
    )?;

    let schema = model
        .schema
        .as_ref()
        .or_else(|| model.dataset.as_ref().map(|d| &d.schema))
        .context("missing fitted schema")?;
    let expand_offset = expanded_numeric_offset(&schema.col_types);
    let draws = model.transform_raw_matrices(Some(&impute_df), m_imputations, true)?;
    let ncols = schema.col_names.len();

    let decoded_dfs = model.transform(
        Some(&impute_df),
        TransformOptions {
            m: m_imputations,
            revert_cols: true,
            format_x: true,
        },
    )?;

    let mut out = Vec::with_capacity(mat.keys.len());
    for (r, key) in mat.keys.iter().enumerate() {
        let rec = &records[key];

        let is_mobile = match mat.is_mobile[r] {
            Some(b) => b,
            None => {
                let mut trues = 0usize;
                for df_draw in &decoded_dfs {
                    if let Some(Column::Boolean(vals)) = df_draw.column("is_mobile")
                        && vals[r] == Some(true)
                    {
                        trues += 1;
                    }
                }
                trues * 2 >= decoded_dfs.len()
            }
        };

        // Onscreen 544 (observed or MIDAS2 imputed at 1080p)
        let obs_544 = mat.raw_values[mat.idx_544][r];
        let samples_544: Vec<f64> = if let Some(actual) = obs_544 {
            vec![actual]
        } else {
            let col_pos = expand_offset + mat.idx_544;
            draws
                .iter()
                .map(|d| scalers[mat.idx_544].inverse_transform(f64::from(d[r * ncols + col_pos])))
                .collect()
        };
        let (fps_544, _, _, _) = summarize_log_draws(&samples_544);

        // Offscreen 545 (observed or MIDAS2 + v2 GBDT ensemble imputed)
        let (fps_545, is_imp_545, samples_545) = match mat.idx_545 {
            Some(i545) => {
                if let Some(actual) = mat.raw_values[i545][r] {
                    (Some(actual), false, Some(vec![actual]))
                } else {
                    let col_pos = expand_offset + i545;
                    let midas_samples: Vec<f64> = draws
                        .iter()
                        .map(|d| {
                            let raw =
                                scalers[i545].inverse_transform(f64::from(d[r * ncols + col_pos]));
                            residual_calibrator.calibrate_fps(raw, rec.vendor, Some(is_mobile))
                        })
                        .collect();
                    let samples = if let Some(ctx) = v2_gbdt
                        && ctx.ensemble.is_fitted()
                    {
                        let gb_scores =
                            collect_gb_scores_for_row(&mat.numeric_cols, &mat.raw_values, r);
                        if gb_scores.is_empty() {
                            midas_samples
                        } else {
                            let feats = extract_features(
                                &rec.canonical_key,
                                rec.vendor,
                                Some(is_mobile),
                                &gb_scores,
                                ctx.bridge,
                                ctx.pci_arch,
                            );
                            let gbdt_q = ctx.ensemble.predict_quantiles(&feats);
                            blend_midas_and_gbdt_draws(&midas_samples, gbdt_q, ctx.weight)
                        }
                    } else {
                        midas_samples
                    };
                    let (geom_mean, _, _, _) = summarize_log_draws(&samples);
                    (Some(geom_mean), true, Some(samples))
                }
            }
            None => (None, false, None),
        };

        let observed_cols = mat.raw_values.iter().filter(|col| col[r].is_some()).count();

        // detect-gpu aligned FPS & tier: observed 544 when present; else calibrated imputed 545.
        let (
            align_fps,
            align_is_imp,
            align_std,
            align_ci_low,
            align_ci_high,
            align_tier,
            align_conf,
        ) = if let Some(actual) = obs_544 {
            (
                actual,
                false,
                0.0,
                actual,
                actual,
                tier_for_fps(actual),
                1.0,
            )
        } else if let Some(s545) = samples_545.as_deref() {
            let calibrated_545: Vec<f64> = s545
                .iter()
                .map(|&v| calibrator.calibrate(v, rec.is_mobile))
                .collect();
            let (_, std_val, ci_low, ci_high) = summarize_log_draws(&calibrated_545);
            let (selected_fps, selected_tier, conf) =
                select_imputed_fps_and_tier(&calibrated_545, observed_cols);
            (
                selected_fps,
                true,
                std_val,
                ci_low,
                ci_high,
                selected_tier,
                conf,
            )
        } else {
            let (_, std_val, ci_low, ci_high) = summarize_log_draws(&samples_544);
            let (selected_fps, selected_tier, conf) =
                select_imputed_fps_and_tier(&samples_544, observed_cols);
            (
                selected_fps,
                true,
                std_val,
                ci_low,
                ci_high,
                selected_tier,
                conf,
            )
        };

        let mut geekbench_scores = BTreeMap::new();
        for (c_idx, col_name) in mat.numeric_cols.iter().enumerate() {
            if col_name.starts_with("gb")
                && let Some(val) = mat.raw_values[c_idx][r]
            {
                geekbench_scores.insert(col_name.clone(), val);
            }
        }

        out.push(ImputedGpuRow {
            canonical_key: rec.canonical_key.clone(),
            display_name: rec.display_name.clone(),
            vendor: rec.vendor.as_str().to_owned(),
            is_mobile,
            aliases: rec.aliases.iter().cloned().collect(),
            detect_gpu_aligned_fps: align_fps,
            detect_gpu_is_imputed: align_is_imp,
            detect_gpu_fps_std: align_std,
            detect_gpu_ci95_low: align_ci_low,
            detect_gpu_ci95_high: align_ci_high,
            detect_gpu_tier: align_tier,
            tier_confidence: align_conf,
            manhattan_544_onscreen_fps: fps_544,
            manhattan_544_is_imputed: obs_544.is_none(),
            manhattan_545_offscreen_fps: fps_545,
            manhattan_545_is_imputed: is_imp_545,
            geekbench_scores,
        });
    }

    Ok(out)
}

/// Maps Manhattan FPS to `pmndrs/detect-gpu` tier `[0, 15, 30, 60]` (rounding FPS to the nearest
/// integer like `detect-gpu`'s `Math.round`).
pub fn tier_for_fps(fps: f64) -> usize {
    let rounded = fps.round();
    for (idx, &threshold) in DETECT_GPU_TIERS.iter().enumerate().rev() {
        if rounded >= threshold {
            return idx;
        }
    }
    0
}

fn build_standardized_dataframe(
    vendors: &[Vendor],
    is_mobile: &[Option<bool>],
    numeric_cols: &[String],
    raw_values: &[Vec<Option<f64>>],
    scalers: &[LogZScaler],
) -> Result<DataFrame> {
    let mut columns = Vec::with_capacity(2 + numeric_cols.len());
    columns.push((
        "vendor".to_owned(),
        Column::Categorical(
            vendors
                .iter()
                .map(|v| Some(v.as_str().to_owned()))
                .collect(),
        ),
    ));
    columns.push(("is_mobile".to_owned(), Column::Boolean(is_mobile.to_vec())));

    for (c_idx, col_name) in numeric_cols.iter().enumerate() {
        let scaler = scalers[c_idx];
        let vals = raw_values[c_idx]
            .iter()
            .map(|opt| opt.map(|v| scaler.transform(v)))
            .collect();
        columns.push((col_name.clone(), Column::Numeric(vals)));
    }

    DataFrame::new(columns)
}

fn gfx_expanded_indices(train_df: &DataFrame, numeric_cols: &[String]) -> Result<Vec<usize>> {
    let ds = Dataset::from_dataframe(train_df)?;
    let offset = expanded_numeric_offset(&ds.schema.col_types);
    Ok(numeric_cols
        .iter()
        .enumerate()
        .filter_map(|(i, name)| (!name.starts_with("gb")).then_some(offset + i))
        .collect())
}

fn expanded_numeric_offset(col_types: &[midas2::ColumnType]) -> usize {
    let mut offset = 0usize;
    for ct in col_types.iter().take(2) {
        offset += match ct {
            midas2::ColumnType::Cat(k) => *k,
            _ => 1,
        };
    }
    offset
}

fn summarize_log_draws(samples: &[f64]) -> (f64, f64, f64, f64) {
    let m = samples.len() as f64;
    let logs: Vec<f64> = samples.iter().map(|x| x.max(1e-6).ln()).collect();
    let mean_log = logs.iter().sum::<f64>() / m;
    let geom_mean = mean_log.exp();

    let mean_lin = samples.iter().sum::<f64>() / m;
    let var_lin = samples.iter().map(|x| (x - mean_lin).powi(2)).sum::<f64>() / (m - 1.0).max(1.0);
    let std_lin = var_lin.sqrt();

    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let low_idx = ((0.025 * (sorted.len() as f64 - 1.0)).floor() as usize).min(sorted.len() - 1);
    let high_idx = ((0.975 * (sorted.len() as f64 - 1.0)).ceil() as usize).min(sorted.len() - 1);
    (geom_mean, std_lin, sorted[low_idx], sorted[high_idx])
}

fn quantile(samples: &[f64], q: f64) -> f64 {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let pos = q.clamp(0.0, 1.0) * (sorted.len().saturating_sub(1) as f64);
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    let frac = pos - lo as f64;
    sorted[lo] * (1.0 - frac) + sorted[hi] * frac
}

fn select_imputed_fps_and_tier(samples: &[f64], observed_cols: usize) -> (f64, usize, f64) {
    let (geom_mean, _, _, _) = summarize_log_draws(samples);
    let (modal_tier, conf) = modal_tier_and_confidence(samples);
    if conf < 0.65 || (conf < 0.75 && observed_cols <= 2) {
        let fps = quantile(samples, 0.25);
        (fps, tier_for_fps(fps), conf)
    } else if geom_mean < 30.0 {
        let q = if conf < 0.75 || observed_cols <= 2 {
            0.25
        } else {
            0.35
        };
        let fps = quantile(samples, q);
        (fps, tier_for_fps(fps), conf)
    } else if conf < 0.75 {
        let fps = quantile(samples, 0.35);
        (fps, tier_for_fps(fps), conf)
    } else {
        (geom_mean, modal_tier, conf)
    }
}

fn modal_tier_and_confidence(samples: &[f64]) -> (usize, f64) {
    let mut counts = [0usize; 4];
    for &s in samples {
        counts[tier_for_fps(s)] += 1;
    }
    let mut best_tier = 0usize;
    let mut best_count = 0usize;
    for (t, &c) in counts.iter().enumerate() {
        if c > best_count {
            best_count = c;
            best_tier = t;
        }
    }
    (best_tier, best_count as f64 / samples.len() as f64)
}

fn compute_target_metrics(
    name: &str,
    pairs: &[(f64, Vec<f64>, usize)],
    use_conservative_rule: bool,
) -> TargetCvMetrics {
    let n = pairs.len() as f64;
    if pairs.is_empty() {
        return TargetCvMetrics {
            target_column: name.to_owned(),
            evaluated_gpus: 0,
            log_rmse: f64::NAN,
            log_mae: f64::NAN,
            mean_log_bias: f64::NAN,
            log_r2: f64::NAN,
            spearman_rho: f64::NAN,
            tier_exact_accuracy: f64::NAN,
            tier_within_one_accuracy: f64::NAN,
            ci95_coverage: f64::NAN,
            tier_confusion_matrix: [[0; 4]; 4],
            per_tier: (0..4)
                .map(|tier| TierCvMetrics {
                    tier,
                    count: 0,
                    mean_log_bias: 0.0,
                    exact_accuracy: 0.0,
                    upward_misclassification_rate: 0.0,
                })
                .collect(),
        };
    }

    let mut actual_logs = Vec::with_capacity(pairs.len());
    let mut pred_logs = Vec::with_capacity(pairs.len());
    let mut sq_err = 0.0f64;
    let mut abs_err = 0.0f64;
    let mut sum_bias = 0.0f64;
    let mut exact_tier = 0usize;
    let mut within_one_tier = 0usize;
    let mut covered = 0usize;
    let mut confusion = [[0usize; 4]; 4];
    let mut tier_counts = [0usize; 4];
    let mut tier_bias_sums = [0.0f64; 4];

    for (actual, draws, observed_cols) in pairs {
        let (geom_mean, _, ci_low, ci_high) = summarize_log_draws(draws);
        let (pred_fps, t_pred) = if use_conservative_rule {
            let (fps, tier, _) = select_imputed_fps_and_tier(draws, *observed_cols);
            (fps, tier)
        } else {
            (geom_mean, tier_for_fps(geom_mean))
        };
        let al = actual.max(1e-6).ln();
        let pl = pred_fps.max(1e-6).ln();
        actual_logs.push(al);
        pred_logs.push(pl);
        let diff = pl - al;
        sq_err += diff * diff;
        abs_err += diff.abs();
        sum_bias += diff;

        let t_actual = tier_for_fps(*actual);
        confusion[t_actual][t_pred] += 1;
        tier_counts[t_actual] += 1;
        tier_bias_sums[t_actual] += diff;
        if t_actual == t_pred {
            exact_tier += 1;
        }
        if t_actual.abs_diff(t_pred) <= 1 {
            within_one_tier += 1;
        }
        if *actual >= ci_low && *actual <= ci_high {
            covered += 1;
        }
    }

    let log_rmse = (sq_err / n).sqrt();
    let log_mae = abs_err / n;
    let mean_log_bias = sum_bias / n;
    let log_r2 = pearson_r2(&actual_logs, &pred_logs);
    let spearman_rho = spearman(&actual_logs, &pred_logs);
    let per_tier = (0..4)
        .map(|tier| {
            let count = tier_counts[tier];
            if count == 0 {
                TierCvMetrics {
                    tier,
                    count: 0,
                    mean_log_bias: 0.0,
                    exact_accuracy: 0.0,
                    upward_misclassification_rate: 0.0,
                }
            } else {
                let upward: usize = ((tier + 1)..4).map(|p| confusion[tier][p]).sum();
                TierCvMetrics {
                    tier,
                    count,
                    mean_log_bias: tier_bias_sums[tier] / count as f64,
                    exact_accuracy: confusion[tier][tier] as f64 / count as f64,
                    upward_misclassification_rate: upward as f64 / count as f64,
                }
            }
        })
        .collect();

    TargetCvMetrics {
        target_column: name.to_owned(),
        evaluated_gpus: pairs.len(),
        log_rmse,
        log_mae,
        mean_log_bias,
        log_r2,
        spearman_rho,
        tier_exact_accuracy: exact_tier as f64 / n,
        tier_within_one_accuracy: within_one_tier as f64 / n,
        ci95_coverage: covered as f64 / n,
        tier_confusion_matrix: confusion,
        per_tier,
    }
}

fn pearson_r2(x: &[f64], y: &[f64]) -> f64 {
    let n = x.len() as f64;
    let mx = x.iter().sum::<f64>() / n;
    let my = y.iter().sum::<f64>() / n;
    let mut num = 0.0f64;
    let mut vx = 0.0f64;
    let mut vy = 0.0f64;
    for (&xi, &yi) in x.iter().zip(y.iter()) {
        let dx = xi - mx;
        let dy = yi - my;
        num += dx * dy;
        vx += dx * dx;
        vy += dy * dy;
    }
    if vx <= 0.0 || vy <= 0.0 {
        return 0.0;
    }
    let r = num / (vx * vy).sqrt();
    r * r
}

fn spearman(x: &[f64], y: &[f64]) -> f64 {
    let rx = average_ranks(x);
    let ry = average_ranks(y);
    pearson_r2(&rx, &ry).sqrt() * {
        let n = rx.len() as f64;
        let mx = rx.iter().sum::<f64>() / n;
        let my = ry.iter().sum::<f64>() / n;
        let num: f64 = rx
            .iter()
            .zip(ry.iter())
            .map(|(&a, &b)| (a - mx) * (b - my))
            .sum();
        if num >= 0.0 { 1.0 } else { -1.0 }
    }
}

fn average_ranks(vals: &[f64]) -> Vec<f64> {
    let mut indexed: Vec<(usize, f64)> = vals.iter().copied().enumerate().collect();
    indexed.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mut ranks = vec![0.0f64; vals.len()];
    let mut i = 0usize;
    while i < indexed.len() {
        let mut j = i + 1;
        while j < indexed.len() && (indexed[j].1 - indexed[i].1).abs() == 0.0 {
            j += 1;
        }
        let avg_rank = 0.5 * ((i + 1) as f64 + j as f64);
        for &(orig_idx, _) in &indexed[i..j] {
            ranks[orig_idx] = avg_rank;
        }
        i = j;
    }
    ranks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_z_scaler_round_trips() {
        let vals = vec![Some(10.0), Some(100.0), None, Some(1000.0)];
        let scaler = LogZScaler::fit(&vals);
        assert_eq!(scaler.observed_count, 3);
        let z = scaler.transform(100.0);
        assert!(z.abs() < 1e-6);
        let back = scaler.inverse_transform(z);
        assert!((back - 100.0).abs() < 1e-6);
    }

    #[test]
    fn tier_thresholds_match_detect_gpu() {
        assert_eq!(tier_for_fps(0.0), 0);
        assert_eq!(tier_for_fps(14.4), 0);
        assert_eq!(tier_for_fps(15.0), 1);
        assert_eq!(tier_for_fps(29.4), 1);
        assert_eq!(tier_for_fps(30.0), 2);
        assert_eq!(tier_for_fps(59.4), 2);
        assert_eq!(tier_for_fps(59.946), 3);
        assert_eq!(tier_for_fps(60.0), 3);
        assert_eq!(tier_for_fps(200.0), 3);
    }

    #[test]
    fn frame_time_calibrator_recovers_synthetic_dt_and_never_inflates() {
        let mut raw_544 = Vec::new();
        let mut raw_545 = Vec::new();
        let mut raw_px = Vec::new();
        let mut is_mobile = Vec::new();

        // 12 mobile rows with dt = 0.0020s
        for i in 0..12 {
            let f545 = 10.0 + f64::from(i) * 3.5;
            raw_545.push(Some(f545));
            raw_544.push(Some(f545 / (1.0 + 0.0020 * f545)));
            raw_px.push(Some(1_920.0 * 1_080.0));
            is_mobile.push(Some(true));
        }
        // 12 desktop rows with dt = 0.0050s
        for i in 0..12 {
            let f545 = 10.0 + f64::from(i) * 3.5;
            raw_545.push(Some(f545));
            raw_544.push(Some(f545 / (1.0 + 0.0050 * f545)));
            raw_px.push(Some(1_920.0 * 1_080.0));
            is_mobile.push(Some(false));
        }

        let cal =
            FrameTimeCalibrator::fit(&[raw_544, raw_px, raw_545], &is_mobile, 0, Some(1), Some(2));
        assert!((cal.dt_mobile_secs - 0.0020).abs() < 1e-4);
        assert!((cal.dt_desktop_secs - 0.0050).abs() < 1e-4);

        for fps in [1.0, 5.0, 10.0, 30.0, 60.0, 200.0] {
            let m = cal.calibrate(fps, Some(true));
            let d = cal.calibrate(fps, Some(false));
            assert!(m > 0.0 && m <= fps);
            assert!(d > 0.0 && d <= fps);
            assert!(m > d);
        }
        assert!(cal.calibrate(60.0, Some(false)) > cal.calibrate(30.0, Some(false)));
        assert_eq!(cal.calibrate(0.0, Some(false)), 0.0);
    }

    #[test]
    fn modal_tier_breaks_ties_conservatively_toward_lower_tier() {
        let (tier, conf) = modal_tier_and_confidence(&[10.0, 20.0]);
        assert_eq!(tier, 0);
        assert!((conf - 0.5).abs() < 1e-6);

        let (tier2, conf2) = modal_tier_and_confidence(&[20.0, 40.0, 22.0, 45.0]);
        assert_eq!(tier2, 1);
        assert!((conf2 - 0.5).abs() < 1e-6);
    }

    #[test]
    fn conservative_quantile_used_for_low_end_or_borderline_uncertain_rows() {
        // Low-end spread across tiers -> low confidence (< 0.75) triggers p25.
        let spread = vec![10.0, 12.0, 14.0, 20.0, 24.0, 28.0, 34.0, 40.0];
        let (fps_low_conf, tier_low_conf, conf) = select_imputed_fps_and_tier(&spread, 5);
        assert!(conf < 0.75);
        assert!((fps_low_conf - quantile(&spread, 0.25)).abs() < 1e-6);
        assert_eq!(tier_low_conf, tier_for_fps(fps_low_conf));

        // Low-end high confidence (>= 0.75) with sparse observations (<= 2) uses p25 < p35.
        let tight_low = vec![18.0, 19.0, 20.0, 21.0, 22.0, 23.0, 24.0, 25.0];
        let (fps_sparse, _, conf_tight) = select_imputed_fps_and_tier(&tight_low, 2);
        let (fps_dense, _, _) = select_imputed_fps_and_tier(&tight_low, 4);
        assert!(conf_tight >= 0.75);
        assert!(fps_sparse < fps_dense);

        // Sparse low-confidence row with geom_mean >= 30.0 (e.g. allwinner a23, actions atm7029)
        // must still apply conservative p25 rather than p35.
        let sparse_mid = vec![12.0, 18.0, 25.0, 35.0, 48.0, 62.0, 80.0, 100.0];
        let (fps_sparse_mid, _, conf_sparse_mid) = select_imputed_fps_and_tier(&sparse_mid, 2);
        assert!(conf_sparse_mid < 0.75);
        assert!((fps_sparse_mid - quantile(&sparse_mid, 0.25)).abs() < 1e-6);

        // High-confidence T3 rows are not unnecessarily demoted.
        let t3_draws = vec![62.0, 65.0, 68.0, 70.0, 72.0, 75.0, 78.0, 80.0];
        let (_, t3_tier, t3_conf) = select_imputed_fps_and_tier(&t3_draws, 2);
        assert_eq!(t3_tier, 3);
        assert!((t3_conf - 1.0).abs() < 1e-6);
    }

    #[test]
    fn monotonic_log_curve_is_non_decreasing_everywhere() {
        // Non-monotonic noisy synthetic observations with systematic low-end overestimation.
        let mut pairs = Vec::new();
        for i in 0..40 {
            let x = 1.5 + f64::from(i) * 0.08;
            let bias = if x < 2.8 { -0.35 } else { 0.0 };
            let noise = if i % 2 == 0 { 0.08 } else { -0.08 };
            pairs.push((x, x + bias + noise));
        }
        let curve = MonotonicLogCurve::fit(&pairs);
        assert!(!curve.knots.is_empty());

        let mut prev = f64::NEG_INFINITY;
        for step in -20..120 {
            let x = f64::from(step) * 0.05;
            let y = curve.calibrate_log(x);
            assert!(
                y >= prev - 1e-12,
                "monotonicity violated at x={x}: {y} < {prev}"
            );
            prev = y;
        }
        // Low-end predictions should be pulled downward.
        assert!(curve.calibrate_log(2.0) < 2.0);
    }

    #[test]
    fn residual_calibrator_respects_hierarchical_fallback() {
        let mut pts = Vec::new();
        // 20 Qualcomm mobile points with -0.30 log shift
        for i in 0..20 {
            let x = 2.0 + f64::from(i) * 0.1;
            pts.push((Vendor::Qualcomm, Some(true), x, x - 0.30));
        }
        // Only 5 ARM mobile points (below min_samples=15 -> should fall back to mobile)
        for i in 0..5 {
            let x = 2.0 + f64::from(i) * 0.1;
            pts.push((Vendor::Arm, Some(true), x, x + 0.50));
        }
        let cal = LogResidualCalibrator::fit(&pts, 15);
        assert!(cal.by_vendor_mobile.contains_key("qualcomm:mobile"));
        assert!(!cal.by_vendor_mobile.contains_key("arm:mobile"));
        assert!(cal.mobile.is_some());
        assert!(cal.desktop.is_none());
        assert!(cal.global.is_some());

        let q_cal = cal.calibrate_fps(20.0, Vendor::Qualcomm, Some(true));
        assert!(q_cal < 20.0);
        // Desktop falls back to global since desktop bucket has < 15 samples.
        let d_cal = cal.calibrate_fps(20.0, Vendor::Nvidia, Some(false));
        assert!(d_cal > 0.0 && d_cal.is_finite());
    }

    #[test]
    fn tier_sample_weights_upweight_rare_low_tiers_and_keep_unlabeled_at_one() {
        let mut raw_544 = Vec::new();
        let mut is_mobile = Vec::new();
        // 1 T0, 4 T1, 16 T3, 2 unlabeled
        raw_544.push(Some(8.0));
        is_mobile.push(Some(true));
        for _ in 0..4 {
            raw_544.push(Some(20.0));
            is_mobile.push(Some(true));
        }
        for _ in 0..16 {
            raw_544.push(Some(60.0));
            is_mobile.push(Some(false));
        }
        raw_544.push(None);
        is_mobile.push(None);
        raw_544.push(None);
        is_mobile.push(Some(false));

        let ft = FrameTimeCalibrator::default();
        let weights = compute_tier_sample_weights(&[raw_544], &is_mobile, 0, None, &ft);
        assert_eq!(weights.len(), 23);
        assert!(weights[0] > weights[1]);
        assert!(weights[1] > weights[5]);
        assert!((weights[21] - 1.0).abs() < 1e-6);
        assert!((weights[22] - 1.0).abs() < 1e-6);
        for &w in &weights {
            assert!((MIN_SAMPLE_WEIGHT as f32..=MAX_SAMPLE_WEIGHT as f32).contains(&w));
        }
    }
}
