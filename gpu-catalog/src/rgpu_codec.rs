//! Shared zero-dependency TSV & deflate-compressed `RGPU` v2 wire codec used by both `build.rs` and `format.rs`.

use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;

pub const TSV_HEADER: &str = "key\tvendor\tmobile\tfps\tfps545\ttier\tconf\timputed\tquirks\n";
const MAGIC: &[u8; 4] = b"RGPU";
const FORMAT_VERSION: u8 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawCatalogRow {
    pub key: String,
    pub vendor_code: u8,
    pub is_mobile: bool,
    pub fps: u16,
    pub fps_545: u16,
    pub tier: u8,
    pub confidence_pct: u8,
    pub is_imputed: bool,
    pub quirks: u16,
}

pub fn vendor_to_code(vendor: &str) -> Result<u8, String> {
    match vendor {
        "nvidia" => Ok(0),
        "amd" => Ok(1),
        "intel" => Ok(2),
        "apple" => Ok(3),
        "qualcomm" => Ok(4),
        "arm" => Ok(5),
        "powervr" => Ok(6),
        "samsung" => Ok(7),
        "other" => Ok(8),
        _ => Err(format!("Unknown vendor slug '{vendor}'")),
    }
}

#[allow(dead_code)]
pub fn vendor_from_code(code: u8) -> Result<&'static str, String> {
    match code {
        0 => Ok("nvidia"),
        1 => Ok("amd"),
        2 => Ok("intel"),
        3 => Ok("apple"),
        4 => Ok("qualcomm"),
        5 => Ok("arm"),
        6 => Ok("powervr"),
        7 => Ok("samsung"),
        8 => Ok("other"),
        _ => Err(format!("Unknown vendor code {code}")),
    }
}

pub fn parse_tsv_raw(tsv: &str) -> Result<Vec<RawCatalogRow>, String> {
    let mut rows = Vec::new();
    for (line_idx, line) in tsv.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if line_idx == 0 && trimmed.starts_with("key\t") {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() != 8 && parts.len() != 9 {
            return Err(format!(
                "Invalid TSV column count at line {}: expected 8 or 9, got {}",
                line_idx + 1,
                parts.len()
            ));
        }
        let key = parts[0].to_owned();
        let vendor_code = vendor_to_code(parts[1])?;
        let is_mobile = parse_flag(parts[2])?;
        let fps = parts[3]
            .parse::<u16>()
            .map_err(|e| format!("Invalid fps at line {}: {e}", line_idx + 1))?;
        let fps_545 = parts[4]
            .parse::<u16>()
            .map_err(|e| format!("Invalid fps545 at line {}: {e}", line_idx + 1))?;
        let tier = parts[5]
            .parse::<u8>()
            .map_err(|e| format!("Invalid tier at line {}: {e}", line_idx + 1))?;
        let confidence_pct = parts[6]
            .parse::<u8>()
            .map_err(|e| format!("Invalid conf at line {}: {e}", line_idx + 1))?;
        let is_imputed = parse_flag(parts[7])?;
        let quirks = if parts.len() == 9 {
            parts[8]
                .parse::<u16>()
                .map_err(|e| format!("Invalid quirks at line {}: {e}", line_idx + 1))?
        } else {
            0
        };

        rows.push(RawCatalogRow {
            key,
            vendor_code,
            is_mobile,
            fps,
            fps_545,
            tier,
            confidence_pct,
            is_imputed,
            quirks,
        });
    }
    Ok(rows)
}

fn parse_flag(raw: &str) -> Result<bool, String> {
    match raw {
        "0" | "false" => Ok(false),
        "1" | "true" => Ok(true),
        _ => Err(format!("Invalid boolean flag '{raw}'")),
    }
}

pub fn encode_rgpu_deflate_raw(rows: &[RawCatalogRow]) -> Result<Vec<u8>, String> {
    let mut sorted = rows.to_vec();
    sorted.sort_by(|a, b| a.key.cmp(&b.key));

    let total_key_bytes: usize = sorted.iter().map(|r| r.key.len()).sum();
    let mut payload = Vec::with_capacity(10 + sorted.len() * 10 + total_key_bytes);

    payload.extend_from_slice(MAGIC);
    payload.push(FORMAT_VERSION);
    payload.push(0u8); // reserved flags
    let count = u32::try_from(sorted.len()).map_err(|_| "Too many catalog rows".to_owned())?;
    payload.extend_from_slice(&count.to_le_bytes());

    for row in &sorted {
        payload.extend_from_slice(&row.fps.to_le_bytes());
        payload.extend_from_slice(&row.fps_545.to_le_bytes());
        payload.extend_from_slice(&row.quirks.to_le_bytes());
        let packed_meta = ((row.tier & 0x03) << 6)
            | (u8::from(row.is_mobile) << 5)
            | (u8::from(row.is_imputed) << 4)
            | (row.vendor_code & 0x0f);
        payload.push(packed_meta);
        payload.push(row.confidence_pct);
        let key_len = u16::try_from(row.key.len())
            .map_err(|_| format!("GPU key '{}' exceeds u16 length", row.key))?;
        payload.extend_from_slice(&key_len.to_le_bytes());
    }

    for row in &sorted {
        payload.extend_from_slice(row.key.as_bytes());
    }

    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
    encoder
        .write_all(&payload)
        .map_err(|e| format!("Zlib write failed: {e}"))?;
    encoder
        .finish()
        .map_err(|e| format!("Zlib finish failed: {e}"))
}

#[allow(dead_code)]
pub fn decode_rgpu_deflate_raw(compressed: &[u8]) -> Result<Vec<RawCatalogRow>, String> {
    let mut decoder = ZlibDecoder::new(compressed);
    let mut payload = Vec::new();
    decoder
        .read_to_end(&mut payload)
        .map_err(|e| format!("Zlib decode failed: {e}"))?;

    if payload.len() < 10 {
        return Err("RGPU payload truncated".to_owned());
    }
    if &payload[0..4] != MAGIC {
        return Err("Invalid RGPU magic header".to_owned());
    }
    let version = payload[4];
    let record_size = match version {
        1 => 8usize,
        FORMAT_VERSION => 10usize,
        other => return Err(format!("Unsupported RGPU version {other}")),
    };
    let count = u32::from_le_bytes([payload[6], payload[7], payload[8], payload[9]]) as usize;
    let records_end = 10 + count * record_size;
    if payload.len() < records_end {
        return Err("RGPU records table truncated".to_owned());
    }

    let mut rows = Vec::with_capacity(count);
    let mut key_cursor = records_end;
    for idx in 0..count {
        let base = 10 + idx * record_size;
        let fps = u16::from_le_bytes([payload[base], payload[base + 1]]);
        let fps_545 = u16::from_le_bytes([payload[base + 2], payload[base + 3]]);
        let (quirks, packed_meta, confidence_pct, key_len) = if version == 1 {
            (
                0u16,
                payload[base + 4],
                payload[base + 5],
                u16::from_le_bytes([payload[base + 6], payload[base + 7]]) as usize,
            )
        } else {
            (
                u16::from_le_bytes([payload[base + 4], payload[base + 5]]),
                payload[base + 6],
                payload[base + 7],
                u16::from_le_bytes([payload[base + 8], payload[base + 9]]) as usize,
            )
        };

        if key_cursor + key_len > payload.len() {
            return Err("RGPU key pool truncated".to_owned());
        }
        let key = String::from_utf8(payload[key_cursor..key_cursor + key_len].to_vec())
            .map_err(|e| format!("Invalid UTF-8 key: {e}"))?;
        key_cursor += key_len;

        let tier = (packed_meta >> 6) & 0x03;
        let is_mobile = ((packed_meta >> 5) & 0x01) != 0;
        let is_imputed = ((packed_meta >> 4) & 0x01) != 0;
        let vendor_code = packed_meta & 0x0f;

        rows.push(RawCatalogRow {
            key,
            vendor_code,
            is_mobile,
            fps,
            fps_545,
            tier,
            confidence_pct,
            is_imputed,
            quirks,
        });
    }

    Ok(rows)
}
