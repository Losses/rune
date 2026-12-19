//! The 285-D Semantic Tone vector of `compat_v1` against the one `origin/master` `5390f6e64`
//! assembled (the V4 path of upstream PR #1072; see `chart-analyzer/tests/data/compat_v1/README.md`),
//! from synthetic samples and a fixed `rune_61`. It needs no model weights, so it runs in every CI.

#[path = "../../chart-analyzer/tests/support/compat_v1_fixtures.rs"]
mod fixtures;

use database::actions::semantic_tone::{Semantic285Stream, assemble_285_from_extract};
use serde_json::Value;

/// Relative L2 error and largest absolute error allowed against the oracle: the `f32` ulp of a
/// tempo near 120 bpm, and what a different CPU's FFT may change.
const REL_L2: f64 = 1e-6;
const MAX_ABS: f64 = 1e-5;

fn golden() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../chart-analyzer/tests/data/compat_v1/golden285_v4.json"
    );
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn vector_285(pcm: &[f32], chunks: &[usize]) -> (Vec<f32>, usize, &'static str) {
    let mut e = Semantic285Stream::new();
    let (mut at, mut k) = (0, 0);
    while at < pcm.len() {
        let end = (at + chunks[k % chunks.len()]).min(pcm.len());
        e.push(&pcm[at..end]);
        at = end;
        k += 1;
    }
    let (x, streamed) = e.finish();
    let out = assemble_285_from_extract(&fixtures::rune_61(), &streamed, &x);
    (
        out.vector.to_vec(),
        out.estimated_key_index,
        out.estimated_mode,
    )
}

#[test]
fn the_285_d_vector_matches_the_5390f6e64_oracle() {
    let g = golden();
    for clip in fixtures::clips() {
        let want = &g["clips"][clip.name];
        let want_v: Vec<f64> = want["vector"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect();
        assert_eq!(want_v.len(), 285);
        for (label, chunks) in [
            ("whole", vec![clip.pcm.len()]),
            ("chunked", fixtures::CHUNKS.to_vec()),
        ] {
            let (got, key, mode) = vector_285(&clip.pcm, &chunks);
            assert_eq!(got.len(), 285);
            let (mut diff2, mut ref2, mut max_abs) = (0.0f64, 0.0f64, 0.0f64);
            for (g, w) in got.iter().zip(&want_v) {
                let d = f64::from(*g) - w;
                diff2 += d * d;
                ref2 += w * w;
                max_abs = max_abs.max(d.abs());
            }
            let rel = (diff2 / ref2.max(1e-30)).sqrt();
            assert!(
                rel <= REL_L2 && max_abs <= MAX_ABS,
                "{} ({label}): relative L2 {rel:e}, max abs {max_abs:e}",
                clip.name
            );
            assert_eq!(key as u64, want["estimated_key_index"].as_u64().unwrap());
            assert_eq!(mode, want["estimated_mode"].as_str().unwrap());
        }
    }
}
