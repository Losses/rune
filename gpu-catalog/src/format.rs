//! Public TSV and compressed `RGPU` v1 serialization helpers for GPU catalogs.

use std::fmt::Write;

use anyhow::{Result, anyhow};

use crate::normalize::Vendor;
use crate::rgpu_codec::{
    RawCatalogRow, TSV_HEADER, decode_rgpu_deflate_raw, encode_rgpu_deflate_raw, parse_tsv_raw,
    vendor_from_code, vendor_to_code,
};

/// Compact GPU benchmark entry stored in `data/gpus.tsv` and `catalog.rgpu.zlib`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogEntry {
    pub key: String,
    pub vendor: Vendor,
    pub is_mobile: bool,
    pub fps: u16,
    pub fps_545: u16,
    pub tier: u8,
    pub confidence_pct: u8,
    pub is_imputed: bool,
}

impl CatalogEntry {
    fn to_raw(&self) -> Result<RawCatalogRow> {
        let vendor_code = vendor_to_code(self.vendor.as_str()).map_err(|e| anyhow!(e))?;
        Ok(RawCatalogRow {
            key: self.key.clone(),
            vendor_code,
            is_mobile: self.is_mobile,
            fps: self.fps,
            fps_545: self.fps_545,
            tier: self.tier,
            confidence_pct: self.confidence_pct,
            is_imputed: self.is_imputed,
        })
    }

    fn from_raw(raw: RawCatalogRow) -> Result<Self> {
        let slug = vendor_from_code(raw.vendor_code).map_err(|e| anyhow!(e))?;
        let vendor =
            Vendor::from_slug(slug).ok_or_else(|| anyhow!("Unknown vendor slug '{slug}'"))?;
        Ok(Self {
            key: raw.key,
            vendor,
            is_mobile: raw.is_mobile,
            fps: raw.fps,
            fps_545: raw.fps_545,
            tier: raw.tier,
            confidence_pct: raw.confidence_pct,
            is_imputed: raw.is_imputed,
        })
    }
}

/// Formats entries into a sorted, minimal-diff TSV string.
pub fn write_tsv(entries: &[CatalogEntry]) -> String {
    let mut sorted = entries.to_vec();
    sorted.sort_by(|a, b| a.key.cmp(&b.key));

    let mut out = String::with_capacity(TSV_HEADER.len() + sorted.len() * 48);
    out.push_str(TSV_HEADER);
    for e in sorted {
        let _ = writeln!(
            out,
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            e.key,
            e.vendor.as_str(),
            u8::from(e.is_mobile),
            e.fps,
            e.fps_545,
            e.tier,
            e.confidence_pct,
            u8::from(e.is_imputed),
        );
    }
    out
}

/// Parses entries from `data/gpus.tsv`.
pub fn parse_tsv(tsv: &str) -> Result<Vec<CatalogEntry>> {
    let raw = parse_tsv_raw(tsv).map_err(|e| anyhow!(e))?;
    raw.into_iter().map(CatalogEntry::from_raw).collect()
}

/// Encodes entries into zlib-compressed `RGPU` v1 binary payload.
pub fn encode_rgpu_deflate(entries: &[CatalogEntry]) -> Result<Vec<u8>> {
    let raw: Vec<RawCatalogRow> = entries
        .iter()
        .map(CatalogEntry::to_raw)
        .collect::<Result<_>>()?;
    encode_rgpu_deflate_raw(&raw).map_err(|e| anyhow!(e))
}

/// Decodes entries from zlib-compressed `RGPU` v1 binary payload.
pub fn decode_rgpu_deflate(bytes: &[u8]) -> Result<Vec<CatalogEntry>> {
    let raw = decode_rgpu_deflate_raw(bytes).map_err(|e| anyhow!(e))?;
    raw.into_iter().map(CatalogEntry::from_raw).collect()
}
