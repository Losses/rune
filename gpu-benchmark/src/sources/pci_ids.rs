//! Offline PCI ID ground-truth ingestion from `pci.ids`, Mesa `iris_pci_ids.h` / `crocus_pci_ids.h`,
//! and libdrm `amdgpu.ids`, compiling a compact sorted `pci_ids.tsv` table for `gpu-catalog`.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use anyhow::Result;
use gpu_catalog::{
    GpuCatalog, GpuQuirks, LookupMatchKind, PCI_ARCH_TIER_NONE, RawPciRow, write_pci_tsv_raw,
};
use regex::Regex;
use reqwest::Client;

use crate::sources::chromium::ChromiumQuirksDb;

const PCI_IDS_URL: &str = "https://pci-ids.ucw.cz/v2.2/pci.ids";
const AMDGPU_IDS_URL: &str =
    "https://gitlab.freedesktop.org/mesa/libdrm/-/raw/main/data/amdgpu.ids";
const IRIS_PCI_IDS_URL: &str =
    "https://gitlab.freedesktop.org/mesa/mesa/-/raw/main/include/pci_ids/iris_pci_ids.h";
const CROCUS_PCI_IDS_URL: &str =
    "https://gitlab.freedesktop.org/mesa/mesa/-/raw/main/include/pci_ids/crocus_pci_ids.h";

const VENDOR_AMD: u16 = 0x1002;
const VENDOR_NVIDIA: u16 = 0x10de;
const VENDOR_INTEL: u16 = 0x8086;

#[derive(Debug, Clone)]
struct PciSourceRecord {
    vendor_id: u16,
    device_id: u16,
    revision_id: Option<u8>,
    marketing_name: String,
    arch_family: Option<String>,
    priority: u8,
}

/// Downloads and caches upstream PCI ID tables into `raw_dir/pci/`.
pub async fn fetch_pci_id_tables(client: &Client, raw_dir: &Path) -> Result<()> {
    let dir = raw_dir.join("pci");
    fs::create_dir_all(&dir)?;

    for (filename, url) in [
        ("pci.ids", PCI_IDS_URL),
        ("amdgpu.ids", AMDGPU_IDS_URL),
        ("iris_pci_ids.h", IRIS_PCI_IDS_URL),
        ("crocus_pci_ids.h", CROCUS_PCI_IDS_URL),
    ] {
        let dest = dir.join(filename);
        let resp = client.get(url).send().await?;
        if resp.status().is_success() {
            let text = resp.text().await?;
            fs::write(&dest, text)?;
            eprintln!("[fetch] pci/{filename} updated");
        } else {
            eprintln!(
                "[fetch] warning: pci/{filename} returned HTTP {}",
                resp.status()
            );
        }
    }
    Ok(())
}

/// Builds `gpu-catalog/data/pci_ids.tsv` from cached `raw_dir/pci/*`, the exported `catalog`,
/// and `chromium_db` PCI quirks.
pub fn export_pci_ids_tsv(
    raw_dir: &Path,
    catalog: &GpuCatalog,
    chromium_db: &ChromiumQuirksDb,
    dest_path: &Path,
) -> Result<usize> {
    let records = load_all_pci_source_records(raw_dir);
    if records.is_empty() {
        eprintln!(
            "[pci] warning: no cached PCI ID files found under {}/pci; skipping pci_ids.tsv",
            raw_dir.display()
        );
        return Ok(0);
    }

    let rows = build_pci_rows(&records, catalog, chromium_db);
    if let Some(parent) = dest_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(dest_path, write_pci_tsv_raw(&rows))?;
    Ok(rows.len())
}

fn load_all_pci_source_records(raw_dir: &Path) -> Vec<PciSourceRecord> {
    let dir = raw_dir.join("pci");
    let mut merged: BTreeMap<(u16, u16, Option<u8>), PciSourceRecord> = BTreeMap::new();

    if let Ok(text) = fs::read_to_string(dir.join("pci.ids")) {
        for rec in parse_pci_ids_file(&text) {
            upsert_record(&mut merged, rec);
        }
    }
    if let Ok(text) = fs::read_to_string(dir.join("crocus_pci_ids.h")) {
        for rec in parse_mesa_intel_header(&text) {
            upsert_record(&mut merged, rec);
        }
    }
    if let Ok(text) = fs::read_to_string(dir.join("iris_pci_ids.h")) {
        for rec in parse_mesa_intel_header(&text) {
            upsert_record(&mut merged, rec);
        }
    }
    if let Ok(text) = fs::read_to_string(dir.join("amdgpu.ids")) {
        for rec in parse_amdgpu_ids_file(&text) {
            upsert_record(&mut merged, rec);
        }
    }

    // Backfill arch_family onto revision-specific AMD entries from their wildcard pci.ids entry.
    let wildcard_arches: BTreeMap<(u16, u16), String> = merged
        .iter()
        .filter_map(|(&(vid, did, rev), rec)| {
            if rev.is_none() {
                rec.arch_family.as_ref().map(|a| ((vid, did), a.clone()))
            } else {
                None
            }
        })
        .collect();
    for rec in merged.values_mut() {
        if rec.arch_family.is_none()
            && let Some(arch) = wildcard_arches.get(&(rec.vendor_id, rec.device_id))
        {
            rec.arch_family = Some(arch.clone());
        }
    }

    merged.into_values().collect()
}

fn upsert_record(
    map: &mut BTreeMap<(u16, u16, Option<u8>), PciSourceRecord>,
    mut rec: PciSourceRecord,
) {
    let key = (rec.vendor_id, rec.device_id, rec.revision_id);
    if let Some(existing) = map.get(&key) {
        if rec.arch_family.is_none() {
            rec.arch_family = existing.arch_family.clone();
        }
        if rec.priority >= existing.priority {
            map.insert(key, rec);
        }
    } else {
        map.insert(key, rec);
    }
}

type ResolvedCatalogMatch = (String, u16, GpuQuirks);

fn build_pci_rows(
    records: &[PciSourceRecord],
    catalog: &GpuCatalog,
    chromium_db: &ChromiumQuirksDb,
) -> Vec<RawPciRow> {
    // Pass 1: resolve exact/high-confidence catalog keys and gather per-(vendor, arch_family) FPS samples.
    let mut resolved: Vec<(&PciSourceRecord, Option<ResolvedCatalogMatch>)> =
        Vec::with_capacity(records.len());
    let mut arch_fps_samples: BTreeMap<(u16, String), Vec<u16>> = BTreeMap::new();

    for rec in records {
        let matched = resolve_marketing_name(catalog, rec.vendor_id, &rec.marketing_name);
        if let Some((_, fps, _)) = &matched
            && let Some(arch) = &rec.arch_family
            && *fps > 0
        {
            arch_fps_samples
                .entry((rec.vendor_id, arch.clone()))
                .or_default()
                .push(*fps);
        }
        resolved.push((rec, matched));
    }

    // Compute conservative p40 FPS per (vendor_id, arch_family) for L2 fallback.
    let mut arch_fallback: BTreeMap<(u16, String), (u16, u8)> = BTreeMap::new();
    for (key, mut samples) in arch_fps_samples {
        samples.sort_unstable();
        let idx = ((samples.len().saturating_sub(1)) * 40) / 100;
        let fps = samples[idx];
        let tier = fps_to_tier(fps);
        arch_fallback.insert(key, (fps, tier));
    }

    // Pass 2: materialize RawPciRow entries.
    let mut out = Vec::with_capacity(resolved.len());
    for (rec, matched) in resolved {
        let pci_quirks = chromium_db.quirks_for_pci(rec.vendor_id, rec.device_id);
        let (catalog_key, entry_quirks) = match matched {
            Some((key, _, q)) => (key, q),
            None => (String::new(), GpuQuirks::NONE),
        };
        let (arch_fps, arch_tier) = rec
            .arch_family
            .as_ref()
            .and_then(|arch| arch_fallback.get(&(rec.vendor_id, arch.clone())).copied())
            .unwrap_or((0, PCI_ARCH_TIER_NONE));

        let quirks = (pci_quirks | entry_quirks).bits();
        if catalog_key.is_empty() && arch_fps == 0 && quirks == 0 {
            continue;
        }
        out.push(RawPciRow {
            vendor_id: rec.vendor_id,
            device_id: rec.device_id,
            revision_id: rec.revision_id,
            catalog_key,
            arch_fps,
            arch_tier,
            quirks,
        });
    }
    out
}

fn fps_to_tier(fps: u16) -> u8 {
    if fps < 15 {
        0
    } else if fps < 30 {
        1
    } else if fps < 60 {
        2
    } else {
        3
    }
}

fn resolve_marketing_name(
    catalog: &GpuCatalog,
    vendor_id: u16,
    marketing_name: &str,
) -> Option<(String, u16, GpuQuirks)> {
    let lower = marketing_name.to_ascii_lowercase();
    let is_mobile = lower.contains("mobile")
        || lower.contains("laptop")
        || lower.contains("max-q")
        || lower.ends_with("m graphics")
        || lower.ends_with("m");

    // Try each slash-delimited candidate (e.g., "Radeon RX 7900 XT/7900 XTX"), picking the
    // conservative lower-FPS match if multiple SKUs share a PCI ID.
    let mut candidates = Vec::new();
    let base = marketing_name.trim();
    if base.contains('/') {
        let parts: Vec<&str> = base.split('/').map(str::trim).collect();
        if let Some(first) = parts.first() {
            candidates.push((*first).to_owned());
        }
        candidates.push(base.to_owned());
    } else {
        candidates.push(base.to_owned());
    }

    let vendor_prefix = match vendor_id {
        VENDOR_NVIDIA => "NVIDIA ",
        VENDOR_AMD => "AMD ",
        VENDOR_INTEL => "Intel ",
        _ => "",
    };

    let mut best: Option<(String, u16, GpuQuirks)> = None;
    for cand in candidates {
        let query = if !vendor_prefix.is_empty()
            && !cand
                .to_ascii_lowercase()
                .starts_with(&vendor_prefix.to_ascii_lowercase())
        {
            format!("{vendor_prefix}{cand}")
        } else {
            cand
        };
        let res = catalog.lookup(&query, Some(is_mobile));
        let accepted = match res.status {
            LookupMatchKind::Exact => true,
            LookupMatchKind::FuzzyVersion => res.distance <= 4,
            LookupMatchKind::Substring => res.distance <= 6,
            _ => false,
        };
        if accepted
            && let (Some(key), Some(fps)) = (res.matched_key, res.fps)
            && best.as_ref().is_none_or(|(_, bfps, _)| fps < *bfps)
        {
            best = Some((key, fps, res.quirks));
        }
    }
    best
}

/// Parses Mesa `iris_pci_ids.h` and `crocus_pci_ids.h` `CHIPSET(0xXXXX, arch, "short", "marketing")` macros.
fn parse_mesa_intel_header(content: &str) -> Vec<PciSourceRecord> {
    static CHIPSET_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"CHIPSET\(\s*0[xX]([0-9a-fA-F]{4})\s*,\s*([a-zA-Z0-9_]+)\s*,\s*"[^"]*"\s*,\s*"([^"]+)"\s*\)"#)
            .expect("valid mesa chipset regex")
    });

    let mut out = Vec::new();
    for caps in CHIPSET_RE.captures_iter(content) {
        let Ok(device_id) = u16::from_str_radix(&caps[1], 16) else {
            continue;
        };
        let arch = caps[2].to_ascii_lowercase();
        let marketing_name = caps[3].trim().to_owned();
        out.push(PciSourceRecord {
            vendor_id: VENDOR_INTEL,
            device_id,
            revision_id: None,
            marketing_name,
            arch_family: Some(arch),
            priority: 3,
        });
    }
    out
}

/// Parses libdrm `amdgpu.ids` (`device_id,\trevision_id,\tproduct_name`).
fn parse_amdgpu_ids_file(content: &str) -> Vec<PciSourceRecord> {
    let mut out = Vec::new();
    for line in content.lines() {
        // Skip comments, version line, and child subsystem lines (which start with whitespace).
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
        let Ok(device_id) = u16::from_str_radix(parts[0].trim(), 16) else {
            continue;
        };
        let Ok(revision_id) = u8::from_str_radix(parts[1].trim(), 16) else {
            continue;
        };
        let marketing_name = parts[2..].join(",").trim().to_owned();
        if marketing_name.is_empty() {
            continue;
        }
        let arch_family = infer_amd_arch_from_name(&marketing_name);
        out.push(PciSourceRecord {
            vendor_id: VENDOR_AMD,
            device_id,
            revision_id: Some(revision_id),
            marketing_name,
            arch_family,
            priority: 3,
        });
    }
    out
}

/// Parses `pci.ids` for NVIDIA (`10de`), AMD (`1002`), and Intel (`8086`) GPU devices.
fn parse_pci_ids_file(content: &str) -> Vec<PciSourceRecord> {
    let mut out = Vec::new();
    let mut current_vendor: Option<u16> = None;

    for line in content.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // Stop at PCI device classes section ("C 00 ...").
        if line.starts_with("C ") {
            break;
        }
        if !line.starts_with('\t') {
            if line.len() >= 4
                && let Ok(vid) = u16::from_str_radix(&line[0..4], 16)
            {
                current_vendor =
                    matches!(vid, VENDOR_NVIDIA | VENDOR_AMD | VENDOR_INTEL).then_some(vid);
            } else {
                current_vendor = None;
            }
            continue;
        }
        // Ignore subsystem lines (two tabs).
        if line.starts_with("\t\t") {
            continue;
        }
        let Some(vendor_id) = current_vendor else {
            continue;
        };
        let rest = &line[1..];
        if rest.len() < 6 {
            continue;
        }
        let Ok(device_id) = u16::from_str_radix(&rest[0..4], 16) else {
            continue;
        };
        let raw_name = rest[4..].trim();
        if !is_likely_gpu_pci_entry(vendor_id, raw_name) {
            continue;
        }
        let (arch_family, marketing_name) = split_pci_ids_arch_and_name(vendor_id, raw_name);
        out.push(PciSourceRecord {
            vendor_id,
            device_id,
            revision_id: None,
            marketing_name,
            arch_family,
            priority: 1,
        });
    }
    out
}

fn is_likely_gpu_pci_entry(vendor_id: u16, raw_name: &str) -> bool {
    let lower = raw_name.to_ascii_lowercase();
    // Exclude non-GPU PCI functions that live under the same vendor ID.
    const NON_GPU_KEYWORDS: &[&str] = &[
        "audio",
        "usb",
        "smbus",
        "ethernet",
        "wireless",
        "wi-fi",
        "wifi",
        "bluetooth",
        "sata",
        "nvme",
        "ahci",
        "raid",
        "ide ",
        "bridge",
        "lpc",
        "isa ",
        "spi ",
        "i2c",
        "uart",
        "serial",
        "thermal",
        "watchdog",
        "mei ",
        "heci",
        "xhci",
        "ehci",
        "uhci",
        "ohci",
        "thunderbolt",
        "network",
        "lan ",
        "modem",
        "mmc",
        "sd host",
        "memory controller",
        "root port",
        "root complex",
        "pci express",
        "dma ",
        "crypto",
        "psp ",
        "ccp ",
        "fch ",
        "iommu",
        "data fabric",
        "nbif",
        "ucsi",
        "type-c",
        "hd audio",
        "hdmi audio",
    ];
    if NON_GPU_KEYWORDS.iter().any(|kw| lower.contains(kw)) {
        return false;
    }

    match vendor_id {
        VENDOR_NVIDIA => {
            lower.contains("geforce")
                || lower.contains("rtx")
                || lower.contains("gtx")
                || lower.contains("quadro")
                || lower.contains("tesla")
                || lower.contains("titan")
                || lower.contains("nvs")
                || lower.contains("tegra")
                || lower.starts_with("gb1")
                || lower.starts_with("gb2")
                || lower.starts_with("gh1")
                || lower.starts_with("ad1")
                || lower.starts_with("ga1")
                || lower.starts_with("tu1")
                || lower.starts_with("gv1")
                || lower.starts_with("gp1")
                || lower.starts_with("gm1")
                || lower.starts_with("gm2")
                || lower.starts_with("gk1")
                || lower.starts_with("gk2")
                || lower.starts_with("gf1")
        }
        VENDOR_AMD => {
            lower.contains("radeon")
                || lower.contains("firepro")
                || lower.contains("instinct")
                || lower.contains("navi")
                || lower.contains("vega")
                || lower.contains("polaris")
                || lower.contains("ellesmere")
                || lower.contains("baffin")
                || lower.contains("lexa")
                || lower.contains("fiji")
                || lower.contains("tonga")
                || lower.contains("hawaii")
                || lower.contains("tahiti")
                || lower.contains("pitcairn")
                || lower.contains("bonaire")
                || lower.contains("cezanne")
                || lower.contains("renoir")
                || lower.contains("rembrandt")
                || lower.contains("phoenix")
                || lower.contains("hawk point")
                || lower.contains("strix")
                || lower.contains("raphael")
                || lower.contains("granite ridge")
                || lower.contains("vangogh")
                || lower.contains("krackan")
        }
        VENDOR_INTEL => {
            lower.contains("graphics")
                || lower.contains("arc ")
                || lower.contains("iris")
                || lower.contains("uhd")
                || lower.contains("dg1")
                || lower.contains("dg2")
                || lower.contains("alchemist")
                || lower.contains("battlemage")
        }
        _ => false,
    }
}

fn split_pci_ids_arch_and_name(vendor_id: u16, raw_name: &str) -> (Option<String>, String) {
    if let Some(open) = raw_name.find('[')
        && let Some(close) = raw_name[open + 1..].find(']')
    {
        let prefix = raw_name[..open].trim();
        let bracketed = raw_name[open + 1..open + 1 + close].trim();
        let arch = if !prefix.is_empty() {
            normalize_arch_family(vendor_id, prefix)
        } else {
            None
        };
        if !bracketed.is_empty() {
            return (arch, bracketed.to_owned());
        }
    }
    let arch = normalize_arch_family(vendor_id, raw_name);
    (arch, raw_name.to_owned())
}

fn normalize_arch_family(vendor_id: u16, prefix: &str) -> Option<String> {
    let lower = prefix.to_ascii_lowercase();
    match vendor_id {
        VENDOR_NVIDIA => {
            // Group by silicon die prefix (e.g. "ad102" -> "ad102", "ga104m" -> "ga104").
            let tok = lower.split_whitespace().next()?;
            let trimmed = tok.trim_end_matches(['m', 'a', 'b', 'x', 'l', '-']);
            if trimmed.len() >= 4 {
                Some(trimmed.to_owned())
            } else {
                Some(tok.to_owned())
            }
        }
        VENDOR_AMD => {
            let clean = lower
                .split(['/', '('])
                .next()
                .unwrap_or(&lower)
                .trim()
                .to_owned();
            if clean.is_empty() { None } else { Some(clean) }
        }
        VENDOR_INTEL => {
            let clean = lower
                .split(['/', '('])
                .next()
                .unwrap_or(&lower)
                .trim()
                .to_owned();
            if clean.is_empty() { None } else { Some(clean) }
        }
        _ => None,
    }
}

fn infer_amd_arch_from_name(marketing_name: &str) -> Option<String> {
    let lower = marketing_name.to_ascii_lowercase();
    if lower.contains("rx 90") {
        Some("rdna4".to_owned())
    } else if lower.contains("rx 7")
        || lower.contains("780m")
        || lower.contains("760m")
        || lower.contains("740m")
    {
        Some("rdna3".to_owned())
    } else if lower.contains("890m")
        || lower.contains("880m")
        || lower.contains("860m")
        || lower.contains("840m")
    {
        Some("rdna3.5".to_owned())
    } else if lower.contains("rx 6") || lower.contains("680m") || lower.contains("660m") {
        Some("rdna2".to_owned())
    } else if lower.contains("rx 5")
        && !lower.contains("rx 550")
        && !lower.contains("rx 560")
        && !lower.contains("rx 570")
        && !lower.contains("rx 580")
        && !lower.contains("rx 590")
    {
        Some("rdna1".to_owned())
    } else if lower.contains("vega") {
        Some("vega".to_owned())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mesa_intel_uhd_600_and_amdgpu_revisions_and_nvidia_pci_ids() {
        let iris = r#"
CHIPSET(0x3184, glk,     "GLK 3", "Intel(R) UHD Graphics 605")
CHIPSET(0x3185, glk_2x6, "GLK 2", "Intel(R) UHD Graphics 600")
"#;
        let intel_recs = parse_mesa_intel_header(iris);
        assert_eq!(intel_recs.len(), 2);
        assert_eq!(intel_recs[1].vendor_id, VENDOR_INTEL);
        assert_eq!(intel_recs[1].device_id, 0x3185);
        assert_eq!(intel_recs[1].arch_family.as_deref(), Some("glk_2x6"));
        assert_eq!(intel_recs[1].marketing_name, "Intel(R) UHD Graphics 600");

        let amd = r#"
1.0.0
1114,	C2,	AMD Radeon 860M Graphics
1114,	C3,	AMD Radeon 840M Graphics
	1002,	1234,	Child Board Override
"#;
        let amd_recs = parse_amdgpu_ids_file(amd);
        assert_eq!(amd_recs.len(), 2);
        assert_eq!(amd_recs[0].device_id, 0x1114);
        assert_eq!(amd_recs[0].revision_id, Some(0xC2));
        assert_eq!(amd_recs[1].revision_id, Some(0xC3));
        assert_eq!(amd_recs[1].marketing_name, "AMD Radeon 840M Graphics");

        let pci_ids = r#"
10de  NVIDIA Corporation
	2684  AD102 [GeForce RTX 4090]
	22ba  AD102 High Definition Audio Controller
"#;
        let nv_recs = parse_pci_ids_file(pci_ids);
        assert_eq!(nv_recs.len(), 1);
        assert_eq!(nv_recs[0].device_id, 0x2684);
        assert_eq!(nv_recs[0].arch_family.as_deref(), Some("ad102"));
        assert_eq!(nv_recs[0].marketing_name, "GeForce RTX 4090");
    }
}
