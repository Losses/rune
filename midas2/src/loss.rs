//! Mixed-type loss functions and masked loss computation (ports `MIDAS2/custom_loss.py`).

use anyhow::{Result, bail};

use crate::processing::ColumnType;

/// Loss weights across column types.
#[derive(Debug, Clone, Copy)]
pub struct LossWeights {
    pub num_adj: f32,
    pub cat_adj: f32,
    pub bin_adj: f32,
    pub pos_adj: f32,
}

impl Default for LossWeights {
    fn default() -> Self {
        Self {
            num_adj: 1.0,
            cat_adj: 1.0,
            bin_adj: 1.0,
            pos_adj: 1.0,
        }
    }
}

/// Computes elementwise and masked mixed-type losses matching PyTorch `MixedLoss`.
#[derive(Debug, Clone)]
pub struct MixedLoss {
    pub total_cols: usize,
    pub num_idx: Vec<usize>,
    pub bin_idx: Vec<usize>,
    pub pos_idx: Vec<usize>,
    pub cat_slices: Vec<(usize, usize)>,
    pub weights: LossWeights,
}

impl MixedLoss {
    /// Builds a [`MixedLoss`] dispatcher from column specifications.
    pub fn new(col_types: &[ColumnType], weights: LossWeights) -> Self {
        let mut num_idx = Vec::new();
        let mut bin_idx = Vec::new();
        let mut pos_idx = Vec::new();
        let mut cat_slices = Vec::new();

        let mut c = 0usize;
        for &col in col_types {
            match col {
                ColumnType::Num => {
                    num_idx.push(c);
                    c += 1;
                }
                ColumnType::Bin => {
                    bin_idx.push(c);
                    c += 1;
                }
                ColumnType::Pos => {
                    pos_idx.push(c);
                    c += 1;
                }
                ColumnType::Cat(k) => {
                    cat_slices.push((c, k));
                    c += k;
                }
            }
        }

        Self {
            total_cols: c,
            num_idx,
            bin_idx,
            pos_idx,
            cat_slices,
            weights,
        }
    }

    /// Computes per-element loss matrix matching `MixedLoss.__call__(pred, target)`.
    pub fn elementwise(&self, pred: &[f32], target: &[f32], rows: usize) -> Result<Vec<f32>> {
        let expected = rows * self.total_cols;
        if pred.len() != expected || target.len() != expected {
            bail!(
                "Shape mismatch in MixedLoss::elementwise: pred={}, target={}, expected={expected}.",
                pred.len(),
                target.len()
            );
        }

        let mut out = vec![0.0f32; expected];
        for r in 0..rows {
            let base = r * self.total_cols;

            for &c in &self.num_idx {
                let d = pred[base + c] - target[base + c];
                out[base + c] = self.weights.num_adj * d * d;
            }
            for &c in &self.pos_idx {
                let d = pred[base + c] - target[base + c];
                out[base + c] = self.weights.pos_adj * d * d;
            }
            for &c in &self.bin_idx {
                let z = pred[base + c];
                let t = target[base + c];
                out[base + c] = self.weights.bin_adj * bce_with_logits(z, t);
            }
            for &(start, k) in &self.cat_slices {
                let tgt = argmax(&target[base + start..base + start + k]);
                let ce = self.weights.cat_adj
                    * cross_entropy_logits(&pred[base + start..base + start + k], tgt);
                for j in 0..k {
                    out[base + start + j] = ce;
                }
            }
        }
        Ok(out)
    }

    /// Computes the masked mean scalar loss and its analytical gradient `dL / d_pred`.
    pub fn masked_loss_and_grad(
        &self,
        pred: &[f32],
        target: &[f32],
        mask: &[bool],
        rows: usize,
    ) -> Result<(f32, Vec<f32>)> {
        let expected = rows * self.total_cols;
        if pred.len() != expected || target.len() != expected || mask.len() != expected {
            bail!(
                "Mixed losses and mask must have the same shape (pred={}, target={}, mask={}, expected={expected}).",
                pred.len(),
                target.len(),
                mask.len()
            );
        }

        let denom_count = mask.iter().filter(|&&m| m).count();
        if denom_count == 0 {
            bail!("Mask contains no observed entries; cannot compute masked loss.");
        }
        let denom = denom_count as f32;

        let mut total = 0.0f32;
        let mut grad = vec![0.0f32; expected];

        for r in 0..rows {
            let base = r * self.total_cols;

            for &c in &self.num_idx {
                if mask[base + c] {
                    let d = pred[base + c] - target[base + c];
                    total += self.weights.num_adj * d * d;
                    grad[base + c] = 2.0 * self.weights.num_adj * d / denom;
                }
            }

            for &c in &self.pos_idx {
                if mask[base + c] {
                    let d = pred[base + c] - target[base + c];
                    total += self.weights.pos_adj * d * d;
                    grad[base + c] = 2.0 * self.weights.pos_adj * d / denom;
                }
            }

            for &c in &self.bin_idx {
                if mask[base + c] {
                    let z = pred[base + c];
                    let t = target[base + c];
                    total += self.weights.bin_adj * bce_with_logits(z, t);
                    grad[base + c] = self.weights.bin_adj * (sigmoid(z) - t) / denom;
                }
            }

            for &(start, k) in &self.cat_slices {
                let block_mask_sum: f32 = (0..k)
                    .map(|j| if mask[base + start + j] { 1.0 } else { 0.0 })
                    .sum();
                if block_mask_sum == 0.0 {
                    continue;
                }

                let tgt = argmax(&target[base + start..base + start + k]);
                let logits = &pred[base + start..base + start + k];
                let max_l = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                let mut sum_exp = 0.0f32;
                for &l in logits {
                    sum_exp += (l - max_l).exp();
                }
                let log_sum_exp = max_l + sum_exp.ln();
                let ce = log_sum_exp - logits[tgt];

                total += self.weights.cat_adj * ce * block_mask_sum;
                let scale = self.weights.cat_adj * block_mask_sum / denom;
                for j in 0..k {
                    let prob = (logits[j] - max_l).exp() / sum_exp;
                    let indicator = if j == tgt { 1.0 } else { 0.0 };
                    grad[base + start + j] = scale * (prob - indicator);
                }
            }
        }

        Ok((total / denom, grad))
    }
}

/// Consolidates a per-element loss matrix over observed positions (`MIDAS2._masked_loss`).
pub fn masked_loss(mixed_losses: &[f32], mask: &[bool]) -> Result<f32> {
    if mixed_losses.len() != mask.len() {
        bail!("Mixed losses and mask must have the same shape.");
    }
    let denom = mask.iter().filter(|&&m| m).count();
    if denom == 0 {
        bail!("Mask contains no observed entries; cannot compute masked loss.");
    }
    let sum: f32 = mixed_losses
        .iter()
        .zip(mask.iter())
        .filter_map(|(&l, &m)| m.then_some(l))
        .sum();
    Ok(sum / (denom as f32))
}

#[inline]
fn sigmoid(z: f32) -> f32 {
    if z >= 0.0 {
        1.0 / (1.0 + (-z).exp())
    } else {
        let e = z.exp();
        e / (1.0 + e)
    }
}

#[inline]
fn bce_with_logits(z: f32, t: f32) -> f32 {
    z.max(0.0) - z * t + (-z.abs()).exp().ln_1p()
}

#[inline]
fn argmax(slice: &[f32]) -> usize {
    let mut best_idx = 0usize;
    let mut best_val = f32::NEG_INFINITY;
    for (idx, &v) in slice.iter().enumerate() {
        if v > best_val {
            best_val = v;
            best_idx = idx;
        }
    }
    best_idx
}

#[inline]
fn cross_entropy_logits(logits: &[f32], tgt: usize) -> f32 {
    let max_l = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let sum_exp: f32 = logits.iter().map(|&l| (l - max_l).exp()).sum();
    max_l + sum_exp.ln() - logits[tgt]
}
