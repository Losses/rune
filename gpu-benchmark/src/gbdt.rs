//! Pure-Rust, zero-external-ML-dependency Gradient Boosted Decision Trees (GBDT)
//! with native missing-value (`NaN`) split routing, L2/Huber regression, and
//! Friedman quantile (pinball loss) regression.

use rand::SeedableRng;
use rand::rngs::StdRng;
use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};

/// Loss function minimized by [`GbdtModel`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum GbdtLoss {
    /// Standard weighted squared-error (L2) loss.
    SquaredError,
    /// Robust Huber loss with transition threshold `delta`.
    Huber { delta: f64 },
    /// Pinball loss for conditional quantile `alpha` in `(0, 1)`.
    Quantile { alpha: f64 },
}

/// Training hyperparameters for [`GbdtModel`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct GbdtConfig {
    pub n_estimators: usize,
    pub learning_rate: f64,
    pub max_depth: usize,
    pub min_child_samples: usize,
    pub min_child_weight: f64,
    pub l2_reg: f64,
    pub col_subsample: f64,
    pub row_subsample: f64,
    pub max_bins: usize,
    pub seed: u64,
    pub loss: GbdtLoss,
}

impl Default for GbdtConfig {
    fn default() -> Self {
        Self {
            n_estimators: 220,
            learning_rate: 0.04,
            max_depth: 4,
            min_child_samples: 8,
            min_child_weight: 5.0,
            l2_reg: 6.0,
            col_subsample: 0.8,
            row_subsample: 0.85,
            max_bins: 64,
            seed: 42,
            loss: GbdtLoss::Huber { delta: 0.35 },
        }
    }
}

/// One node in a serialized regression tree.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TreeNode {
    Split {
        feature: usize,
        threshold: f64,
        missing_left: bool,
        left: usize,
        right: usize,
    },
    Leaf {
        value: f64,
    },
}

/// Flat array-backed binary regression tree with native `NaN` routing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecisionTree {
    pub nodes: Vec<TreeNode>,
}

impl DecisionTree {
    #[inline]
    pub fn predict_one(&self, x: &[f64]) -> f64 {
        if self.nodes.is_empty() {
            return 0.0;
        }
        let mut idx = 0usize;
        loop {
            match self.nodes[idx] {
                TreeNode::Leaf { value } => return value,
                TreeNode::Split {
                    feature,
                    threshold,
                    missing_left,
                    left,
                    right,
                } => {
                    let v = x.get(feature).copied().unwrap_or(f64::NAN);
                    let go_left = if v.is_nan() {
                        missing_left
                    } else {
                        v <= threshold
                    };
                    idx = if go_left { left } else { right };
                }
            }
        }
    }
}

/// Deterministic pure-Rust GBDT regressor.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GbdtModel {
    pub base_score: f64,
    pub learning_rate: f64,
    pub trees: Vec<DecisionTree>,
}

/// Bundled mean/Huber + quantile (`p25`, `p50`, `p75`) GBDT ensemble in `ln(FPS)` space.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QuantileGbdtEnsemble {
    pub mean_model: GbdtModel,
    pub p25_model: GbdtModel,
    pub p50_model: GbdtModel,
    pub p75_model: GbdtModel,
}

impl QuantileGbdtEnsemble {
    /// Trains the full 4-model ensemble (`mean/Huber`, `p25`, `p50`, `p75`) on `(x, y, weights)`.
    pub fn fit(x: &[Vec<f64>], y: &[f64], weights: &[f64], base_cfg: &GbdtConfig) -> Self {
        let mean_model = GbdtModel::fit(x, y, weights, base_cfg);

        let mut q_cfg = *base_cfg;
        q_cfg.n_estimators = (base_cfg.n_estimators * 3 / 4).max(80);
        q_cfg.max_depth = base_cfg.max_depth.min(3);

        q_cfg.loss = GbdtLoss::Quantile { alpha: 0.25 };
        q_cfg.seed = base_cfg.seed.wrapping_add(101);
        let p25_model = GbdtModel::fit(x, y, weights, &q_cfg);

        q_cfg.loss = GbdtLoss::Quantile { alpha: 0.50 };
        q_cfg.seed = base_cfg.seed.wrapping_add(202);
        let p50_model = GbdtModel::fit(x, y, weights, &q_cfg);

        q_cfg.loss = GbdtLoss::Quantile { alpha: 0.75 };
        q_cfg.seed = base_cfg.seed.wrapping_add(303);
        let p75_model = GbdtModel::fit(x, y, weights, &q_cfg);

        Self {
            mean_model,
            p25_model,
            p50_model,
            p75_model,
        }
    }

    /// Returns `true` when the ensemble contains fitted trees.
    pub fn is_fitted(&self) -> bool {
        !self.mean_model.trees.is_empty()
    }

    /// Predicts `(mean, p25, p50, p75)` in `ln(FPS)` space with non-crossing quantile ordering.
    #[inline]
    pub fn predict_quantiles(&self, row: &[f64]) -> (f64, f64, f64, f64) {
        let mean = self.mean_model.predict_one(row);
        let raw_p25 = self.p25_model.predict_one(row);
        let raw_p50 = self.p50_model.predict_one(row);
        let raw_p75 = self.p75_model.predict_one(row);

        let mut qs = [raw_p25, raw_p50, raw_p75];
        qs.sort_by(f64::total_cmp);
        (mean, qs[0], qs[1], qs[2])
    }
}

impl GbdtModel {
    /// Fits a deterministic GBDT regressor on row-major feature matrix `x`, target `y`,
    /// and non-negative sample weights `weights`.
    pub fn fit(x: &[Vec<f64>], y: &[f64], weights: &[f64], config: &GbdtConfig) -> Self {
        let n = x.len();
        if n == 0 || y.len() != n || weights.len() != n {
            return Self::default();
        }
        let n_features = x[0].len();
        if n_features == 0 {
            return Self::default();
        }

        let all_idxs: Vec<usize> = (0..n).collect();
        let base_score = match config.loss {
            GbdtLoss::SquaredError | GbdtLoss::Huber { .. } => {
                let sw: f64 = weights.iter().sum();
                if sw <= 0.0 {
                    0.0
                } else {
                    y.iter()
                        .zip(weights.iter())
                        .map(|(&yi, &wi)| yi * wi)
                        .sum::<f64>()
                        / sw
                }
            }
            GbdtLoss::Quantile { alpha } => weighted_quantile(y, weights, &all_idxs, alpha),
        };

        // Precompute column-major feature values and quantile split thresholds once.
        let mut col_vals: Vec<Vec<f64>> = vec![Vec::with_capacity(n); n_features];
        for row in x {
            for (f, &v) in row.iter().enumerate() {
                col_vals[f].push(v);
            }
        }
        let thresholds: Vec<Vec<f64>> = col_vals
            .iter()
            .map(|col| compute_quantile_thresholds(col, config.max_bins))
            .collect();

        // Pre-bin each feature value to its bin index (u16::MAX represents NaN).
        let mut binned_cols: Vec<Vec<u16>> = Vec::with_capacity(n_features);
        for f in 0..n_features {
            let ths = &thresholds[f];
            let mut bcol = Vec::with_capacity(n);
            for &v in &col_vals[f] {
                if v.is_nan() {
                    bcol.push(u16::MAX);
                } else {
                    let bin = ths.partition_point(|&t| v > t);
                    bcol.push(bin as u16);
                }
            }
            binned_cols.push(bcol);
        }

        let mut preds = vec![base_score; n];
        let mut grads = vec![0.0f64; n];
        let mut hess = vec![0.0f64; n];
        let mut trees = Vec::with_capacity(config.n_estimators);

        let mut rng = StdRng::seed_from_u64(config.seed);
        let mut feature_order: Vec<usize> = (0..n_features).collect();
        let mut row_order: Vec<usize> = (0..n).collect();
        let n_sub_features = ((n_features as f64) * config.col_subsample.clamp(0.1, 1.0))
            .ceil()
            .clamp(1.0, n_features as f64) as usize;
        let n_sub_rows = ((n as f64) * config.row_subsample.clamp(0.1, 1.0))
            .ceil()
            .clamp(1.0, n as f64) as usize;

        for _ in 0..config.n_estimators {
            for i in 0..n {
                let w = weights[i].max(0.0);
                let diff = preds[i] - y[i];
                match config.loss {
                    GbdtLoss::SquaredError => {
                        grads[i] = w * diff;
                        hess[i] = w;
                    }
                    GbdtLoss::Huber { delta } => {
                        if diff.abs() <= delta {
                            grads[i] = w * diff;
                            hess[i] = w;
                        } else {
                            grads[i] = w * delta * diff.signum();
                            hess[i] = w * 0.1;
                        }
                    }
                    GbdtLoss::Quantile { alpha } => {
                        let residual = y[i] - preds[i];
                        grads[i] = if residual > 0.0 {
                            -w * alpha
                        } else if residual < 0.0 {
                            w * (1.0 - alpha)
                        } else {
                            0.0
                        };
                        hess[i] = w;
                    }
                }
            }

            let active_features: Vec<usize> = if n_sub_features < n_features {
                feature_order.shuffle(&mut rng);
                feature_order[..n_sub_features].to_vec()
            } else {
                feature_order.clone()
            };

            let active_rows: Vec<usize> = if n_sub_rows < n {
                row_order.shuffle(&mut rng);
                row_order[..n_sub_rows].to_vec()
            } else {
                row_order.clone()
            };

            let mut nodes = Vec::new();
            build_tree_recursive(
                &BuildContext {
                    binned_cols: &binned_cols,
                    thresholds: &thresholds,
                    y,
                    preds: &preds,
                    weights,
                    grads: &grads,
                    hess: &hess,
                    active_features: &active_features,
                    config,
                },
                &active_rows,
                0,
                &mut nodes,
            );
            let tree = DecisionTree { nodes };

            for (i, row) in x.iter().enumerate() {
                preds[i] += config.learning_rate * tree.predict_one(row);
            }
            trees.push(tree);
        }

        Self {
            base_score,
            learning_rate: config.learning_rate,
            trees,
        }
    }

    #[inline]
    pub fn predict_one(&self, row: &[f64]) -> f64 {
        let mut out = self.base_score;
        for tree in &self.trees {
            out += self.learning_rate * tree.predict_one(row);
        }
        out
    }

    #[cfg(test)]
    pub fn predict(&self, x: &[Vec<f64>]) -> Vec<f64> {
        x.iter().map(|row| self.predict_one(row)).collect()
    }
}

struct BuildContext<'a> {
    binned_cols: &'a [Vec<u16>],
    thresholds: &'a [Vec<f64>],
    y: &'a [f64],
    preds: &'a [f64],
    weights: &'a [f64],
    grads: &'a [f64],
    hess: &'a [f64],
    active_features: &'a [usize],
    config: &'a GbdtConfig,
}

fn leaf_value(ctx: &BuildContext<'_>, rows: &[usize]) -> f64 {
    let mut g_sum = 0.0;
    let mut h_sum = 0.0;
    for &r in rows {
        g_sum += ctx.grads[r];
        h_sum += ctx.hess[r];
    }
    match ctx.config.loss {
        GbdtLoss::SquaredError => -g_sum / (h_sum + ctx.config.l2_reg),
        GbdtLoss::Huber { .. } => (-g_sum / (h_sum + ctx.config.l2_reg)).clamp(-2.5, 2.5),
        GbdtLoss::Quantile { alpha } => {
            let residuals: Vec<f64> = rows.iter().map(|&r| ctx.y[r] - ctx.preds[r]).collect();
            let ws: Vec<f64> = rows.iter().map(|&r| ctx.weights[r].max(0.0)).collect();
            let local_idxs: Vec<usize> = (0..rows.len()).collect();
            let raw_q = weighted_quantile(&residuals, &ws, &local_idxs, alpha);
            let w_sum: f64 = ws.iter().sum();
            let shrink = w_sum / (w_sum + ctx.config.l2_reg);
            (raw_q * shrink).clamp(-2.5, 2.5)
        }
    }
}

fn build_tree_recursive(
    ctx: &BuildContext<'_>,
    rows: &[usize],
    depth: usize,
    nodes: &mut Vec<TreeNode>,
) -> usize {
    let my_idx = nodes.len();
    nodes.push(TreeNode::Leaf { value: 0.0 });

    if depth >= ctx.config.max_depth || rows.len() < ctx.config.min_child_samples * 2 {
        nodes[my_idx] = TreeNode::Leaf {
            value: leaf_value(ctx, rows),
        };
        return my_idx;
    }

    let mut g_tot = 0.0;
    let mut h_tot = 0.0;
    for &r in rows {
        g_tot += ctx.grads[r];
        h_tot += ctx.hess[r];
    }
    if h_tot < ctx.config.min_child_weight * 2.0 {
        nodes[my_idx] = TreeNode::Leaf {
            value: leaf_value(ctx, rows),
        };
        return my_idx;
    }

    let l2 = ctx.config.l2_reg;
    let parent_score = (g_tot * g_tot) / (h_tot + l2);
    let min_samples = ctx.config.min_child_samples;
    let min_weight = ctx.config.min_child_weight;

    let mut best_gain = 1e-7f64;
    let mut best_split: Option<(usize, usize, f64, bool)> = None;

    for &f in ctx.active_features {
        let ths = &ctx.thresholds[f];
        if ths.is_empty() {
            continue;
        }
        let n_bins = ths.len() + 1;
        let mut bin_g = vec![0.0f64; n_bins];
        let mut bin_h = vec![0.0f64; n_bins];
        let mut bin_n = vec![0usize; n_bins];
        let mut nan_g = 0.0f64;
        let mut nan_h = 0.0f64;
        let mut nan_n = 0usize;

        let bcol = &ctx.binned_cols[f];
        for &r in rows {
            let b = bcol[r];
            if b == u16::MAX {
                nan_g += ctx.grads[r];
                nan_h += ctx.hess[r];
                nan_n += 1;
            } else {
                let bi = usize::from(b);
                bin_g[bi] += ctx.grads[r];
                bin_h[bi] += ctx.hess[r];
                bin_n[bi] += 1;
            }
        }

        let fin_g = g_tot - nan_g;
        let fin_h = h_tot - nan_h;
        let fin_n = rows.len() - nan_n;
        if fin_n == 0 {
            continue;
        }

        let mut left_g = 0.0;
        let mut left_h = 0.0;
        let mut left_n = 0usize;
        for b in 0..ths.len() {
            left_g += bin_g[b];
            left_h += bin_h[b];
            left_n += bin_n[b];
            let right_g = fin_g - left_g;
            let right_h = fin_h - left_h;
            let right_n = fin_n - left_n;

            // Candidate 1: route missing values to the left child.
            {
                let lg = left_g + nan_g;
                let lh = left_h + nan_h;
                let ln = left_n + nan_n;
                if ln >= min_samples
                    && right_n >= min_samples
                    && lh >= min_weight
                    && right_h >= min_weight
                {
                    let gain = 0.5
                        * ((lg * lg) / (lh + l2) + (right_g * right_g) / (right_h + l2)
                            - parent_score);
                    if gain > best_gain {
                        best_gain = gain;
                        best_split = Some((f, b, ths[b], true));
                    }
                }
            }

            // Candidate 2: route missing values to the right child.
            if nan_n > 0 {
                let rg = right_g + nan_g;
                let rh = right_h + nan_h;
                let rn = right_n + nan_n;
                if left_n >= min_samples
                    && rn >= min_samples
                    && left_h >= min_weight
                    && rh >= min_weight
                {
                    let gain = 0.5
                        * ((left_g * left_g) / (left_h + l2) + (rg * rg) / (rh + l2)
                            - parent_score);
                    if gain > best_gain {
                        best_gain = gain;
                        best_split = Some((f, b, ths[b], false));
                    }
                }
            }
        }
    }

    let Some((feature, bin_threshold, threshold, missing_left)) = best_split else {
        nodes[my_idx] = TreeNode::Leaf {
            value: leaf_value(ctx, rows),
        };
        return my_idx;
    };

    let bcol = &ctx.binned_cols[feature];
    let mut left_rows = Vec::new();
    let mut right_rows = Vec::new();
    for &r in rows {
        let b = bcol[r];
        let go_left = if b == u16::MAX {
            missing_left
        } else {
            usize::from(b) <= bin_threshold
        };
        if go_left {
            left_rows.push(r);
        } else {
            right_rows.push(r);
        }
    }

    if left_rows.is_empty() || right_rows.is_empty() {
        nodes[my_idx] = TreeNode::Leaf {
            value: leaf_value(ctx, rows),
        };
        return my_idx;
    }

    let left_idx = build_tree_recursive(ctx, &left_rows, depth + 1, nodes);
    let right_idx = build_tree_recursive(ctx, &right_rows, depth + 1, nodes);
    nodes[my_idx] = TreeNode::Split {
        feature,
        threshold,
        missing_left,
        left: left_idx,
        right: right_idx,
    };
    my_idx
}

fn compute_quantile_thresholds(col: &[f64], max_bins: usize) -> Vec<f64> {
    let mut finite: Vec<f64> = col.iter().copied().filter(|v| v.is_finite()).collect();
    if finite.len() < 2 {
        return Vec::new();
    }
    finite.sort_by(f64::total_cmp);
    finite.dedup_by(|a, b| (*a - *b).abs() <= 1e-12);
    if finite.len() < 2 {
        return Vec::new();
    }

    let max_splits = max_bins.saturating_sub(1).max(1);
    if finite.len() - 1 <= max_splits {
        return finite.windows(2).map(|w| 0.5 * (w[0] + w[1])).collect();
    }

    let mut out = Vec::with_capacity(max_splits);
    for k in 1..=max_splits {
        let idx = (k * (finite.len() - 1)) / (max_splits + 1);
        let next = (idx + 1).min(finite.len() - 1);
        let mid = 0.5 * (finite[idx] + finite[next]);
        if out
            .last()
            .is_none_or(|&prev: &f64| (mid - prev).abs() > 1e-12)
        {
            out.push(mid);
        }
    }
    out
}

fn weighted_quantile(vals: &[f64], weights: &[f64], idxs: &[usize], alpha: f64) -> f64 {
    if idxs.is_empty() {
        return 0.0;
    }
    let mut pairs: Vec<(f64, f64)> = idxs
        .iter()
        .map(|&i| (vals[i], weights[i].max(0.0)))
        .filter(|&(v, w)| v.is_finite() && w > 0.0)
        .collect();
    if pairs.is_empty() {
        return 0.0;
    }
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let total_w: f64 = pairs.iter().map(|&(_, w)| w).sum();
    if total_w <= 0.0 {
        return pairs[pairs.len() / 2].0;
    }
    let target = alpha.clamp(0.0, 1.0) * total_w;
    let mut acc = 0.0;
    for &(v, w) in &pairs {
        acc += w;
        if acc >= target {
            return v;
        }
    }
    pairs.last().map_or(0.0, |&(v, _)| v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gbdt_fits_nonlinear_function_accurately() {
        let mut x = Vec::new();
        let mut y = Vec::new();
        let mut w = Vec::new();
        for i in 0..200 {
            let a = (i as f64) / 200.0 * 4.0 - 2.0;
            let b = ((i * 37) % 200) as f64 / 200.0 * 2.0 - 1.0;
            x.push(vec![a, b]);
            y.push(a * a + 1.5 * b);
            w.push(1.0);
        }
        let cfg = GbdtConfig {
            n_estimators: 120,
            learning_rate: 0.08,
            max_depth: 4,
            min_child_samples: 4,
            min_child_weight: 2.0,
            l2_reg: 1.0,
            col_subsample: 1.0,
            row_subsample: 1.0,
            max_bins: 64,
            seed: 7,
            loss: GbdtLoss::SquaredError,
        };
        let model = GbdtModel::fit(&x, &y, &w, &cfg);
        let preds = model.predict(&x);
        let rmse = (preds
            .iter()
            .zip(y.iter())
            .map(|(p, t)| (p - t).powi(2))
            .sum::<f64>()
            / y.len() as f64)
            .sqrt();
        assert!(rmse < 0.25, "expected RMSE < 0.25, got {rmse}");
    }

    #[test]
    fn gbdt_routes_missing_values_natively() {
        let mut x = Vec::new();
        let mut y = Vec::new();
        let mut w = Vec::new();
        for i in 0..120 {
            if i < 40 {
                // Low finite group
                x.push(vec![1.0 + (i as f64) * 0.01]);
                y.push(10.0);
            } else if i < 80 {
                // High finite group
                x.push(vec![5.0 + ((i - 40) as f64) * 0.01]);
                y.push(50.0);
            } else {
                // Missing feature correlates with the high group!
                x.push(vec![f64::NAN]);
                y.push(50.0);
            }
            w.push(1.0);
        }
        let cfg = GbdtConfig {
            n_estimators: 40,
            learning_rate: 0.15,
            max_depth: 2,
            min_child_samples: 5,
            min_child_weight: 2.0,
            l2_reg: 1.0,
            col_subsample: 1.0,
            row_subsample: 1.0,
            max_bins: 32,
            seed: 13,
            loss: GbdtLoss::SquaredError,
        };
        let model = GbdtModel::fit(&x, &y, &w, &cfg);
        let low_pred = model.predict_one(&[1.2]);
        let high_pred = model.predict_one(&[5.2]);
        let nan_pred = model.predict_one(&[f64::NAN]);
        assert!((low_pred - 10.0).abs() < 2.0, "low_pred={low_pred}");
        assert!((high_pred - 50.0).abs() < 2.0, "high_pred={high_pred}");
        assert!(
            (nan_pred - 50.0).abs() < 2.0,
            "missing value should route to high group: nan_pred={nan_pred}"
        );
    }

    #[test]
    fn quantile_ensemble_preserves_ordering_and_spread() {
        let mut x = Vec::new();
        let mut y = Vec::new();
        let mut w = Vec::new();
        for i in 0..180 {
            let group = if i < 90 { 0.0 } else { 1.0 };
            let noise = ((i % 9) as f64 - 4.0) * 0.25;
            x.push(vec![group]);
            y.push(2.0 + group * 2.0 + noise);
            w.push(1.0);
        }
        let cfg = GbdtConfig {
            n_estimators: 60,
            learning_rate: 0.08,
            max_depth: 2,
            min_child_samples: 5,
            min_child_weight: 2.0,
            l2_reg: 1.0,
            col_subsample: 1.0,
            row_subsample: 1.0,
            max_bins: 16,
            seed: 99,
            loss: GbdtLoss::Huber { delta: 0.35 },
        };
        let ens = QuantileGbdtEnsemble::fit(&x, &y, &w, &cfg);
        for g in [0.0, 1.0] {
            let (mean, p25, p50, p75) = ens.predict_quantiles(&[g]);
            assert!(
                p25 <= p50 && p50 <= p75,
                "ordering violated: {p25}, {p50}, {p75}"
            );
            assert!(p75 - p25 > 0.3, "expected meaningful IQR: {p25}..{p75}");
            assert!((mean - (2.0 + g * 2.0)).abs() < 0.3, "mean={mean}");
        }
    }

    #[test]
    fn gbdt_round_trips_through_serde_json() {
        let x = vec![
            vec![1.0, f64::NAN],
            vec![2.0, 3.0],
            vec![3.0, 1.0],
            vec![4.0, 5.0],
        ];
        let y = vec![1.0, 2.0, 2.5, 4.0];
        let w = vec![1.0; 4];
        let cfg = GbdtConfig {
            n_estimators: 10,
            learning_rate: 0.1,
            max_depth: 2,
            min_child_samples: 1,
            min_child_weight: 0.5,
            l2_reg: 1.0,
            col_subsample: 1.0,
            row_subsample: 1.0,
            max_bins: 16,
            seed: 1,
            loss: GbdtLoss::SquaredError,
        };
        let model = GbdtModel::fit(&x, &y, &w, &cfg);
        let json = serde_json::to_string(&model).expect("serialize gbdt");
        let restored: GbdtModel = serde_json::from_str(&json).expect("deserialize gbdt");
        for row in &x {
            let a = model.predict_one(row);
            let b = restored.predict_one(row);
            assert!((a - b).abs() < 1e-12);
        }
    }
}
