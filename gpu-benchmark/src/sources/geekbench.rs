//! Downloads and parses historical pre-flush snapshots of Geekbench GPU charts
//! (`opencl-benchmarks`, `vulkan-benchmarks`, `metal-benchmarks`, `cuda-benchmarks`)
//! from the Internet Archive Wayback Machine.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use flate2::read::GzDecoder;
use regex::Regex;
use reqwest::Client;
use serde::Serialize;
use tokio::time::sleep;

/// Specification of one Wayback pre-flush snapshot for a Geekbench GPU benchmark chart.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct GeekbenchSnapshotSpec {
    pub column: &'static str,
    pub chart_slug: &'static str,
    pub expected_major: u8,
    pub timestamp: &'static str,
}

/// Verified final captures immediately prior to each Geekbench major-version chart flush
/// (GB4 -> Sep 2019 GB5 -> Feb 2023 GB6 -> Jul 2026 GB7), plus GB7 snapshots.
pub const GEEKBENCH_SNAPSHOTS: &[GeekbenchSnapshotSpec] = &[
    // OpenCL (requested primary Geekbench chart)
    GeekbenchSnapshotSpec {
        column: "gb4_opencl",
        chart_slug: "opencl-benchmarks",
        expected_major: 4,
        timestamp: "20190723075348",
    },
    GeekbenchSnapshotSpec {
        column: "gb5_opencl",
        chart_slug: "opencl-benchmarks",
        expected_major: 5,
        timestamp: "20230217173228",
    },
    GeekbenchSnapshotSpec {
        column: "gb6_opencl",
        chart_slug: "opencl-benchmarks",
        expected_major: 6,
        timestamp: "20260718165829",
    },
    GeekbenchSnapshotSpec {
        column: "gb7_opencl",
        chart_slug: "opencl-benchmarks",
        expected_major: 7,
        timestamp: "20260725063929",
    },
    // Vulkan (critical for Android Adreno/Mali/Xclipse coverage)
    GeekbenchSnapshotSpec {
        column: "gb5_vulkan",
        chart_slug: "vulkan-benchmarks",
        expected_major: 5,
        timestamp: "20230215145748",
    },
    GeekbenchSnapshotSpec {
        column: "gb6_vulkan",
        chart_slug: "vulkan-benchmarks",
        expected_major: 6,
        timestamp: "20260718165829",
    },
    GeekbenchSnapshotSpec {
        column: "gb7_vulkan",
        chart_slug: "vulkan-benchmarks",
        expected_major: 7,
        timestamp: "20260920085418",
    },
    // Metal (critical for Apple Silicon M-series & iOS A-series)
    GeekbenchSnapshotSpec {
        column: "gb4_metal",
        chart_slug: "metal-benchmarks",
        expected_major: 4,
        timestamp: "20190712160147",
    },
    GeekbenchSnapshotSpec {
        column: "gb5_metal",
        chart_slug: "metal-benchmarks",
        expected_major: 5,
        timestamp: "20230215145832",
    },
    GeekbenchSnapshotSpec {
        column: "gb6_metal",
        chart_slug: "metal-benchmarks",
        expected_major: 6,
        timestamp: "20260718165829",
    },
    GeekbenchSnapshotSpec {
        column: "gb7_metal",
        chart_slug: "metal-benchmarks",
        expected_major: 7,
        timestamp: "20260910070109",
    },
    // CUDA (additional NVIDIA signal across GB4/GB5)
    GeekbenchSnapshotSpec {
        column: "gb4_cuda",
        chart_slug: "cuda-benchmarks",
        expected_major: 4,
        timestamp: "20190822163219",
    },
    GeekbenchSnapshotSpec {
        column: "gb5_cuda",
        chart_slug: "cuda-benchmarks",
        expected_major: 5,
        timestamp: "20230201040146",
    },
];

/// One parsed GPU score row from a Geekbench chart page.
#[derive(Debug, Clone)]
pub struct GeekbenchRow {
    pub column: String,
    pub device_name: String,
    pub score: f64,
}

/// Summary metadata for a downloaded Geekbench chart snapshot.
#[derive(Debug, Clone, Serialize)]
pub struct GeekbenchSnapshotStats {
    pub column: String,
    pub chart_slug: String,
    pub timestamp: String,
    pub expected_major: u8,
    pub detected_major: Option<u8>,
    pub parsed_rows: usize,
}

static ROW_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)<td class='name'>\s*(.*?)\s*(?:<div class='description'>.*?</div>)?\s*</td>\s*<td class='score'>\s*([0-9][0-9,\.]*)\s*</td>")
        .expect("valid geekbench row regex")
});

static TAG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<[^>]+>").expect("valid html tag regex"));

static VERSION_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)calculated from[^<]*<a[^>]*>Geekbench ([0-9]+)</a>|Download Geekbench ([0-9]+)",
    )
    .expect("valid geekbench version regex")
});

/// Downloads all Geekbench historical snapshots into `raw_dir/geekbench/`, respecting Wayback rate limits.
pub async fn fetch_all_geekbench_snapshots(
    client: &Client,
    raw_dir: &Path,
    discover_cdx: bool,
) -> Result<()> {
    let dir = raw_dir.join("geekbench");
    fs::create_dir_all(&dir)?;

    if discover_cdx {
        discover_and_log_cdx_summary(client).await?;
    }

    for spec in GEEKBENCH_SNAPSHOTS {
        let dest = dir.join(format!("{}_{}.html", spec.column, spec.timestamp));
        if dest.exists() && fs::metadata(&dest)?.len() > 0 {
            continue;
        }

        let url = format!(
            "https://web.archive.org/web/{}id_/https://browser.geekbench.com/{}",
            spec.timestamp, spec.chart_slug
        );
        eprintln!("[geekbench] downloading {}", url);
        let html = fetch_wayback_text_with_retry(client, &url).await?;
        let detected = detect_geekbench_major(&html);
        if let Some(maj) = detected
            && maj != spec.expected_major
        {
            bail!(
                "Snapshot {} ({}) resolved to Geekbench {}, expected Geekbench {}.",
                spec.column,
                spec.timestamp,
                maj,
                spec.expected_major
            );
        }
        fs::write(&dest, html.as_bytes())?;
        sleep(Duration::from_millis(1100)).await;
    }

    Ok(())
}

const WAYBACK_USER_AGENT: &str = "Mozilla/5.0 (compatible; RuneGpuBenchmarkResearch/0.1)";

/// Active Geekbench 7 chart columns and their `browser.geekbench.com` slugs.
pub const ACTIVE_GB7_CHARTS: &[(&str, &str)] = &[
    ("gb7_opencl", "opencl-benchmarks"),
    ("gb7_vulkan", "vulkan-benchmarks"),
    ("gb7_metal", "metal-benchmarks"),
];

/// Returns the initial GB7 Wayback snapshot timestamps baked into [`GEEKBENCH_SNAPSHOTS`].
pub fn initial_gb7_timestamps() -> BTreeMap<String, String> {
    GEEKBENCH_SNAPSHOTS
        .iter()
        .filter(|spec| spec.expected_major == 7)
        .map(|spec| (spec.column.to_owned(), spec.timestamp.to_owned()))
        .collect()
}

/// Queries the read-only Wayback CDX API for the latest `HTTP 200` snapshot timestamps
/// of active Geekbench 7 charts (`opencl-benchmarks`, `vulkan-benchmarks`, `metal-benchmarks`).
pub async fn query_latest_wayback_gb7_timestamps(
    client: &Client,
) -> Result<BTreeMap<String, String>> {
    let mut timestamps = BTreeMap::new();
    for &(col, slug) in ACTIVE_GB7_CHARTS {
        let cdx_url = format!(
            "https://web.archive.org/cdx/search/cdx?url=browser.geekbench.com/{slug}&output=json&filter=statuscode:2..&limit=-1&fl=timestamp,length"
        );
        let cdx_body = fetch_wayback_text_with_retry(client, &cdx_url)
            .await
            .with_context(|| format!("CDX query {cdx_url}"))?;
        let rows: Vec<Vec<String>> = serde_json::from_str(&cdx_body)
            .with_context(|| format!("Parsing CDX JSON from {cdx_url}"))?;
        let ts = rows
            .get(1)
            .and_then(|r| r.first())
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("No Wayback capture found for {slug}"))?;
        timestamps.insert(col.to_owned(), ts);
    }
    Ok(timestamps)
}

/// Returns the cached HTML for a specific Geekbench 7 snapshot timestamp if present on disk.
pub fn load_cached_gb7_snapshot(raw_dir: &Path, col: &str, ts: &str) -> Result<Option<String>> {
    let cache_path = raw_dir.join("geekbench").join(format!("{col}_{ts}.html"));
    if cache_path.exists() && fs::metadata(&cache_path)?.len() > 0 {
        let bytes = fs::read(&cache_path)?;
        return Ok(Some(decode_maybe_gzip(&bytes)?));
    }
    Ok(None)
}

/// Downloads (or loads from local cache) the Wayback HTML pages identified by `timestamps`.
pub async fn fetch_wayback_gb7_snapshots_by_timestamps(
    client: &Client,
    raw_dir: &Path,
    timestamps: &BTreeMap<String, String>,
) -> Result<Vec<(String, String, String)>> {
    let dir = raw_dir.join("geekbench");
    fs::create_dir_all(&dir)?;

    let mut out = Vec::new();
    for &(col, slug) in ACTIVE_GB7_CHARTS {
        let Some(ts) = timestamps.get(col) else {
            continue;
        };
        let cache_path = dir.join(format!("{col}_{ts}.html"));
        let html = if cache_path.exists() && fs::metadata(&cache_path)?.len() > 0 {
            let bytes = fs::read(&cache_path)?;
            decode_maybe_gzip(&bytes)?
        } else {
            let url =
                format!("https://web.archive.org/web/{ts}id_/https://browser.geekbench.com/{slug}");
            eprintln!("[refresh] downloading Wayback capture {url}");
            let html = fetch_wayback_text_with_retry(client, &url).await?;
            fs::write(&cache_path, html.as_bytes())?;
            sleep(Duration::from_millis(1100)).await;
            html
        };
        out.push((col.to_owned(), ts.clone(), html));
    }
    Ok(out)
}

/// Parses all cached Geekbench HTML snapshots into structured rows and metadata stats.
pub fn load_all_geekbench_rows(
    raw_dir: &Path,
) -> Result<(Vec<GeekbenchRow>, Vec<GeekbenchSnapshotStats>)> {
    let dir = raw_dir.join("geekbench");
    let mut rows = Vec::new();
    let mut stats = Vec::new();

    for spec in GEEKBENCH_SNAPSHOTS {
        let path = dir.join(format!("{}_{}.html", spec.column, spec.timestamp));
        if !path.exists() {
            bail!(
                "Missing cached Geekbench snapshot '{}'. Run `fetch` first.",
                path.display()
            );
        }
        let raw_bytes = fs::read(&path)?;
        let html = decode_maybe_gzip(&raw_bytes)?;
        let detected_major = detect_geekbench_major(&html);
        let parsed = parse_geekbench_html(spec.column, &html);
        let parsed_count = parsed.len();
        rows.extend(parsed);

        stats.push(GeekbenchSnapshotStats {
            column: spec.column.to_owned(),
            chart_slug: spec.chart_slug.to_owned(),
            timestamp: spec.timestamp.to_owned(),
            expected_major: spec.expected_major,
            detected_major,
            parsed_rows: parsed_count,
        });
    }

    Ok((rows, stats))
}

/// Parses device names and scores from a Geekbench benchmark chart HTML document.
pub fn parse_geekbench_html(column: &str, html: &str) -> Vec<GeekbenchRow> {
    let mut out = Vec::new();
    for cap in ROW_RE.captures_iter(html) {
        let raw_name = &cap[1];
        let cleaned_name = unescape_html(&TAG_RE.replace_all(raw_name, " "))
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if cleaned_name.is_empty() {
            continue;
        }
        let score_str = cap[2].replace(',', "");
        if let Ok(score) = score_str.parse::<f64>()
            && score.is_finite()
            && score > 0.0
        {
            out.push(GeekbenchRow {
                column: column.to_owned(),
                device_name: cleaned_name,
                score,
            });
        }
    }
    out
}

/// Extracts the Geekbench major version advertised on the chart page.
pub fn detect_geekbench_major(html: &str) -> Option<u8> {
    let caps = VERSION_RE.captures(html)?;
    caps.get(1)
        .or_else(|| caps.get(2))
        .and_then(|m| m.as_str().parse::<u8>().ok())
}

async fn fetch_wayback_text_with_retry(client: &Client, url: &str) -> Result<String> {
    let mut backoff_ms = 2000u64;
    for attempt in 1..=5 {
        let resp = client
            .get(url)
            .header(reqwest::header::USER_AGENT, WAYBACK_USER_AGENT)
            .send()
            .await;

        match resp {
            Ok(r) if r.status().is_success() => {
                let bytes = r.bytes().await?;
                return decode_maybe_gzip(&bytes);
            }
            Ok(r)
                if attempt < 5 && (r.status().as_u16() == 429 || r.status().is_server_error()) =>
            {
                eprintln!(
                    "[geekbench] HTTP {} on attempt {attempt} for {url}; retrying in {backoff_ms}ms",
                    r.status()
                );
                sleep(Duration::from_millis(backoff_ms)).await;
                backoff_ms *= 2;
            }
            Ok(r) => {
                bail!("HTTP {} fetching {url}", r.status());
            }
            Err(err) if attempt < 5 => {
                eprintln!(
                    "[geekbench] request error on attempt {attempt} for {url}: {err}; retrying in {backoff_ms}ms"
                );
                sleep(Duration::from_millis(backoff_ms)).await;
                backoff_ms *= 2;
            }
            Err(err) => {
                return Err(err).with_context(|| format!("Fetching {url}"));
            }
        }
    }
    bail!("Exhausted retries fetching {url}")
}

fn decode_maybe_gzip(bytes: &[u8]) -> Result<String> {
    if bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x8b {
        let mut decoder = GzDecoder::new(bytes);
        let mut s = String::new();
        decoder.read_to_string(&mut s)?;
        Ok(s)
    } else {
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }
}

fn unescape_html(input: &str) -> String {
    input
        .replace("&amp;", "&")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
}

async fn discover_and_log_cdx_summary(client: &Client) -> Result<()> {
    for slug in [
        "opencl-benchmarks",
        "vulkan-benchmarks",
        "metal-benchmarks",
        "cuda-benchmarks",
    ] {
        let url = format!(
            "https://web.archive.org/cdx/search/cdx?url=browser.geekbench.com/{slug}&output=json&filter=statuscode:2..&collapse=timestamp:6&fl=timestamp,length"
        );
        let body = fetch_wayback_text_with_retry(client, &url).await?;
        let rows: Vec<Vec<String>> = serde_json::from_str(&body)?;
        let count = rows.len().saturating_sub(1);
        let first = rows
            .get(1)
            .and_then(|r| r.first())
            .map_or("-", String::as_str);
        let last = rows
            .last()
            .and_then(|r| r.first())
            .map_or("-", String::as_str);
        eprintln!("[cdx] {slug}: {count} monthly captures ({first} .. {last})");
        sleep(Duration::from_millis(500)).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_geekbench_table_rows_and_version() {
        let html = r#"
        Welcome to the Geekbench OpenCL Benchmark Chart. The data on this chart is calculated from <a href="https://www.geekbench.com/">Geekbench 6</a> results.
        <table class='table benchmark-chart-table' id='opencl'>
        <tbody>
        <tr>
        <td class='name'>
        NVIDIA GeForce RTX 4090 &amp; Friends
        <div class='description'></div>
        </td>
        <td class='score'>
        315,420
        </td>
        </tr>
        <tr>
        <td class='name'>
        Apple M2 Max
        <div class='description'></div>
        </td>
        <td class='score'>
        112345
        </td>
        </tr>
        </tbody>
        </table>
        "#;

        assert_eq!(detect_geekbench_major(html), Some(6));
        let rows = parse_geekbench_html("gb6_opencl", html);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].device_name, "NVIDIA GeForce RTX 4090 & Friends");
        assert_eq!(rows[0].score, 315420.0);
        assert_eq!(rows[1].device_name, "Apple M2 Max");
        assert_eq!(rows[1].score, 112345.0);
    }
}
