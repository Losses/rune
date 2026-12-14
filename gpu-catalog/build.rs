//! Build script compiling `data/gpus.tsv` into deflate-compressed `RGPU` v2 binary
//! (`$OUT_DIR/catalog.rgpu.zlib`) and `data/pci_ids.tsv` into deflate-compressed `RPCI` v1 binary
//! (`$OUT_DIR/pci_ids.rgpu.zlib`).

use std::env;
use std::fs;
use std::path::Path;

#[path = "src/rgpu_codec.rs"]
mod rgpu_codec;

#[path = "src/pci_codec.rs"]
mod pci_codec;

use pci_codec::{PCI_TSV_HEADER, encode_rpci_deflate_raw, parse_pci_tsv_raw};
use rgpu_codec::{encode_rgpu_deflate_raw, parse_tsv_raw};

fn main() {
    let manifest_dir = env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let manifest_path = Path::new(&manifest_dir);
    let tsv_path = manifest_path.join("data/gpus.tsv");
    let pci_tsv_path = manifest_path.join("data/pci_ids.tsv");
    println!("cargo:rerun-if-changed={}", tsv_path.display());
    println!("cargo:rerun-if-changed={}", pci_tsv_path.display());

    let tsv = fs::read_to_string(&tsv_path).unwrap_or_else(|_| rgpu_codec::TSV_HEADER.to_owned());
    let rows = parse_tsv_raw(&tsv).expect("valid gpu-catalog/data/gpus.tsv");
    let compressed = encode_rgpu_deflate_raw(&rows).expect("encode RGPU v2");

    let pci_tsv = fs::read_to_string(&pci_tsv_path).unwrap_or_else(|_| PCI_TSV_HEADER.to_owned());
    let pci_rows = parse_pci_tsv_raw(&pci_tsv).expect("valid gpu-catalog/data/pci_ids.tsv");
    let pci_compressed = encode_rpci_deflate_raw(&pci_rows, &rows).expect("encode RPCI v1");

    let out_dir = env::var_os("OUT_DIR").expect("OUT_DIR set by cargo");
    let out_path = Path::new(&out_dir);
    fs::write(out_path.join("catalog.rgpu.zlib"), compressed).expect("write catalog.rgpu.zlib");
    fs::write(out_path.join("pci_ids.rgpu.zlib"), pci_compressed).expect("write pci_ids.rgpu.zlib");
}
