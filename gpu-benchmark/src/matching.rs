//! Cross-source GPU entity merging and audit metrics (delegating canonical string
//! normalization to `gpu_catalog`).

use std::collections::{BTreeMap, BTreeSet};

pub use gpu_catalog::{Vendor, is_generic_unidentifiable, is_non_gpu_device, normalize_gpu_name};
use serde::{Deserialize, Serialize};

use crate::sources::geekbench::GeekbenchRow;
use crate::sources::gfxbench::GfxRow;

/// Resolution-specific entry retained for `pmndrs/detect-gpu` test `544` (`Manhattan`) output.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScreenBenchmark {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub device: String,
}

/// Unified GPU record aggregating all GFXBench, CompuBench, and Geekbench measurements.
#[derive(Debug, Clone)]
pub struct CanonicalGpuRecord {
    pub canonical_key: String,
    pub display_name: String,
    pub vendor: Vendor,
    pub is_mobile: Option<bool>,
    pub aliases: BTreeSet<String>,
    pub gfx_544_entries: Vec<ScreenBenchmark>,
    /// Observed values per feature column name (`gfx_*`, `cb_*`, `glb_*`, `gb*`).
    pub observations: BTreeMap<String, Vec<f64>>,
}

/// Builds the unified canonical GPU registry from GFXBench/CompuBench and Geekbench rows.
pub fn merge_sources(
    gfx_rows: &[GfxRow],
    gb_rows: &[GeekbenchRow],
) -> BTreeMap<String, CanonicalGpuRecord> {
    let mut records: BTreeMap<String, CanonicalGpuRecord> = BTreeMap::new();

    for row in gfx_rows {
        if is_non_gpu_device(&row.hardware_name) {
            continue;
        }
        let (vendor, canonical_key) = normalize_gpu_name(&row.hardware_name);
        if canonical_key.is_empty() || is_generic_unidentifiable(&canonical_key) {
            continue;
        }
        let entry = records
            .entry(canonical_key.clone())
            .or_insert_with(|| CanonicalGpuRecord {
                canonical_key,
                display_name: row.hardware_name.clone(),
                vendor,
                is_mobile: Some(row.is_mobile),
                aliases: BTreeSet::new(),
                gfx_544_entries: Vec::new(),
                observations: BTreeMap::new(),
            });

        entry.aliases.insert(row.hardware_name.clone());
        if entry.is_mobile.is_none() {
            entry.is_mobile = Some(row.is_mobile);
        }
        if row.test_id == "544" {
            entry.gfx_544_entries.push(ScreenBenchmark {
                width: row.width,
                height: row.height,
                fps: row.value,
                device: row.device_name.to_ascii_lowercase(),
            });
        } else {
            entry
                .observations
                .entry(row.feature_col.clone())
                .or_default()
                .push(row.value);
        }
    }

    for row in gb_rows {
        if is_non_gpu_device(&row.device_name) {
            continue;
        }
        let (vendor, canonical_key) = normalize_gpu_name(&row.device_name);
        if canonical_key.is_empty() || is_generic_unidentifiable(&canonical_key) {
            continue;
        }
        let inferred_mobile = infer_mobile_from_geekbench(&row.column, &canonical_key);
        let entry = records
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

        entry.aliases.insert(row.device_name.clone());
        if entry.is_mobile.is_none() {
            entry.is_mobile = inferred_mobile;
        }
        entry
            .observations
            .entry(row.column.clone())
            .or_default()
            .push(row.score);
    }

    // Compute canonical 1080p-anchored gfx_544_manhattan value from gfx_544_entries.
    const REF_PIXELS: i64 = 1920 * 1080;
    for rec in records.values_mut() {
        if rec.gfx_544_entries.is_empty() {
            continue;
        }
        let valid: Vec<&ScreenBenchmark> = rec
            .gfx_544_entries
            .iter()
            .filter(|e| e.width > 0 && e.height > 0)
            .collect();
        if valid.is_empty() {
            continue;
        }
        let min_dist = valid
            .iter()
            .map(|e| (i64::from(e.width) * i64::from(e.height) - REF_PIXELS).abs())
            .min()
            .unwrap_or(0);
        let closest_entries: Vec<&ScreenBenchmark> = valid
            .into_iter()
            .filter(|e| (i64::from(e.width) * i64::from(e.height) - REF_PIXELS).abs() == min_dist)
            .collect();
        let closest_vals: Vec<f64> = closest_entries.iter().map(|e| e.fps).collect();
        let closest_pixels: Vec<f64> = closest_entries
            .iter()
            .map(|e| f64::from(e.width) * f64::from(e.height))
            .collect();
        rec.observations
            .insert("gfx_544_manhattan".to_owned(), closest_vals);
        rec.observations
            .insert("gfx_544_screen_pixels".to_owned(), closest_pixels);
    }

    records
}

fn infer_mobile_from_geekbench(column: &str, canonical_key: &str) -> Option<bool> {
    if canonical_key.contains("adreno")
        || canonical_key.contains("mali")
        || canonical_key.contains("powervr")
        || canonical_key.contains("xclipse")
    {
        return Some(true);
    }
    if canonical_key.starts_with("apple a") {
        return Some(true);
    }
    if canonical_key.starts_with("apple m") {
        return Some(false);
    }
    if canonical_key.contains("laptop") || canonical_key.contains("mobile") {
        return Some(false);
    }
    if column.ends_with("_cuda") {
        return Some(false);
    }
    if canonical_key.starts_with("nvidia ")
        || canonical_key.starts_with("amd ")
        || canonical_key.starts_with("intel ")
    {
        return Some(false);
    }
    None
}

/// Computes the arithmetic median of a non-empty slice of finite floats.
pub fn median(vals: &[f64]) -> Option<f64> {
    if vals.is_empty() {
        return None;
    }
    let mut sorted = vals.to_vec();
    sorted.sort_by(f64::total_cmp);
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        Some(sorted[mid])
    } else {
        Some(0.5 * (sorted[mid - 1] + sorted[mid]))
    }
}

/// Audit summary printed and exported to `report.json`.
#[derive(Debug, Clone, Serialize)]
pub struct MatchAuditReport {
    pub total_canonical_gpus: usize,
    pub gfx_544_gpus: usize,
    pub gfx_545_gpus: usize,
    pub any_gfxbench_gpus: usize,
    pub any_geekbench_gpus: usize,
    pub overlap_gb_and_gfx544: usize,
    pub overlap_gb_and_gfx545: usize,
    pub overlap_gb_and_any_gfxbench: usize,
    pub overlap_by_geekbench_col: BTreeMap<String, usize>,
    pub sample_matched_544: Vec<(String, f64, Vec<String>)>,
    pub top_unmatched_geekbench: Vec<(String, Vec<String>)>,
}

/// Generates an overlap and quality audit across canonical GPU records.
pub fn build_match_audit(records: &BTreeMap<String, CanonicalGpuRecord>) -> MatchAuditReport {
    let mut gfx_544_gpus = 0usize;
    let mut gfx_545_gpus = 0usize;
    let mut any_gfxbench_gpus = 0usize;
    let mut any_geekbench_gpus = 0usize;
    let mut overlap_gb_and_gfx544 = 0usize;
    let mut overlap_gb_and_gfx545 = 0usize;
    let mut overlap_gb_and_any_gfxbench = 0usize;
    let mut overlap_by_geekbench_col: BTreeMap<String, usize> = BTreeMap::new();
    let mut sample_matched_544 = Vec::new();
    let mut unmatched_gb = Vec::new();

    for rec in records.values() {
        let has_544 = rec.observations.contains_key("gfx_544_manhattan");
        let has_545 = rec.observations.keys().any(|k| k.starts_with("gfx_545_"));
        let has_any_gfx = rec
            .observations
            .keys()
            .any(|k| k.starts_with("gfx_") || k.starts_with("cb_") || k.starts_with("glb_"));
        let gb_cols: Vec<String> = rec
            .observations
            .keys()
            .filter(|k| k.starts_with("gb"))
            .cloned()
            .collect();
        let has_gb = !gb_cols.is_empty();

        if has_544 {
            gfx_544_gpus += 1;
        }
        if has_545 {
            gfx_545_gpus += 1;
        }
        if has_any_gfx {
            any_gfxbench_gpus += 1;
        }
        if has_gb {
            any_geekbench_gpus += 1;
        }
        if has_gb && has_544 {
            overlap_gb_and_gfx544 += 1;
            if sample_matched_544.len() < 25
                && let Some(fps) = rec
                    .observations
                    .get("gfx_544_manhattan")
                    .and_then(|v| median(v))
            {
                sample_matched_544.push((
                    rec.canonical_key.clone(),
                    fps,
                    rec.aliases.iter().take(4).cloned().collect(),
                ));
            }
        }
        if has_gb && has_545 {
            overlap_gb_and_gfx545 += 1;
        }
        if has_gb && has_any_gfx {
            overlap_gb_and_any_gfxbench += 1;
            for col in &gb_cols {
                *overlap_by_geekbench_col.entry(col.clone()).or_insert(0) += 1;
            }
        } else if has_gb {
            let max_score = gb_cols
                .iter()
                .filter_map(|c| rec.observations.get(c).and_then(|v| median(v)))
                .fold(0.0f64, f64::max);
            unmatched_gb.push((
                max_score,
                rec.canonical_key.clone(),
                rec.aliases.iter().take(3).cloned().collect(),
            ));
        }
    }

    unmatched_gb.sort_by(|a, b| b.0.total_cmp(&a.0));
    let top_unmatched_geekbench = unmatched_gb
        .into_iter()
        .take(25)
        .map(|(_, k, aliases)| (k, aliases))
        .collect();

    MatchAuditReport {
        total_canonical_gpus: records.len(),
        gfx_544_gpus,
        gfx_545_gpus,
        any_gfxbench_gpus,
        any_geekbench_gpus,
        overlap_gb_and_gfx544,
        overlap_gb_and_gfx545,
        overlap_gb_and_any_gfxbench,
        overlap_by_geekbench_col,
        sample_matched_544,
        top_unmatched_geekbench,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_nvidia_amd_intel_qualcomm_apple_consistently() {
        assert_eq!(
            normalize_gpu_name("NVIDIA GeForce RTX 3080").1,
            normalize_gpu_name("GeForce RTX 3080").1
        );
        assert_eq!(
            normalize_gpu_name("NVIDIA GeForce RTX 3080 Ti").1,
            "nvidia geforce rtx 3080 ti"
        );
        assert_ne!(
            normalize_gpu_name("NVIDIA GeForce RTX 3080").1,
            normalize_gpu_name("NVIDIA GeForce RTX 3080 Ti").1
        );
        assert_eq!(
            normalize_gpu_name("AMD Radeon RX 6900XT").1,
            normalize_gpu_name("Radeon RX 6900 XT Graphics").1
        );
        assert_eq!(
            normalize_gpu_name("Intel(R) UHD Graphics 630 (CFL GT2)").1,
            "intel uhd 630"
        );
        assert_eq!(
            normalize_gpu_name("Qualcomm Adreno (TM) 650").1,
            normalize_gpu_name("Adreno 650").1
        );
        assert_eq!(
            normalize_gpu_name("Apple A14 GPU").1,
            normalize_gpu_name("Apple A14 Bionic").1
        );
        assert_eq!(
            normalize_gpu_name("Apple M2 Pro GPU").1,
            normalize_gpu_name("Apple M2 Pro").1
        );
        assert_eq!(
            normalize_gpu_name("AMD Radeon HD - FirePro D300 OpenGL Engine").1,
            normalize_gpu_name("AMD FirePro D300").1
        );
        assert_eq!(
            normalize_gpu_name("AMD FirePro M5100 FireGL V").1,
            normalize_gpu_name("AMD FirePro M5100").1
        );
        assert_eq!(
            normalize_gpu_name("AMD Radeon HD - FirePro D300 Compute Engine").1,
            normalize_gpu_name("AMD FirePro D300").1
        );
        assert_eq!(
            normalize_gpu_name("AMD Radeon RX 6700 XT Compute Engine").1,
            normalize_gpu_name("AMD Radeon RX 6700 XT").1
        );
        assert_eq!(
            normalize_gpu_name("AMD FirePro W2100 Graphics Adapter").1,
            normalize_gpu_name("AMD FirePro W2100").1
        );
        assert_eq!(
            normalize_gpu_name("940MX").1,
            normalize_gpu_name("NVIDIA GeForce 940MX").1
        );
        assert_eq!(
            normalize_gpu_name("A100-PCIE-40GB"),
            (Vendor::Nvidia, "nvidia a100 pcie 40gb".to_owned())
        );
        assert_eq!(
            normalize_gpu_name("Renoir").1,
            normalize_gpu_name("AMD Renoir").1
        );
        assert_eq!(
            normalize_gpu_name("67EF:C0").1,
            normalize_gpu_name("AMD 67EF:C0").1
        );
        assert_ne!(
            normalize_gpu_name("Intel(R) Graphics (ADL GT2)").1,
            normalize_gpu_name("Intel(R) Graphics (BMG G21)").1
        );
        assert_ne!(
            normalize_gpu_name("Intel(R) Graphics (ADL GT2)").1,
            normalize_gpu_name("Intel(R) Graphics [0x56a0]").1
        );
        assert!(is_generic_unidentifiable(
            &normalize_gpu_name("Intel(R) Graphics").1
        ));
        assert!(is_generic_unidentifiable(
            &normalize_gpu_name("AMD Radeon Graphics").1
        ));
    }

    #[test]
    fn filters_cpu_and_software_renderers() {
        assert!(is_non_gpu_device(
            "Intel(R) Core(TM) i7-12700K CPU @ 3.60GHz"
        ));
        assert!(is_non_gpu_device("AMD Ryzen 9 5950X 16-Core Processor"));
        assert!(is_non_gpu_device("Google SwiftShader"));
        assert!(is_non_gpu_device("llvmpipe (LLVM 12.0.0, 256 bits)"));
        assert!(is_non_gpu_device(
            "Virtio-GPU Venus (AMD Radeon 780M Graphics (RADV PHOENIX))"
        ));
        assert!(!is_non_gpu_device("Intel(R) UHD Graphics 630"));
        assert!(!is_non_gpu_device("AMD Radeon Graphics"));
        assert!(!is_non_gpu_device("NVIDIA GeForce RTX 4090"));
    }
}
