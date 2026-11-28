//! Dataset container storing encoded row-major values and observedness masks.

use anyhow::Result;

use crate::processing::{DataFrame, DatasetSchema, FormattedData, format_cols, format_cols_test};

/// Formatted dataset ready for MIDAS2 training and imputation.
#[derive(Debug, Clone)]
pub struct Dataset {
    /// Row-major tensor with missing values zero-filled (`nrows * ncols`).
    pub data: Vec<f32>,
    /// Row-major observedness mask (`true` = observed, `false` = missing).
    pub mask_expand: Vec<bool>,
    pub nrows: usize,
    pub ncols: usize,
    pub schema: DatasetSchema,
}

impl Dataset {
    /// Infers column types and builds a [`Dataset`] from a training [`DataFrame`].
    pub fn from_dataframe(df: &DataFrame) -> Result<Self> {
        let FormattedData { matrix, schema } = format_cols(df)?;
        Ok(Self {
            data: matrix.data,
            mask_expand: matrix.mask_expand,
            nrows: matrix.nrows,
            ncols: matrix.ncols,
            schema,
        })
    }

    /// Formats a [`DataFrame`] against an existing training [`DatasetSchema`].
    pub fn from_dataframe_with_schema(
        df: &DataFrame,
        schema: DatasetSchema,
        test_format: bool,
    ) -> Result<Self> {
        let matrix = if test_format {
            format_cols_test(df, &schema)?
        } else {
            format_cols(df)?.matrix
        };
        Ok(Self {
            data: matrix.data,
            mask_expand: matrix.mask_expand,
            nrows: matrix.nrows,
            ncols: matrix.ncols,
            schema,
        })
    }

    /// Returns a slice of row `r` in `data`.
    pub fn row_data(&self, r: usize) -> &[f32] {
        let start = r * self.ncols;
        &self.data[start..start + self.ncols]
    }

    /// Returns a slice of row `r` in `mask_expand`.
    pub fn row_mask(&self, r: usize) -> &[bool] {
        let start = r * self.ncols;
        &self.mask_expand[start..start + self.ncols]
    }
}
