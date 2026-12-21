//! Main MIDAS2 imputer model (`MIDAS2/model.py`).

use anyhow::{Result, bail};
use rand::rngs::StdRng;
use rand::seq::SliceRandom;
use rand::{Rng, SeedableRng};
use serde::{Deserialize, Serialize};

use crate::dataset::Dataset;
use crate::loss::{LossWeights, MixedLoss};
use crate::nn::{AdamW, Autoencoder};
use crate::processing::{DataFrame, DatasetSchema, decode_matrix, raw_matrix_to_dataframe};

/// Configuration for [`Midas`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MidasConfig {
    pub hidden_layers: Vec<usize>,
    pub dropout_prob: f32,
}

impl Default for MidasConfig {
    fn default() -> Self {
        Self {
            hidden_layers: vec![256, 128, 64],
            dropout_prob: 0.5,
        }
    }
}

/// Training hyperparameters for [`Midas::fit`].
#[derive(Debug, Clone)]
pub struct FitOptions {
    pub epochs: usize,
    pub batch_size: usize,
    pub lr: f32,
    pub corrupt_rate: f32,
    pub loss_weights: LossWeights,
    pub omit_first: bool,
    /// When `true`, concatenates binary observed-and-kept indicators to the encoder input so the
    /// network distinguishes observed `0.0` from missing `0.0`.
    pub input_mask_indicators: bool,
    /// Optional structured block corruption `(expanded_col_indices, drop_prob)`: during training,
    /// rows with observed values outside the block have all block columns masked out with
    /// probability `drop_prob`, preventing block-missing shrinkage at inference time.
    pub block_corrupt: Option<(Vec<usize>, f32)>,
    /// Optional per-row non-negative sample weights (length must equal `df.nrows()`).
    pub sample_weights: Option<Vec<f32>>,
    pub verbose: bool,
    pub seed: Option<u64>,
    pub custom_schema: Option<DatasetSchema>,
}

impl Default for FitOptions {
    fn default() -> Self {
        Self {
            epochs: 75,
            batch_size: 64,
            lr: 0.001,
            corrupt_rate: 0.8,
            loss_weights: LossWeights::default(),
            omit_first: false,
            input_mask_indicators: false,
            block_corrupt: None,
            sample_weights: None,
            verbose: false,
            seed: None,
            custom_schema: None,
        }
    }
}

/// Options for [`Midas::transform`].
#[derive(Debug, Clone, Copy)]
pub struct TransformOptions {
    pub m: usize,
    pub revert_cols: bool,
    pub format_x: bool,
}

impl Default for TransformOptions {
    fn default() -> Self {
        Self {
            m: 5,
            revert_cols: true,
            format_x: false,
        }
    }
}

/// Multiple Imputation using Denoising Autoencoders (MIDAS2).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Midas {
    pub config: MidasConfig,
    pub seed: Option<u64>,
    pub schema: Option<DatasetSchema>,
    #[serde(skip)]
    pub dataset: Option<Dataset>,
    pub model: Option<Autoencoder>,
}

impl Midas {
    /// Creates a new [`Midas`] imputer with the given architecture configuration.
    pub fn new(config: MidasConfig) -> Self {
        Self {
            config,
            seed: None,
            schema: None,
            dataset: None,
            model: None,
        }
    }

    /// Fits the denoising autoencoder to `df`, returning per-epoch total batch losses.
    pub fn fit(&mut self, df: &DataFrame, opts: FitOptions) -> Result<Vec<f32>> {
        if self.config.hidden_layers.is_empty() {
            bail!("hidden_layers must not be empty.");
        }
        if opts.batch_size == 0 {
            bail!("batch_size must be greater than 0.");
        }

        self.seed = opts.seed;
        let mut rng = make_rng(self.seed);

        let dataset = match opts.custom_schema {
            Some(schema) => Dataset::from_dataframe_with_schema(df, schema, false)?,
            None => Dataset::from_dataframe(df)?,
        };
        let input_dim = dataset.ncols;
        if opts.omit_first && input_dim <= 1 {
            bail!("omit_first requires at least 2 expanded columns.");
        }
        if let Some(ref sw) = opts.sample_weights {
            if sw.len() != dataset.nrows {
                bail!(
                    "sample_weights length ({}) must equal dataset nrows ({}).",
                    sw.len(),
                    dataset.nrows
                );
            }
            for (i, &w) in sw.iter().enumerate() {
                if !w.is_finite() || w < 0.0 {
                    bail!("sample_weights[{i}] must be finite and non-negative, got {w}.");
                }
            }
        }

        let mut model = Autoencoder::with_mask_indicators(
            input_dim,
            &self.config.hidden_layers,
            self.config.dropout_prob,
            &dataset.schema.col_types,
            opts.omit_first,
            opts.input_mask_indicators,
            &mut rng,
        );

        let loss_fn = MixedLoss::new(&dataset.schema.col_types, opts.loss_weights);
        let mut optimizer = AdamW::new(&model.layers, opts.lr);

        let mut in_block = vec![false; input_dim];
        let mut block_drop_prob = 0.0f32;
        if let Some((ref cols, prob)) = opts.block_corrupt {
            for &c in cols {
                if c < input_dim {
                    in_block[c] = true;
                }
            }
            block_drop_prob = prob.clamp(0.0, 1.0);
        }

        let mut indices: Vec<usize> = (0..dataset.nrows).collect();
        let mut epoch_losses = Vec::with_capacity(opts.epochs);
        let mut forward_scratch = crate::nn::ForwardScratch::default();

        for epoch in 0..opts.epochs {
            indices.shuffle(&mut rng);
            let mut epoch_loss = 0.0f32;

            for batch in indices.chunks(opts.batch_size) {
                let b_rows = batch.len();
                let mut x_batch = Vec::with_capacity(b_rows * input_dim);
                let mut m_batch = Vec::with_capacity(b_rows * input_dim);
                let mut w_batch = opts
                    .sample_weights
                    .as_ref()
                    .map(|_| Vec::with_capacity(b_rows));
                for &r in batch {
                    x_batch.extend_from_slice(dataset.row_data(r));
                    m_batch.extend_from_slice(dataset.row_mask(r));
                    if let (Some(sw), Some(wb)) = (opts.sample_weights.as_ref(), w_batch.as_mut()) {
                        wb.push(sw[r]);
                    }
                }

                let mut x_corrupted = Vec::with_capacity(b_rows * input_dim);
                let mut eff_mask = Vec::with_capacity(b_rows * input_dim);
                for r in 0..b_rows {
                    let row_start = r * input_dim;
                    let has_outside_obs =
                        (0..input_dim).any(|c| !in_block[c] && m_batch[row_start + c]);
                    let drop_block = block_drop_prob > 0.0
                        && has_outside_obs
                        && rng.random::<f32>() < block_drop_prob;

                    for (c, &is_block_col) in in_block.iter().enumerate() {
                        let idx = row_start + c;
                        let block_masked = drop_block && is_block_col;
                        let kept = !block_masked && rng.random::<f32>() < opts.corrupt_rate;
                        x_corrupted.push(if kept { x_batch[idx] } else { 0.0 });
                        eff_mask.push(m_batch[idx] && kept);
                    }
                }

                let enc_input = build_encoder_input(
                    &x_corrupted,
                    &eff_mask,
                    b_rows,
                    input_dim,
                    opts.omit_first,
                    opts.input_mask_indicators,
                );

                let step_loss = model.train_step_weighted_with_scratch(
                    &enc_input,
                    &x_batch,
                    &m_batch,
                    b_rows,
                    w_batch.as_deref(),
                    &loss_fn,
                    &mut optimizer,
                    &mut rng,
                    &mut forward_scratch,
                )?;
                epoch_loss += step_loss;
            }

            if opts.verbose {
                eprintln!("Epoch: {epoch} Loss: {epoch_loss:.6}");
            }
            epoch_losses.push(epoch_loss);
        }

        self.schema = Some(dataset.schema.clone());
        self.dataset = Some(dataset);
        self.model = Some(model);
        Ok(epoch_losses)
    }

    /// Generates `opts.m` completed [`DataFrame`] draws via MC Dropout.
    pub fn transform(
        &self,
        test_df: Option<&DataFrame>,
        opts: TransformOptions,
    ) -> Result<Vec<DataFrame>> {
        let matrices = self.transform_raw_matrices(test_df, opts.m, opts.format_x)?;
        let schema = self
            .schema
            .as_ref()
            .or_else(|| self.dataset.as_ref().map(|d| &d.schema))
            .ok_or_else(|| anyhow::anyhow!("MIDAS model must be fit before transform."))?;
        let ncols = schema.col_names.len();

        let mut out = Vec::with_capacity(opts.m);
        for mat in matrices {
            let df = if opts.revert_cols {
                decode_matrix(&mat, mat.len() / ncols, ncols, schema)?
            } else {
                raw_matrix_to_dataframe(&mat, mat.len() / ncols, ncols, &schema.col_names)?
            };
            out.push(df);
        }
        Ok(out)
    }

    /// Generates `m` completed expanded numeric matrices (`nrows * ncols`, row-major) with observed entries preserved.
    pub fn transform_raw_matrices(
        &self,
        test_df: Option<&DataFrame>,
        m: usize,
        format_x: bool,
    ) -> Result<Vec<Vec<f32>>> {
        let model = self
            .model
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("MIDAS model must be fit before transform."))?;

        let target_ds_owned;
        let target_ds = match test_df {
            None => self.dataset.as_ref().ok_or_else(|| {
                anyhow::anyhow!(
                    "Serialized MIDAS model does not retain training rows; pass test_df = Some(...)."
                )
            })?,
            Some(df) => {
                let schema = self
                    .schema
                    .as_ref()
                    .or_else(|| self.dataset.as_ref().map(|d| &d.schema))
                    .ok_or_else(|| anyhow::anyhow!("MIDAS model missing schema."))?;
                target_ds_owned =
                    Dataset::from_dataframe_with_schema(df, schema.clone(), format_x)?;
                &target_ds_owned
            }
        };

        let mut rng = make_rng(self.seed);
        let input_tensor = build_encoder_input(
            &target_ds.data,
            &target_ds.mask_expand,
            target_ds.nrows,
            target_ds.ncols,
            model.omit_first,
            model.input_mask_indicators,
        );

        let mut draws = Vec::with_capacity(m);
        for _ in 0..m {
            let mut imputed = model.forward(&input_tensor, target_ds.nrows, &mut rng);
            for (idx, &is_obs) in target_ds.mask_expand.iter().enumerate() {
                if is_obs {
                    imputed[idx] = target_ds.data[idx];
                }
            }
            draws.push(imputed);
        }
        Ok(draws)
    }

    /// Convenience wrapper running [`Self::fit`] then [`Self::transform`].
    pub fn fit_transform(
        &mut self,
        df: &DataFrame,
        fit_opts: FitOptions,
        transform_opts: TransformOptions,
    ) -> Result<Vec<DataFrame>> {
        self.fit(df, fit_opts)?;
        self.transform(None, transform_opts)
    }
}

fn make_rng(seed: Option<u64>) -> StdRng {
    match seed {
        Some(s) => StdRng::seed_from_u64(s),
        None => StdRng::from_rng(&mut rand::rng()),
    }
}

fn build_encoder_input(
    data: &[f32],
    mask: &[bool],
    rows: usize,
    ncols: usize,
    omit_first: bool,
    include_mask_indicators: bool,
) -> Vec<f32> {
    let start_col = usize::from(omit_first);
    let active_cols = ncols - start_col;
    let width = active_cols * if include_mask_indicators { 2 } else { 1 };
    let mut out = Vec::with_capacity(rows * width);

    for r in 0..rows {
        let base = r * ncols;
        out.extend_from_slice(&data[base + start_col..base + ncols]);
        if include_mask_indicators {
            for &m in &mask[base + start_col..base + ncols] {
                out.push(if m { 1.0 } else { 0.0 });
            }
        }
    }
    out
}
