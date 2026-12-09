# Semantic Tone Training Toolkit

Reproducible offline training, knowledge distillation, evaluation, and pure-Rust / ONNX export toolkit for Rune's `semantic-tone` crate.

This package contains **zero dataset downloaders or crawlers**. You prepare your own local audio manifest, native-Rust DSP features, and optional precomputed teacher embeddings following [DATA_FORMAT.md](DATA_FORMAT.md).

## Architecture Overview

- **Offline Teacher Probe (`MultiTaskTeacherProbe`)**: Consumes precomputed multi-layer audio foundation embeddings (`[N, L, D]`, e.g. `[N, 24, 1024]`) with learnable task-specific softmax layer weights, producing calibrated soft targets for 6 continuous Tone axes, 13 Semantic Tone channels, 155 multi-label tags (59 mood/theme + 64 genre + 32 instrument), and a 64-D L2-normalized embedding.
- **On-Device Student (`SemanticToneStudentMLP`)**: Compact pure-MLP student (`285-D` or `187-D` native-Rust DSP input -> embedded z-score -> 2x `Linear -> LayerNorm(1e-5) -> SiLU` -> multi-task heads) distilled via masked BCE, Tone regression, soft-logit KL, and Relational Gram-Matrix KD with EMA weights.
- **Optional CLAP Projector (`ClapProjectorMLP`)**: Compact `< 1 MB` `285-D -> 512-D` unit-norm projector (`RNPJ0001`) aligning pure-Rust DSP features with a 512-D audio-text embedding space for optional sparse dictionary steering (`BatchTopKSae`).
- **Exact Binary & ONNX Exporters**: Exports `RNST0001` (FP32 `< 2 MB` and FP16 `< 1 MB`) and `RNPJ0001` (`< 1 MB`) binaries that load directly in `semantic-tone/src/{model,sae}.rs`, plus ONNX with `< 1e-5` PyTorch <-> NumPy <-> ONNX numerical parity verification.

## Installation

```bash
cd semantic-tone/training
uv sync --extra ml --extra dev
```

## Quickstart: Offline Synthetic Smoke Test (< 5s, Zero External Files)

Run a complete end-to-end Teacher -> Distilled Student -> `RNST0001` FP32/FP16 + `RNPJ0001` + ONNX export -> Parity -> Evaluation smoke pipeline on synthetic data:

```bash
uv run semantic-tone-train --synthetic-smoke --out-dir ./tmp_smoke
```

Or run the test suite directly:

```bash
uv run pytest tests -v
```

## Full Local Reproduction Workflow

Once your local dataset is prepared per [DATA_FORMAT.md](DATA_FORMAT.md):

```bash
# 1. Train the multi-task Teacher Probe and export soft distillation targets
uv run semantic-tone-train train-teacher \
  --manifest /path/to/manifest.parquet \
  --teacher-embeddings /path/to/teacher_layers.safetensors \
  --out-dir ./artifacts/teacher

# 2. Distill into the compact 285-D Student and export RNST0001 (FP32 & FP16) + ONNX
uv run semantic-tone-train train-student \
  --manifest /path/to/manifest.parquet \
  --features /path/to/features_285.f32 \
  --input-dim 285 \
  --teacher-targets ./artifacts/teacher/teacher_kd_targets.safetensors \
  --out-dir ./artifacts/student

# 3. (Optional) Train and export the 285-D -> 512-D projector (RNPJ0001)
uv run semantic-tone-train train-projector \
  --manifest /path/to/manifest.parquet \
  --features /path/to/features_285.f32 \
  --input-dim 285 \
  --target-embeddings /path/to/audio_512d.safetensors \
  --out-dir ./artifacts/projector

# 4. Evaluate exported RNST0001 artifact on the held-out test split (explicit --vocab)
uv run semantic-tone-train evaluate \
  --manifest /path/to/manifest.parquet \
  --features /path/to/features_285.f32 \
  --input-dim 285 \
  --model-bin ./artifacts/student/semantic_tone_student_fp16.bin \
  --vocab ./artifacts/student/vocab.json \
  --out-json ./artifacts/student/eval_report.json
```
