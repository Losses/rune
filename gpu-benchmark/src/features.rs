//! Inference-time GPU feature engineering: hardware architecture/generation parsing
//! (enriched by PCI ID tables), fold-safe log-linear Geekbench version/API bridging,
//! and cross-API ratios. Strictly excludes all GFXBench/CompuBench columns so CV and
//! Geekbench-only inference remain 100% leakage-free.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use gpu_catalog::{Vendor, normalize_gpu_name};
use regex::Regex;
use serde::{Deserialize, Serialize};

/// Canonical ordered Geekbench feature columns used by the v2 GBDT feature extractor.
pub const GB_FEATURE_COLS: [&str; 13] = [
    "gb4_opencl",
    "gb5_opencl",
    "gb6_opencl",
    "gb7_opencl",
    "gb5_vulkan",
    "gb6_vulkan",
    "gb7_vulkan",
    "gb4_metal",
    "gb5_metal",
    "gb6_metal",
    "gb7_metal",
    "gb4_cuda",
    "gb5_cuda",
];

const VENDOR_AMD: u16 = 0x1002;
const VENDOR_NVIDIA: u16 = 0x10de;
const VENDOR_INTEL: u16 = 0x8086;

/// Fitted affine log-linear bridge `ln(gb6_opencl) ≈ intercept + slope * ln(col_score)`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct LogLinearBridge {
    pub slope: f64,
    pub intercept: f64,
    pub residual_var: f64,
    pub sample_count: usize,
}

impl LogLinearBridge {
    #[inline]
    pub fn predict(&self, log_score: f64) -> f64 {
        self.intercept + self.slope * log_score
    }

    #[inline]
    pub fn weight(&self) -> f64 {
        1.0 / (self.residual_var.max(0.01) + 0.02)
    }
}

/// Fold-fitted collection of log-linear bridges mapping every Geekbench version/API
/// onto a unified `ln(gb6_opencl)` scale.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GeekbenchBridge {
    pub bridges: BTreeMap<String, LogLinearBridge>,
}

impl GeekbenchBridge {
    /// Fits log-linear bridges strictly on `allowed_rows` (e.g. non-validation rows in CV).
    pub fn fit(
        numeric_cols: &[String],
        raw_values: &[Vec<Option<f64>>],
        allowed_rows: &[usize],
    ) -> Self {
        let mut col_idx: HashMap<&str, usize> = HashMap::new();
        for (i, name) in numeric_cols.iter().enumerate() {
            if name.starts_with("gb") {
                col_idx.insert(name.as_str(), i);
            }
        }

        let mut bridges = BTreeMap::new();
        let Some(&anchor_idx) = col_idx.get("gb6_opencl") else {
            return Self { bridges };
        };

        let anchor_count = allowed_rows
            .iter()
            .filter(|&&r| raw_values[anchor_idx][r].is_some_and(|v| v > 0.0))
            .count();
        bridges.insert(
            "gb6_opencl".to_owned(),
            LogLinearBridge {
                slope: 1.0,
                intercept: 0.0,
                residual_var: 0.005,
                sample_count: anchor_count,
            },
        );

        // Pass 1: direct bridges to gb6_opencl.
        let mut missing_direct = Vec::new();
        for &col in &GB_FEATURE_COLS {
            if col == "gb6_opencl" {
                continue;
            }
            let Some(&ci) = col_idx.get(col) else {
                continue;
            };
            let pairs: Vec<(f64, f64)> = allowed_rows
                .iter()
                .filter_map(|&r| {
                    let x = raw_values[ci][r].filter(|&v| v > 0.0)?;
                    let y = raw_values[anchor_idx][r].filter(|&v| v > 0.0)?;
                    Some((x.ln(), y.ln()))
                })
                .collect();
            if pairs.len() >= 10 {
                bridges.insert(col.to_owned(), fit_robust_ols(&pairs));
            } else {
                missing_direct.push((col, ci));
            }
        }

        // Pass 2: 2-hop fallback via already-bridged columns (e.g. gb4_metal -> gb5_metal -> gb6_opencl).
        for (col, ci) in missing_direct {
            let mut best_pairs: Vec<(f64, f64)> = Vec::new();
            for (mid_col, mid_bridge) in &bridges {
                let Some(&mi) = col_idx.get(mid_col.as_str()) else {
                    continue;
                };
                let pairs: Vec<(f64, f64)> = allowed_rows
                    .iter()
                    .filter_map(|&r| {
                        let x = raw_values[ci][r].filter(|&v| v > 0.0)?;
                        let m = raw_values[mi][r].filter(|&v| v > 0.0)?;
                        Some((x.ln(), mid_bridge.predict(m.ln())))
                    })
                    .collect();
                if pairs.len() > best_pairs.len() {
                    best_pairs = pairs;
                }
            }
            if best_pairs.len() >= 5 {
                let mut b = fit_robust_ols(&best_pairs);
                b.residual_var += 0.05;
                bridges.insert(col.to_owned(), b);
            }
        }

        Self { bridges }
    }

    #[inline]
    pub fn bridge_log(&self, col: &str, log_score: f64) -> Option<(f64, f64)> {
        let b = self.bridges.get(col)?;
        Some((b.predict(log_score), b.weight()))
    }
}

/// Fits a 2-pass trimmed OLS `y = intercept + slope * x` robust to entity-matching outliers.
fn fit_robust_ols(pairs: &[(f64, f64)]) -> LogLinearBridge {
    let (slope1, int1) = fit_ols_raw(pairs);
    let mut residuals: Vec<(f64, (f64, f64))> = pairs
        .iter()
        .map(|&(x, y)| ((y - (int1 + slope1 * x)).abs(), (x, y)))
        .collect();
    residuals.sort_by(|a, b| a.0.total_cmp(&b.0));

    // Trim top 10% largest residuals when enough samples exist.
    let keep = if residuals.len() >= 20 {
        (residuals.len() * 9) / 10
    } else {
        residuals.len()
    };
    let inliers: Vec<(f64, f64)> = residuals[..keep].iter().map(|&(_, p)| p).collect();
    let (slope, intercept) = fit_ols_raw(&inliers);

    let sse: f64 = inliers
        .iter()
        .map(|&(x, y)| (y - (intercept + slope * x)).powi(2))
        .sum();
    let residual_var = (sse / (inliers.len().max(1) as f64)).max(0.01);

    LogLinearBridge {
        slope: slope.clamp(0.4, 2.0),
        intercept,
        residual_var,
        sample_count: pairs.len(),
    }
}

fn fit_ols_raw(pairs: &[(f64, f64)]) -> (f64, f64) {
    let n = pairs.len() as f64;
    if n < 2.0 {
        return (1.0, 0.0);
    }
    let mx = pairs.iter().map(|&(x, _)| x).sum::<f64>() / n;
    let my = pairs.iter().map(|&(_, y)| y).sum::<f64>() / n;
    let mut cov = 0.0;
    let mut var_x = 0.0;
    for &(x, y) in pairs {
        let dx = x - mx;
        cov += dx * (y - my);
        var_x += dx * dx;
    }
    if var_x <= 1e-9 {
        return (1.0, my - mx);
    }
    let slope = cov / var_x;
    let intercept = my - slope * mx;
    (slope, intercept)
}

/// Lightweight architecture lookup built from cached `data/raw/pci/` tables
/// (`iris_pci_ids.h`, `crocus_pci_ids.h`, `amdgpu.ids`, `pci.ids`).
#[derive(Debug, Clone, Default)]
pub struct PciArchIndex {
    pub by_pci_id: HashMap<(u16, u16), String>,
    pub by_canonical_key: HashMap<String, String>,
}

impl PciArchIndex {
    /// Loads PCI architecture metadata from `raw_dir/pci/` if present (returns empty index if absent).
    pub fn load(raw_dir: &Path) -> Self {
        let dir = raw_dir.join("pci");
        if !dir.exists() {
            return Self::default();
        }
        let mut idx = Self::default();

        if let Ok(text) = fs::read_to_string(dir.join("pci.ids")) {
            idx.ingest_pci_ids(&text);
        }
        if let Ok(text) = fs::read_to_string(dir.join("crocus_pci_ids.h")) {
            idx.ingest_mesa_intel(&text);
        }
        if let Ok(text) = fs::read_to_string(dir.join("iris_pci_ids.h")) {
            idx.ingest_mesa_intel(&text);
        }
        if let Ok(text) = fs::read_to_string(dir.join("amdgpu.ids")) {
            idx.ingest_amdgpu_ids(&text);
        }
        idx
    }

    fn ingest_mesa_intel(&mut self, content: &str) {
        static CHIPSET_RE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r#"CHIPSET\(\s*0[xX]([0-9a-fA-F]{4})\s*,\s*([a-zA-Z0-9_]+)\s*,\s*"[^"]*"\s*,\s*"([^"]+)"\s*\)"#)
                .expect("valid mesa chipset regex")
        });
        for caps in CHIPSET_RE.captures_iter(content) {
            let Ok(did) = u16::from_str_radix(&caps[1], 16) else {
                continue;
            };
            let arch = caps[2].to_ascii_lowercase();
            let name = caps[3].trim();
            self.by_pci_id.insert((VENDOR_INTEL, did), arch.clone());
            let (_, key) = normalize_gpu_name(name);
            if !key.is_empty() {
                self.by_canonical_key.insert(key, arch);
            }
        }
    }

    fn ingest_amdgpu_ids(&mut self, content: &str) {
        for line in content.lines() {
            if line.is_empty()
                || line.starts_with('#')
                || line.starts_with('\t')
                || line.starts_with(' ')
            {
                continue;
            }
            let parts: Vec<&str> = line.split(',').collect();
            if parts.len() < 3 {
                continue;
            }
            let Ok(did) = u16::from_str_radix(parts[0].trim(), 16) else {
                continue;
            };
            let name = parts[2..].join(",");
            let lower = name.to_ascii_lowercase();
            if let Some(arch) = infer_amd_codename_from_text(&lower) {
                self.by_pci_id
                    .entry((VENDOR_AMD, did))
                    .or_insert_with(|| arch.clone());
                let (_, key) = normalize_gpu_name(name.trim());
                if !key.is_empty() {
                    self.by_canonical_key.entry(key).or_insert(arch);
                }
            }
        }
    }

    fn ingest_pci_ids(&mut self, content: &str) {
        let mut current_vendor: Option<u16> = None;
        for line in content.lines() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line.starts_with("C ") {
                break;
            }
            if !line.starts_with('\t') {
                current_vendor = line
                    .get(0..4)
                    .and_then(|s| u16::from_str_radix(s, 16).ok())
                    .filter(|v| matches!(*v, VENDOR_NVIDIA | VENDOR_AMD | VENDOR_INTEL));
                continue;
            }
            if line.starts_with("\t\t") {
                continue;
            }
            let Some(vid) = current_vendor else {
                continue;
            };
            let rest = &line[1..];
            let Some(did) = rest.get(0..4).and_then(|s| u16::from_str_radix(s, 16).ok()) else {
                continue;
            };
            let raw_name = rest.get(4..).unwrap_or("").trim();
            if let Some(open) = raw_name.find('[')
                && let Some(close) = raw_name[open + 1..].find(']')
            {
                let prefix = raw_name[..open].trim().to_ascii_lowercase();
                let bracketed = raw_name[open + 1..open + 1 + close].trim();
                if !prefix.is_empty() {
                    let arch = prefix
                        .split(['/', '(', ' '])
                        .next()
                        .unwrap_or(&prefix)
                        .trim()
                        .to_owned();
                    if !arch.is_empty() {
                        self.by_pci_id
                            .entry((vid, did))
                            .or_insert_with(|| arch.clone());
                        let full_name = match vid {
                            VENDOR_NVIDIA => format!("NVIDIA {bracketed}"),
                            VENDOR_AMD => format!("AMD {bracketed}"),
                            VENDOR_INTEL => format!("Intel {bracketed}"),
                            _ => bracketed.to_owned(),
                        };
                        let (_, key) = normalize_gpu_name(&full_name);
                        if !key.is_empty() {
                            self.by_canonical_key.entry(key).or_insert(arch);
                        }
                    }
                }
            }
        }
    }

    /// Looks up a PCI architecture tag for `(vendor, canonical_key)`, checking both canonical
    /// marketing key and any embedded hex PCI device ID (`0xXXXX`, `XXXX:YY`, `dev.XXXX`).
    pub fn lookup(&self, vendor: Vendor, canonical_key: &str) -> Option<&str> {
        if let Some(arch) = self.by_canonical_key.get(canonical_key) {
            return Some(arch.as_str());
        }
        let vid = match vendor {
            Vendor::Intel => VENDOR_INTEL,
            Vendor::Amd => VENDOR_AMD,
            Vendor::Nvidia => VENDOR_NVIDIA,
            _ => return None,
        };
        let did = extract_hex_device_id(canonical_key)?;
        self.by_pci_id.get(&(vid, did)).map(String::as_str)
    }
}

fn extract_hex_device_id(key: &str) -> Option<u16> {
    static HEX_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:0x|dev\.)([0-9a-f]{4})\b|\b([0-9a-f]{4}):[0-9a-f]{2}\b")
            .expect("valid hex device id regex")
    });
    let caps = HEX_RE.captures(key)?;
    let hex = caps.get(1).or_else(|| caps.get(2))?.as_str();
    u16::from_str_radix(hex, 16).ok()
}

/// Collects ONLY Geekbench (`gb*`) observed scores for row `r` from a benchmark matrix.
/// Guarantees zero leakage of GFXBench/CompuBench columns.
pub fn collect_gb_scores_for_row(
    numeric_cols: &[String],
    raw_values: &[Vec<Option<f64>>],
    row_idx: usize,
) -> BTreeMap<String, f64> {
    let mut out = BTreeMap::new();
    for (c_idx, col) in numeric_cols.iter().enumerate() {
        if col.starts_with("gb")
            && let Some(v) = raw_values[c_idx][row_idx]
            && v.is_finite()
            && v > 0.0
        {
            out.insert(col.clone(), v);
        }
    }
    out
}

/// Structured hardware architecture features parsed from `canonical_key` + optional PCI metadata.
#[derive(Debug, Clone, Copy)]
pub struct ArchFeatures {
    pub arch_gen: f64,
    pub arch_tier: f64,
    pub mali_cores: f64,
    pub apple_cores: f64,
    pub is_rtx: f64,
    pub is_gtx: f64,
    pub is_gt: f64,
    pub is_workstation: f64,
    pub is_datacenter: f64,
    pub is_laptop_mobile_dgpu: f64,
    pub is_igpu: f64,
    pub is_ti_super_xt: f64,
    pub is_apple_m: f64,
    pub apple_variant: f64,
    pub has_pci_arch: f64,
}

impl Default for ArchFeatures {
    fn default() -> Self {
        Self {
            arch_gen: f64::NAN,
            arch_tier: f64::NAN,
            mali_cores: f64::NAN,
            apple_cores: f64::NAN,
            is_rtx: 0.0,
            is_gtx: 0.0,
            is_gt: 0.0,
            is_workstation: 0.0,
            is_datacenter: 0.0,
            is_laptop_mobile_dgpu: 0.0,
            is_igpu: 0.0,
            is_ti_super_xt: 0.0,
            is_apple_m: 0.0,
            apple_variant: 0.0,
            has_pci_arch: 0.0,
        }
    }
}

/// Extracts hardware architecture generation, tier, and class flags from `canonical_key`
/// and optional PCI metadata.
pub fn parse_arch_features(
    vendor: Vendor,
    canonical_key: &str,
    pci_arch: Option<&PciArchIndex>,
) -> ArchFeatures {
    let mut f = ArchFeatures::default();
    let k = canonical_key;
    let pci_tag = pci_arch.and_then(|idx| idx.lookup(vendor, k));
    if pci_tag.is_some() {
        f.has_pci_arch = 1.0;
    }

    // Shared modifier flags
    if k.contains(" ti") || k.contains(" super") || k.contains(" xt") || k.contains(" xtx") {
        f.is_ti_super_xt = 1.0;
    }
    if k.contains("laptop")
        || k.contains("mobile")
        || k.contains("max q")
        || k.contains("max-q")
        || k.contains(" mx")
    {
        f.is_laptop_mobile_dgpu = 1.0;
    }
    if k.contains("quadro")
        || k.contains("firepro")
        || k.contains("radeon pro")
        || k.contains("rtx a")
        || k.contains(" ada generation")
        || k.contains("workstation")
        || k.contains("nvs")
    {
        f.is_workstation = 1.0;
    }
    if k.contains("tesla")
        || k.contains("instinct")
        || k.contains("h100")
        || k.contains("h200")
        || k.contains("a100")
        || k.contains("a10")
        || k.contains("l40")
        || k.contains("v100")
        || k.contains("p100")
        || k.contains("t4")
    {
        f.is_datacenter = 1.0;
    }

    match vendor {
        Vendor::Intel => parse_intel_arch(k, pci_tag, &mut f),
        Vendor::Amd => parse_amd_arch(k, pci_tag, &mut f),
        Vendor::Nvidia => parse_nvidia_arch(k, pci_tag, &mut f),
        Vendor::Qualcomm => parse_qualcomm_arch(k, &mut f),
        Vendor::Arm => parse_arm_mali_arch(k, &mut f),
        Vendor::Apple => parse_apple_arch(k, &mut f),
        Vendor::PowerVr => parse_powervr_arch(k, &mut f),
        Vendor::Samsung => {
            f.arch_gen = 9.0; // Xclipse (RDNA2/3 mobile)
            if let Some(num) = first_number_in(k) {
                f.arch_tier = (num % 100) as f64;
            }
        }
        Vendor::Other => {}
    }

    f
}

fn parse_intel_arch(k: &str, pci_tag: Option<&str>, f: &mut ArchFeatures) {
    let is_arc_discrete = k.contains("arc a") || k.contains("arc b") || k.contains("arc pro");
    if !is_arc_discrete {
        f.is_igpu = 1.0;
    }

    // 1) PCI codename enrichment (highest precision for Intel Gen & EU tiers)
    if let Some(tag) = pci_tag {
        if tag.starts_with("bmg") || tag.starts_with("lnl") {
            f.arch_gen = 14.0;
            f.arch_tier = if tag.starts_with("bmg") { 6.0 } else { 4.5 };
        } else if tag.starts_with("dg2") || tag.starts_with("atsm") {
            f.arch_gen = 12.7;
            f.arch_tier = 6.0;
            f.is_igpu = 0.0;
        } else if tag.starts_with("mtl") || tag.starts_with("arl") {
            f.arch_gen = 12.7;
            f.arch_tier = 4.0;
        } else if tag.starts_with("adl") || tag.starts_with("rpl") || tag.starts_with("dg1") {
            f.arch_gen = 12.2;
            f.arch_tier = if tag.contains("gt1") { 2.0 } else { 3.5 };
        } else if tag.starts_with("tgl") || tag.starts_with("rkl") {
            f.arch_gen = 12.0;
            f.arch_tier = if tag.contains("gt1") { 2.0 } else { 4.0 };
        } else if tag.starts_with("icl") || tag.starts_with("ehl") || tag.starts_with("jsl") {
            f.arch_gen = 11.0;
            f.arch_tier = if tag.starts_with("ehl") || tag.starts_with("jsl") {
                1.5
            } else {
                2.5
            };
        } else if tag.starts_with("glk") || tag.starts_with("bxt") {
            f.arch_gen = 9.0;
            f.arch_tier = if tag.contains("2x6") { 1.0 } else { 1.2 };
        } else if tag.starts_with("cfl")
            || tag.starts_with("whl")
            || tag.starts_with("cml")
            || tag.starts_with("kbl")
            || tag.starts_with("skl")
        {
            f.arch_gen = 9.5;
            f.arch_tier = if tag.contains("gt1") {
                1.5
            } else if tag.contains("gt3") || tag.contains("gt4") {
                3.0
            } else {
                2.0
            };
        } else if tag.starts_with("bdw") || tag.starts_with("chv") {
            f.arch_gen = 8.0;
            f.arch_tier = if tag.starts_with("chv") { 1.0 } else { 2.0 };
        } else if tag.starts_with("hsw") {
            f.arch_gen = 7.5;
            f.arch_tier = 2.0;
        } else if tag.starts_with("ivb") || tag.starts_with("byt") {
            f.arch_gen = 7.0;
            f.arch_tier = if tag.starts_with("byt") { 1.0 } else { 1.8 };
        } else if tag.starts_with("snb") {
            f.arch_gen = 6.0;
            f.arch_tier = 1.2;
        }
    }

    // 2) Marketing name refinement (works even without PCI lookup)
    if k.contains("arc b5") || k.contains("arc b") || k.contains("bmg") {
        f.arch_gen = 14.0;
        f.arch_tier = 6.0;
        f.is_igpu = 0.0;
    } else if k.contains("arc a7") {
        f.arch_gen = 12.7;
        f.arch_tier = 7.0;
        f.is_igpu = 0.0;
    } else if k.contains("arc a5") {
        f.arch_gen = 12.7;
        f.arch_tier = 6.0;
        f.is_igpu = 0.0;
    } else if k.contains("arc a3") {
        f.arch_gen = 12.7;
        f.arch_tier = 5.0;
        f.is_igpu = 0.0;
    } else if k.contains("arc") {
        if f.arch_gen.is_nan() {
            f.arch_gen = 12.7;
        }
        if f.arch_tier.is_nan() {
            f.arch_tier = 4.2;
        }
    } else if k.contains("iris xe") {
        f.arch_gen = 12.0;
        f.arch_tier = 4.0;
    } else if k.contains("iris plus") {
        if k.contains("g7") {
            f.arch_gen = 11.0;
            f.arch_tier = 3.5;
        } else if k.contains("g4") {
            f.arch_gen = 11.0;
            f.arch_tier = 2.8;
        } else {
            f.arch_gen = 9.5;
            f.arch_tier = 3.0;
        }
    } else if k.contains("iris pro") || k.contains("iris ") {
        f.arch_gen = if k.contains("580") || k.contains("540") || k.contains("550") {
            9.0
        } else {
            8.0
        };
        f.arch_tier = 3.0;
    } else if k.contains("uhd 770") || k.contains("uhd 750") || k.contains("uhd 730") {
        f.arch_gen = 12.0;
        f.arch_tier = if k.contains("770") { 2.4 } else { 2.0 };
    } else if k.contains("uhd 600") || k.contains("uhd 605") {
        f.arch_gen = 9.0;
        f.arch_tier = if k.contains("600") { 1.0 } else { 1.2 };
    } else if k.contains("uhd 610") || k.contains("hd 610") || k.contains("hd 510") {
        f.arch_gen = 9.0;
        f.arch_tier = 1.5;
    } else if k.contains("uhd 620")
        || k.contains("uhd 630")
        || k.contains("hd 620")
        || k.contains("hd 630")
        || k.contains("hd 520")
        || k.contains("hd 530")
    {
        f.arch_gen = 9.5;
        f.arch_tier = 2.0;
    } else if k.contains("hd 500")
        || k.contains("hd 505")
        || k.contains("hd 400")
        || k.contains("hd 405")
    {
        f.arch_gen = 8.5;
        f.arch_tier = 1.0;
    } else if k.contains("g1") {
        f.arch_gen = 11.0;
        f.arch_tier = 2.0;
    } else if k.contains("hd 5500") || k.contains("hd 5300") || k.contains("hd 6000") {
        f.arch_gen = 8.0;
        f.arch_tier = 2.0;
    } else if k.contains("hd 4600")
        || k.contains("hd 4400")
        || k.contains("hd 4200")
        || k.contains("hd 5000")
    {
        f.arch_gen = 7.5;
        f.arch_tier = 2.0;
    } else if k.contains("hd 4000") || k.contains("hd 2500") {
        f.arch_gen = 7.0;
        f.arch_tier = 1.8;
    } else if k.contains("hd 3000") || k.contains("hd 2000") {
        f.arch_gen = 6.0;
        f.arch_tier = 1.2;
    }
}

fn infer_amd_codename_from_text(lower: &str) -> Option<String> {
    if lower.contains("rx 90") || lower.contains("navi 4") {
        Some("rdna4".to_owned())
    } else if lower.contains("890m")
        || lower.contains("880m")
        || lower.contains("860m")
        || lower.contains("840m")
        || lower.contains("strix")
    {
        Some("rdna3.5".to_owned())
    } else if lower.contains("rx 7")
        || lower.contains("780m")
        || lower.contains("760m")
        || lower.contains("740m")
        || lower.contains("navi 3")
        || lower.contains("phoenix")
    {
        Some("rdna3".to_owned())
    } else if lower.contains("rx 6")
        || lower.contains("680m")
        || lower.contains("660m")
        || lower.contains("610m")
        || lower.contains("navi 2")
        || lower.contains("rembrandt")
        || lower.contains("raphael")
        || lower.contains("vangogh")
    {
        Some("rdna2".to_owned())
    } else if (lower.contains("rx 5")
        && !lower.contains("rx 550")
        && !lower.contains("rx 560")
        && !lower.contains("rx 570")
        && !lower.contains("rx 580")
        && !lower.contains("rx 590"))
        || lower.contains("navi 1")
    {
        Some("rdna1".to_owned())
    } else if lower.contains("vega")
        || lower.contains("renoir")
        || lower.contains("cezanne")
        || lower.contains("barcelo")
        || lower.contains("lucien")
        || lower.contains("picasso")
        || lower.contains("raven")
    {
        Some("vega".to_owned())
    } else if lower.contains("polaris")
        || lower.contains("ellesmere")
        || lower.contains("baffin")
        || lower.contains("lexa")
        || lower.contains("rx 4")
        || lower.contains("rx 550")
        || lower.contains("rx 560")
        || lower.contains("rx 570")
        || lower.contains("rx 580")
        || lower.contains("rx 590")
    {
        Some("polaris".to_owned())
    } else {
        None
    }
}

fn parse_amd_arch(k: &str, pci_tag: Option<&str>, f: &mut ArchFeatures) {
    // Check iGPU markers
    if k.contains("780m")
        || k.contains("760m")
        || k.contains("740m")
        || k.contains("680m")
        || k.contains("660m")
        || k.contains("610m")
        || k.contains("890m")
        || k.contains("880m")
        || k.contains("860m")
        || k.contains("840m")
        || k.contains("vega 3")
        || k.contains("vega 6")
        || k.contains("vega 7")
        || k.contains("vega 8")
        || k.contains("vega 10")
        || k.contains("vega 11")
        || k.contains("renoir")
        || k.contains("cezanne")
        || k.contains("rembrandt")
        || k.contains("phoenix")
        || k.contains("raphael")
    {
        f.is_igpu = 1.0;
    }

    let tag = pci_tag
        .map(str::to_owned)
        .or_else(|| infer_amd_codename_from_text(k));
    if let Some(t) = tag.as_deref() {
        f.arch_gen = match t {
            s if s.contains("rdna4") || s.contains("navi4") => 10.0,
            s if s.contains("rdna3.5") || s.contains("strix") => 9.5,
            s if s.contains("rdna3") || s.contains("navi3") || s.contains("phoenix") => 9.0,
            s if s.contains("rdna2")
                || s.contains("navi2")
                || s.contains("rembrandt")
                || s.contains("raphael") =>
            {
                8.0
            }
            s if s.contains("rdna1") || s.contains("navi1") => 7.0,
            s if s.contains("vega") || s.contains("renoir") || s.contains("cezanne") => 6.0,
            s if s.contains("polaris")
                || s.contains("ellesmere")
                || s.contains("baffin")
                || s.contains("lexa") =>
            {
                5.0
            }
            s if s.contains("fiji") || s.contains("tonga") || s.contains("carrizo") => 4.0,
            s if s.contains("hawaii") || s.contains("bonaire") => 3.0,
            s if s.contains("tahiti") || s.contains("pitcairn") || s.contains("cape") => 2.0,
            _ => f64::NAN,
        };
    }

    if f.arch_gen.is_nan() {
        if k.contains("r9 3")
            || k.contains("r7 3")
            || k.contains("r9 fury")
            || k.contains("r9 nano")
        {
            f.arch_gen = 4.0;
        } else if k.contains("r9 2") || k.contains("r7 2") || k.contains("r5 ") {
            f.arch_gen = 3.0;
        } else if k.contains("hd 7") || k.contains("hd 8") {
            f.arch_gen = 2.0;
        } else if k.contains("hd 4") || k.contains("hd 5") || k.contains("hd 6") {
            f.arch_gen = 1.0;
        }
    }

    // Model tier extraction (e.g. RX 7900 -> 90, RX 6600 -> 60, RX 580 -> 80)
    static AMD_RX_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\brx\s+(\d{3,4})\b").expect("valid amd rx regex"));
    if let Some(caps) = AMD_RX_RE.captures(k)
        && let Ok(num) = caps[1].parse::<u32>()
    {
        let tier = if num >= 1000 {
            ((num / 10) % 100) as f64
        } else {
            (num % 100) as f64
        };
        f.arch_tier = tier + if f.is_ti_super_xt > 0.5 { 5.0 } else { 0.0 };
    } else if k.contains("890m") || k.contains("780m") || k.contains("680m") {
        f.arch_tier = 55.0;
    } else if k.contains("860m") || k.contains("760m") || k.contains("660m") {
        f.arch_tier = 45.0;
    } else if k.contains("840m") || k.contains("740m") || k.contains("610m") {
        f.arch_tier = 30.0;
    } else if k.contains("vega 11") || k.contains("vega 10") {
        f.arch_tier = 32.0;
    } else if k.contains("vega 8") || k.contains("vega 7") {
        f.arch_tier = 25.0;
    } else if k.contains("vega 3") || k.contains("vega 6") {
        f.arch_tier = 16.0;
    }
}

fn parse_nvidia_arch(k: &str, pci_tag: Option<&str>, f: &mut ArchFeatures) {
    if k.contains("rtx") {
        f.is_rtx = 1.0;
    }
    if k.contains("gtx") {
        f.is_gtx = 1.0;
    }
    if k.contains(" gt ") || k.contains("geforce gt ") {
        f.is_gt = 1.0;
    }

    // 1) PCI silicon die prefix (e.g. ad102 -> Ada, ga104 -> Ampere, tu106 -> Turing)
    if let Some(tag) = pci_tag {
        if tag.starts_with("gb") {
            f.arch_gen = 9.0;
        } else if tag.starts_with("ad") {
            f.arch_gen = 8.0;
        } else if tag.starts_with("ga") || tag.starts_with("gh") {
            f.arch_gen = 7.0;
        } else if tag.starts_with("tu") {
            f.arch_gen = 6.0;
        } else if tag.starts_with("gv") {
            f.arch_gen = 5.0;
        } else if tag.starts_with("gp") {
            f.arch_gen = 4.0;
        } else if tag.starts_with("gm") {
            f.arch_gen = 3.0;
        } else if tag.starts_with("gk") {
            f.arch_gen = 2.0;
        } else if tag.starts_with("gf") {
            f.arch_gen = 1.0;
        }
    }

    // 2) Marketing model number (RTX/GTX/GT/MX)
    static NV_NUM_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b(?:rtx|gtx|gt|geforce|mx)\s*(\d{3,4})\b").expect("valid nvidia num regex")
    });
    if let Some(caps) = NV_NUM_RE.captures(k)
        && let Ok(num) = caps[1].parse::<u32>()
    {
        if f.arch_gen.is_nan() {
            f.arch_gen = match num {
                5000..=5999 => 9.0,                 // Blackwell
                4000..=4999 => 8.0,                 // Ada
                3000..=3999 => 7.0,                 // Ampere
                1600..=2999 => 6.0,                 // Turing
                1000..=1099 => 4.0,                 // Pascal
                900..=999 | 750 | 800..=899 => 3.0, // Maxwell
                600..=799 => 2.0,                   // Kepler
                400..=599 => 1.0,                   // Fermi
                100..=399 => 4.0,                   // MX1xx-3xx
                _ => f64::NAN,
            };
        }
        let tier = (num % 100) as f64;
        f.arch_tier = tier + if f.is_ti_super_xt > 0.5 { 5.0 } else { 0.0 };
    } else if f.arch_gen.is_nan() {
        if k.contains("b100") || k.contains("b200") {
            f.arch_gen = 9.0;
        } else if k.contains("l40") || k.contains("l4") || k.contains("ada") {
            f.arch_gen = 8.0;
        } else if k.contains("h100") || k.contains("h200") {
            f.arch_gen = 8.5;
        } else if k.contains("a100")
            || k.contains("rtx a")
            || k.contains("a10")
            || k.contains("a40")
        {
            f.arch_gen = 7.0;
        } else if k.contains("t4")
            || k.contains("quadro t")
            || k.contains("rtx 4000")
            || k.contains("rtx 5000")
        {
            f.arch_gen = 6.0;
        } else if k.contains("v100") || k.contains("titan v") {
            f.arch_gen = 5.0;
        } else if k.contains("p100") || k.contains("quadro p") {
            f.arch_gen = 4.0;
        } else if k.contains("quadro m") {
            f.arch_gen = 3.0;
        } else if k.contains("quadro k") || k.contains("tesla k") {
            f.arch_gen = 2.0;
        }
    }
}

fn parse_qualcomm_arch(k: &str, f: &mut ArchFeatures) {
    if k.contains("x1") {
        f.arch_gen = 7.5;
        f.arch_tier = 85.0;
        return;
    }
    static ADRENO_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"adreno\s+(\d{3})\b").expect("valid adreno regex"));
    if let Some(caps) = ADRENO_RE.captures(k)
        && let Ok(num) = caps[1].parse::<u32>()
    {
        f.arch_gen = (num / 100) as f64;
        f.arch_tier = (num % 100) as f64;
    }
}

fn parse_arm_mali_arch(k: &str, f: &mut ArchFeatures) {
    static CORES_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b(?:mc|mp)(\d+)\b").expect("valid mali cores regex"));
    if let Some(caps) = CORES_RE.captures(k)
        && let Ok(c) = caps[1].parse::<u32>()
    {
        f.mali_cores = f64::from(c);
    }

    if k.contains("immortalis")
        || k.contains("g720")
        || k.contains("g725")
        || k.contains("g925")
        || k.contains("g1 ultra")
        || k.contains("g2 ultra")
    {
        f.arch_gen = 5.0; // 5th Gen
        f.arch_tier = 92.0;
    } else if k.contains("g715") || k.contains("g710") || k.contains("g615") || k.contains("g610") {
        f.arch_gen = 4.5; // Valhall 3rd/4th gen
        f.arch_tier = if k.contains("71") { 82.0 } else { 70.0 };
    } else if k.contains("g510") || k.contains("g310") {
        f.arch_gen = 4.2;
        f.arch_tier = if k.contains("510") { 58.0 } else { 38.0 };
    } else if k.contains("g78") || k.contains("g77") || k.contains("g68") || k.contains("g57") {
        f.arch_gen = 4.0; // Valhall 1st/2nd gen
        f.arch_tier = if k.contains("78") {
            78.0
        } else if k.contains("77") {
            77.0
        } else if k.contains("68") {
            68.0
        } else {
            57.0
        };
    } else if k.contains("g76")
        || k.contains("g72")
        || k.contains("g71")
        || k.contains("g52")
        || k.contains("g51")
        || k.contains("g31")
    {
        f.arch_gen = 3.0; // Bifrost
        f.arch_tier = if k.contains("76") {
            76.0
        } else if k.contains("72") {
            72.0
        } else if k.contains("71") {
            71.0
        } else if k.contains("52") {
            52.0
        } else if k.contains("51") {
            51.0
        } else {
            31.0
        };
    } else if k.contains("t8") || k.contains("t7") || k.contains("t6") {
        f.arch_gen = 2.0; // Midgard
        if let Some(num) = first_number_in(k) {
            f.arch_tier = (num % 100) as f64;
        }
    } else if k.contains("400")
        || k.contains("450")
        || k.contains("470")
        || k.contains("300")
        || k.contains("200")
    {
        f.arch_gen = 1.0; // Utgard
        f.arch_tier = 10.0;
    }
}

fn parse_apple_arch(k: &str, f: &mut ArchFeatures) {
    static APPLE_M_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\bapple m(\d+)\b").expect("valid apple m regex"));
    static APPLE_A_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\bapple a(\d+)").expect("valid apple a regex"));
    static APPLE_CORES_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b(\d+)\s*core\b").expect("valid apple core regex"));

    if let Some(caps) = APPLE_CORES_RE.captures(k)
        && let Ok(c) = caps[1].parse::<u32>()
    {
        f.apple_cores = f64::from(c);
    }

    if k.contains("ultra") {
        f.apple_variant = 3.0;
    } else if k.contains("max") {
        f.apple_variant = 2.0;
    } else if k.contains("pro") || k.contains("x") || k.contains("z") {
        f.apple_variant = 1.0;
    }

    if let Some(caps) = APPLE_M_RE.captures(k)
        && let Ok(generation) = caps[1].parse::<u32>()
    {
        f.is_apple_m = 1.0;
        f.arch_gen = 20.0 + f64::from(generation);
        f.arch_tier = 10.0 + f.apple_variant * 10.0;
    } else if let Some(caps) = APPLE_A_RE.captures(k)
        && let Ok(generation) = caps[1].parse::<u32>()
    {
        f.is_apple_m = 0.0;
        f.arch_gen = f64::from(generation);
        f.arch_tier = 10.0 + f.apple_variant * 10.0;
    }
}

fn parse_powervr_arch(k: &str, f: &mut ArchFeatures) {
    if k.contains("sgx") {
        f.arch_gen = 1.0;
        f.arch_tier = 10.0;
    } else if k.contains("bxt")
        || k.contains("bxm")
        || k.contains("bxe")
        || k.contains("cxt")
        || k.contains("dxt")
    {
        f.arch_gen = 3.0;
        f.arch_tier = 50.0;
    } else {
        f.arch_gen = 2.0;
        if let Some(num) = first_number_in(k) {
            f.arch_tier = (num % 100) as f64;
        }
    }
}

fn first_number_in(s: &str) -> Option<u32> {
    static NUM_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b(\d{2,4})\b").expect("valid num regex"));
    NUM_RE.captures(s).and_then(|c| c[1].parse::<u32>().ok())
}

/// Extracts the full fixed-length inference-time feature vector for a GPU.
/// Uses ONLY Geekbench scores, `vendor`, `is_mobile`, `canonical_key`, `GeekbenchBridge`,
/// and optional `PciArchIndex` — never GFXBench/CompuBench columns.
pub fn extract_features(
    canonical_key: &str,
    vendor: Vendor,
    is_mobile: Option<bool>,
    gb_scores: &BTreeMap<String, f64>,
    bridge: &GeekbenchBridge,
    pci_arch: Option<&PciArchIndex>,
) -> Vec<f64> {
    let mut feats = Vec::with_capacity(56);

    // 1. Raw Geekbench log-scores (13 features)
    let mut log_gb = [f64::NAN; 13];
    for (i, &col) in GB_FEATURE_COLS.iter().enumerate() {
        if let Some(&v) = gb_scores.get(col)
            && v.is_finite()
            && v > 0.0
        {
            log_gb[i] = v.ln();
        }
        feats.push(log_gb[i]);
    }

    // 2. Version-bridged unified Geekbench log-scores (8 features)
    let mut bridged_vals = Vec::new();
    let mut bridged_w_sum = 0.0;
    let mut bridged_wy_sum = 0.0;
    let mut obs_count = 0usize;
    let mut latest_major = 0u8;

    for (i, &col) in GB_FEATURE_COLS.iter().enumerate() {
        let lv = log_gb[i];
        if lv.is_nan() {
            continue;
        }
        obs_count += 1;
        let maj = col
            .as_bytes()
            .get(2)
            .copied()
            .unwrap_or(b'0')
            .saturating_sub(b'0');
        latest_major = latest_major.max(maj);
        if let Some((y_hat, w)) = bridge.bridge_log(col, lv) {
            bridged_vals.push(y_hat);
            bridged_w_sum += w;
            bridged_wy_sum += w * y_hat;
        }
    }

    let gb_unified_mean = if bridged_w_sum > 0.0 {
        bridged_wy_sum / bridged_w_sum
    } else {
        f64::NAN
    };
    let (gb_unified_min, gb_unified_max, gb_unified_std) = if bridged_vals.is_empty() {
        (f64::NAN, f64::NAN, f64::NAN)
    } else {
        let mn = bridged_vals.iter().copied().fold(f64::INFINITY, f64::min);
        let mx = bridged_vals
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max);
        let std = if bridged_vals.len() >= 2 {
            let mean = bridged_vals.iter().sum::<f64>() / bridged_vals.len() as f64;
            let var = bridged_vals
                .iter()
                .map(|&v| (v - mean).powi(2))
                .sum::<f64>()
                / (bridged_vals.len() - 1) as f64;
            var.sqrt()
        } else {
            f64::NAN
        };
        (mn, mx, std)
    };

    let bridged_for_priority = |cols: &[&str]| -> f64 {
        for &c in cols {
            if let Some(&v) = gb_scores.get(c)
                && v.is_finite()
                && v > 0.0
                && let Some((y_hat, _)) = bridge.bridge_log(c, v.ln())
            {
                return y_hat;
            }
        }
        f64::NAN
    };

    let gb_unified_ocl =
        bridged_for_priority(&["gb6_opencl", "gb7_opencl", "gb5_opencl", "gb4_opencl"]);
    let gb_unified_vk = bridged_for_priority(&["gb6_vulkan", "gb7_vulkan", "gb5_vulkan"]);
    let gb_unified_metal =
        bridged_for_priority(&["gb6_metal", "gb7_metal", "gb5_metal", "gb4_metal"]);
    let gb_unified_cuda = bridged_for_priority(&["gb5_cuda", "gb4_cuda"]);

    feats.extend_from_slice(&[
        gb_unified_mean,
        gb_unified_min,
        gb_unified_max,
        gb_unified_std,
        gb_unified_ocl,
        gb_unified_vk,
        gb_unified_metal,
        gb_unified_cuda,
    ]);

    // 3. Cross-API ratios & counts (9 features)
    let pair_log_ratio = |pairs: &[(&str, &str)]| -> f64 {
        for &(num_c, den_c) in pairs {
            if let (Some(&num), Some(&den)) = (gb_scores.get(num_c), gb_scores.get(den_c))
                && num > 0.0
                && den > 0.0
            {
                return (num / den).ln();
            }
        }
        f64::NAN
    };

    let ratio_vk_ocl = pair_log_ratio(&[
        ("gb6_vulkan", "gb6_opencl"),
        ("gb7_vulkan", "gb7_opencl"),
        ("gb5_vulkan", "gb5_opencl"),
    ]);
    let ratio_metal_ocl = pair_log_ratio(&[
        ("gb6_metal", "gb6_opencl"),
        ("gb7_metal", "gb7_opencl"),
        ("gb5_metal", "gb5_opencl"),
        ("gb4_metal", "gb4_opencl"),
    ]);
    let ratio_cuda_ocl = pair_log_ratio(&[("gb5_cuda", "gb5_opencl"), ("gb4_cuda", "gb4_opencl")]);
    let diff_bridged_vk_ocl = if gb_unified_vk.is_finite() && gb_unified_ocl.is_finite() {
        gb_unified_vk - gb_unified_ocl
    } else {
        f64::NAN
    };
    let ratio_gb6_gb5_ocl = pair_log_ratio(&[("gb6_opencl", "gb5_opencl")]);
    let ratio_gb7_gb6_ocl = pair_log_ratio(&[("gb7_opencl", "gb6_opencl")]);

    let api_count = usize::from(!gb_unified_ocl.is_nan())
        + usize::from(!gb_unified_vk.is_nan())
        + usize::from(!gb_unified_metal.is_nan())
        + usize::from(!gb_unified_cuda.is_nan());
    let latest_major_f = if latest_major > 0 {
        f64::from(latest_major)
    } else {
        f64::NAN
    };

    feats.extend_from_slice(&[
        ratio_vk_ocl,
        ratio_metal_ocl,
        ratio_cuda_ocl,
        diff_bridged_vk_ocl,
        ratio_gb6_gb5_ocl,
        ratio_gb7_gb6_ocl,
        obs_count as f64,
        api_count as f64,
        latest_major_f,
    ]);

    // 4. Vendor & form factor (10 features)
    let is_mob_f = match is_mobile {
        Some(true) => 1.0,
        Some(false) => 0.0,
        None => f64::NAN,
    };
    feats.push(is_mob_f);
    let vendor_flags = [
        Vendor::Nvidia,
        Vendor::Amd,
        Vendor::Intel,
        Vendor::Apple,
        Vendor::Qualcomm,
        Vendor::Arm,
        Vendor::PowerVr,
        Vendor::Samsung,
        Vendor::Other,
    ];
    for v in vendor_flags {
        feats.push(if vendor == v { 1.0 } else { 0.0 });
    }

    // 5. Hardware architecture family, generation & tier features (16 features)
    let arch = parse_arch_features(vendor, canonical_key, pci_arch);
    let gb_x_mob = if gb_unified_mean.is_finite() && is_mob_f.is_finite() {
        gb_unified_mean * is_mob_f
    } else {
        f64::NAN
    };
    feats.extend_from_slice(&[
        arch.arch_gen,
        arch.arch_tier,
        arch.mali_cores,
        arch.apple_cores,
        arch.is_rtx,
        arch.is_gtx,
        arch.is_gt,
        arch.is_workstation,
        arch.is_datacenter,
        arch.is_laptop_mobile_dgpu,
        arch.is_igpu,
        arch.is_ti_super_xt,
        arch.is_apple_m,
        arch.apple_variant,
        arch.has_pci_arch,
        gb_x_mob,
    ]);

    feats
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hardware_architectures_across_all_major_vendors() {
        let adreno = parse_arch_features(Vendor::Qualcomm, "qualcomm adreno 506", None);
        assert_eq!(adreno.arch_gen, 5.0);
        assert_eq!(adreno.arch_tier, 6.0);

        let mali = parse_arch_features(Vendor::Arm, "arm mali g57 mc2", None);
        assert_eq!(mali.arch_gen, 4.0);
        assert_eq!(mali.arch_tier, 57.0);
        assert_eq!(mali.mali_cores, 2.0);

        let intel_low = parse_arch_features(Vendor::Intel, "intel uhd 600", None);
        assert_eq!(intel_low.arch_gen, 9.0);
        assert_eq!(intel_low.arch_tier, 1.0);
        assert_eq!(intel_low.is_igpu, 1.0);

        let nv = parse_arch_features(Vendor::Nvidia, "nvidia geforce rtx 4090 laptop", None);
        assert_eq!(nv.arch_gen, 8.0);
        assert_eq!(nv.arch_tier, 90.0);
        assert_eq!(nv.is_rtx, 1.0);
        assert_eq!(nv.is_laptop_mobile_dgpu, 1.0);

        let amd = parse_arch_features(Vendor::Amd, "amd radeon rx 7900 xtx", None);
        assert_eq!(amd.arch_gen, 9.0);
        assert_eq!(amd.arch_tier, 95.0);
        assert_eq!(amd.is_ti_super_xt, 1.0);

        let apple = parse_arch_features(Vendor::Apple, "apple m3 max", None);
        assert_eq!(apple.is_apple_m, 1.0);
        assert_eq!(apple.arch_gen, 23.0);
        assert_eq!(apple.apple_variant, 2.0);
    }

    #[test]
    fn geekbench_bridge_aligns_versions_and_computes_cross_api_ratios() {
        let cols = vec![
            "gb6_opencl".to_owned(),
            "gb5_opencl".to_owned(),
            "gb6_vulkan".to_owned(),
        ];
        let mut raw = vec![vec![None; 20], vec![None; 20], vec![None; 20]];
        for i in 0..20 {
            let base = 500.0 * (1.25f64).powi(i as i32);
            raw[0][i] = Some(base);
            raw[1][i] = Some(base * 0.8);
            raw[2][i] = Some(base * 1.15);
        }
        let allowed: Vec<usize> = (0..20).collect();
        let bridge = GeekbenchBridge::fit(&cols, &raw, &allowed);

        assert!(bridge.bridges.contains_key("gb6_opencl"));
        assert!(bridge.bridges.contains_key("gb5_opencl"));
        assert!(bridge.bridges.contains_key("gb6_vulkan"));

        let mut scores = BTreeMap::new();
        scores.insert("gb5_opencl".to_owned(), 800.0);
        scores.insert("gb6_vulkan".to_owned(), 1150.0);
        let feats = extract_features(
            "intel uhd 630",
            Vendor::Intel,
            Some(false),
            &scores,
            &bridge,
            None,
        );
        assert_eq!(feats.len(), 56);
        // Bridged unified mean should recover ln(1000.0) ~= 6.9078 closely.
        let unified_mean = feats[13];
        assert!(
            (unified_mean - 1000.0f64.ln()).abs() < 0.05,
            "unified_mean={unified_mean}"
        );
        // gb_obs_count = 2.0
        assert_eq!(feats[27], 2.0);
    }
}
