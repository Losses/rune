//! Zero-GPU-overhead runtime GPU matcher modeled after `pmndrs/detect-gpu`
//! (blocklist -> Apple M-series heuristic -> exact binary search -> version-scoped
//! tokenized Levenshtein with qualifier guards -> conservative substring fallback).

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;

use crate::format::{CatalogEntry, GpuQuirks, decode_rgpu_deflate};
use crate::normalize::{Vendor, is_non_gpu_device, normalize_gpu_name};

static EMBEDDED_RGPU_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/catalog.rgpu.zlib"));
static EMBEDDED_CATALOG: LazyLock<GpuCatalog> = LazyLock::new(|| {
    GpuCatalog::from_rgpu_deflate(EMBEDDED_RGPU_BYTES)
        .expect("embedded RGPU v2 GPU catalog must decode cleanly")
});

/// GPU blocklist inherited from `pmndrs/detect-gpu` plus software renderers.
const BLOCKLISTED_GPUS: &[&str] = &[
    "geforce 320m",
    "geforce 8600",
    "geforce 8600m gt",
    "geforce 8800 gs",
    "geforce 8800 gt",
    "geforce 9400",
    "geforce 9400m g",
    "geforce 9400m",
    "geforce 9600m gt",
    "geforce 9600m",
    "geforce fx go5200",
    "geforce gt 120",
    "geforce gt 130",
    "geforce gt 330m",
    "geforce gtx 285",
    "swiftshader",
    "llvmpipe",
    "softpipe",
    "microsoft basic render",
    "apple software",
    "warp",
    "virtio",
    "venus",
    "intel g41",
    "intel g45",
    "intel gma 4500mhd",
    "intel gma x3100",
    "intel hd 3000",
    "intel q45",
    "legacy",
    "mali 2",
    "mali 3",
    "mali 4",
    "quadro fx 1500",
    "quadro fx 4",
    "quadro fx 5",
    "radeon hd 2400",
    "radeon hd 2600",
    "radeon hd 4670",
    "radeon hd 4850",
    "radeon hd 4870",
    "radeon hd 5670",
    "radeon hd 5750",
    "radeon hd 6290",
    "radeon hd 6300",
    "radeon hd 6310",
    "radeon hd 6320",
    "radeon hd 6490m",
    "radeon hd 6630m",
    "radeon hd 6750m",
    "radeon hd 6770m",
    "radeon hd 6970m",
    "sgx 543",
    "sgx543",
];

const QUALIFIERS: &[&str] = &[
    "ti", "super", "xt", "xtx", "pro", "max", "ultra", "laptop", "mobile", "max-q", "m", "mx", "d",
    "le", "se", "gre",
];

/// How [`GpuCatalog::lookup`] resolved the queried renderer string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookupMatchKind {
    Exact,
    FuzzyVersion,
    Substring,
    GenericAppleSilicon,
    Blocklisted,
    NotFound,
}

/// Optional hardware adapter metadata (e.g., from `wgpu::AdapterInfo`) to aid
/// vendor disambiguation and driver quirk detection during lookup.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AdapterHint<'a> {
    pub vendor_id: Option<u32>,
    pub device_id: Option<u32>,
    pub driver_info: Option<&'a str>,
}

/// Result returned by [`GpuCatalog::lookup`] and [`GpuCatalog::lookup_with_hint`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LookupResult {
    pub status: LookupMatchKind,
    pub matched_key: Option<String>,
    pub tier: Option<u8>,
    pub fps: Option<u16>,
    pub fps_545: Option<u16>,
    pub confidence_pct: Option<u8>,
    pub is_imputed: bool,
    pub quirks: GpuQuirks,
    pub distance: usize,
}

#[derive(Debug, Clone)]
struct IndexedEntry {
    entry: CatalogEntry,
    gpu_version: String,
    tokenized: String,
}

/// In-memory indexed GPU catalog for fast, zero-GPU-overhead lookups.
#[derive(Debug, Clone)]
pub struct GpuCatalog {
    items: Vec<IndexedEntry>,
}

impl GpuCatalog {
    /// Returns the compile-time embedded GPU catalog decoded once on first access.
    pub fn embedded() -> &'static Self {
        &EMBEDDED_CATALOG
    }

    /// Builds a [`GpuCatalog`] from a compressed `RGPU` v1 byte slice.
    pub fn from_rgpu_deflate(bytes: &[u8]) -> anyhow::Result<Self> {
        let entries = decode_rgpu_deflate(bytes)?;
        Ok(Self::from_entries(entries))
    }

    /// Builds a [`GpuCatalog`] from already-parsed [`CatalogEntry`] rows.
    pub fn from_entries(mut entries: Vec<CatalogEntry>) -> Self {
        entries.sort_by(|a, b| a.key.cmp(&b.key));
        let items = entries
            .into_iter()
            .map(|entry| {
                let gpu_version = get_gpu_version(&entry.key);
                let tokenized = tokenize_for_levenshtein(&entry.key);
                IndexedEntry {
                    entry,
                    gpu_version,
                    tokenized,
                }
            })
            .collect();
        Self { items }
    }

    /// Returns the number of entries in the catalog.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Returns `true` if the catalog has zero entries.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Looks up a raw GPU renderer string (e.g., from `wgpu::AdapterInfo::name` or `GL_RENDERER`)
    /// without touching the GPU.
    pub fn lookup(&self, raw_renderer: &str, is_mobile_hint: Option<bool>) -> LookupResult {
        self.lookup_with_hint(raw_renderer, is_mobile_hint, None)
    }

    /// Looks up a raw GPU renderer string using optional hardware adapter metadata
    /// (`vendor_id`, `device_id`, `driver_info`) for vendor disambiguation and driver quirk detection.
    pub fn lookup_with_hint(
        &self,
        raw_renderer: &str,
        is_mobile_hint: Option<bool>,
        hint: Option<&AdapterHint<'_>>,
    ) -> LookupResult {
        let lower = raw_renderer.trim().to_ascii_lowercase();
        let cleaned_for_blocklist = lower.replace([',', '-'], " ");
        let driver_is_software = hint
            .and_then(|h| h.driver_info)
            .is_some_and(is_software_driver_info);
        if BLOCKLISTED_GPUS
            .iter()
            .any(|b| cleaned_for_blocklist.contains(b))
            || is_non_gpu_device(raw_renderer)
            || driver_is_software
        {
            return LookupResult {
                status: LookupMatchKind::Blocklisted,
                matched_key: None,
                tier: Some(0),
                fps: Some(0),
                fps_545: None,
                confidence_pct: Some(100),
                is_imputed: false,
                quirks: GpuQuirks::WEBGPU_BLOCKLISTED,
                distance: 0,
            };
        }

        // Apple Silicon desktop Safari / masked "Apple GPU": deterministic M1+ floor matching detect-gpu.
        if is_mobile_hint == Some(false) && lower == "apple gpu" {
            return LookupResult {
                status: LookupMatchKind::GenericAppleSilicon,
                matched_key: Some("apple m-series".to_owned()),
                tier: Some(3),
                fps: Some(60),
                fps_545: None,
                confidence_pct: Some(100),
                is_imputed: false,
                quirks: GpuQuirks::NONE,
                distance: 0,
            };
        }

        let hint_vendor = hint.and_then(|h| h.vendor_id).and_then(vendor_from_pci_id);
        let hint_quirks = hint.map_or(GpuQuirks::NONE, quirks_from_adapter_hint);

        let (mut vendor, mut canonical_key) = normalize_gpu_name(raw_renderer);
        if canonical_key.is_empty() {
            return LookupResult::not_found();
        }
        if vendor == Vendor::Other
            && let Some(hv) = hint_vendor
        {
            vendor = hv;
            let prefix = hv.as_str();
            if !canonical_key.starts_with(prefix) {
                let prefixed = format!("{prefix} {canonical_key}");
                if self
                    .items
                    .binary_search_by(|item| item.entry.key.cmp(&prefixed))
                    .is_ok()
                {
                    canonical_key = prefixed;
                }
            }
        }

        // 1. Exact binary search on canonical_key.
        if let Ok(idx) = self
            .items
            .binary_search_by(|item| item.entry.key.cmp(&canonical_key))
        {
            return LookupResult::from_entry(
                LookupMatchKind::Exact,
                &self.items[idx].entry,
                0,
                hint_quirks,
            );
        }

        // 2. Version-scoped tokenized Levenshtein match (matching detect-gpu's core design,
        //    tightened with vendor filter, qualifier mismatch penalty, and distance gate).
        let query_ver = get_gpu_version(&canonical_key);
        let query_tok = tokenize_for_levenshtein(&canonical_key);
        if !query_ver.is_empty() {
            let mut best: Option<(usize, usize, usize)> = None; // (penalized_score, raw_dist, idx)

            for (idx, item) in self.items.iter().enumerate() {
                if vendor != Vendor::Other && item.entry.vendor != vendor {
                    continue;
                }
                if item.gpu_version != query_ver {
                    continue;
                }
                let raw_dist = levenshtein_distance(&query_tok, &item.tokenized);
                let max_len = query_tok.len().max(item.tokenized.len());
                if raw_dist > 10 || raw_dist * 2 > max_len {
                    continue;
                }
                let mobile_penalty = match is_mobile_hint {
                    Some(m) if item.entry.is_mobile != m => 4,
                    _ => 0,
                };
                let qual_penalty = qualifier_mismatch_count(&canonical_key, &item.entry.key) * 20;
                let score = raw_dist + mobile_penalty + qual_penalty;

                let is_better = match best {
                    None => true,
                    Some((best_score, _, best_idx)) => {
                        score < best_score
                            || (score == best_score
                                && item.entry.fps < self.items[best_idx].entry.fps)
                    }
                };
                if is_better {
                    best = Some((score, raw_dist, idx));
                }
            }

            if let Some((score, raw_dist, idx)) = best
                && score < 20
            {
                return LookupResult::from_entry(
                    LookupMatchKind::FuzzyVersion,
                    &self.items[idx].entry,
                    raw_dist,
                    hint_quirks,
                );
            }
        }

        // 3. Conservative substring fallback (handles AIB vendor prefixes like "msi geforce rtx 3060 ventus").
        let mut best_sub: Option<(usize, usize)> = None; // (key_len, idx)
        for (idx, item) in self.items.iter().enumerate() {
            if vendor != Vendor::Other && item.entry.vendor != vendor {
                continue;
            }
            if !query_ver.is_empty() && item.gpu_version != query_ver {
                continue;
            }
            let key = &item.entry.key;
            if key.len() < 6 {
                continue;
            }
            if (canonical_key.contains(key.as_str()) || key.contains(canonical_key.as_str()))
                && qualifier_mismatch_count(&canonical_key, key) == 0
            {
                let score = key.len();
                if best_sub.is_none_or(|(b_len, _)| score > b_len) {
                    best_sub = Some((score, idx));
                }
            }
        }

        if let Some((_, idx)) = best_sub {
            let item = &self.items[idx];
            let dist = levenshtein_distance(&query_tok, &item.tokenized);
            return LookupResult::from_entry(
                LookupMatchKind::Substring,
                &item.entry,
                dist,
                hint_quirks,
            );
        }

        LookupResult::not_found()
    }
}

fn vendor_from_pci_id(vendor_id: u32) -> Option<Vendor> {
    match vendor_id {
        0x10de => Some(Vendor::Nvidia),
        0x1002 | 0x1022 => Some(Vendor::Amd),
        0x8086 => Some(Vendor::Intel),
        0x106b => Some(Vendor::Apple),
        0x5143 | 0x4d4f => Some(Vendor::Qualcomm),
        0x13b5 => Some(Vendor::Arm),
        0x1010 => Some(Vendor::PowerVr),
        0x144d => Some(Vendor::Samsung),
        _ => None,
    }
}

fn is_software_driver_info(driver_info: &str) -> bool {
    let lower = driver_info.to_ascii_lowercase();
    lower.contains("llvmpipe")
        || lower.contains("lavapipe")
        || lower.contains("swiftshader")
        || lower.contains("softpipe")
        || lower.contains("microsoft basic render")
}

fn quirks_from_adapter_hint(hint: &AdapterHint<'_>) -> GpuQuirks {
    let mut quirks = GpuQuirks::NONE;
    if hint.vendor_id == Some(0x8086) {
        quirks.insert(GpuQuirks::MSAA_IS_SLOW);
    }
    if let Some(info) = hint.driver_info {
        let lower = info.to_ascii_lowercase();
        if lower.contains("nouveau") {
            quirks.insert(GpuQuirks::VULKAN_UNRELIABLE | GpuQuirks::WEBGPU_BLOCKLISTED);
        }
    }
    quirks
}

impl LookupResult {
    fn not_found() -> Self {
        Self {
            status: LookupMatchKind::NotFound,
            matched_key: None,
            tier: None,
            fps: None,
            fps_545: None,
            confidence_pct: None,
            is_imputed: false,
            quirks: GpuQuirks::NONE,
            distance: usize::MAX,
        }
    }

    fn from_entry(
        status: LookupMatchKind,
        entry: &CatalogEntry,
        distance: usize,
        extra_quirks: GpuQuirks,
    ) -> Self {
        Self {
            status,
            matched_key: Some(entry.key.clone()),
            tier: Some(entry.tier),
            fps: Some(entry.fps),
            fps_545: (entry.fps_545 > 0).then_some(entry.fps_545),
            confidence_pct: Some(entry.confidence_pct),
            is_imputed: entry.is_imputed,
            quirks: entry.quirks | extra_quirks,
            distance,
        }
    }
}

/// Extracts the primary numeric/alphanumeric version signature (`getGPUVersion` from `detect-gpu`).
pub fn get_gpu_version(model: &str) -> String {
    static DIGIT_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\d+").expect("valid digit re"));
    static WORD_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:\W|^)([A-Za-z]{1,3})(?:\W|$)").expect("valid word re"));

    if let Some(m) = DIGIT_RE.find(model) {
        return m.as_str().to_owned();
    }
    let joined: String = WORD_RE
        .captures_iter(model)
        .filter_map(|c| c.get(1).map(|m| m.as_str().to_ascii_lowercase()))
        .filter(|w| w != "amd")
        .collect();
    joined
}

/// Sorts and deduplicates tokens for order-invariant Levenshtein distance (`tokenizeForLevenshteinDistance`).
pub fn tokenize_for_levenshtein(input: &str) -> String {
    let mut tokens = BTreeSet::new();
    for tok in input.split(|c: char| !c.is_ascii_alphanumeric()) {
        if !tok.is_empty() {
            tokens.insert(tok.to_ascii_lowercase());
        }
    }
    tokens.into_iter().collect::<Vec<_>>().join(" ")
}

/// Standard Levenshtein edit distance between two strings.
pub fn levenshtein_distance(a: &str, b: &str) -> usize {
    if a == b {
        return 0;
    }
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let m = a_chars.len();
    let n = b_chars.len();
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }
    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr = vec![0usize; n + 1];

    for (i, &ca) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b_chars.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[n]
}

fn qualifier_mismatch_count(a: &str, b: &str) -> usize {
    let ta: BTreeSet<&str> = a.split_whitespace().collect();
    let tb: BTreeSet<&str> = b.split_whitespace().collect();
    QUALIFIERS
        .iter()
        .filter(|&&q| ta.contains(q) != tb.contains(q))
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::{encode_rgpu_deflate, parse_tsv, write_tsv};

    fn sample_catalog() -> GpuCatalog {
        let entries = vec![
            CatalogEntry {
                key: "apple m2 max".to_owned(),
                vendor: Vendor::Apple,
                is_mobile: false,
                fps: 120,
                fps_545: 1050,
                tier: 3,
                confidence_pct: 100,
                is_imputed: false,
                quirks: GpuQuirks::NONE,
            },
            CatalogEntry {
                key: "arm mali g78".to_owned(),
                vendor: Vendor::Arm,
                is_mobile: true,
                fps: 42,
                fps_545: 55,
                tier: 2,
                confidence_pct: 100,
                is_imputed: false,
                quirks: GpuQuirks::NONE,
            },
            CatalogEntry {
                key: "intel uhd 630".to_owned(),
                vendor: Vendor::Intel,
                is_mobile: false,
                fps: 66,
                fps_545: 76,
                tier: 3,
                confidence_pct: 100,
                is_imputed: false,
                quirks: GpuQuirks::MSAA_IS_SLOW,
            },
            CatalogEntry {
                key: "nvidia geforce rtx 3060".to_owned(),
                vendor: Vendor::Nvidia,
                is_mobile: false,
                fps: 60,
                fps_545: 808,
                tier: 3,
                confidence_pct: 100,
                is_imputed: false,
                quirks: GpuQuirks::NONE,
            },
            CatalogEntry {
                key: "nvidia geforce rtx 3080".to_owned(),
                vendor: Vendor::Nvidia,
                is_mobile: false,
                fps: 60,
                fps_545: 1100,
                tier: 3,
                confidence_pct: 100,
                is_imputed: false,
                quirks: GpuQuirks::NONE,
            },
            CatalogEntry {
                key: "nvidia geforce rtx 3080 ti".to_owned(),
                vendor: Vendor::Nvidia,
                is_mobile: false,
                fps: 60,
                fps_545: 1250,
                tier: 3,
                confidence_pct: 100,
                is_imputed: false,
                quirks: GpuQuirks::NONE,
            },
            CatalogEntry {
                key: "qualcomm adreno 506".to_owned(),
                vendor: Vendor::Qualcomm,
                is_mobile: true,
                fps: 10,
                fps_545: 10,
                tier: 0,
                confidence_pct: 100,
                is_imputed: false,
                quirks: GpuQuirks::NO_SHADER_DISK_CACHE
                    | GpuQuirks::NO_GPU_TIMER_QUERY
                    | GpuQuirks::VULKAN_UNRELIABLE,
            },
            CatalogEntry {
                key: "qualcomm adreno 650".to_owned(),
                vendor: Vendor::Qualcomm,
                is_mobile: true,
                fps: 88,
                fps_545: 122,
                tier: 3,
                confidence_pct: 100,
                is_imputed: false,
                quirks: GpuQuirks::NO_GPU_TIMER_QUERY,
            },
        ];
        GpuCatalog::from_entries(entries)
    }

    #[test]
    fn tsv_and_rgpu_round_trip() {
        let cat = sample_catalog();
        let entries: Vec<CatalogEntry> = cat.items.iter().map(|i| i.entry.clone()).collect();
        let tsv = write_tsv(&entries);
        let reparsed = parse_tsv(&tsv).unwrap();
        assert_eq!(reparsed.len(), entries.len());

        let blob = encode_rgpu_deflate(&reparsed).unwrap();
        let decoded = decode_rgpu_deflate(&blob).unwrap();
        assert_eq!(decoded, reparsed);
    }

    #[test]
    fn handles_messy_flutter_angle_d3d_aib_and_blocklist_strings() {
        let cat = sample_catalog();

        // ANGLE + Direct3D11 wrapper
        let r1 = cat.lookup(
            "ANGLE (NVIDIA, NVIDIA GeForce RTX 3060 Direct3D11 vs_5_0 ps_5_0, D3D11)",
            Some(false),
        );
        assert!(matches!(
            r1.status,
            LookupMatchKind::Exact | LookupMatchKind::FuzzyVersion
        ));
        assert_eq!(r1.matched_key.as_deref(), Some("nvidia geforce rtx 3060"));
        assert_eq!(r1.tier, Some(3));

        // Fuzzy version match: mobile/variant string with minor extra tokens
        let r1_fuzzy = cat.lookup("NVIDIA GeForce RTX 3060 Founders", Some(false));
        assert_eq!(r1_fuzzy.status, LookupMatchKind::FuzzyVersion);
        assert_eq!(
            r1_fuzzy.matched_key.as_deref(),
            Some("nvidia geforce rtx 3060")
        );

        // Exact via normalization
        let r2 = cat.lookup("Intel(R) UHD Graphics 630", Some(false));
        assert_eq!(r2.status, LookupMatchKind::Exact);
        assert_eq!(r2.matched_key.as_deref(), Some("intel uhd 630"));

        // AIB partner string -> fuzzy/substring without colliding with 3080 Ti
        let r3 = cat.lookup("ASUS GeForce RTX 3080", Some(false));
        assert_eq!(r3.matched_key.as_deref(), Some("nvidia geforce rtx 3080"));
        let r3_ti = cat.lookup("MSI GeForce RTX 3080 Ti", Some(false));
        assert_eq!(
            r3_ti.matched_key.as_deref(),
            Some("nvidia geforce rtx 3080 ti")
        );

        // Mobile Adreno
        let r4 = cat.lookup("Adreno (TM) 650", Some(true));
        assert_eq!(r4.status, LookupMatchKind::Exact);
        assert_eq!(r4.tier, Some(3));

        // Software renderer / blocklist
        let r5 = cat.lookup("Google SwiftShader", Some(true));
        assert_eq!(r5.status, LookupMatchKind::Blocklisted);
        assert_eq!(r5.tier, Some(0));

        // Unknown future GPU must NOT falsely match existing GPU
        let r6 = cat.lookup("NVIDIA GeForce RTX 9990 Super", Some(false));
        assert_eq!(r6.status, LookupMatchKind::NotFound);
    }

    #[test]
    fn embedded_real_catalog_lookup_works() {
        let cat = GpuCatalog::embedded();
        assert!(
            cat.len() >= 3500,
            "expected >= 3500 GPUs, got {}",
            cat.len()
        );

        let rtx4090 = cat.lookup(
            "ANGLE (NVIDIA, NVIDIA GeForce RTX 4090 Direct3D11 vs_5_0 ps_5_0, D3D11)",
            Some(false),
        );
        assert_eq!(rtx4090.tier, Some(3));
        assert_eq!(
            rtx4090.matched_key.as_deref(),
            Some("nvidia geforce rtx 4090")
        );

        let rtx5090d = cat.lookup("NVIDIA GeForce RTX 5090 D", Some(false));
        assert_eq!(rtx5090d.tier, Some(3));
        assert!(rtx5090d.is_imputed);

        let apple_generic = cat.lookup("Apple GPU", Some(false));
        assert_eq!(apple_generic.status, LookupMatchKind::GenericAppleSilicon);
        assert_eq!(apple_generic.tier, Some(3));

        let adreno750 = cat.lookup("Adreno (TM) 750", Some(true));
        assert_eq!(adreno750.tier, Some(3));

        let unknown = cat.lookup("Future Quantum GPU 9999X", Some(false));
        assert_eq!(unknown.status, LookupMatchKind::NotFound);
    }

    #[test]
    fn lookup_with_hint_propagates_quirks_and_disambiguates_adapter() {
        let cat = sample_catalog();

        let adreno506 = cat.lookup("Adreno (TM) 506", Some(true));
        assert_eq!(adreno506.status, LookupMatchKind::Exact);
        assert!(adreno506.quirks.contains(GpuQuirks::NO_SHADER_DISK_CACHE));
        assert!(adreno506.quirks.contains(GpuQuirks::NO_GPU_TIMER_QUERY));
        assert!(adreno506.quirks.contains(GpuQuirks::VULKAN_UNRELIABLE));

        // Software driver_info forces blocklist even for an otherwise valid name.
        let sw_hint = AdapterHint {
            vendor_id: Some(0x10de),
            device_id: None,
            driver_info: Some("Mesa llvmpipe 24.0"),
        };
        let sw = cat.lookup_with_hint("NVIDIA GeForce RTX 3060", Some(false), Some(&sw_hint));
        assert_eq!(sw.status, LookupMatchKind::Blocklisted);
        assert!(sw.quirks.contains(GpuQuirks::WEBGPU_BLOCKLISTED));

        // Nouveau driver hint adds Vulkan/WebGPU quirks on top of matched GPU.
        let nouveau_hint = AdapterHint {
            vendor_id: Some(0x10de),
            device_id: Some(0x2504),
            driver_info: Some("nouveau Mesa 24.1"),
        };
        let nv = cat.lookup_with_hint("NVIDIA GeForce RTX 3060", Some(false), Some(&nouveau_hint));
        assert_eq!(nv.status, LookupMatchKind::Exact);
        assert!(nv.quirks.contains(GpuQuirks::VULKAN_UNRELIABLE));
        assert!(nv.quirks.contains(GpuQuirks::WEBGPU_BLOCKLISTED));
    }
}
