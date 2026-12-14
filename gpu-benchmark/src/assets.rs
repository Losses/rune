//! Persistence for the frozen MIDAS2 model bundle, Wayback refresh cursor, and incremental TSV updates.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};
use gpu_catalog::{CatalogEntry, is_generic_unidentifiable, is_non_gpu_device, normalize_gpu_name};
use midas2::Midas;
use serde::{Deserialize, Serialize};

use crate::export::row_to_catalog_entry;
use crate::features::{GeekbenchBridge, PciArchIndex};
use crate::gbdt::QuantileGbdtEnsemble;
use crate::imputation::{
    BenchmarkMatrix, DEFAULT_GBDT_ENSEMBLE_WEIGHT, FrameTimeCalibrator, LogResidualCalibrator,
    LogZScaler, V2GbdtContext, build_benchmark_matrix_with_columns, impute_with_model,
};
use crate::matching::CanonicalGpuRecord;
use crate::sources::chromium::ChromiumQuirksDb;
use crate::sources::geekbench::{GeekbenchRow, detect_geekbench_major, parse_geekbench_html};

const BUNDLE_FORMAT_VERSION: u32 = 1;
const ACTIVE_GEEKBENCH_MAJOR: u8 = 7;

fn default_gbdt_weight() -> f64 {
    DEFAULT_GBDT_ENSEMBLE_WEIGHT
}

/// Serialized MIDAS2 weights, v2 Quantile GBDT ensemble, scalers, schema, and version circuit breakers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FrozenModelBundle {
    pub format_version: u32,
    pub active_geekbench_major: u8,
    pub min_expected_rows: BTreeMap<String, usize>,
    pub numeric_cols: Vec<String>,
    pub scalers: Vec<LogZScaler>,
    pub idx_544: usize,
    pub idx_544_pixels: Option<usize>,
    pub idx_545: Option<usize>,
    #[serde(default)]
    pub frame_time_calibrator: FrameTimeCalibrator,
    #[serde(default)]
    pub residual_calibrator: LogResidualCalibrator,
    #[serde(default)]
    pub geekbench_bridge: GeekbenchBridge,
    #[serde(default)]
    pub gbdt_ensemble: QuantileGbdtEnsemble,
    #[serde(default = "default_gbdt_weight")]
    pub gbdt_weight: f64,
    pub model: Midas,
}

/// Last-seen Wayback snapshot timestamps per active Geekbench 7 chart.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaybackRefreshState {
    pub timestamps: BTreeMap<String, String>,
}

impl WaybackRefreshState {
    /// Returns `true` when `latest` contains any chart missing from `self` or with a strictly newer timestamp.
    pub fn has_newer_capture(&self, latest: &BTreeMap<String, String>) -> bool {
        latest.iter().any(|(col, ts)| {
            self.timestamps
                .get(col)
                .is_none_or(|prev| ts.as_str() > prev.as_str())
        })
    }
}

/// Counts emitted by [`refresh_catalog_from_html_pages`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RefreshSummary {
    pub total_entries: usize,
    pub added_gpus: usize,
    pub updated_imputed_gpus: usize,
    pub preserved_observed_gpus: usize,
}

/// Builds the frozen [`FrozenModelBundle`] after a full `train` / `run-all`.
#[allow(clippy::too_many_arguments)]
pub fn build_frozen_bundle(
    mat: &BenchmarkMatrix,
    model: Midas,
    scalers: Vec<LogZScaler>,
    frame_time_calibrator: FrameTimeCalibrator,
    residual_calibrator: LogResidualCalibrator,
    geekbench_bridge: GeekbenchBridge,
    gbdt_ensemble: QuantileGbdtEnsemble,
    gbdt_weight: f64,
    gb_counts: &BTreeMap<String, usize>,
) -> FrozenModelBundle {
    let mut min_expected_rows = BTreeMap::new();
    for col in ["gb7_opencl", "gb7_vulkan", "gb7_metal"] {
        if let Some(&count) = gb_counts.get(col) {
            min_expected_rows.insert(col.to_owned(), (count / 2).max(50));
        }
    }

    FrozenModelBundle {
        format_version: BUNDLE_FORMAT_VERSION,
        active_geekbench_major: ACTIVE_GEEKBENCH_MAJOR,
        min_expected_rows,
        numeric_cols: mat.numeric_cols.clone(),
        scalers,
        idx_544: mat.idx_544,
        idx_544_pixels: mat.idx_544_pixels,
        idx_545: mat.idx_545,
        frame_time_calibrator,
        residual_calibrator,
        geekbench_bridge,
        gbdt_ensemble,
        gbdt_weight,
        model,
    }
}

/// Validates fresh Geekbench HTML pages against version & row-count circuit breakers, runs
/// them directly through [`FrozenModelBundle`], and merges updated imputed GPUs into
/// `existing_entries` while preserving observed GFXBench entries.
pub fn refresh_catalog_from_html_pages(
    bundle: &FrozenModelBundle,
    existing_entries: &[CatalogEntry],
    pages: &[(String, String)],
    quirks_db: &ChromiumQuirksDb,
    pci_arch: Option<&PciArchIndex>,
    m_imputations: usize,
) -> Result<(Vec<CatalogEntry>, RefreshSummary)> {
    if bundle.format_version != BUNDLE_FORMAT_VERSION {
        bail!("Unsupported frozen asset format version.");
    }

    let mut parsed_gb7: Vec<GeekbenchRow> = Vec::new();
    for (col, html) in pages {
        let detected = detect_geekbench_major(html);
        if detected != Some(bundle.active_geekbench_major) {
            bail!(
                "Circuit breaker tripped on {col}: detected Geekbench {:?}, expected Geekbench {}. \
                 If Geekbench {} has launched, archive the final GB{} snapshots and retrain.",
                detected,
                bundle.active_geekbench_major,
                detected.unwrap_or(0),
                bundle.active_geekbench_major
            );
        }
        let rows = parse_geekbench_html(col, html);
        let min_rows = bundle.min_expected_rows.get(col).copied().unwrap_or(100);
        if rows.len() < min_rows {
            bail!(
                "Circuit breaker tripped on {col}: parsed {} rows, below minimum expected {min_rows}.",
                rows.len()
            );
        }
        eprintln!(
            "[refresh] verified {col}: GB{}, {} rows",
            bundle.active_geekbench_major,
            rows.len()
        );
        parsed_gb7.extend(rows);
    }

    let mut catalog_map: BTreeMap<String, CatalogEntry> = existing_entries
        .iter()
        .cloned()
        .map(|entry| (entry.key.clone(), entry))
        .collect();

    let mut batch_records: BTreeMap<String, CanonicalGpuRecord> = BTreeMap::new();
    let mut preserved_observed = BTreeSet::new();

    for row in parsed_gb7 {
        if is_non_gpu_device(&row.device_name) {
            continue;
        }
        let (vendor, canonical_key) = normalize_gpu_name(&row.device_name);
        if canonical_key.is_empty() || is_generic_unidentifiable(&canonical_key) {
            continue;
        }
        if let Some(existing) = catalog_map.get(&canonical_key)
            && !existing.is_imputed
        {
            preserved_observed.insert(canonical_key);
            continue;
        }

        let inferred_mobile = catalog_map
            .get(&canonical_key)
            .map(|e| e.is_mobile)
            .or_else(|| infer_mobile_simple(&canonical_key));
        let entry = batch_records
            .entry(canonical_key.clone())
            .or_insert_with(|| CanonicalGpuRecord {
                canonical_key,
                display_name: row.device_name.clone(),
                vendor,
                is_mobile: inferred_mobile,
                aliases: BTreeSet::new(),
                gfx_544_entries: Vec::new(),
                observations: BTreeMap::new(),
            });
        entry.aliases.insert(row.device_name);
        if entry.is_mobile.is_none() {
            entry.is_mobile = inferred_mobile;
        }
        entry
            .observations
            .entry(row.column)
            .or_default()
            .push(row.score);
    }

    let mut summary = RefreshSummary {
        total_entries: catalog_map.len(),
        added_gpus: 0,
        updated_imputed_gpus: 0,
        preserved_observed_gpus: preserved_observed.len(),
    };

    if !batch_records.is_empty() {
        let mat = build_benchmark_matrix_with_columns(
            &batch_records,
            &bundle.numeric_cols,
            bundle.idx_544,
            bundle.idx_544_pixels,
            bundle.idx_545,
        );
        let v2_ctx = bundle.gbdt_ensemble.is_fitted().then_some(V2GbdtContext {
            bridge: &bundle.geekbench_bridge,
            ensemble: &bundle.gbdt_ensemble,
            pci_arch,
            weight: bundle.gbdt_weight,
        });
        let imputed = impute_with_model(
            &batch_records,
            &mat,
            &bundle.model,
            &bundle.scalers,
            &bundle.frame_time_calibrator,
            &bundle.residual_calibrator,
            v2_ctx,
            m_imputations,
        )?;
        for row in imputed {
            let mut entry = row_to_catalog_entry(&row, quirks_db);
            if let Some(existing) = catalog_map.get(&entry.key) {
                entry.quirks |= existing.quirks;
                summary.updated_imputed_gpus += 1;
            } else {
                summary.added_gpus += 1;
            }
            catalog_map.insert(entry.key.clone(), entry);
        }
    }

    summary.total_entries = catalog_map.len();
    Ok((catalog_map.into_values().collect(), summary))
}

fn infer_mobile_simple(canonical_key: &str) -> Option<bool> {
    if canonical_key.contains("adreno")
        || canonical_key.contains("mali")
        || canonical_key.contains("powervr")
        || canonical_key.contains("xclipse")
        || canonical_key.starts_with("apple a")
    {
        return Some(true);
    }
    if canonical_key.starts_with("apple m")
        || canonical_key.contains("laptop")
        || canonical_key.contains("mobile")
        || canonical_key.starts_with("nvidia ")
        || canonical_key.starts_with("amd ")
        || canonical_key.starts_with("intel ")
    {
        return Some(false);
    }
    None
}

/// Saves any serializable asset as multi-line pretty JSON.
pub fn save_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut json_bytes = serde_json::to_vec_pretty(value)?;
    json_bytes.push(b'\n');
    fs::write(path, json_bytes).with_context(|| format!("Writing {}", path.display()))?;
    Ok(())
}

/// Loads a JSON asset.
pub fn load_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T> {
    let json_bytes = fs::read(path).with_context(|| format!("Reading {}", path.display()))?;
    let value = serde_json::from_slice(&json_bytes)
        .with_context(|| format!("Parsing {}", path.display()))?;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use gpu_catalog::{GpuQuirks, Vendor};

    use super::*;

    #[test]
    fn wayback_refresh_state_detects_newer_captures_only() {
        let mut prev_map = BTreeMap::new();
        prev_map.insert("gb7_opencl".to_owned(), "20260725063929".to_owned());
        prev_map.insert("gb7_vulkan".to_owned(), "20260920085418".to_owned());
        let state = WaybackRefreshState {
            timestamps: prev_map.clone(),
        };

        assert!(!state.has_newer_capture(&prev_map));

        let mut older = prev_map.clone();
        older.insert("gb7_opencl".to_owned(), "20260718165829".to_owned());
        assert!(!state.has_newer_capture(&older));

        let mut newer = prev_map.clone();
        newer.insert("gb7_opencl".to_owned(), "20260801000000".to_owned());
        assert!(state.has_newer_capture(&newer));

        let mut extra_chart = prev_map;
        extra_chart.insert("gb7_metal".to_owned(), "20260910070109".to_owned());
        assert!(state.has_newer_capture(&extra_chart));
    }

    #[test]
    fn refresh_circuit_breaker_and_preserves_observed_entries() {
        let bundle: FrozenModelBundle = load_json(Path::new("assets/midas2_model.json"))
            .expect("load assets/midas2_model.json");

        // Wrong Geekbench major must trip circuit breaker.
        let wrong_major_html = r#"
        calculated from <a href="https://www.geekbench.com/">Geekbench 8</a> results.
        <table><tr><td class='name'>NVIDIA GeForce RTX 9090</td><td class='score'>999999</td></tr></table>
        "#;
        let quirks_db = ChromiumQuirksDb::offline_fallback();
        let err = refresh_catalog_from_html_pages(
            &bundle,
            &[],
            &[("gb7_opencl".to_owned(), wrong_major_html.to_owned())],
            &quirks_db,
            None,
            4,
        )
        .expect_err("expected GB8 circuit breaker failure");
        assert!(err.to_string().contains("Circuit breaker tripped"));

        // Valid GB7 HTML updates imputed/new entries while keeping observed entries untouched.
        let observed = CatalogEntry {
            key: "nvidia geforce rtx 4090".to_owned(),
            vendor: Vendor::Nvidia,
            is_mobile: false,
            fps: 60,
            fps_545: 1371,
            tier: 3,
            confidence_pct: 100,
            is_imputed: false,
            quirks: GpuQuirks::NONE,
        };
        let old_imputed = CatalogEntry {
            key: "nvidia geforce rtx 5090 d".to_owned(),
            vendor: Vendor::Nvidia,
            is_mobile: false,
            fps: 10,
            fps_545: 10,
            tier: 0,
            confidence_pct: 50,
            is_imputed: true,
            quirks: GpuQuirks::MSAA_IS_SLOW,
        };
        let mut custom_bundle = bundle;
        custom_bundle
            .min_expected_rows
            .insert("gb7_opencl".to_owned(), 2);

        let gb7_html = r#"
        calculated from <a href="https://www.geekbench.com/">Geekbench 7</a> results.
        <table>
          <tr><td class='name'>NVIDIA GeForce RTX 4090</td><td class='score'>318,582</td></tr>
          <tr><td class='name'>NVIDIA GeForce RTX 5090 D</td><td class='score'>387,489</td></tr>
          <tr><td class='name'>NVIDIA GeForce RTX 5990 Prototype</td><td class='score'>450,000</td></tr>
        </table>
        "#;
        let (merged, summary) = refresh_catalog_from_html_pages(
            &custom_bundle,
            &[observed.clone(), old_imputed],
            &[("gb7_opencl".to_owned(), gb7_html.to_owned())],
            &quirks_db,
            None,
            6,
        )
        .expect("refresh merge succeeds");

        assert_eq!(summary.preserved_observed_gpus, 1);
        assert_eq!(summary.updated_imputed_gpus, 1);
        assert_eq!(summary.added_gpus, 1);
        assert_eq!(summary.total_entries, 3);

        let rtx4090 = merged
            .iter()
            .find(|e| e.key == "nvidia geforce rtx 4090")
            .unwrap();
        assert_eq!(*rtx4090, observed);

        let rtx5090d = merged
            .iter()
            .find(|e| e.key == "nvidia geforce rtx 5090 d")
            .unwrap();
        assert!(rtx5090d.is_imputed);
        assert!(rtx5090d.fps > 10);
        assert!(rtx5090d.quirks.contains(GpuQuirks::MSAA_IS_SLOW));

        assert!(
            merged
                .iter()
                .any(|e| e.key == "nvidia geforce rtx 5990 prototype")
        );
    }
}
