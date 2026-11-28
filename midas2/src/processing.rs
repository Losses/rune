//! Tabular schema detection, encoding, and decoding for MIDAS2.

use std::collections::{BTreeSet, HashMap};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

/// Typed column in a tabular [`DataFrame`].
#[derive(Debug, Clone, PartialEq)]
pub enum Column {
    /// Floating-point numeric column (`None` represents missing / `NaN`).
    Numeric(Vec<Option<f64>>),
    /// Boolean column (`None` represents missing).
    Boolean(Vec<Option<bool>>),
    /// Categorical string column (`None` represents missing).
    Categorical(Vec<Option<String>>),
}

impl Column {
    /// Returns the number of rows in this column.
    pub fn len(&self) -> usize {
        match self {
            Self::Numeric(v) => v.len(),
            Self::Boolean(v) => v.len(),
            Self::Categorical(v) => v.len(),
        }
    }

    /// Returns `true` if this column has zero rows.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Ordered column store mirroring the subset of pandas DataFrame semantics used by MIDAS2.
#[derive(Debug, Clone, PartialEq)]
pub struct DataFrame {
    pub columns: Vec<(String, Column)>,
}

impl DataFrame {
    /// Builds a [`DataFrame`] after validating equal column lengths and unique column names.
    pub fn new(columns: Vec<(String, Column)>) -> Result<Self> {
        if columns.is_empty() {
            bail!("DataFrame must contain at least one column.");
        }
        let expected_len = columns[0].1.len();
        let mut seen = BTreeSet::new();
        for (name, col) in &columns {
            if !seen.insert(name.as_str()) {
                bail!("Duplicate column name '{name}'.");
            }
            if col.len() != expected_len {
                bail!(
                    "Column '{name}' has length {}, expected {expected_len}.",
                    col.len()
                );
            }
        }
        Ok(Self { columns })
    }

    /// Returns the number of rows.
    pub fn nrows(&self) -> usize {
        self.columns.first().map_or(0, |(_, c)| c.len())
    }

    /// Returns the number of logical columns.
    pub fn ncols(&self) -> usize {
        self.columns.len()
    }

    /// Returns the ordered column names.
    pub fn column_names(&self) -> Vec<&str> {
        self.columns.iter().map(|(n, _)| n.as_str()).collect()
    }

    /// Looks up a column by name.
    pub fn column(&self, name: &str) -> Option<&Column> {
        self.columns.iter().find(|(n, _)| n == name).map(|(_, c)| c)
    }

    /// Returns the number of missing cells across all columns.
    pub fn missing_count(&self) -> usize {
        self.columns
            .iter()
            .map(|(_, col)| match col {
                Column::Numeric(v) => v.iter().filter(|x| x.is_none()).count(),
                Column::Boolean(v) => v.iter().filter(|x| x.is_none()).count(),
                Column::Categorical(v) => v.iter().filter(|x| x.is_none()).count(),
            })
            .sum()
    }
}

/// Column semantic type inferred by MIDAS2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColumnType {
    /// Unconstrained real-valued numeric column (identity activation, MSE loss).
    Num,
    /// Non-negative numeric column (ReLU output activation, MSE loss).
    Pos,
    /// Binary column (logit output, BCE-with-logits loss).
    Bin,
    /// Multi-class categorical block expanded to `k` one-hot columns (softmax CE loss).
    Cat(usize),
}

/// Metadata required to encode unseen test rows and decode imputed outputs back to original columns.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ColumnMeta {
    Numeric,
    Positive,
    BinaryBool([bool; 2]),
    BinaryNumeric([f64; 2]),
    BinaryCategory([String; 2]),
    Categories(Vec<String>),
}

/// Schema captured when fitting or manually configuring a [`crate::Dataset`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DatasetSchema {
    pub col_types: Vec<ColumnType>,
    pub col_meta: Vec<ColumnMeta>,
    /// Expanded column names (e.g. one-hot columns `cat_a`, `cat_b`, `cat_c`).
    pub col_names: Vec<String>,
    /// Logical column names before one-hot expansion.
    pub original_col_names: Vec<String>,
}

/// Row-major numeric matrix with missingness mask produced by formatting a [`DataFrame`].
#[derive(Debug, Clone)]
pub struct FormattedMatrix {
    pub data: Vec<f32>,
    pub mask_expand: Vec<bool>,
    pub nrows: usize,
    pub ncols: usize,
}

/// Result of auto-formatting a training [`DataFrame`].
#[derive(Debug, Clone)]
pub struct FormattedData {
    pub matrix: FormattedMatrix,
    pub schema: DatasetSchema,
}

/// Sigmoid helper matching `scipy.special.expit`.
#[inline]
pub fn expit(x: f32) -> f32 {
    if x >= 0.0 {
        1.0 / (1.0 + (-x).exp())
    } else {
        let e = x.exp();
        e / (1.0 + e)
    }
}

/// Infers column types and expands categoricals into a row-major `f32` matrix.
pub fn format_cols(df: &DataFrame) -> Result<FormattedData> {
    let nrows = df.nrows();
    let mut col_types = Vec::with_capacity(df.ncols());
    let mut col_meta = Vec::with_capacity(df.ncols());
    let mut col_names = Vec::new();
    let mut original_col_names = Vec::with_capacity(df.ncols());
    let mut expanded_cols: Vec<Vec<Option<f32>>> = Vec::new();

    for (name, col) in &df.columns {
        original_col_names.push(name.clone());
        match col {
            Column::Boolean(vals) => {
                col_types.push(ColumnType::Bin);
                col_meta.push(ColumnMeta::BinaryBool([false, true]));
                col_names.push(name.clone());
                let enc = vals
                    .iter()
                    .map(|v| v.map(|b| if b { 1.0 } else { 0.0 }))
                    .collect();
                expanded_cols.push(enc);
            }
            Column::Categorical(vals) => {
                let mut cats_set = BTreeSet::new();
                for v in vals.iter().flatten() {
                    cats_set.insert(v.clone());
                }
                if cats_set.is_empty() {
                    bail!("Categorical column '{name}' has no observed values.");
                }
                let cats: Vec<String> = cats_set.into_iter().collect();
                if cats.len() == 2 {
                    col_types.push(ColumnType::Bin);
                    col_meta.push(ColumnMeta::BinaryCategory([
                        cats[0].clone(),
                        cats[1].clone(),
                    ]));
                    col_names.push(name.clone());
                    let enc = vals
                        .iter()
                        .map(|v| v.as_ref().map(|s| if s == &cats[1] { 1.0 } else { 0.0 }))
                        .collect();
                    expanded_cols.push(enc);
                } else {
                    let k = cats.len();
                    let cat_index: HashMap<&str, usize> = cats
                        .iter()
                        .enumerate()
                        .map(|(idx, c)| (c.as_str(), idx))
                        .collect();
                    let mut blocks = vec![vec![None; nrows]; k];
                    for (r, v) in vals.iter().enumerate() {
                        if let Some(s) = v
                            && let Some(&idx) = cat_index.get(s.as_str())
                        {
                            for (j, block) in blocks.iter_mut().enumerate() {
                                block[r] = Some(if j == idx { 1.0 } else { 0.0 });
                            }
                        }
                    }
                    col_types.push(ColumnType::Cat(k));
                    for c in &cats {
                        col_names.push(format!("{name}_{c}"));
                    }
                    col_meta.push(ColumnMeta::Categories(cats));
                    expanded_cols.extend(blocks);
                }
            }
            Column::Numeric(vals) => {
                let mut has_zero = false;
                let mut has_one = false;
                let mut has_other = false;
                let mut min_val = f64::INFINITY;
                let mut count_obs = 0usize;

                let enc: Vec<Option<f32>> = vals
                    .iter()
                    .map(|opt| {
                        opt.filter(|v| v.is_finite()).map(|v| {
                            count_obs += 1;
                            if v < min_val {
                                min_val = v;
                            }
                            if (v - 0.0).abs() == 0.0 {
                                has_zero = true;
                            } else if (v - 1.0).abs() == 0.0 {
                                has_one = true;
                            } else {
                                has_other = true;
                            }
                            v as f32
                        })
                    })
                    .collect();

                if has_zero && has_one && !has_other {
                    col_types.push(ColumnType::Bin);
                    col_meta.push(ColumnMeta::BinaryNumeric([0.0, 1.0]));
                } else if count_obs > 0 && min_val >= 0.0 {
                    col_types.push(ColumnType::Pos);
                    col_meta.push(ColumnMeta::Positive);
                } else {
                    col_types.push(ColumnType::Num);
                    col_meta.push(ColumnMeta::Numeric);
                }
                col_names.push(name.clone());
                expanded_cols.push(enc);
            }
        }
    }

    let matrix = pack_columns_row_major(&expanded_cols, nrows);
    Ok(FormattedData {
        matrix,
        schema: DatasetSchema {
            col_types,
            col_meta,
            col_names,
            original_col_names,
        },
    })
}

/// Formats an unseen [`DataFrame`] using an existing training [`DatasetSchema`].
///
/// Unseen categorical levels are marked as missing across their entire binary/one-hot block.
pub fn format_cols_test(df: &DataFrame, schema: &DatasetSchema) -> Result<FormattedMatrix> {
    let nrows = df.nrows();
    let mut expanded_cols: Vec<Vec<Option<f32>>> = Vec::with_capacity(schema.col_names.len());

    for (orig_name, meta) in schema.original_col_names.iter().zip(schema.col_meta.iter()) {
        let col = df
            .column(orig_name)
            .ok_or_else(|| anyhow::anyhow!("Test DataFrame missing column '{orig_name}'."))?;

        match (meta, col) {
            (ColumnMeta::BinaryBool(_), Column::Boolean(vals)) => {
                expanded_cols.push(
                    vals.iter()
                        .map(|v| v.map(|b| if b { 1.0 } else { 0.0 }))
                        .collect(),
                );
            }
            (ColumnMeta::BinaryBool(_), Column::Numeric(vals)) => {
                expanded_cols.push(
                    vals.iter()
                        .map(|v| v.filter(|x| x.is_finite()).map(|x| x as f32))
                        .collect(),
                );
            }
            (ColumnMeta::BinaryCategory(pair), Column::Categorical(vals)) => {
                expanded_cols.push(
                    vals.iter()
                        .map(|v| {
                            v.as_ref().and_then(|s| {
                                if s == &pair[1] {
                                    Some(1.0)
                                } else if s == &pair[0] {
                                    Some(0.0)
                                } else {
                                    None
                                }
                            })
                        })
                        .collect(),
                );
            }
            (ColumnMeta::Categories(cats), Column::Categorical(vals)) => {
                let k = cats.len();
                let cat_index: HashMap<&str, usize> = cats
                    .iter()
                    .enumerate()
                    .map(|(idx, c)| (c.as_str(), idx))
                    .collect();
                let mut blocks = vec![vec![None; nrows]; k];
                for (r, v) in vals.iter().enumerate() {
                    if let Some(s) = v
                        && let Some(&idx) = cat_index.get(s.as_str())
                    {
                        for (j, block) in blocks.iter_mut().enumerate() {
                            block[r] = Some(if j == idx { 1.0 } else { 0.0 });
                        }
                    }
                }
                expanded_cols.extend(blocks);
            }
            (
                ColumnMeta::Numeric | ColumnMeta::Positive | ColumnMeta::BinaryNumeric(_),
                Column::Numeric(vals),
            ) => {
                expanded_cols.push(
                    vals.iter()
                        .map(|v| v.filter(|x| x.is_finite()).map(|x| x as f32))
                        .collect(),
                );
            }
            _ => {
                bail!("Column '{orig_name}' type does not match training schema.");
            }
        }
    }

    Ok(pack_columns_row_major(&expanded_cols, nrows))
}

/// Decodes a row-major expanded matrix back into a [`DataFrame`] with original column types.
pub fn decode_matrix(
    imputed: &[f32],
    nrows: usize,
    ncols: usize,
    schema: &DatasetSchema,
) -> Result<DataFrame> {
    if imputed.len() != nrows * ncols {
        bail!(
            "Matrix size mismatch: got {}, expected {}x{}.",
            imputed.len(),
            nrows,
            ncols
        );
    }

    let mut columns = Vec::with_capacity(schema.original_col_names.len());
    let mut col_idx = 0usize;

    for ((col_type, meta), name) in schema
        .col_types
        .iter()
        .zip(schema.col_meta.iter())
        .zip(schema.original_col_names.iter())
    {
        match (col_type, meta) {
            (ColumnType::Bin, ColumnMeta::BinaryBool(pair)) => {
                let mut out = Vec::with_capacity(nrows);
                for r in 0..nrows {
                    let p = expit(imputed[r * ncols + col_idx]);
                    out.push(Some(if p > 0.5 { pair[1] } else { pair[0] }));
                }
                columns.push((name.clone(), Column::Boolean(out)));
                col_idx += 1;
            }
            (ColumnType::Bin, ColumnMeta::BinaryNumeric(pair)) => {
                let mut out = Vec::with_capacity(nrows);
                for r in 0..nrows {
                    let p = expit(imputed[r * ncols + col_idx]);
                    out.push(Some(if p > 0.5 { pair[1] } else { pair[0] }));
                }
                columns.push((name.clone(), Column::Numeric(out)));
                col_idx += 1;
            }
            (ColumnType::Bin, ColumnMeta::BinaryCategory(pair)) => {
                let mut out = Vec::with_capacity(nrows);
                for r in 0..nrows {
                    let p = expit(imputed[r * ncols + col_idx]);
                    out.push(Some(if p > 0.5 {
                        pair[1].clone()
                    } else {
                        pair[0].clone()
                    }));
                }
                columns.push((name.clone(), Column::Categorical(out)));
                col_idx += 1;
            }
            (ColumnType::Cat(k), ColumnMeta::Categories(cats)) => {
                let mut out = Vec::with_capacity(nrows);
                for r in 0..nrows {
                    let base = r * ncols + col_idx;
                    let mut best_j = 0usize;
                    let mut best_v = f32::NEG_INFINITY;
                    for j in 0..*k {
                        let v = imputed[base + j];
                        if v > best_v {
                            best_v = v;
                            best_j = j;
                        }
                    }
                    out.push(Some(cats[best_j].clone()));
                }
                columns.push((name.clone(), Column::Categorical(out)));
                col_idx += *k;
            }
            (ColumnType::Num | ColumnType::Pos, _) => {
                let mut out = Vec::with_capacity(nrows);
                for r in 0..nrows {
                    out.push(Some(f64::from(imputed[r * ncols + col_idx])));
                }
                columns.push((name.clone(), Column::Numeric(out)));
                col_idx += 1;
            }
            _ => bail!("Inconsistent column type/meta for '{name}'."),
        }
    }

    DataFrame::new(columns)
}

/// Builds a [`DataFrame`] directly from raw logits without decoding categoricals/binaries.
pub fn raw_matrix_to_dataframe(
    imputed: &[f32],
    nrows: usize,
    ncols: usize,
    col_names: &[String],
) -> Result<DataFrame> {
    if col_names.len() != ncols {
        bail!("Expected {} column names, got {}.", ncols, col_names.len());
    }
    let mut columns = Vec::with_capacity(ncols);
    for (c, name) in col_names.iter().enumerate() {
        let mut vals = Vec::with_capacity(nrows);
        for r in 0..nrows {
            vals.push(Some(f64::from(imputed[r * ncols + c])));
        }
        columns.push((name.clone(), Column::Numeric(vals)));
    }
    DataFrame::new(columns)
}

fn pack_columns_row_major(expanded_cols: &[Vec<Option<f32>>], nrows: usize) -> FormattedMatrix {
    let ncols = expanded_cols.len();
    let mut data = vec![0.0f32; nrows * ncols];
    let mut mask_expand = vec![false; nrows * ncols];

    for (c, col) in expanded_cols.iter().enumerate() {
        for (r, &val) in col.iter().enumerate() {
            if let Some(v) = val {
                let idx = r * ncols + c;
                data[idx] = v;
                mask_expand[idx] = true;
            }
        }
    }

    FormattedMatrix {
        data,
        mask_expand,
        nrows,
        ncols,
    }
}
