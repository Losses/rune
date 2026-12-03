//! Fetches and parses all GFXBench, GLBenchmark, and CompuBench CSV files from
//! `Kishonti-Opensource/GFXBench_and_CompuBench_results`, plus `pmndrs/detect-gpu`'s
//! internal benchmark rows for test `544` (`Manhattan`).

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use csv::ReaderBuilder;
use reqwest::Client;

const BASE_RAW_URL: &str =
    "https://raw.githubusercontent.com/Kishonti-Opensource/GFXBench_and_CompuBench_results/main";

/// All 11 benchmark CSV files in the Kishonti repository, ordered newest-to-oldest
/// so deduplication prefers the latest release.
pub const KISHONTI_CSV_FILES: &[&str] = &[
    "GFXBench-5.0-results.csv",
    "GFXBench-4.0-results.csv",
    "GFXBench-3.1-results.csv",
    "GFXBench-3.0-results.csv",
    "GFXBench-2.7-results.csv",
    "GLBenchmark-2.5-results.csv",
    "GLBenchmark-2.1-results.csv",
    "CompuBench-2.0-Desktop-results.csv",
    "CompuBench-1.5-Desktop-results.csv",
    "CompuBench-1.5-Mobile-results.csv",
    "CompuBench-RS-results.csv",
];

/// Parsed benchmark observation from a Kishonti CSV or `detect-gpu` internal table.
#[derive(Debug, Clone)]
pub struct GfxRow {
    pub test_id: String,
    pub feature_col: String,
    pub device_name: String,
    pub hardware_name: String,
    pub width: u32,
    pub height: u32,
    pub is_mobile: bool,
    pub value: f64,
}

/// Summary counts per downloaded Kishonti CSV file.
#[derive(Debug, Clone, serde::Serialize)]
pub struct GfxFileStats {
    pub file: String,
    pub raw_rows: usize,
    pub kept_rows: usize,
}

/// Downloads any missing Kishonti CSV files into `raw_dir/gfxbench/`.
pub async fn fetch_all_gfxbench_csvs(client: &Client, raw_dir: &Path) -> Result<Vec<PathBuf>> {
    let dir = raw_dir.join("gfxbench");
    fs::create_dir_all(&dir)?;

    let mut paths = Vec::with_capacity(KISHONTI_CSV_FILES.len());
    for &file in KISHONTI_CSV_FILES {
        let dest = dir.join(file);
        if dest.exists() && fs::metadata(&dest)?.len() > 0 {
            paths.push(dest);
            continue;
        }
        let url = format!("{BASE_RAW_URL}/{file}");
        eprintln!("[gfxbench] downloading {url}");
        let resp = client
            .get(&url)
            .send()
            .await
            .with_context(|| format!("GET {url}"))?
            .error_for_status()
            .with_context(|| format!("HTTP status for {url}"))?;
        let bytes = resp.bytes().await?;
        fs::write(&dest, &bytes)?;
        paths.push(dest);
    }
    Ok(paths)
}

/// Loads, validates, and deduplicates all GFXBench/CompuBench CSVs plus `detect-gpu` internal rows.
pub fn load_all_gfxbench_rows(raw_dir: &Path) -> Result<(Vec<GfxRow>, Vec<GfxFileStats>)> {
    let dir = raw_dir.join("gfxbench");
    let mut rows = Vec::new();
    let mut stats = Vec::new();
    let mut seen_keys: HashSet<(String, String, String, String)> = HashSet::new();

    for &file in KISHONTI_CSV_FILES {
        let path = dir.join(file);
        if !path.exists() {
            anyhow::bail!(
                "Missing cached GFXBench CSV '{}'. Run `fetch` first.",
                path.display()
            );
        }

        let source_prefix = source_prefix_for(file);
        let mut reader = ReaderBuilder::new()
            .flexible(true)
            .has_headers(true)
            .from_path(&path)
            .with_context(|| format!("Opening {}", path.display()))?;

        let headers = reader.headers()?.clone();
        let col_idx = HeaderIndices::from_headers(&headers);

        let mut raw_count = 0usize;
        let mut kept_count = 0usize;

        for result in reader.records() {
            let record = match result {
                Ok(r) => r,
                Err(_) => continue,
            };
            raw_count += 1;

            let test_id = col_idx.get(&record, col_idx.test_id).trim();
            let test_name = col_idx.get(&record, col_idx.test_name).trim();
            if test_id.is_empty() || test_name.is_empty() || is_excluded_test(test_name) {
                continue;
            }

            let formatted = col_idx.get(&record, col_idx.best_formatted).trim();
            if formatted.starts_with("Failed") {
                continue;
            }

            let hardware_type = col_idx.get(&record, col_idx.hardware_type).trim();
            if hardware_type.eq_ignore_ascii_case("CPU") {
                continue;
            }

            let hardware_name = col_idx.get(&record, col_idx.hardware_name).trim();
            let device_name = col_idx.get(&record, col_idx.device_name).trim();
            if hardware_name.is_empty()
                || hardware_name == "-1"
                || hardware_name.eq_ignore_ascii_case("null")
                || hardware_name.eq_ignore_ascii_case("gl")
            {
                continue;
            }

            let median_fps = col_idx
                .get(&record, col_idx.median_fps)
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v > 0.0);
            let median_raw = col_idx
                .get(&record, col_idx.median_raw)
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v > 0.0);
            let value = match median_fps.or(median_raw) {
                Some(v) => v,
                None => continue,
            };

            let screen_size = col_idx.get(&record, col_idx.screen_size).trim();
            let (width, height) = parse_resolution(screen_size);
            // For onscreen test 544 (Manhattan), detect-gpu requires a valid screen resolution.
            if test_id == "544" && (width == 0 || height == 0) {
                continue;
            }

            let device_id = col_idx.get(&record, col_idx.device_id).trim();
            let api = col_idx.get(&record, col_idx.api).trim();
            let form_factor = col_idx.get(&record, col_idx.form_factor);
            let is_mobile = form_factor.to_ascii_lowercase().contains("mobile");

            let dedup_key = (
                device_id.to_owned(),
                format!("{source_prefix}:{test_id}"),
                api.to_owned(),
                screen_size.to_owned(),
            );
            if !seen_keys.insert(dedup_key) {
                continue;
            }

            let feature_col = make_feature_column_name(source_prefix, test_id, test_name);
            rows.push(GfxRow {
                test_id: test_id.to_owned(),
                feature_col,
                device_name: device_name.to_owned(),
                hardware_name: hardware_name.to_owned(),
                width,
                height,
                is_mobile,
                value,
            });
            kept_count += 1;
        }

        stats.push(GfxFileStats {
            file: file.to_owned(),
            raw_rows: raw_count,
            kept_rows: kept_count,
        });
    }

    // Append pmndrs/detect-gpu internalBenchmarkResults for test 544 (Manhattan).
    for item in detect_gpu_internal_results() {
        let (width, height) = parse_resolution(item.resolution);
        rows.push(GfxRow {
            test_id: "544".to_owned(),
            feature_col: "gfx_544_manhattan".to_owned(),
            device_name: item.device.to_owned(),
            hardware_name: item.gpu.to_owned(),
            width,
            height,
            is_mobile: item.mobile,
            value: f64::from(item.fps),
        });
    }

    Ok((rows, stats))
}

fn source_prefix_for(file: &str) -> &'static str {
    if file.starts_with("CompuBench") {
        "cb"
    } else if file.starts_with("GLBenchmark") {
        "glb"
    } else {
        "gfx"
    }
}

fn make_feature_column_name(prefix: &str, test_id: &str, test_name: &str) -> String {
    let mut slug = String::new();
    let mut prev_underscore = false;
    for ch in test_name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_underscore = false;
        } else if !prev_underscore {
            slug.push('_');
            prev_underscore = true;
        }
    }
    let slug = slug.trim_matches('_');
    format!("{prefix}_{test_id}_{slug}")
}

fn is_excluded_test(test_name: &str) -> bool {
    let lower = test_name.to_ascii_lowercase();
    lower.contains("render quality")
        || lower.contains("battery")
        || lower.contains("long term performance")
}

/// Parses `"1920 x 1080"` into `(1920, 1080)`; returns `(0, 0)` for `"-1 x -1"` or invalid inputs.
pub fn parse_resolution(raw: &str) -> (u32, u32) {
    let parts: Vec<&str> = raw.split('x').collect();
    if parts.len() != 2 {
        return (0, 0);
    }
    let w = parts[0].trim().parse::<i64>().unwrap_or(-1);
    let h = parts[1].trim().parse::<i64>().unwrap_or(-1);
    if w > 0 && h > 0 {
        (w as u32, h as u32)
    } else {
        (0, 0)
    }
}

struct HeaderIndices {
    test_id: Option<usize>,
    test_name: Option<usize>,
    device_id: Option<usize>,
    device_name: Option<usize>,
    best_formatted: Option<usize>,
    median_raw: Option<usize>,
    median_fps: Option<usize>,
    screen_size: Option<usize>,
    api: Option<usize>,
    hardware_type: Option<usize>,
    hardware_name: Option<usize>,
    form_factor: Option<usize>,
}

impl HeaderIndices {
    fn from_headers(headers: &csv::StringRecord) -> Self {
        let mut map = BTreeMap::new();
        for (i, h) in headers.iter().enumerate() {
            map.insert(h.trim().to_ascii_lowercase(), i);
        }
        Self {
            test_id: map.get("test id").copied(),
            test_name: map.get("test name").copied(),
            device_id: map.get("device id").copied(),
            device_name: map.get("device name").copied(),
            best_formatted: map.get("best result (formatted)").copied(),
            median_raw: map.get("median result (raw)").copied(),
            median_fps: map.get("median result (fps)").copied(),
            screen_size: map.get("screen size").copied(),
            api: map.get("api").copied(),
            hardware_type: map.get("hardware type").copied(),
            hardware_name: map.get("hardware name").copied(),
            form_factor: map.get("form factor").copied(),
        }
    }

    fn get<'a>(&self, record: &'a csv::StringRecord, idx: Option<usize>) -> &'a str {
        idx.and_then(|i| record.get(i)).unwrap_or("")
    }
}

struct InternalRow {
    device: &'static str,
    fps: u32,
    gpu: &'static str,
    mobile: bool,
    resolution: &'static str,
}

fn detect_gpu_internal_results() -> Vec<InternalRow> {
    vec![
        InternalRow {
            device: "ONEPLUS A6003",
            fps: 58,
            gpu: "Adreno (TM) 630",
            mobile: true,
            resolution: "2280 x 1080",
        },
        InternalRow {
            device: "Google Pixel 3a",
            fps: 20,
            gpu: "Adreno (TM) 615",
            mobile: true,
            resolution: "2088 x 1080",
        },
        InternalRow {
            device: "Google Pixel 5",
            fps: 42,
            gpu: "Adreno (TM) 620",
            mobile: true,
            resolution: "2340 x 1080",
        },
        InternalRow {
            device: "Google Pixel 4",
            fps: 60,
            gpu: "Adreno (TM) 640",
            mobile: true,
            resolution: "2280 x 1080",
        },
        InternalRow {
            device: "Xiaomi Mi 9T",
            fps: 34,
            gpu: "Adreno (TM) 618",
            mobile: true,
            resolution: "2210 x 1080",
        },
        InternalRow {
            device: "Google Pixel XL",
            fps: 28,
            gpu: "Adreno (TM) 530",
            mobile: true,
            resolution: "2392 x 1440",
        },
        InternalRow {
            device: "Samsung GM-J600FN",
            fps: 10,
            gpu: "Mali-T830",
            mobile: true,
            resolution: "1480 x 720",
        },
        InternalRow {
            device: "Samsung Galaxy S7 (SM-930x)",
            fps: 27,
            gpu: "Adreno (TM) 530",
            mobile: true,
            resolution: "2560 x 1140",
        },
        InternalRow {
            device: "motorola moto g(7) play",
            fps: 18,
            gpu: "Adreno (TM) 506",
            mobile: true,
            resolution: "1512 x 720",
        },
        InternalRow {
            device: "Samsung S8+ SM-G955F",
            fps: 54,
            gpu: "Mali-G71",
            mobile: true,
            resolution: "2220 x 1080",
        },
        InternalRow {
            device: "Samsung S9+ SM-G965F",
            fps: 56,
            gpu: "Mali-G72",
            mobile: true,
            resolution: "2220 x 1080",
        },
        InternalRow {
            device: "Apple iPhone 12 Pro Max",
            fps: 60,
            gpu: "Apple A14 GPU",
            mobile: true,
            resolution: "2778 x 1284",
        },
        InternalRow {
            device: "Apple iPad Pro (12.9 inch) (4th generation)",
            fps: 60,
            gpu: "Apple A12Z GPU",
            mobile: true,
            resolution: "2732 x 2048",
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolution_parsing_handles_valid_and_sentinel() {
        assert_eq!(parse_resolution("1920 x 1080"), (1920, 1080));
        assert_eq!(parse_resolution("-1 x -1"), (0, 0));
        assert_eq!(parse_resolution(""), (0, 0));
    }

    #[test]
    fn feature_column_naming_is_stable() {
        assert_eq!(
            make_feature_column_name("gfx", "544", "Manhattan"),
            "gfx_544_manhattan"
        );
        assert_eq!(
            make_feature_column_name("gfx", "545", "1080p Manhattan Offscreen"),
            "gfx_545_1080p_manhattan_offscreen"
        );
        assert_eq!(
            make_feature_column_name("cb", "583", "TV-L1 Optical Flow"),
            "cb_583_tv_l1_optical_flow"
        );
    }
}
