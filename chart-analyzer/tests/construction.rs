//! Every entry point builds each stage once: one decode for a file, none for PCM,
//! one front end with its fine and coarse STFT and one HPSS, and no second `Stft(CN, CHOP)` in
//! the compat extractor. Needs `--features count-construction`; the counters are per thread.
#![cfg(feature = "count-construction")]

use std::f32::consts::TAU;
use std::sync::atomic::AtomicBool;

use chart_analyzer::compat_v1::Extractor;
use chart_analyzer::construction::{Counts, counts, reset};
use chart_analyzer::decode::decode_source_with;
use chart_analyzer::front::{CHOP, CN, HOP, N};
use chart_analyzer::{
    Params, analyze, analyze_bundle, analyze_bundle_with, analyze_bundle_with_prior, analyze_diag,
    analyze_file, analyze_file_bundle, analyze_file_bundle_with, analyze_file_bundle_with_prior,
    analyze_file_diag, analyze_file_with, analyze_file_with_prior, analyze_source,
    analyze_source_bundle, analyze_with, analyze_with_prior, back, front,
};
use fsio::FsIo;
use std::io::Cursor;
use std::path::PathBuf;

const RATE: u32 = 22050;

fn tone(seconds: usize) -> Vec<f32> {
    (0..seconds * RATE as usize)
        .map(|i| 0.3 * (TAU * 440.0 * i as f32 / RATE as f32).sin())
        .collect()
}

fn wav(samples: &[f32]) -> Vec<u8> {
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
        b.extend_from_slice(&((s * 30000.0) as i16).to_le_bytes());
    }
    b
}

/// One front end: the fine and the coarse STFT, one HPSS.
fn one_front(decodes: usize) -> Counts {
    Counts {
        decodes,
        stfts: vec![(N, HOP), (CN, CHOP)],
        hpss: 1,
        fronts: 1,
    }
}

#[test]
fn pcm_is_one_front_and_no_decode() {
    let x = tone(3);
    reset();
    analyze(&x);
    assert_eq!(counts(), one_front(0));
    reset();
    analyze_bundle(&x);
    assert_eq!(counts(), one_front(0));
}

#[test]
fn a_source_is_one_decode_and_one_front() {
    let bytes = wav(&tone(3));
    reset();
    analyze_source(
        Box::new(Cursor::new(bytes)),
        Some("wav"),
        "t",
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(counts(), one_front(1));
}

#[test]
fn a_decode_alone_builds_no_front() {
    let bytes = wav(&tone(1));
    reset();
    decode_source_with(
        Box::new(Cursor::new(bytes)),
        Some("wav"),
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(
        counts(),
        Counts {
            decodes: 1,
            ..Counts::default()
        }
    );
}

#[test]
fn the_compat_extractor_runs_no_second_coarse_stft() {
    reset();
    let mut e = Extractor::new();
    e.push(&tone(3));
    let _ = e.finish();
    assert_eq!(counts(), one_front(0));
}

/// Counts the coarse rows it is given.
#[derive(Default)]
struct CountRows(usize);

impl chart_analyzer::compat_v1::CoarseRowSink for CountRows {
    fn row(&mut self, _: &[f32]) {
        self.0 += 1;
    }
}

#[test]
fn one_front_one_coarse_stft() {
    // With a sink the extractor still builds one front end and its own coarse STFT (counted
    // with the front end's), and the sink gets one row for each frame the front end's own coarse
    // curves have: the sink is fed from that STFT, not from a second one over the samples.
    reset();
    let mut e = Extractor::with_sink(CountRows::default());
    for c in tone(3).chunks(1000) {
        e.push(c);
    }
    let (x, rows) = e.finish();
    assert_eq!(counts(), one_front(0));
    assert_eq!(rows.0, x.front.loud.len());
    assert!(rows.0 > 50);
}

/// An entry point of the library by name, as a closure that runs it.
type Entry<'a> = (&'a str, Box<dyn Fn() + 'a>);

/// Every PCM entry point: 0 decodes, one front end, its two STFTs and one HPSS, nothing else.
#[test]
fn every_pcm_entry_point_makes_one_front_and_no_decode() {
    let x = tone(3);
    let p = Params::default();
    let prior = chart_analyzer::SemanticPrior::default();
    let entries: Vec<Entry<'_>> = vec![
        ("analyze", Box::new(|| drop(analyze(&x)))),
        ("analyze_bundle", Box::new(|| drop(analyze_bundle(&x)))),
        ("analyze_diag", Box::new(|| drop(analyze_diag(&x)))),
        (
            "analyze_with",
            Box::new(|| drop(analyze_with(&x, &p).unwrap())),
        ),
        (
            "analyze_bundle_with",
            Box::new(|| drop(analyze_bundle_with(&x, &p).unwrap())),
        ),
        (
            "analyze_with_prior",
            Box::new(|| drop(analyze_with_prior(&x, Some(&prior), &p).unwrap())),
        ),
        (
            "analyze_bundle_with_prior",
            Box::new(|| drop(analyze_bundle_with_prior(&x, Some(&prior), &p).unwrap())),
        ),
        ("front_with", Box::new(|| drop(front::front_with(&x, &p)))),
        (
            "back_bundle_with (over one front_with)",
            Box::new(|| {
                let f = front::front_with(&x, &p);
                drop(back::back_bundle_with(&f, None, &p));
            }),
        ),
    ];
    for (name, run) in entries {
        reset();
        run();
        assert_eq!(counts(), one_front(0), "{name}");
    }
}

/// A WAV file of the tone, in a folder of its own.
fn wav_file(name: &str, seconds: usize) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("construction_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("tone.wav");
    std::fs::write(&path, wav(&tone(seconds))).unwrap();
    path
}

/// Every file entry point: one decode, one front end and nothing more.
#[test]
fn every_file_entry_point_is_one_decode_and_one_front() {
    let path = wav_file("files", 3);
    let (fsio, no, p) = (FsIo::new(), AtomicBool::new(false), Params::default());
    let prior = chart_analyzer::SemanticPrior::default();
    let entries: Vec<Entry<'_>> = vec![
        (
            "analyze_file",
            Box::new(|| drop(analyze_file(&fsio, &path, &no).unwrap())),
        ),
        (
            "analyze_file_bundle",
            Box::new(|| drop(analyze_file_bundle(&fsio, &path, &no).unwrap())),
        ),
        (
            "analyze_file_with",
            Box::new(|| drop(analyze_file_with(&fsio, &path, &no, &p).unwrap())),
        ),
        (
            "analyze_file_bundle_with",
            Box::new(|| drop(analyze_file_bundle_with(&fsio, &path, &no, &p).unwrap())),
        ),
        (
            "analyze_file_with_prior",
            Box::new(|| {
                drop(analyze_file_with_prior(&fsio, &path, &no, Some(&prior), &p).unwrap())
            }),
        ),
        (
            "analyze_file_bundle_with_prior",
            Box::new(|| {
                drop(analyze_file_bundle_with_prior(&fsio, &path, &no, Some(&prior), &p).unwrap())
            }),
        ),
        (
            "analyze_file_diag",
            Box::new(|| drop(analyze_file_diag(&fsio, &path, &no, &p).unwrap())),
        ),
        (
            "analyze_source_bundle",
            Box::new(|| {
                drop(
                    analyze_source_bundle(
                        Box::new(Cursor::new(std::fs::read(&path).unwrap())),
                        Some("wav"),
                        "t",
                        &no,
                    )
                    .unwrap(),
                )
            }),
        ),
    ];
    for (name, run) in entries {
        reset();
        run();
        assert_eq!(counts(), one_front(1), "{name}");
    }
    std::fs::remove_dir_all(path.parent().unwrap()).ok();
}
