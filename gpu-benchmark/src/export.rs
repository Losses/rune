//! Exports imputed GPU databases in JSON, CSV, `detect-gpu` chunk format, and audit report JSON.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use anyhow::Result;
use csv::Writer;
use gpu_catalog::{CatalogEntry, Vendor, write_tsv};
use regex::Regex;
use serde::Serialize;

use crate::imputation::{CvReport, ImputedGpuRow};
use crate::matching::{CanonicalGpuRecord, MatchAuditReport};
use crate::sources::chromium::ChromiumQuirksDb;
use crate::sources::geekbench::GeekbenchSnapshotStats;
use crate::sources::gfxbench::GfxFileStats;

/// Landmark GPU entry in `report.json` for sanity verification.
#[derive(Debug, Clone, Serialize)]
pub struct LandmarkCheck {
    pub query: String,
    pub canonical_key: String,
    pub detect_gpu_aligned_fps: f64,
    pub detect_gpu_is_imputed: bool,
    pub manhattan_544_onscreen_fps: f64,
    pub manhattan_545_offscreen_fps: Option<f64>,
    pub detect_gpu_tier: usize,
    pub gb6_opencl: Option<f64>,
    pub gb6_vulkan: Option<f64>,
    pub gb6_metal: Option<f64>,
}

/// Complete machine-readable pipeline report written to `output/report.json`.
#[derive(Debug, Clone, Serialize)]
pub struct PipelineReport {
    pub gfxbench_files: Vec<GfxFileStats>,
    pub geekbench_snapshots: Vec<GeekbenchSnapshotStats>,
    pub match_audit: MatchAuditReport,
    pub cv_report: Option<CvReport>,
    pub total_output_gpus: usize,
    pub observed_544_gpus: usize,
    pub imputed_gpus: usize,
    pub landmark_checks: Vec<LandmarkCheck>,
}

/// Writes `imputed_gpus.json`, `imputed_gpus.csv`, and `detect_gpu_benchmarks/*.json`.
pub fn export_imputed_outputs(
    out_dir: &Path,
    rows: &[ImputedGpuRow],
    records: &BTreeMap<String, CanonicalGpuRecord>,
) -> Result<()> {
    fs::create_dir_all(out_dir)?;

    let json_path = out_dir.join("imputed_gpus.json");
    fs::write(&json_path, serde_json::to_string_pretty(rows)?)?;

    let csv_path = out_dir.join("imputed_gpus.csv");
    let mut writer = Writer::from_path(&csv_path)?;
    writer.write_record([
        "canonical_key",
        "display_name",
        "vendor",
        "is_mobile",
        "detect_gpu_aligned_fps",
        "detect_gpu_is_imputed",
        "detect_gpu_fps_std",
        "detect_gpu_ci95_low",
        "detect_gpu_ci95_high",
        "detect_gpu_tier",
        "tier_confidence",
        "manhattan_544_onscreen_fps",
        "manhattan_544_is_imputed",
        "manhattan_545_offscreen_fps",
        "manhattan_545_is_imputed",
        "gb4_opencl",
        "gb5_opencl",
        "gb6_opencl",
        "gb7_opencl",
        "gb6_vulkan",
        "gb6_metal",
    ])?;

    for row in rows {
        let fmt_opt = |v: Option<f64>| v.map_or_else(String::new, |x| format!("{x:.2}"));
        let flag = |b: bool| if b { "true" } else { "false" };
        writer.write_record([
            row.canonical_key.as_str(),
            row.display_name.as_str(),
            row.vendor.as_str(),
            flag(row.is_mobile),
            &format!("{:.2}", row.detect_gpu_aligned_fps),
            flag(row.detect_gpu_is_imputed),
            &format!("{:.2}", row.detect_gpu_fps_std),
            &format!("{:.2}", row.detect_gpu_ci95_low),
            &format!("{:.2}", row.detect_gpu_ci95_high),
            &row.detect_gpu_tier.to_string(),
            &format!("{:.3}", row.tier_confidence),
            &format!("{:.2}", row.manhattan_544_onscreen_fps),
            flag(row.manhattan_544_is_imputed),
            &fmt_opt(row.manhattan_545_offscreen_fps),
            flag(row.manhattan_545_is_imputed),
            &fmt_opt(row.geekbench_scores.get("gb4_opencl").copied()),
            &fmt_opt(row.geekbench_scores.get("gb5_opencl").copied()),
            &fmt_opt(row.geekbench_scores.get("gb6_opencl").copied()),
            &fmt_opt(row.geekbench_scores.get("gb7_opencl").copied()),
            &fmt_opt(row.geekbench_scores.get("gb6_vulkan").copied()),
            &fmt_opt(row.geekbench_scores.get("gb6_metal").copied()),
        ])?;
    }
    writer.flush()?;

    export_detect_gpu_benchmarks(&out_dir.join("detect_gpu_benchmarks"), rows, records)?;
    Ok(())
}

/// Converts one [`ImputedGpuRow`] into a compact [`CatalogEntry`] with Chromium driver quirks.
pub fn row_to_catalog_entry(row: &ImputedGpuRow, quirks_db: &ChromiumQuirksDb) -> CatalogEntry {
    let vendor = Vendor::from_slug(&row.vendor).unwrap_or(Vendor::Other);
    let quirks = quirks_db.quirks_for(vendor, &row.canonical_key);
    CatalogEntry {
        key: row.canonical_key.clone(),
        vendor,
        is_mobile: row.is_mobile,
        fps: row
            .detect_gpu_aligned_fps
            .round()
            .clamp(0.0, f64::from(u16::MAX)) as u16,
        fps_545: row
            .manhattan_545_offscreen_fps
            .map_or(0, |v| v.round().clamp(0.0, f64::from(u16::MAX)) as u16),
        tier: row.detect_gpu_tier as u8,
        confidence_pct: (row.tier_confidence * 100.0).round().clamp(0.0, 100.0) as u8,
        is_imputed: row.detect_gpu_is_imputed,
        quirks,
    }
}

/// Writes pre-built [`CatalogEntry`] rows to `tsv_path` using the tracked Git TSV format.
pub fn write_catalog_tsv(tsv_path: &Path, entries: &[CatalogEntry]) -> Result<()> {
    if let Some(parent) = tsv_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(tsv_path, write_tsv(entries))?;
    Ok(())
}

/// Exports the sorted, minimal-diff `gpu-catalog/data/gpus.tsv` tracked in Git.
pub fn export_catalog_tsv(
    tsv_path: &Path,
    rows: &[ImputedGpuRow],
    quirks_db: &ChromiumQuirksDb,
) -> Result<()> {
    let entries: Vec<CatalogEntry> = rows
        .iter()
        .map(|row| row_to_catalog_entry(row, quirks_db))
        .collect();
    write_catalog_tsv(tsv_path, &entries)
}

/// Exports `detect-gpu`-compatible JSON chunks (`d-*.json` and `m-*.json`) combining
/// observed GFXBench `544` rows and MIDAS2-imputed entries at `1920 x 1080`.
fn export_detect_gpu_benchmarks(
    dir: &Path,
    rows: &[ImputedGpuRow],
    records: &BTreeMap<String, CanonicalGpuRecord>,
) -> Result<()> {
    fs::create_dir_all(dir)?;
    let mut grouped: BTreeMap<String, Vec<serde_json::Value>> = BTreeMap::new();

    for row in rows {
        let rec = &records[&row.canonical_key];
        let prefix = if row.is_mobile { "m" } else { "d" };
        let type_slug = rec.vendor.detect_gpu_type(&row.canonical_key);
        let file_key = format!("{prefix}-{type_slug}.json");

        let screen_entries: Vec<serde_json::Value> = if !rec.gfx_544_entries.is_empty() {
            let mut by_res: BTreeMap<(u32, u32), (String, i64)> = BTreeMap::new();
            for e in &rec.gfx_544_entries {
                if e.width == 0 || e.height == 0 {
                    continue;
                }
                by_res.insert(
                    (e.width, e.height),
                    (e.device.clone(), e.fps.round() as i64),
                );
            }
            by_res
                .into_iter()
                .map(|((w, h), (dev, fps))| {
                    if row.is_mobile {
                        serde_json::json!([w, h, fps, dev])
                    } else {
                        serde_json::json!([w, h, fps])
                    }
                })
                .collect()
        } else {
            let fps = row.detect_gpu_aligned_fps.round().max(1.0) as i64;
            if row.is_mobile {
                vec![serde_json::json!([1920, 1080, fps, row.canonical_key])]
            } else {
                vec![serde_json::json!([1920, 1080, fps])]
            }
        };

        if screen_entries.is_empty() {
            continue;
        }

        let gpu_ver = get_gpu_version(&row.canonical_key);
        let tokenized = tokenize_for_levenshtein(&row.canonical_key);
        let entry = serde_json::json!([row.canonical_key, gpu_ver, tokenized, 0, screen_entries]);
        grouped.entry(file_key).or_default().push(entry);
    }

    for (file_name, mut entries) in grouped {
        let mut payload = Vec::with_capacity(entries.len() + 1);
        payload.push(serde_json::json!("5"));
        payload.append(&mut entries);
        fs::write(dir.join(file_name), serde_json::to_string_pretty(&payload)?)?;
    }

    Ok(())
}

/// Builds landmark GPU checks and writes `report.json`.
pub fn export_report(
    out_dir: &Path,
    gfxbench_files: Vec<GfxFileStats>,
    geekbench_snapshots: Vec<GeekbenchSnapshotStats>,
    match_audit: MatchAuditReport,
    cv_report: Option<CvReport>,
    rows: &[ImputedGpuRow],
) -> Result<PipelineReport> {
    fs::create_dir_all(out_dir)?;

    let queries = [
        "qualcomm adreno 506",
        "intel uhd 600",
        "arm mali g52 mc2",
        "arm mali g57 mc2",
        "allwinner a23",
        "actions atm7029",
        "intel uhd 630",
        "nvidia geforce gtx 1060",
        "nvidia geforce rtx 3060",
        "nvidia geforce rtx 4090",
        "nvidia geforce rtx 4090 d",
        "nvidia geforce rtx 5090",
        "nvidia geforce rtx 5090 d",
        "nvidia h200",
        "amd radeon rx 5700 xt",
        "amd radeon rx 7900 xtx",
        "amd radeon rx 9070 gre",
        "apple m1",
        "apple m2",
        "apple m3",
        "apple m4",
        "qualcomm adreno 650",
        "qualcomm adreno 740",
        "qualcomm adreno 750",
    ];

    let mut landmark_checks = Vec::new();
    for &q in &queries {
        if let Some(row) = rows
            .iter()
            .find(|r| r.canonical_key == q)
            .or_else(|| rows.iter().find(|r| r.canonical_key.contains(q)))
        {
            landmark_checks.push(LandmarkCheck {
                query: q.to_owned(),
                canonical_key: row.canonical_key.clone(),
                detect_gpu_aligned_fps: row.detect_gpu_aligned_fps,
                detect_gpu_is_imputed: row.detect_gpu_is_imputed,
                manhattan_544_onscreen_fps: row.manhattan_544_onscreen_fps,
                manhattan_545_offscreen_fps: row.manhattan_545_offscreen_fps,
                detect_gpu_tier: row.detect_gpu_tier,
                gb6_opencl: row.geekbench_scores.get("gb6_opencl").copied(),
                gb6_vulkan: row.geekbench_scores.get("gb6_vulkan").copied(),
                gb6_metal: row.geekbench_scores.get("gb6_metal").copied(),
            });
        }
    }

    let observed_544_gpus = rows.iter().filter(|r| !r.detect_gpu_is_imputed).count();
    let imputed_gpus = rows.len() - observed_544_gpus;

    let report = PipelineReport {
        gfxbench_files,
        geekbench_snapshots,
        match_audit,
        cv_report,
        total_output_gpus: rows.len(),
        observed_544_gpus,
        imputed_gpus,
        landmark_checks,
    };

    fs::write(
        out_dir.join("report.json"),
        serde_json::to_string_pretty(&report)?,
    )?;
    Ok(report)
}

fn get_gpu_version(gpu: &str) -> String {
    static VERSION_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\d+(?:[a-z]+)?").expect("valid gpu version regex"));
    VERSION_RE
        .find_iter(gpu)
        .map(|m| m.as_str())
        .collect::<Vec<_>>()
        .join("")
}

fn tokenize_for_levenshtein(gpu: &str) -> String {
    static NON_TOKEN_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[^a-z0-9]+").expect("valid tokenize regex"));
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for tok in NON_TOKEN_RE.split(gpu) {
        if !tok.is_empty() && seen.insert(tok) {
            out.push(tok);
        }
    }
    out.join(" ")
}
