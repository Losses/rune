//! Chromium `gpu_driver_bug_list.json` & `software_rendering_list.json` fetcher and quirk mapper.

use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use anyhow::Result;
use gpu_catalog::{GpuQuirks, Vendor};
use regex::Regex;
use reqwest::Client;
use serde::Deserialize;
use serde_json::Value;

const DRIVER_BUG_LIST_URL: &str =
    "https://raw.githubusercontent.com/chromium/chromium/main/gpu/config/gpu_driver_bug_list.json";
const SOFTWARE_RENDERING_LIST_URL: &str = "https://raw.githubusercontent.com/chromium/chromium/main/gpu/config/software_rendering_list.json";

#[derive(Debug, Deserialize)]
struct ChromiumListFile {
    #[serde(default)]
    entries: Vec<ChromiumEntry>,
}

#[derive(Debug, Deserialize)]
struct ChromiumEntry {
    #[serde(default)]
    os: Option<ChromiumOs>,
    #[serde(default)]
    vendor_id: Option<String>,
    #[serde(default)]
    device_id: Vec<String>,
    #[serde(default)]
    gl_vendor: Option<String>,
    #[serde(default)]
    gl_renderer: Option<String>,
    #[serde(default)]
    features: Vec<Value>,
}

#[derive(Debug, Deserialize)]
struct ChromiumOs {
    #[serde(rename = "type")]
    os_type: Option<String>,
}

#[derive(Debug, Clone)]
struct QuirkRule {
    quirk: GpuQuirks,
    vendor_filter: Option<Vendor>,
    renderer_regex: Option<Regex>,
}

#[derive(Debug, Clone)]
struct PciQuirkRule {
    quirk: GpuQuirks,
    vendor_id: u16,
    device_ids: Vec<u16>,
}

/// Loaded Chromium driver bug and blocklist rules mapping canonical GPUs to [`GpuQuirks`].
#[derive(Debug, Clone)]
pub struct ChromiumQuirksDb {
    rules: Vec<QuirkRule>,
    pci_rules: Vec<PciQuirkRule>,
}

impl Default for ChromiumQuirksDb {
    fn default() -> Self {
        Self::offline_fallback()
    }
}

impl ChromiumQuirksDb {
    /// Loads cached Chromium JSON lists from `raw_dir/chromium/`, falling back cleanly to
    /// built-in rules derived from Chromium's driver bug & software rendering lists if absent.
    pub fn load(raw_dir: &Path) -> Self {
        let dir = raw_dir.join("chromium");
        let bug_path = dir.join("gpu_driver_bug_list.json");
        let sw_path = dir.join("software_rendering_list.json");

        let mut rules = Vec::new();
        let mut pci_rules = Vec::new();
        let mut loaded_any = false;

        if let Ok(raw) = fs::read_to_string(&bug_path)
            && let Ok(parsed) = parse_chromium_json(&raw)
        {
            loaded_any = true;
            extract_driver_bug_rules(&parsed.entries, &mut rules, &mut pci_rules);
        }

        if let Ok(raw) = fs::read_to_string(&sw_path)
            && let Ok(parsed) = parse_chromium_json(&raw)
        {
            loaded_any = true;
            extract_software_rendering_rules(&parsed.entries, &mut rules, &mut pci_rules);
        }

        if !loaded_any {
            return Self::offline_fallback();
        }

        // Supplement with Chromium Android Vulkan blocklist rules (gpu/vulkan/vulkan_util.cc),
        // which live outside the JSON lists in Chromium's C++ source.
        append_vulkan_unreliable_rules(&mut rules);

        Self { rules, pci_rules }
    }

    /// Built-in offline fallback rules mirroring key Chromium driver bug & blocklist entries.
    pub fn offline_fallback() -> Self {
        let mut rules = vec![
            QuirkRule {
                quirk: GpuQuirks::MSAA_IS_SLOW,
                vendor_filter: Some(Vendor::Intel),
                renderer_regex: None,
            },
            QuirkRule {
                quirk: GpuQuirks::MSAA_IS_SLOW,
                vendor_filter: Some(Vendor::Arm),
                renderer_regex: Some(Regex::new(r"(?i)mali[\s-]*g720").expect("valid regex")),
            },
            QuirkRule {
                quirk: GpuQuirks::NO_SHADER_DISK_CACHE,
                vendor_filter: Some(Vendor::Qualcomm),
                renderer_regex: Some(
                    Regex::new(r"(?i)adreno\s*(?:\(tm\)\s*)?[345]\d{2}").expect("valid regex"),
                ),
            },
            QuirkRule {
                quirk: GpuQuirks::NO_SHADER_DISK_CACHE,
                vendor_filter: Some(Vendor::PowerVr),
                renderer_regex: None,
            },
            QuirkRule {
                quirk: GpuQuirks::NO_GPU_TIMER_QUERY,
                vendor_filter: Some(Vendor::Qualcomm),
                renderer_regex: None,
            },
            QuirkRule {
                quirk: GpuQuirks::WEBGPU_BLOCKLISTED,
                vendor_filter: Some(Vendor::Qualcomm),
                renderer_regex: Some(
                    Regex::new(r"(?i)adreno\s*(?:\(tm\)\s*)?3\d{2}").expect("valid regex"),
                ),
            },
            QuirkRule {
                quirk: GpuQuirks::WEBGPU_BLOCKLISTED,
                vendor_filter: Some(Vendor::PowerVr),
                renderer_regex: Some(Regex::new(r"(?i)(?:sgx|rogue)").expect("valid regex")),
            },
        ];
        append_vulkan_unreliable_rules(&mut rules);
        let pci_rules = vec![PciQuirkRule {
            quirk: GpuQuirks::MSAA_IS_SLOW,
            vendor_id: 0x8086,
            device_ids: Vec::new(),
        }];
        Self { rules, pci_rules }
    }

    /// Evaluates all loaded Chromium rules for `(vendor, canonical_key)` and returns the combined bitflags.
    pub fn quirks_for(&self, vendor: Vendor, canonical_key: &str) -> GpuQuirks {
        let candidates = build_renderer_candidates(vendor, canonical_key);
        let mut quirks = GpuQuirks::NONE;
        for rule in &self.rules {
            if let Some(req_vendor) = rule.vendor_filter
                && req_vendor != vendor
            {
                continue;
            }
            if let Some(re) = &rule.renderer_regex
                && !candidates.iter().any(|cand| re.is_match(cand))
            {
                continue;
            }
            quirks.insert(rule.quirk);
        }
        quirks
    }

    /// Evaluates Chromium PCI-scoped rules for `(vendor_id, device_id)`.
    pub fn quirks_for_pci(&self, vendor_id: u16, device_id: u16) -> GpuQuirks {
        let mut quirks = GpuQuirks::NONE;
        for rule in &self.pci_rules {
            if rule.vendor_id != vendor_id {
                continue;
            }
            if !rule.device_ids.is_empty() && !rule.device_ids.contains(&device_id) {
                continue;
            }
            quirks.insert(rule.quirk);
        }
        quirks
    }
}

/// Downloads Chromium's `gpu_driver_bug_list.json` and `software_rendering_list.json` into `raw_dir/chromium/`.
pub async fn fetch_chromium_lists(client: &Client, raw_dir: &Path) -> Result<()> {
    let dir = raw_dir.join("chromium");
    fs::create_dir_all(&dir)?;

    for (filename, url) in [
        ("gpu_driver_bug_list.json", DRIVER_BUG_LIST_URL),
        ("software_rendering_list.json", SOFTWARE_RENDERING_LIST_URL),
    ] {
        let dest = dir.join(filename);
        let resp = client.get(url).send().await?;
        if resp.status().is_success() {
            let text = resp.text().await?;
            fs::write(&dest, text)?;
            eprintln!("[fetch] chromium/{filename} updated");
        } else {
            eprintln!(
                "[fetch] warning: chromium/{filename} returned HTTP {}",
                resp.status()
            );
        }
    }
    Ok(())
}

fn parse_chromium_json(raw: &str) -> Result<ChromiumListFile> {
    let stripped: String = raw
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(serde_json::from_str(&stripped)?)
}

fn parse_hex_u16(raw: &str) -> Option<u16> {
    let trimmed = raw.trim();
    let hex = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    u16::from_str_radix(hex, 16).ok()
}

fn extract_driver_bug_rules(
    entries: &[ChromiumEntry],
    rules: &mut Vec<QuirkRule>,
    pci_rules: &mut Vec<PciQuirkRule>,
) {
    for entry in entries {
        let os_type = entry
            .os
            .as_ref()
            .and_then(|o| o.os_type.as_deref())
            .unwrap_or("");
        // Skip ChromeOS-only broad rules (e.g. id=440 Mali.* on CrOS) to avoid over-flagging Android Mali.
        if os_type == "chromeos" {
            continue;
        }

        let mut quirk = GpuQuirks::NONE;
        for feat in &entry.features {
            if let Some(name) = feat.as_str() {
                match name {
                    "msaa_is_slow" | "msaa_is_slow_2" | "disable_ganesh_msaa" => {
                        quirk.insert(GpuQuirks::MSAA_IS_SLOW);
                    }
                    "disable_program_disk_cache" | "disable_program_cache" => {
                        quirk.insert(GpuQuirks::NO_SHADER_DISK_CACHE);
                    }
                    "disable_timestamp_queries" => {
                        quirk.insert(GpuQuirks::NO_GPU_TIMER_QUERY);
                    }
                    "disable_dawn_vulkan_adapter_enumeration" => {
                        quirk.insert(GpuQuirks::VULKAN_UNRELIABLE);
                    }
                    _ => {}
                }
            }
        }
        if quirk.is_empty() {
            continue;
        }

        if let Some(vendor_id) = entry.vendor_id.as_deref().and_then(parse_hex_u16) {
            let device_ids: Vec<u16> = entry
                .device_id
                .iter()
                .filter_map(|d| parse_hex_u16(d))
                .collect();
            if !device_ids.is_empty() || entry.gl_renderer.is_none() {
                pci_rules.push(PciQuirkRule {
                    quirk,
                    vendor_id,
                    device_ids,
                });
            }
        }

        let vendor_filter = infer_entry_vendor(entry);
        let renderer_regex = entry
            .gl_renderer
            .as_deref()
            .and_then(|pat| Regex::new(&format!("(?i){pat}")).ok());

        // Require at least a vendor filter or renderer regex so global driver-version-only entries
        // do not blanket-flag every GPU in the catalog.
        if vendor_filter.is_none() && renderer_regex.is_none() {
            continue;
        }

        rules.push(QuirkRule {
            quirk,
            vendor_filter,
            renderer_regex,
        });
    }
}

fn extract_software_rendering_rules(
    entries: &[ChromiumEntry],
    rules: &mut Vec<QuirkRule>,
    pci_rules: &mut Vec<PciQuirkRule>,
) {
    for entry in entries {
        let blocks_gpu = entry.features.iter().any(|feat| {
            matches!(
                feat.as_str(),
                Some(
                    "all"
                        | "accelerated_webgl"
                        | "accelerated_webgl2"
                        | "gpu_tile_rasterization"
                        | "skia_graphite"
                )
            )
        });
        if !blocks_gpu {
            continue;
        }

        if let Some(vendor_id) = entry.vendor_id.as_deref().and_then(parse_hex_u16) {
            let device_ids: Vec<u16> = entry
                .device_id
                .iter()
                .filter_map(|d| parse_hex_u16(d))
                .collect();
            if !device_ids.is_empty() {
                pci_rules.push(PciQuirkRule {
                    quirk: GpuQuirks::WEBGPU_BLOCKLISTED,
                    vendor_id,
                    device_ids,
                });
            }
        }

        // Only apply software_rendering_list rules that explicitly narrow by gl_renderer so we
        // do not blanket-blocklist entire vendors for old OS/driver versions.
        let Some(pat) = entry.gl_renderer.as_deref() else {
            continue;
        };
        // Skip generic catch-all vendor patterns like ".*AMD.*" or ".*ATI.*".
        let simplified = pat.replace(['.', '*', '(', ')', '?', 'i'], "");
        if matches!(
            simplified.to_ascii_lowercase().as_str(),
            "amd" | "ati" | "intel" | "nvidia"
        ) {
            continue;
        }
        if let Ok(re) = Regex::new(&format!("(?i){pat}")) {
            rules.push(QuirkRule {
                quirk: GpuQuirks::WEBGPU_BLOCKLISTED,
                vendor_filter: infer_entry_vendor(entry),
                renderer_regex: Some(re),
            });
        }
    }
}

fn append_vulkan_unreliable_rules(rules: &mut Vec<QuirkRule>) {
    // Chromium Android Vulkan blocklist (gpu/vulkan/vulkan_util.cc):
    // Adreno 3xx/4xx/5xx, legacy Mali-4xx / Mali-T6xx-T8xx, and PowerVR SGX/Rogue GE8xxx.
    rules.push(QuirkRule {
        quirk: GpuQuirks::VULKAN_UNRELIABLE,
        vendor_filter: Some(Vendor::Qualcomm),
        renderer_regex: Some(
            Regex::new(r"(?i)adreno\s*(?:\(tm\)\s*)?[345]\d{2}").expect("valid regex"),
        ),
    });
    rules.push(QuirkRule {
        quirk: GpuQuirks::VULKAN_UNRELIABLE,
        vendor_filter: Some(Vendor::Arm),
        renderer_regex: Some(
            Regex::new(r"(?i)mali[\s-]*(?:4\d{2}|t[678]\d{2})").expect("valid regex"),
        ),
    });
    rules.push(QuirkRule {
        quirk: GpuQuirks::VULKAN_UNRELIABLE,
        vendor_filter: Some(Vendor::PowerVr),
        renderer_regex: Some(Regex::new(r"(?i)(?:sgx|ge8\d{3})").expect("valid regex")),
    });
}

fn infer_entry_vendor(entry: &ChromiumEntry) -> Option<Vendor> {
    if let Some(vid) = entry.vendor_id.as_deref() {
        match vid.to_ascii_lowercase().as_str() {
            "0x10de" => return Some(Vendor::Nvidia),
            "0x1002" | "0x1022" => return Some(Vendor::Amd),
            "0x8086" => return Some(Vendor::Intel),
            "0x106b" => return Some(Vendor::Apple),
            "0x5143" => return Some(Vendor::Qualcomm),
            "0x13b5" => return Some(Vendor::Arm),
            "0x1010" => return Some(Vendor::PowerVr),
            _ => {}
        }
    }
    if let Some(gv) = entry.gl_vendor.as_deref() {
        let lower = gv.to_ascii_lowercase();
        if lower.contains("intel") {
            return Some(Vendor::Intel);
        }
        if lower.contains("qualcomm") {
            return Some(Vendor::Qualcomm);
        }
        if lower.contains("arm") {
            return Some(Vendor::Arm);
        }
        if lower.contains("imagination") || lower.contains("powervr") {
            return Some(Vendor::PowerVr);
        }
        if lower.contains("nvidia") {
            return Some(Vendor::Nvidia);
        }
        if lower.contains("amd") || lower.contains("ati") {
            return Some(Vendor::Amd);
        }
    }
    None
}

/// Builds GL-renderer-like candidate strings from a canonical catalog key so Chromium's
/// `gl_renderer` regexes (e.g. `Adreno \(TM\) [45].*`, `Mali-G720`) match cleanly.
fn build_renderer_candidates(vendor: Vendor, canonical_key: &str) -> Vec<String> {
    static ADRENO_NUM_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\badreno\s+(\d+\w*)\b").expect("valid adreno regex"));
    static MALI_MODEL_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\bmali\s+([a-z0-9]+)\b").expect("valid mali regex"));

    let mut out = vec![canonical_key.to_owned()];
    match vendor {
        Vendor::Qualcomm => {
            if let Some(caps) = ADRENO_NUM_RE.captures(canonical_key) {
                out.push(format!("Adreno (TM) {}", &caps[1]));
            }
        }
        Vendor::Arm => {
            if let Some(caps) = MALI_MODEL_RE.captures(canonical_key) {
                out.push(format!("Mali-{}", caps[1].to_ascii_uppercase()));
            }
        }
        Vendor::PowerVr => {
            let rest = canonical_key
                .strip_prefix("powervr ")
                .unwrap_or(canonical_key);
            out.push(format!("PowerVR Rogue {rest}"));
            out.push(format!("PowerVR {rest}"));
        }
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_intel_uhd_600_and_adreno_506_quirks() {
        let db = ChromiumQuirksDb::load(Path::new("data/raw"));

        let uhd600 = db.quirks_for(Vendor::Intel, "intel uhd 600");
        assert!(uhd600.contains(GpuQuirks::MSAA_IS_SLOW));

        let adreno506 = db.quirks_for(Vendor::Qualcomm, "qualcomm adreno 506");
        assert!(adreno506.contains(GpuQuirks::NO_SHADER_DISK_CACHE));
        assert!(adreno506.contains(GpuQuirks::NO_GPU_TIMER_QUERY));
        assert!(adreno506.contains(GpuQuirks::VULKAN_UNRELIABLE));

        // High-end NVIDIA desktop GPU should remain quirk-free.
        let rtx4090 = db.quirks_for(Vendor::Nvidia, "nvidia geforce rtx 4090");
        assert!(rtx4090.is_empty());
    }

    #[test]
    fn offline_fallback_matches_key_low_end_quirks() {
        let db = ChromiumQuirksDb::offline_fallback();

        let uhd600 = db.quirks_for(Vendor::Intel, "intel uhd 600");
        assert!(uhd600.contains(GpuQuirks::MSAA_IS_SLOW));

        let adreno506 = db.quirks_for(Vendor::Qualcomm, "qualcomm adreno 506");
        assert!(adreno506.contains(GpuQuirks::NO_SHADER_DISK_CACHE));
        assert!(adreno506.contains(GpuQuirks::NO_GPU_TIMER_QUERY));
        assert!(adreno506.contains(GpuQuirks::VULKAN_UNRELIABLE));
    }
}
