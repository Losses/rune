//! Shared zero-dependency PCI ID TSV & deflate-compressed `RPCI` v1 binary codec
//! used by both `build.rs`, `lookup.rs`, and `gpu-benchmark`.

use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;

use crate::rgpu_codec::RawCatalogRow;

pub const PCI_TSV_HEADER: &str =
    "vendor_id\tdevice_id\trevision_id\tcatalog_key\tarch_fps\tarch_tier\tquirks\n";
const MAGIC: &[u8; 4] = b"RPCI";
const FORMAT_VERSION: u8 = 1;

/// Wildcard revision sentinel in binary `RPCI` records (PCIe rev `0xFF` is reserved/invalid).
pub const PCI_REV_WILDCARD: u8 = 0xFF;
/// Sentinel indicating no exact `gpus.tsv` catalog index for a PCI entry.
pub const PCI_CATALOG_NONE: u16 = 0xFFFF;
/// Sentinel indicating no architecture fallback tier for a PCI entry.
pub const PCI_ARCH_TIER_NONE: u8 = 0xFF;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawPciRow {
    pub vendor_id: u16,
    pub device_id: u16,
    pub revision_id: Option<u8>,
    pub catalog_key: String,
    pub arch_fps: u16,
    pub arch_tier: u8,
    pub quirks: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PciCatalogEntry {
    pub vendor_id: u16,
    pub device_id: u16,
    pub revision_id: u8,
    pub catalog_idx: u16,
    pub arch_fps: u16,
    pub arch_tier: u8,
    pub quirks: u16,
}

pub fn parse_pci_tsv_raw(tsv: &str) -> Result<Vec<RawPciRow>, String> {
    let mut rows = Vec::new();
    for (line_idx, line) in tsv.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if line_idx == 0 && trimmed.starts_with("vendor_id\t") {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() != 7 {
            return Err(format!(
                "Invalid PCI TSV column count at line {}: expected 7, got {}",
                line_idx + 1,
                parts.len()
            ));
        }
        let vendor_id = u16::from_str_radix(parts[0].trim_start_matches("0x"), 16)
            .map_err(|e| format!("Invalid vendor_id at line {}: {e}", line_idx + 1))?;
        let device_id = u16::from_str_radix(parts[1].trim_start_matches("0x"), 16)
            .map_err(|e| format!("Invalid device_id at line {}: {e}", line_idx + 1))?;
        let revision_id = if parts[2] == "*" || parts[2].is_empty() {
            None
        } else {
            let rev = u8::from_str_radix(parts[2].trim_start_matches("0x"), 16)
                .map_err(|e| format!("Invalid revision_id at line {}: {e}", line_idx + 1))?;
            if rev == PCI_REV_WILDCARD {
                None
            } else {
                Some(rev)
            }
        };
        let catalog_key = parts[3].to_owned();
        let arch_fps = parts[4]
            .parse::<u16>()
            .map_err(|e| format!("Invalid arch_fps at line {}: {e}", line_idx + 1))?;
        let arch_tier = if parts[5] == "-" || parts[5].is_empty() {
            PCI_ARCH_TIER_NONE
        } else {
            parts[5]
                .parse::<u8>()
                .map_err(|e| format!("Invalid arch_tier at line {}: {e}", line_idx + 1))?
        };
        let quirks = parts[6]
            .parse::<u16>()
            .map_err(|e| format!("Invalid quirks at line {}: {e}", line_idx + 1))?;

        rows.push(RawPciRow {
            vendor_id,
            device_id,
            revision_id,
            catalog_key,
            arch_fps,
            arch_tier,
            quirks,
        });
    }
    Ok(rows)
}

#[allow(dead_code)]
pub fn write_pci_tsv_raw(rows: &[RawPciRow]) -> String {
    let mut sorted = rows.to_vec();
    sorted.sort_by_key(|r| {
        (
            r.vendor_id,
            r.device_id,
            r.revision_id.unwrap_or(PCI_REV_WILDCARD),
        )
    });

    let mut out = String::with_capacity(PCI_TSV_HEADER.len() + sorted.len() * 48);
    out.push_str(PCI_TSV_HEADER);
    for r in sorted {
        let rev = match r.revision_id {
            Some(v) if v != PCI_REV_WILDCARD => format!("{v:02x}"),
            _ => "*".to_owned(),
        };
        let tier = if r.arch_tier == PCI_ARCH_TIER_NONE {
            "-".to_owned()
        } else {
            r.arch_tier.to_string()
        };
        out.push_str(&format!(
            "{:04x}\t{:04x}\t{}\t{}\t{}\t{}\t{}\n",
            r.vendor_id, r.device_id, rev, r.catalog_key, r.arch_fps, tier, r.quirks
        ));
    }
    out
}

pub fn encode_rpci_deflate_raw(
    pci_rows: &[RawPciRow],
    catalog_rows: &[RawCatalogRow],
) -> Result<Vec<u8>, String> {
    let mut sorted_keys: Vec<&str> = catalog_rows.iter().map(|r| r.key.as_str()).collect();
    sorted_keys.sort_unstable();

    let mut entries: Vec<PciCatalogEntry> = pci_rows
        .iter()
        .map(|row| {
            let catalog_idx = if row.catalog_key.is_empty() {
                PCI_CATALOG_NONE
            } else {
                sorted_keys
                    .binary_search(&row.catalog_key.as_str())
                    .ok()
                    .and_then(|idx| u16::try_from(idx).ok())
                    .filter(|&idx| idx != PCI_CATALOG_NONE)
                    .unwrap_or(PCI_CATALOG_NONE)
            };
            PciCatalogEntry {
                vendor_id: row.vendor_id,
                device_id: row.device_id,
                revision_id: row.revision_id.unwrap_or(PCI_REV_WILDCARD),
                catalog_idx,
                arch_fps: row.arch_fps,
                arch_tier: row.arch_tier,
                quirks: row.quirks,
            }
        })
        .collect();

    entries.sort_by_key(|e| (e.vendor_id, e.device_id, e.revision_id));
    entries.dedup_by_key(|e| (e.vendor_id, e.device_id, e.revision_id));

    let mut payload = Vec::with_capacity(10 + entries.len() * 12);
    payload.extend_from_slice(MAGIC);
    payload.push(FORMAT_VERSION);
    payload.push(0u8);
    let count = u32::try_from(entries.len()).map_err(|_| "Too many PCI entries".to_owned())?;
    payload.extend_from_slice(&count.to_le_bytes());

    for e in &entries {
        payload.extend_from_slice(&e.vendor_id.to_le_bytes());
        payload.extend_from_slice(&e.device_id.to_le_bytes());
        payload.push(e.revision_id);
        payload.push(e.arch_tier);
        payload.extend_from_slice(&e.catalog_idx.to_le_bytes());
        payload.extend_from_slice(&e.arch_fps.to_le_bytes());
        payload.extend_from_slice(&e.quirks.to_le_bytes());
    }

    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
    encoder
        .write_all(&payload)
        .map_err(|e| format!("RPCI zlib write failed: {e}"))?;
    encoder
        .finish()
        .map_err(|e| format!("RPCI zlib finish failed: {e}"))
}

#[allow(dead_code)]
pub fn decode_rpci_deflate_raw(compressed: &[u8]) -> Result<Vec<PciCatalogEntry>, String> {
    let mut decoder = ZlibDecoder::new(compressed);
    let mut payload = Vec::new();
    decoder
        .read_to_end(&mut payload)
        .map_err(|e| format!("RPCI zlib decode failed: {e}"))?;

    if payload.len() < 10 {
        return Err("RPCI payload truncated".to_owned());
    }
    if &payload[0..4] != MAGIC {
        return Err("Invalid RPCI magic header".to_owned());
    }
    let version = payload[4];
    if version != FORMAT_VERSION {
        return Err(format!("Unsupported RPCI version {version}"));
    }
    let count = u32::from_le_bytes([payload[6], payload[7], payload[8], payload[9]]) as usize;
    let expected_len = 10 + count * 12;
    if payload.len() < expected_len {
        return Err("RPCI records table truncated".to_owned());
    }

    let mut entries = Vec::with_capacity(count);
    for idx in 0..count {
        let base = 10 + idx * 12;
        entries.push(PciCatalogEntry {
            vendor_id: u16::from_le_bytes([payload[base], payload[base + 1]]),
            device_id: u16::from_le_bytes([payload[base + 2], payload[base + 3]]),
            revision_id: payload[base + 4],
            arch_tier: payload[base + 5],
            catalog_idx: u16::from_le_bytes([payload[base + 6], payload[base + 7]]),
            arch_fps: u16::from_le_bytes([payload[base + 8], payload[base + 9]]),
            quirks: u16::from_le_bytes([payload[base + 10], payload[base + 11]]),
        });
    }
    Ok(entries)
}
