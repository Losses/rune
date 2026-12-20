//! The scan path builds each stage once: `decode_and_predict_285` decodes the file
//! once, makes one front end (its fine and coarse STFT and one HPSS, so no second `Stft(CN, CHOP)`
//! for the coarse spectrum), and a two-pass use (the chart analysis and then the scan, the shape of
//! the off-by-default Tier 2 helper) is two of each and nothing more.
//!
//! Needs `--features count-construction`. The scan needs the model: the embedded one, or the weights
//! file named by `SEMANTIC_TONE_MODEL_FILE` where the checkout has only the Git LFS pointer. With
//! neither the test says so and passes without checking (the chart analyzer's own
//! `tests/construction.rs` covers the front end and the extractor then).
#![cfg(feature = "count-construction")]

use std::f32::consts::TAU;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use chart_analyzer::construction::{counts, reset};
use chart_analyzer::front::{CHOP, CN, HOP, N};
use database::actions::semantic_tone::decode_and_predict_285;
use fsio::FsIo;
use semantic_tone::SemanticToneStudentModel;

const RATE: u32 = 22_050;

fn wav_file(name: &str) -> PathBuf {
    let samples: Vec<i16> = (0..4 * RATE as usize)
        .map(|i| (0.3 * (TAU * 440.0 * i as f32 / RATE as f32).sin() * 30_000.0) as i16)
        .collect();
    let data = samples.len() as u32 * 2;
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&RATE.to_le_bytes());
    b.extend_from_slice(&(RATE * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        b.extend_from_slice(&s.to_le_bytes());
    }
    let dir = std::env::temp_dir().join(format!("db_construction_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("tone.wav");
    std::fs::write(&path, b).unwrap();
    path
}

#[test]
fn the_scan_decodes_once_and_makes_one_front_and_a_chart_then_a_scan_is_two_of_each() {
    // The embedded model, or (where the checkout has the Git LFS pointer) the weights file named by
    // `SEMANTIC_TONE_MODEL_FILE`; with neither the test says so and passes without checking.
    let loaded;
    let model = match semantic_tone::default_model() {
        Ok(m) => m,
        Err(_) => match std::env::var("SEMANTIC_TONE_MODEL_FILE") {
            Ok(file) => {
                let bytes = std::fs::read(file).expect("SEMANTIC_TONE_MODEL_FILE is unreadable");
                loaded = SemanticToneStudentModel::load_from_bytes(&bytes, None)
                    .expect("SEMANTIC_TONE_MODEL_FILE is not a model");
                &loaded
            }
            Err(_) => {
                eprintln!("skipped: no embedded model and no SEMANTIC_TONE_MODEL_FILE");
                return;
            }
        },
    };
    let path = wav_file("scan");
    let fsio = FsIo::new();
    let rune_61 = [0.0f32; 61];

    reset();
    decode_and_predict_285(&fsio, &path, &rune_61, model).unwrap();
    let scan = counts();
    assert_eq!(scan.decodes, 1);
    assert_eq!(scan.fronts, 1);
    assert_eq!(scan.hpss, 1);
    // The front end's own two: no second `Stft(CN, CHOP)` for the coarse spectrum.
    assert_eq!(scan.stfts, vec![(N, HOP), (CN, CHOP)]);

    reset();
    chart_analyzer::analyze_file(&fsio, &path, &AtomicBool::new(false)).unwrap();
    decode_and_predict_285(&fsio, &path, &rune_61, model).unwrap();
    let both = counts();
    assert_eq!((both.decodes, both.fronts, both.hpss), (2, 2, 2));
    assert_eq!(both.stfts, vec![(N, HOP), (CN, CHOP), (N, HOP), (CN, CHOP)]);
    std::fs::remove_dir_all(path.parent().unwrap()).ok();
}
