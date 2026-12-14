//! Pure-Rust MLP Denoising Autoencoder, MixedActivation, and AdamW optimizer.

use rand::Rng;
use rand::rngs::StdRng;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::processing::ColumnType;

/// Dense linear layer (`y = x W^T + b`) initialized with PyTorch's Kaiming Uniform default.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Linear {
    pub in_features: usize,
    pub out_features: usize,
    /// Row-major weights `[out_features, in_features]`.
    pub weight: Vec<f32>,
    pub bias: Vec<f32>,
}

impl Linear {
    /// Creates a new [`Linear`] layer matching `torch.nn.Linear` initialization.
    pub fn new(in_features: usize, out_features: usize, rng: &mut StdRng) -> Self {
        let bound = 1.0 / (in_features as f32).sqrt();
        let mut weight = Vec::with_capacity(out_features * in_features);
        for _ in 0..(out_features * in_features) {
            weight.push(rng.random_range(-bound..=bound));
        }
        let mut bias = Vec::with_capacity(out_features);
        for _ in 0..out_features {
            bias.push(rng.random_range(-bound..=bound));
        }
        Self {
            in_features,
            out_features,
            weight,
            bias,
        }
    }

    /// Forward pass `out = input * W^T + b` for a batch of `rows`.
    pub fn forward(&self, input: &[f32], rows: usize) -> Vec<f32> {
        let in_f = self.in_features;
        let out_f = self.out_features;
        let mut out = vec![0.0f32; rows * out_f];

        let compute_row = |(r, out_row): (usize, &mut [f32])| {
            let x_row = &input[r * in_f..(r + 1) * in_f];
            for (o, out_cell) in out_row.iter_mut().enumerate().take(out_f) {
                let w_row = &self.weight[o * in_f..(o + 1) * in_f];
                let mut acc = self.bias[o];
                for i in 0..in_f {
                    acc += x_row[i] * w_row[i];
                }
                *out_cell = acc;
            }
        };

        if rows * out_f >= 8192 {
            out.par_chunks_mut(out_f).enumerate().for_each(compute_row);
        } else {
            out.chunks_mut(out_f).enumerate().for_each(compute_row);
        }
        out
    }

    /// Backward pass returning `(grad_input, grad_weight, grad_bias)`.
    pub fn backward(
        &self,
        input: &[f32],
        grad_out: &[f32],
        rows: usize,
    ) -> (Vec<f32>, Vec<f32>, Vec<f32>) {
        let in_f = self.in_features;
        let out_f = self.out_features;

        let mut grad_input = vec![0.0f32; rows * in_f];
        let mut grad_weight = vec![0.0f32; out_f * in_f];
        let mut grad_bias = vec![0.0f32; out_f];

        for r in 0..rows {
            let x_row = &input[r * in_f..(r + 1) * in_f];
            let go_row = &grad_out[r * out_f..(r + 1) * out_f];
            let gi_row = &mut grad_input[r * in_f..(r + 1) * in_f];

            for o in 0..out_f {
                let go = go_row[o];
                if go == 0.0 {
                    continue;
                }
                grad_bias[o] += go;
                let w_row = &self.weight[o * in_f..(o + 1) * in_f];
                let gw_row = &mut grad_weight[o * in_f..(o + 1) * in_f];
                for i in 0..in_f {
                    gi_row[i] += go * w_row[i];
                    gw_row[i] += go * x_row[i];
                }
            }
        }

        (grad_input, grad_weight, grad_bias)
    }
}

/// Output activation applying `ReLU` only to `ColumnType::Pos` columns (`MIDAS2/mixed_activation.py`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MixedActivation {
    pub pos_idx: Vec<usize>,
}

impl MixedActivation {
    pub fn new(col_types: &[ColumnType]) -> Self {
        let mut pos_idx = Vec::new();
        let mut c = 0usize;
        for &spec in col_types {
            match spec {
                ColumnType::Pos => {
                    pos_idx.push(c);
                    c += 1;
                }
                ColumnType::Cat(k) => c += k,
                ColumnType::Num | ColumnType::Bin => c += 1,
            }
        }
        Self { pos_idx }
    }

    pub fn forward(&self, input: &[f32], rows: usize, cols: usize) -> Vec<f32> {
        let mut out = input.to_vec();
        if self.pos_idx.is_empty() {
            return out;
        }
        for r in 0..rows {
            let base = r * cols;
            for &c in &self.pos_idx {
                if out[base + c] < 0.0 {
                    out[base + c] = 0.0;
                }
            }
        }
        out
    }

    pub fn backward(
        &self,
        pre_act: &[f32],
        grad_out: &[f32],
        rows: usize,
        cols: usize,
    ) -> Vec<f32> {
        let mut grad = grad_out.to_vec();
        if self.pos_idx.is_empty() {
            return grad;
        }
        for r in 0..rows {
            let base = r * cols;
            for &c in &self.pos_idx {
                if pre_act[base + c] <= 0.0 {
                    grad[base + c] = 0.0;
                }
            }
        }
        grad
    }
}

/// Encoder-decoder MLP with MC Dropout (`dropout_prob` stays active during both `fit` and `transform`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Autoencoder {
    pub layers: Vec<Linear>,
    pub has_hidden_act: Vec<bool>,
    pub dropout_prob: f32,
    pub mal: MixedActivation,
    pub omit_first: bool,
    pub input_mask_indicators: bool,
    pub input_dim: usize,
}

struct ForwardCache {
    layer_inputs: Vec<Vec<f32>>,
    linear_outputs: Vec<Vec<f32>>,
    drop_masks: Vec<Vec<f32>>,
    pre_mal: Vec<f32>,
}

/// Loss scalar paired with per-layer weight and bias gradients.
pub type ParamGradients = (f32, Vec<Vec<f32>>, Vec<Vec<f32>>);

impl Autoencoder {
    /// Builds the symmetric encoder-decoder network matching `MIDAS._build_model`.
    pub fn new(
        input_dim: usize,
        hidden_layers: &[usize],
        dropout_prob: f32,
        col_types: &[ColumnType],
        omit_first: bool,
        rng: &mut StdRng,
    ) -> Self {
        Self::with_mask_indicators(
            input_dim,
            hidden_layers,
            dropout_prob,
            col_types,
            omit_first,
            false,
            rng,
        )
    }

    /// Builds the encoder-decoder network with optional binary missingness-mask inputs.
    pub fn with_mask_indicators(
        input_dim: usize,
        hidden_layers: &[usize],
        dropout_prob: f32,
        col_types: &[ColumnType],
        omit_first: bool,
        input_mask_indicators: bool,
        rng: &mut StdRng,
    ) -> Self {
        let mut layers = Vec::new();
        let mut has_hidden_act = Vec::new();

        let base_in = if omit_first { input_dim - 1 } else { input_dim };
        let mut prev_dim = if input_mask_indicators {
            base_in * 2
        } else {
            base_in
        };

        // Encoder
        for &hidden_dim in hidden_layers {
            layers.push(Linear::new(prev_dim, hidden_dim, rng));
            has_hidden_act.push(true);
            prev_dim = hidden_dim;
        }

        // Decoder
        let decode_layers: Vec<usize> = hidden_layers.iter().copied().rev().collect();
        for pair in decode_layers.windows(2) {
            layers.push(Linear::new(pair[0], pair[1], rng));
            has_hidden_act.push(true);
        }
        let last_hidden = *decode_layers.last().unwrap_or(&prev_dim);
        layers.push(Linear::new(last_hidden, input_dim, rng));
        has_hidden_act.push(false);

        Self {
            layers,
            has_hidden_act,
            dropout_prob,
            mal: MixedActivation::new(col_types),
            omit_first,
            input_mask_indicators,
            input_dim,
        }
    }

    /// Returns the expected number of input features fed to the first encoder layer.
    pub fn encoder_in_features(&self) -> usize {
        self.layers.first().map_or(0, |l| l.in_features)
    }

    /// Runs a stochastic forward pass (MC Dropout stays enabled).
    pub fn forward(&self, input: &[f32], rows: usize, rng: &mut StdRng) -> Vec<f32> {
        self.forward_with_cache(input, rows, rng).0
    }

    fn forward_with_cache(
        &self,
        input: &[f32],
        rows: usize,
        rng: &mut StdRng,
    ) -> (Vec<f32>, ForwardCache) {
        let mut cur = input.to_vec();
        let mut layer_inputs = Vec::with_capacity(self.layers.len());
        let mut linear_outputs = Vec::with_capacity(self.layers.len());
        let mut drop_masks = Vec::with_capacity(self.layers.len());

        let keep_prob = 1.0 - self.dropout_prob;
        let inv_keep = if keep_prob > 0.0 {
            1.0 / keep_prob
        } else {
            0.0
        };

        for (idx, layer) in self.layers.iter().enumerate() {
            layer_inputs.push(cur.clone());
            let lin = layer.forward(&cur, rows);

            if self.has_hidden_act[idx] {
                linear_outputs.push(lin.clone());
                let mut mask = vec![1.0f32; lin.len()];
                let mut next = vec![0.0f32; lin.len()];
                for i in 0..lin.len() {
                    let drop_scale = if self.dropout_prob <= 0.0 {
                        1.0
                    } else if rng.random::<f32>() < keep_prob {
                        inv_keep
                    } else {
                        0.0
                    };
                    mask[i] = drop_scale;
                    let dropped = lin[i] * drop_scale;
                    next[i] = if dropped > 0.0 { dropped } else { 0.0 };
                }
                drop_masks.push(mask);
                cur = next;
            } else {
                linear_outputs.push(Vec::new());
                drop_masks.push(Vec::new());
                cur = lin;
            }
        }

        let pre_mal = cur;
        let out = self.mal.forward(&pre_mal, rows, self.input_dim);

        (
            out,
            ForwardCache {
                layer_inputs,
                linear_outputs,
                drop_masks,
                pre_mal,
            },
        )
    }

    /// Computes forward output, masked loss, and parameter gradients without mutating weights.
    pub fn loss_and_param_gradients(
        &self,
        input: &[f32],
        target: &[f32],
        mask: &[bool],
        rows: usize,
        loss_fn: &crate::loss::MixedLoss,
        rng: &mut StdRng,
    ) -> anyhow::Result<ParamGradients> {
        self.loss_and_param_gradients_weighted(input, target, mask, rows, None, loss_fn, rng)
    }

    /// Computes forward output, optionally row-weighted masked loss, and parameter gradients
    /// without mutating weights.
    #[allow(clippy::too_many_arguments)]
    pub fn loss_and_param_gradients_weighted(
        &self,
        input: &[f32],
        target: &[f32],
        mask: &[bool],
        rows: usize,
        sample_weights: Option<&[f32]>,
        loss_fn: &crate::loss::MixedLoss,
        rng: &mut StdRng,
    ) -> anyhow::Result<ParamGradients> {
        let (pred, cache) = self.forward_with_cache(input, rows, rng);
        let (loss_val, grad_out) =
            loss_fn.masked_loss_and_grad_weighted(&pred, target, mask, rows, sample_weights)?;

        let mut grad = self
            .mal
            .backward(&cache.pre_mal, &grad_out, rows, self.input_dim);

        let mut grad_weights = vec![Vec::new(); self.layers.len()];
        let mut grad_biases = vec![Vec::new(); self.layers.len()];

        for idx in (0..self.layers.len()).rev() {
            if self.has_hidden_act[idx] {
                let lin = &cache.linear_outputs[idx];
                let dmask = &cache.drop_masks[idx];
                for i in 0..grad.len() {
                    let dropped = lin[i] * dmask[i];
                    grad[i] = if dropped > 0.0 {
                        grad[i] * dmask[i]
                    } else {
                        0.0
                    };
                }
            }

            let (gi, gw, gb) = self.layers[idx].backward(&cache.layer_inputs[idx], &grad, rows);
            grad_weights[idx] = gw;
            grad_biases[idx] = gb;
            grad = gi;
        }

        Ok((loss_val, grad_weights, grad_biases))
    }

    /// Computes forward output, masked loss, and updates parameters via AdamW.
    #[allow(clippy::too_many_arguments)]
    pub fn train_step(
        &mut self,
        input: &[f32],
        target: &[f32],
        mask: &[bool],
        rows: usize,
        loss_fn: &crate::loss::MixedLoss,
        optimizer: &mut AdamW,
        rng: &mut StdRng,
    ) -> anyhow::Result<f32> {
        self.train_step_weighted(input, target, mask, rows, None, loss_fn, optimizer, rng)
    }

    /// Computes forward output, optionally row-weighted masked loss, and updates parameters via AdamW.
    #[allow(clippy::too_many_arguments)]
    pub fn train_step_weighted(
        &mut self,
        input: &[f32],
        target: &[f32],
        mask: &[bool],
        rows: usize,
        sample_weights: Option<&[f32]>,
        loss_fn: &crate::loss::MixedLoss,
        optimizer: &mut AdamW,
        rng: &mut StdRng,
    ) -> anyhow::Result<f32> {
        let (loss_val, grad_weights, grad_biases) = self.loss_and_param_gradients_weighted(
            input,
            target,
            mask,
            rows,
            sample_weights,
            loss_fn,
            rng,
        )?;
        optimizer.step(&mut self.layers, &grad_weights, &grad_biases);
        Ok(loss_val)
    }
}

/// Decoupled AdamW optimizer matching `torch.optim.AdamW` defaults (`betas=(0.9, 0.999)`, `eps=1e-8`, `weight_decay=0.01`).
#[derive(Debug, Clone)]
pub struct AdamW {
    pub lr: f32,
    pub beta1: f32,
    pub beta2: f32,
    pub eps: f32,
    pub weight_decay: f32,
    step_count: u64,
    m_w: Vec<Vec<f32>>,
    v_w: Vec<Vec<f32>>,
    m_b: Vec<Vec<f32>>,
    v_b: Vec<Vec<f32>>,
}

impl AdamW {
    pub fn new(layers: &[Linear], lr: f32) -> Self {
        let m_w = layers.iter().map(|l| vec![0.0; l.weight.len()]).collect();
        let v_w = layers.iter().map(|l| vec![0.0; l.weight.len()]).collect();
        let m_b = layers.iter().map(|l| vec![0.0; l.bias.len()]).collect();
        let v_b = layers.iter().map(|l| vec![0.0; l.bias.len()]).collect();

        Self {
            lr,
            beta1: 0.9,
            beta2: 0.999,
            eps: 1e-8,
            weight_decay: 0.01,
            step_count: 0,
            m_w,
            v_w,
            m_b,
            v_b,
        }
    }

    pub fn step(&mut self, layers: &mut [Linear], grad_w: &[Vec<f32>], grad_b: &[Vec<f32>]) {
        self.step_count += 1;
        let t = self.step_count as i32;
        let bc1 = 1.0 - self.beta1.powi(t);
        let bc2 = 1.0 - self.beta2.powi(t);
        let wd_factor = 1.0 - self.lr * self.weight_decay;

        for (idx, layer) in layers.iter_mut().enumerate() {
            update_param_slice(
                &mut layer.weight,
                &grad_w[idx],
                &mut self.m_w[idx],
                &mut self.v_w[idx],
                self.lr,
                self.beta1,
                self.beta2,
                self.eps,
                wd_factor,
                bc1,
                bc2,
            );
            update_param_slice(
                &mut layer.bias,
                &grad_b[idx],
                &mut self.m_b[idx],
                &mut self.v_b[idx],
                self.lr,
                self.beta1,
                self.beta2,
                self.eps,
                wd_factor,
                bc1,
                bc2,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn update_param_slice(
    params: &mut [f32],
    grads: &[f32],
    m: &mut [f32],
    v: &mut [f32],
    lr: f32,
    beta1: f32,
    beta2: f32,
    eps: f32,
    wd_factor: f32,
    bc1: f32,
    bc2: f32,
) {
    let one_m_b1 = 1.0 - beta1;
    let one_m_b2 = 1.0 - beta2;

    for i in 0..params.len() {
        let g = grads[i];
        let p = params[i] * wd_factor;
        m[i] = beta1 * m[i] + one_m_b1 * g;
        v[i] = beta2 * v[i] + one_m_b2 * g * g;
        let m_hat = m[i] / bc1;
        let v_hat = v[i] / bc2;
        params[i] = p - lr * m_hat / (v_hat.sqrt() + eps);
    }
}
