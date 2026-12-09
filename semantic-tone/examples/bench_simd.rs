//! Native `--release` benchmark comparing Scalar vs Rune's `fearless_simd = "1.2.0"`
//! across MLP inference (`285-D` & `187-D`), `10,000` & `100,000`-track `64-D` k-NN scans,
//! and `512 -> 4096` BatchTopK SAE encoding & concept steering.

use std::env;
use std::fs;
use std::hint::black_box;
use std::path::PathBuf;
use std::process::exit;
use std::time::Instant;

use semantic_tone::{BatchTopKSae, CalibratedKnn, SemanticToneStudentModel, SimdKernels};

fn max_abs_diff(a: &[f32], b: &[f32]) -> f32 {
    a.iter()
        .zip(b.iter())
        .map(|(x, y)| (x - y).abs())
        .fold(0.0_f32, f32::max)
}

fn bench_us<F: FnMut()>(warmup: usize, iters: usize, mut f: F) -> f64 {
    for _ in 0..warmup {
        f();
    }
    let t0 = Instant::now();
    for _ in 0..iters {
        f();
    }
    (t0.elapsed().as_secs_f64() * 1e6) / (iters as f64)
}

fn make_knn(n_tracks: usize, dim: usize) -> (CalibratedKnn, Vec<f32>) {
    let mut items = Vec::with_capacity(n_tracks);
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut next_f32 = || -> f32 {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        let bits = ((state >> 40) as f32) / ((1u32 << 24) as f32);
        bits * 2.0 - 1.0
    };
    for id in 1..=(n_tracks as u32) {
        let mut v = Vec::with_capacity(dim);
        for _ in 0..dim {
            v.push(next_f32());
        }
        items.push((id, v));
    }
    let mut query = Vec::with_capacity(dim);
    for _ in 0..dim {
        query.push(next_f32());
    }
    (CalibratedKnn::new(items), query)
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let mut out_path: Option<PathBuf> = None;
    let mut model_285_path = PathBuf::from("semantic-tone/weights/semantic_tone_285d_fp16.bin");
    let mut model_187_path =
        PathBuf::from("release/semantic-tone-v0.1.0/semantic_tone_v4_187d.bin");
    let mut sae_path =
        PathBuf::from("release/semantic-tone-v0.1.0/semantic_tone_sae_htsat_fp16.safetensors");
    let mut dsp_per_track_ms: f64 = 3898.7;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--out" if i + 1 < args.len() => {
                out_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--model-285" if i + 1 < args.len() => {
                model_285_path = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            "--model-187" if i + 1 < args.len() => {
                model_187_path = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            "--sae" if i + 1 < args.len() => {
                sae_path = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            "--dsp-ms" if i + 1 < args.len() => {
                dsp_per_track_ms = args[i + 1].parse().unwrap_or(3898.7);
                i += 2;
            }
            _ => i += 1,
        }
    }

    let simd = SimdKernels::new();
    let scalar = SimdKernels::scalar();
    let backend = simd.backend_name();

    // (a) Single-track MLP 285-D & 187-D
    let m285 = SemanticToneStudentModel::load_from_file(&model_285_path, false)
        .unwrap_or_else(|e| panic!("Failed to load {}: {e}", model_285_path.display()));
    let x285: Vec<f32> = (0..m285.input_dim)
        .map(|k| ((k as f32) * 0.11).sin())
        .collect();
    let p285_sc = m285.predict_with_kernels(&x285, &scalar).expect("285 sc");
    let p285_si = m285.predict_with_kernels(&x285, &simd).expect("285 si");
    let diff_285 = max_abs_diff(&p285_sc.embedding, &p285_si.embedding)
        .max(max_abs_diff(&p285_sc.channel_probs, &p285_si.channel_probs));
    assert!(
        diff_285 < 1e-5,
        "285-D scalar vs fearless_simd diff {diff_285} >= 1e-5"
    );
    let m285_sc_us = bench_us(50, 2000, || {
        let r = m285
            .predict_with_kernels(black_box(&x285), &scalar)
            .unwrap();
        black_box(r.embedding[0]);
    });
    let m285_si_us = bench_us(50, 2000, || {
        let r = m285.predict_with_kernels(black_box(&x285), &simd).unwrap();
        black_box(r.embedding[0]);
    });

    let m187 = SemanticToneStudentModel::load_from_file(&model_187_path, false)
        .unwrap_or_else(|e| panic!("Failed to load {}: {e}", model_187_path.display()));
    let x187: Vec<f32> = (0..m187.input_dim)
        .map(|k| ((k as f32) * 0.17).cos())
        .collect();
    let p187_sc = m187.predict_with_kernels(&x187, &scalar).expect("187 sc");
    let p187_si = m187.predict_with_kernels(&x187, &simd).expect("187 si");
    let diff_187 = max_abs_diff(&p187_sc.embedding, &p187_si.embedding)
        .max(max_abs_diff(&p187_sc.channel_probs, &p187_si.channel_probs));
    assert!(
        diff_187 < 1e-5,
        "187-D scalar vs fearless_simd diff {diff_187} >= 1e-5"
    );
    let m187_sc_us = bench_us(50, 2000, || {
        let r = m187
            .predict_with_kernels(black_box(&x187), &scalar)
            .unwrap();
        black_box(r.embedding[0]);
    });
    let m187_si_us = bench_us(50, 2000, || {
        let r = m187.predict_with_kernels(black_box(&x187), &simd).unwrap();
        black_box(r.embedding[0]);
    });

    // (b) 10,000-track & 100,000-track 64-D k-NN recommendation scan
    let (knn_10k, q64) = make_knn(10_000, 64);
    let r10_sc = knn_10k.nearest_with_kernels(&q64, 10, &scalar);
    let r10_si = knn_10k.nearest_with_kernels(&q64, 10, &simd);
    let diff_10k = r10_sc
        .iter()
        .zip(r10_si.iter())
        .map(|(a, b)| (a.1 - b.1).abs())
        .fold(0.0_f32, f32::max);
    assert!(
        diff_10k < 1e-5,
        "10k k-NN scalar vs fearless_simd diff {diff_10k} >= 1e-5"
    );
    let knn10k_sc_us = bench_us(5, 80, || {
        let r = knn_10k.nearest_with_kernels(black_box(&q64), 10, &scalar);
        black_box(r[0].0);
    });
    let knn10k_si_us = bench_us(5, 80, || {
        let r = knn_10k.nearest_with_kernels(black_box(&q64), 10, &simd);
        black_box(r[0].0);
    });

    let (knn_100k, q64_100k) = make_knn(100_000, 64);
    let r100_sc = knn_100k.nearest_with_kernels(&q64_100k, 10, &scalar);
    let r100_si = knn_100k.nearest_with_kernels(&q64_100k, 10, &simd);
    let diff_100k = r100_sc
        .iter()
        .zip(r100_si.iter())
        .map(|(a, b)| (a.1 - b.1).abs())
        .fold(0.0_f32, f32::max);
    assert!(
        diff_100k < 1e-5,
        "100k k-NN scalar vs fearless_simd diff {diff_100k} >= 1e-5"
    );
    let knn100k_sc_us = bench_us(2, 15, || {
        let r = knn_100k.nearest_with_kernels(black_box(&q64_100k), 10, &scalar);
        black_box(r[0].0);
    });
    let knn100k_si_us = bench_us(2, 15, || {
        let r = knn_100k.nearest_with_kernels(black_box(&q64_100k), 10, &simd);
        black_box(r[0].0);
    });

    // (c) 512 -> 4096 BatchTopK SAE encode_topk & steer_sparse_concepts
    let sae = BatchTopKSae::load_from_safetensors(&sae_path)
        .unwrap_or_else(|e| panic!("Failed to load {}: {e}", sae_path.display()));
    let x512: Vec<f32> = (0..512).map(|k| ((k as f32) * 0.13).sin()).collect();
    let sae_sc = sae
        .forward_topk_with_kernels(&x512, Some(10), &scalar)
        .expect("sae sc");
    let sae_si = sae
        .forward_topk_with_kernels(&x512, Some(10), &simd)
        .expect("sae si");
    let diff_sae = max_abs_diff(&sae_sc.x_hat, &sae_si.x_hat);
    assert!(
        diff_sae < 1e-5,
        "SAE scalar vs fearless_simd diff {diff_sae} >= 1e-5"
    );
    let top_atom = sae_si.active_atoms[0].0;
    let edits = [(top_atom, 0.35_f32)];
    let st_sc = sae
        .steer_sparse_concepts_with_kernels(&x512, &edits, Some(10), &scalar)
        .expect("steer sc");
    let st_si = sae
        .steer_sparse_concepts_with_kernels(&x512, &edits, Some(10), &simd)
        .expect("steer si");
    let diff_steer = max_abs_diff(&st_sc.steered_embedding, &st_si.steered_embedding);
    assert!(
        diff_steer < 1e-5,
        "SAE steer scalar vs fearless_simd diff {diff_steer} >= 1e-5"
    );

    let sae_enc_sc_us = bench_us(20, 300, || {
        let r = sae
            .forward_topk_with_kernels(black_box(&x512), Some(10), &scalar)
            .unwrap();
        black_box(r.x_hat[0]);
    });
    let sae_enc_si_us = bench_us(20, 300, || {
        let r = sae
            .forward_topk_with_kernels(black_box(&x512), Some(10), &simd)
            .unwrap();
        black_box(r.x_hat[0]);
    });
    let sae_steer_sc_us = bench_us(20, 300, || {
        let r = sae
            .steer_sparse_concepts_with_kernels(black_box(&x512), &edits, Some(10), &scalar)
            .unwrap();
        black_box(r.steered_embedding[0]);
    });
    let sae_steer_si_us = bench_us(20, 300, || {
        let r = sae
            .steer_sparse_concepts_with_kernels(black_box(&x512), &edits, Some(10), &simd)
            .unwrap();
        black_box(r.steered_embedding[0]);
    });

    let mlp_share_pct = ((m285_si_us / 1000.0) / dsp_per_track_ms) * 100.0;

    let json = format!(
        concat!(
            "{{\n",
            "  \"backend\": \"{}\",\n",
            "  \"fearless_simd_version\": \"1.2.0\",\n",
            "  \"parity_all_passed_under_1e5\": true,\n",
            "  \"workloads\": {{\n",
            "    \"mlp_285d\": {{\"scalar_us\": {:.2}, \"simd_us\": {:.2}, \"speedup_x\": {:.2}, \"max_abs_diff\": {:.3e}}},\n",
            "    \"mlp_187d\": {{\"scalar_us\": {:.2}, \"simd_us\": {:.2}, \"speedup_x\": {:.2}, \"max_abs_diff\": {:.3e}}},\n",
            "    \"knn_10k_64d\": {{\"scalar_us\": {:.2}, \"simd_us\": {:.2}, \"speedup_x\": {:.2}, \"max_abs_diff\": {:.3e}}},\n",
            "    \"knn_100k_64d\": {{\"scalar_us\": {:.2}, \"simd_us\": {:.2}, \"speedup_x\": {:.2}, \"max_abs_diff\": {:.3e}}},\n",
            "    \"sae_encode_512x4096\": {{\"scalar_us\": {:.2}, \"simd_us\": {:.2}, \"speedup_x\": {:.2}, \"max_abs_diff\": {:.3e}}},\n",
            "    \"sae_steer_512x4096\": {{\"scalar_us\": {:.2}, \"simd_us\": {:.2}, \"speedup_x\": {:.2}, \"max_abs_diff\": {:.3e}}}\n",
            "  }},\n",
            "  \"e2e_breakdown\": {{\n",
            "    \"audio_decode_and_dsp_per_track_ms\": {:.2},\n",
            "    \"mlp_285d_simd_ms\": {:.4},\n",
            "    \"mlp_share_of_analyze_pct\": {:.4},\n",
            "    \"knn_10k_simd_ms\": {:.4},\n",
            "    \"knn_100k_simd_ms\": {:.4},\n",
            "    \"sae_steer_simd_ms\": {:.4}\n",
            "  }}\n",
            "}}\n"
        ),
        backend,
        m285_sc_us,
        m285_si_us,
        m285_sc_us / m285_si_us,
        diff_285,
        m187_sc_us,
        m187_si_us,
        m187_sc_us / m187_si_us,
        diff_187,
        knn10k_sc_us,
        knn10k_si_us,
        knn10k_sc_us / knn10k_si_us,
        diff_10k,
        knn100k_sc_us,
        knn100k_si_us,
        knn100k_sc_us / knn100k_si_us,
        diff_100k,
        sae_enc_sc_us,
        sae_enc_si_us,
        sae_enc_sc_us / sae_enc_si_us,
        diff_sae,
        sae_steer_sc_us,
        sae_steer_si_us,
        sae_steer_sc_us / sae_steer_si_us,
        diff_steer,
        dsp_per_track_ms,
        m285_si_us / 1000.0,
        mlp_share_pct,
        knn10k_si_us / 1000.0,
        knn100k_si_us / 1000.0,
        sae_steer_si_us / 1000.0,
    );

    if let Some(p) = out_path {
        if let Some(parent) = p.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Err(e) = fs::write(&p, &json) {
            eprintln!("Failed to write {}: {e}", p.display());
            exit(1);
        }
    }
    print!("{json}");
}
