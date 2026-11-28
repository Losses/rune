//! Build script compiling `data/gpus.tsv` into deflate-compressed `RGPU` v1 binary (`$OUT_DIR/catalog.rgpu.zlib`).

use std::env;
use std::fs;
use std::path::Path;

#[path = "src/rgpu_codec.rs"]
mod rgpu_codec;

use rgpu_codec::{encode_rgpu_deflate_raw, parse_tsv_raw};

fn main() {
    let manifest_dir = env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let tsv_path = Path::new(&manifest_dir).join("data/gpus.tsv");
    println!("cargo:rerun-if-changed={}", tsv_path.display());

    let tsv = fs::read_to_string(&tsv_path).unwrap_or_else(|_| rgpu_codec::TSV_HEADER.to_owned());
    let rows = parse_tsv_raw(&tsv).expect("valid gpu-catalog/data/gpus.tsv");
    let compressed = encode_rgpu_deflate_raw(&rows).expect("encode RGPU v1");

    let out_dir = env::var_os("OUT_DIR").expect("OUT_DIR set by cargo");
    let dest = Path::new(&out_dir).join("catalog.rgpu.zlib");
    fs::write(&dest, compressed).expect("write catalog.rgpu.zlib");
}
