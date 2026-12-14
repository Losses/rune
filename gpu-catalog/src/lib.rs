//! Lightweight zero-GPU-overhead runtime GPU benchmark catalog & matcher.

pub mod format;
pub mod lookup;
pub mod normalize;
mod rgpu_codec;

pub use format::{
    CatalogEntry, GpuQuirks, decode_rgpu_deflate, encode_rgpu_deflate, parse_tsv, write_tsv,
};
pub use lookup::{
    AdapterHint, GpuCatalog, LookupMatchKind, LookupResult, get_gpu_version, levenshtein_distance,
    tokenize_for_levenshtein,
};
pub use normalize::{Vendor, is_generic_unidentifiable, is_non_gpu_device, normalize_gpu_name};
