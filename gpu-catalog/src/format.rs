//! Public TSV and compressed `RGPU` v2 serialization helpers for GPU catalogs.

use std::fmt::Write;
use std::ops::{BitAnd, BitOr, BitOrAssign};

use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};

use crate::normalize::Vendor;
use crate::rgpu_codec::{
    RawCatalogRow, TSV_HEADER, decode_rgpu_deflate_raw, encode_rgpu_deflate_raw, parse_tsv_raw,
    vendor_from_code, vendor_to_code,
};

/// Compact Chromium-derived driver quirk bitflags attached to GPU catalog entries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(transparent)]
pub struct GpuQuirks(u16);

impl GpuQuirks {
    /// No known driver quirks.
    pub const NONE: Self = Self(0);
    /// MSAA rendering is slow or produces artifacts (e.g. Chromium `msaa_is_slow`).
    pub const MSAA_IS_SLOW: Self = Self(1 << 0);
    /// Shader/program disk cache is unreliable or crash-prone (e.g. Chromium `disable_program_disk_cache`).
    pub const NO_SHADER_DISK_CACHE: Self = Self(1 << 1);
    /// GPU timer/timestamp queries are broken (e.g. Chromium `disable_timestamp_queries`).
    pub const NO_GPU_TIMER_QUERY: Self = Self(1 << 2);
    /// Vulkan driver is known to be unreliable or blocklisted for this hardware.
    pub const VULKAN_UNRELIABLE: Self = Self(1 << 3);
    /// WebGPU or hardware GPU acceleration is blocklisted for this hardware.
    pub const WEBGPU_BLOCKLISTED: Self = Self(1 << 4);

    const ALL_KNOWN_MASK: u16 = Self::MSAA_IS_SLOW.0
        | Self::NO_SHADER_DISK_CACHE.0
        | Self::NO_GPU_TIMER_QUERY.0
        | Self::VULKAN_UNRELIABLE.0
        | Self::WEBGPU_BLOCKLISTED.0;

    /// Creates a [`GpuQuirks`] mask from raw `u16` bits, masking off unknown bits.
    #[inline]
    pub const fn from_bits_truncate(bits: u16) -> Self {
        Self(bits & Self::ALL_KNOWN_MASK)
    }

    /// Returns the raw `u16` bitmask.
    #[inline]
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// Returns `true` if no quirk bits are set.
    #[inline]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Returns `true` if all bits in `other` are set in `self`.
    #[inline]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Sets all bits from `other` into `self`.
    #[inline]
    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    /// Returns the bitwise union of `self` and `other`.
    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl BitOr for GpuQuirks {
    type Output = Self;

    #[inline]
    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for GpuQuirks {
    #[inline]
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl BitAnd for GpuQuirks {
    type Output = Self;

    #[inline]
    fn bitand(self, rhs: Self) -> Self::Output {
        Self(self.0 & rhs.0)
    }
}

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
    pub quirks: GpuQuirks,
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
            quirks: self.quirks.bits(),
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
            quirks: GpuQuirks::from_bits_truncate(raw.quirks),
        })
    }
}

/// Formats entries into a sorted, minimal-diff TSV string.
pub fn write_tsv(entries: &[CatalogEntry]) -> String {
    let mut sorted = entries.to_vec();
    sorted.sort_by(|a, b| a.key.cmp(&b.key));

    let mut out = String::with_capacity(TSV_HEADER.len() + sorted.len() * 52);
    out.push_str(TSV_HEADER);
    for e in sorted {
        let _ = writeln!(
            out,
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            e.key,
            e.vendor.as_str(),
            u8::from(e.is_mobile),
            e.fps,
            e.fps_545,
            e.tier,
            e.confidence_pct,
            u8::from(e.is_imputed),
            e.quirks.bits(),
        );
    }
    out
}

/// Parses entries from `data/gpus.tsv`.
pub fn parse_tsv(tsv: &str) -> Result<Vec<CatalogEntry>> {
    let raw = parse_tsv_raw(tsv).map_err(|e| anyhow!(e))?;
    raw.into_iter().map(CatalogEntry::from_raw).collect()
}

/// Encodes entries into zlib-compressed `RGPU` v2 binary payload.
pub fn encode_rgpu_deflate(entries: &[CatalogEntry]) -> Result<Vec<u8>> {
    let raw: Vec<RawCatalogRow> = entries
        .iter()
        .map(CatalogEntry::to_raw)
        .collect::<Result<_>>()?;
    encode_rgpu_deflate_raw(&raw).map_err(|e| anyhow!(e))
}

/// Decodes entries from zlib-compressed `RGPU` binary payload (v1 or v2).
pub fn decode_rgpu_deflate(bytes: &[u8]) -> Result<Vec<CatalogEntry>> {
    let raw = decode_rgpu_deflate_raw(bytes).map_err(|e| anyhow!(e))?;
    raw.into_iter().map(CatalogEntry::from_raw).collect()
}
