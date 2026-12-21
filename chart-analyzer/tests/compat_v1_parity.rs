//! `compat_v1` against the oracle recorded from `origin/master` `2527a29d3` (see
//! `tests/data/compat_v1/README.md`): the legacy `Front` curves, the full-length onset strength,
//! the padded coarse spectrum and the rounded tempo, bpm, pulse and feel, for four kinds of clip
//! and for awkward push sizes. Nothing here reads model weights.

#[path = "support/compat_v1_fixtures.rs"]
mod fixtures;

use chart_analyzer::compat_v1::{CollectRows, Extractor, SemanticToneExtract};
use chart_analyzer::front::front_with;
use chart_analyzer::front::{CHOP, CN, Stft, hz_bin};
use chart_analyzer::{Params, analyze, analyze_with};
use serde_json::Value;

/// The oracle was recorded on aarch64 with a release build. There every `f64` must match to
/// `1e-12` and the coarse spectrum bit for bit. On other CPUs (x86_64 rounds the FFT and `libm`
/// differently) and in debug builds the `f32`-derived curves differ in the last bits, so they are
/// held to `REL` / `ABS` instead, and the tempo to `TEMPO_ABS`: still tight enough to catch a
/// changed formula or a shifted bin.
const STRICT: bool = cfg!(all(target_arch = "aarch64", not(debug_assertions)));
const TOL: f64 = 1e-12;
const REL: f64 = 1e-5;
const ABS: f64 = 1e-6;
const TEMPO_ABS: f64 = 0.01;
/// Relative error allowed in a row's coarse-spectrum energy.
const ROW_REL: f64 = if STRICT { 1e-9 } else { 1e-6 };

struct Golden {
    json: Value,
    bin: Vec<f64>,
}

fn golden() -> Golden {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/compat_v1");
    let json =
        serde_json::from_str(&std::fs::read_to_string(format!("{dir}/golden.json")).unwrap())
            .unwrap();
    let bytes = std::fs::read(format!("{dir}/golden.bin")).unwrap();
    let bin = bytes
        .as_chunks::<8>()
        .0
        .iter()
        .map(|b| f64::from_le_bytes(*b))
        .collect();
    Golden { json, bin }
}

impl Golden {
    fn clip(&self, name: &str) -> &Value {
        self.json["clips"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .unwrap_or_else(|| panic!("no clip {name} in the oracle"))
    }

    fn field(&self, clip: &Value, name: &str) -> &[f64] {
        let at = &clip["fields"][name];
        let (start, len) = (
            at[0].as_u64().unwrap() as usize,
            at[1].as_u64().unwrap() as usize,
        );
        &self.bin[start..start + len]
    }
}

/// The extract and the coarse rows the front end handed to the collecting sink (the independent
/// baseline: the whole spectrum held, as `coarse_mag` was).
fn extract_rows(pcm: &[f32], chunks: Option<&[usize]>) -> (SemanticToneExtract, Vec<Vec<f32>>) {
    let mut e = Extractor::with_sink(CollectRows::default());
    match chunks {
        None => e.push(pcm),
        Some(sizes) => {
            let (mut at, mut k) = (0, 0);
            while at < pcm.len() {
                let end = (at + sizes[k % sizes.len()]).min(pcm.len());
                e.push(&pcm[at..end]);
                at = end;
                k += 1;
            }
        }
    }
    let (x, sink) = e.finish();
    (x, sink.rows)
}

fn extract(pcm: &[f32], chunks: Option<&[usize]>) -> SemanticToneExtract {
    extract_rows(pcm, chunks).0
}

fn close(what: &str, got: &[f64], want: &[f64]) {
    assert_eq!(got.len(), want.len(), "{what}: length");
    for (i, (g, w)) in got.iter().zip(want).enumerate() {
        let d = (g - w).abs();
        let ok = if STRICT {
            d <= TOL
        } else {
            d <= ABS || d <= REL * w.abs()
        };
        assert!(ok, "{what}[{i}]: got {g:e}, oracle {w:e}, difference {d:e}");
    }
}

fn flat<const K: usize>(rows: &[[f64; K]]) -> Vec<f64> {
    rows.iter().flatten().copied().collect()
}

fn check(name: &str, x: &SemanticToneExtract, coarse: &[Vec<f32>], g: &Golden) {
    let c = g.clip(name);
    let f = &x.front;
    assert_eq!(
        f.samples as u64,
        c["front_samples"].as_u64().unwrap(),
        "{name}: samples"
    );
    assert_eq!(
        f.flux.len() as u64,
        c["nf"].as_u64().unwrap(),
        "{name}: fine frames"
    );
    assert_eq!(
        f.loud.len() as u64,
        c["nc"].as_u64().unwrap(),
        "{name}: coarse frames"
    );
    for (field, got) in [
        ("raw_low", &f.raw_low),
        ("raw_mid", &f.raw_mid),
        ("raw_high", &f.raw_high),
        ("raw_harmonic", &f.raw_harmonic),
        ("band_low", &f.band_low),
        ("band_mid", &f.band_mid),
        ("band_high", &f.band_high),
        ("flux", &f.flux),
        ("loud", &f.loud),
        ("cent", &f.cent),
        ("energy_p", &f.energy_p),
        ("energy_h", &f.energy_h),
        ("share_low", &f.share_low),
        ("share_mid", &f.share_mid),
        ("share_high", &f.share_high),
        ("onset_strength", &x.onset_strength),
    ] {
        close(&format!("{name}.{field}"), got, g.field(c, field));
    }
    close(
        &format!("{name}.chroma"),
        &flat(&f.chroma),
        g.field(c, "chroma"),
    );
    close(
        &format!("{name}.timbre"),
        &flat(&f.timbre),
        g.field(c, "timbre"),
    );

    for (what, got, key) in [
        ("bpm", x.bpm, "bpm"),
        ("bpm_confidence", x.bpm_confidence, "bpm_confidence"),
        ("feel_hz", x.feel_hz, "feel_hz"),
    ] {
        let want = c[key].as_f64().unwrap();
        let tol = if STRICT { TOL } else { TEMPO_ABS };
        assert!(
            (got - want).abs() <= tol,
            "{name}.{what}: got {got}, oracle {want}"
        );
    }
    // The 2-argument `back::onset_strength` is the same frozen curve.
    assert_eq!(
        chart_analyzer::back::onset_strength(f, f.flux.len()),
        x.onset_strength,
        "{name}: back::onset_strength(f, nf)"
    );

    // The padded coarse spectrum, `Stft::finish` row included.
    assert_eq!(
        coarse.len() as u64,
        c["coarse_rows"].as_u64().unwrap(),
        "{name}: coarse rows"
    );
    assert!(
        coarse
            .iter()
            .all(|r| r.len() as u64 == c["coarse_cols"].as_u64().unwrap())
    );
    let sums = fixtures::row_sumsq(coarse);
    let want = g.field(c, "coarse_row_sumsq");
    for (i, (s, w)) in sums.iter().zip(want).enumerate() {
        assert!(
            (s - w).abs() <= ROW_REL * w.abs().max(1.0),
            "{name}: coarse row {i} energy {s} vs {w}"
        );
    }
    let hash = format!("{:016x}", fixtures::fnv_rows(coarse));
    if STRICT {
        // The machine and profile of the oracle (a release build): every `f32` of the spectrum is
        // the same bit for bit. A debug build of one clip differs in the last bit of some `f32`s
        // (its rows still hold to the energy check above), so the bits are pinned in release.
        assert_eq!(
            hash,
            c["coarse_fnv"].as_str().unwrap(),
            "{name}: coarse spectrum bits"
        );
    }
}

/// The bin regions whose energy `REGION_PINS` holds: below 300 Hz, 300 Hz to 3 kHz and above (the
/// coarse spectrum's bins are `SR / CN` = 5.4 Hz wide).
const REGIONS: [std::ops::Range<usize>; 3] = [0..56, 56..557, 557..CN / 2 + 1];

/// The energy of a clip's coarse spectrum in each of `REGIONS`, over all its rows.
fn region_energy(rows: &[Vec<f32>]) -> [f64; 3] {
    let mut out = [0.0; 3];
    for row in rows {
        for (o, r) in out.iter_mut().zip(&REGIONS) {
            *o += row[r.clone()]
                .iter()
                .map(|&v| f64::from(v).powi(2))
                .sum::<f64>();
        }
    }
    out
}

/// The coarse spectrum's energy per region of every clip, from the run that made the oracle
/// (the energy per row is in the oracle, the energy per region is not).
const REGION_PINS: &[(&str, [f64; 3])] = &[
    (
        "a_drums_harmony_120",
        [8.870307570286718, 4.584538484232225, 0.10953074995650185],
    ),
    (
        "b_soft_piano_60_slow_grid",
        [12.137601398035057, 5.990648458238909, 0.10149431648373315],
    ),
    (
        "c_800_frames",
        [5.059863664757534, 2.5937451620977763, 0.06129887544406202],
    ),
    (
        "c_801_frames",
        [5.0598636872782725, 2.5937451374157976, 0.06129887873848221],
    ),
];

/// The rows of `x` against a fresh `Stft` of the same samples (the pinned public API), bin by
/// bin: the same frames with the same value in every bin, so that a swapped or shifted bin cannot
/// pass on its row energy alone. The energy of three frequency regions is pinned too, to a
/// relative `ROW_REL`, where the oracle's bit hash does not run (other CPUs, debug builds).
fn rows_keep_their_bins(name: &str, pcm: &[f32], coarse: &[Vec<f32>]) {
    let mut rows: Vec<Vec<f32>> = vec![];
    let mut stft = Stft::new(CN, CHOP);
    stft.push(pcm, &mut |r| rows.push(r.to_vec()));
    stft.finish(&mut |r| rows.push(r.to_vec()));
    assert_eq!(rows.len(), coarse.len(), "{name}: rows");
    for (i, (a, b)) in rows.iter().zip(coarse).enumerate() {
        assert_eq!(a.len(), b.len(), "{name}: row {i} width");
        let top = a.iter().copied().fold(0.0f32, f32::max);
        for (k, (&va, &vb)) in a.iter().zip(b).enumerate() {
            assert!(
                (va - vb).abs() <= 1e-5 * top.max(1e-3),
                "{name}: row {i}, bin {k}: {vb} against the spectrum's own {va}"
            );
        }
    }
    let got = region_energy(coarse);
    if std::env::var_os("PRINT_REGION_PINS").is_some() {
        eprintln!("PIN (\"{name}\", {got:?}),");
        return;
    }
    let (_, want) = REGION_PINS
        .iter()
        .find(|(n, _)| *n == name)
        .unwrap_or_else(|| panic!("{name}: no region pin"));
    for (r, (g, w)) in got.iter().zip(want).enumerate() {
        assert!(
            (g - w).abs() <= ROW_REL * w.abs().max(1.0),
            "{name}: region {r} holds {g}, pinned {w}"
        );
    }
}

#[test]
fn every_clip_matches_the_oracle() {
    let g = golden();
    for clip in fixtures::clips() {
        let (x, coarse) = extract_rows(&clip.pcm, None);
        check(clip.name, &x, &coarse, &g);
        rows_keep_their_bins(clip.name, &clip.pcm, &coarse);
    }
}

/// The modern defaults are free to leave `Params::v1_frozen()` (the four front-end knobs may
/// move), and the compat path does not follow. The thawed defaults
/// change the modern front end and chart, and the compat output stays the oracle's, bit for bit
/// as the frozen front end gives it.
#[test]
fn thawed_modern_defaults_do_not_reach_compat_v1() {
    let g = golden();
    // The four front-end knobs, each moved to another value.
    let mut thawed = Params::v1_frozen();
    thawed.compression = 500.0;
    thawed.raw_mid.lag = 3;
    thawed.raw_harmonic.lag = 3;
    thawed.chroma_compression = 200.0;
    assert_ne!(thawed, Params::v1_frozen());

    let mut chart_moved = false;
    for clip in fixtures::clips() {
        let (x, coarse) = extract_rows(&clip.pcm, None);
        // The compat output is the oracle's...
        check(clip.name, &x, &coarse, &g);
        // ...and is the `v1_frozen` front end, not the thawed one.
        let frozen = front_with(&clip.pcm, &Params::v1_frozen());
        let modern = front_with(&clip.pcm, &thawed);
        assert_eq!(x.front.raw_mid, frozen.raw_mid, "{}: raw_mid", clip.name);
        assert_eq!(x.front.raw_harmonic, frozen.raw_harmonic, "{}", clip.name);
        assert_eq!(x.front.flux, frozen.flux, "{}: flux", clip.name);
        assert_eq!(x.front.chroma, frozen.chroma, "{}: chroma", clip.name);
        // The modern front end does follow the thawed values, in every one of the four.
        assert_ne!(modern.raw_mid, frozen.raw_mid, "{}: raw_mid", clip.name);
        assert_ne!(modern.raw_harmonic, frozen.raw_harmonic, "{}", clip.name);
        assert_ne!(modern.flux, frozen.flux, "{}: flux", clip.name);
        assert_ne!(modern.chroma, frozen.chroma, "{}: chroma", clip.name);
        // And the compat output does not move when the thawed analysis has run before it.
        let _ = analyze_with(&clip.pcm, &thawed).unwrap();
        let (again, again_rows) = extract_rows(&clip.pcm, None);
        check(clip.name, &again, &again_rows, &g);
        assert_eq!(again.onset_strength, x.onset_strength);
        chart_moved |= analyze_with(&clip.pcm, &thawed).unwrap()
            != analyze_with(&clip.pcm, &Params::v1_frozen()).unwrap();
    }
    assert!(chart_moved, "the thawed values change some modern chart");
}

#[test]
fn awkward_push_sizes_match_the_oracle() {
    let g = golden();
    for clip in fixtures::clips() {
        let (x, coarse) = extract_rows(&clip.pcm, Some(&fixtures::CHUNKS));
        check(clip.name, &x, &coarse, &g);
    }
    // Chunks of one sample and of one sample more than a hop.
    let a = fixtures::clips().remove(0);
    for sizes in [[1usize, 1, 1, 7], [221, 221, 221, 221]] {
        let pcm = &a.pcm[..60_000];
        let (whole, whole_rows) = extract_rows(pcm, None);
        let (chunked, chunked_rows) = extract_rows(pcm, Some(&sizes));
        assert_eq!(whole_rows, chunked_rows);
        close(
            "onset strength",
            &chunked.onset_strength,
            &whole.onset_strength,
        );
    }
}

#[test]
fn the_tempo_window_decides_the_early_return() {
    let g = golden();
    // The window is the oracle's own, not the modern analysis' (which may be tuned).
    let window = g.json["tempo_window"].as_u64().unwrap() as usize;
    assert_eq!(window, 801);
    let clips = fixtures::clips();
    let short = clips.iter().find(|c| c.name == "c_800_frames").unwrap();
    let edge = clips.iter().find(|c| c.name == "c_801_frames").unwrap();
    let (s, e) = (extract(&short.pcm, None), extract(&edge.pcm, None));
    assert_eq!(s.front.flux.len(), window - 1);
    assert_eq!(e.front.flux.len(), window);
    // One frame short: no tempo, no pulse, no feel (`nf < tempo_window()`, 8 s). At the window: a
    // tempo.
    assert_eq!((s.bpm, s.bpm_confidence, s.feel_hz), (0.0, 0.0, 0.0));
    assert!(e.bpm > 100.0 && e.bpm_confidence > 0.0 && e.feel_hz > 0.0);
}

#[test]
fn the_slow_grid_does_not_reach_compat_v1() {
    // The soft piano at 60 bpm: the modern analysis (C3, drum weight 0) reads 60, the frozen one
    // the double, as `2527a29d3` did. If the modern tempo changes, this half may change with it;
    // the oracle half may not.
    let g = golden();
    let clip = fixtures::clips().remove(1);
    let x = extract(&clip.pcm, None);
    let c = g.clip(clip.name);
    assert_eq!(x.bpm, c["bpm"].as_f64().unwrap());
    assert!(x.bpm > 115.0, "compat bpm {}", x.bpm);
    let modern = analyze(&clip.pcm);
    assert!(
        (modern.tempo.bpm - 60.3).abs() < 2.0,
        "modern bpm {} should be the slow grid's",
        modern.tempo.bpm
    );
}

#[test]
fn the_pinned_public_api_taps_the_coarse_spectrum() {
    // `Stft`, `CN`, `CHOP` and `hz_bin` are public API the Semantic Tone feature bank uses.
    let clip = fixtures::clips().remove(0);
    let pcm = &clip.pcm[..50_000];
    let mut rows: Vec<Vec<f32>> = vec![];
    let mut stft = Stft::new(CN, CHOP);
    stft.push(pcm, &mut |r| rows.push(r.to_vec()));
    stft.finish(&mut |r| rows.push(r.to_vec()));
    assert_eq!(rows, extract_rows(pcm, None).1);
    assert_eq!(rows[0].len(), CN / 2 + 1);
    assert_eq!(
        (hz_bin(160.0, CN), hz_bin(4000.0, CN), hz_bin(5000.0, CN)),
        (30, 743, 929)
    );
}
