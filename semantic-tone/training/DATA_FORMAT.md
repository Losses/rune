# Local Data Format Specification

This document specifies the exact local files you provide to `semantic-tone-training`. No external downloaders or scrapers are bundled; all inputs are read strictly from local paths you supply.

## 1. Track Manifest (`manifest.parquet` or `manifest.jsonl`)

Each row corresponds to one audio track/clip in a deterministic order. The row index `i` aligns 1:1 with row `i` of `features_285.f32` (and optional teacher embedding tensors).

| Column | Type | Required | Description |
| :--- | :--- | :---: | :--- |
| `track_id` | `string` | Yes | Globally unique track/clip identifier. |
| `group_key` | `string` | Yes | Grouping key (e.g. album or artist ID) used to enforce zero-leakage splits. |
| `split` | `string` | Yes | One of `"train"`, `"val"`, `"test"`. `schema.py` asserts strict disjointness across `group_key` and `track_id`. |
| `channels_13` | `list<string>` | Opt | Subset of the 13 canonical Semantic Tone channel slugs (see Section 4). |
| `mood_tags` | `list<string>` | Opt | Mood/theme tags (top-59 built strictly on `train` split). |
| `genres` | `list<string>` | Opt | Genre tags (top-64 built strictly on `train` split). |
| `instruments` | `list<string>` | Opt | Instrument tags (top-32 built strictly on `train` split). |
| `valence`, `arousal`, `energy`, `danceability`, `acousticness`, `instrumentalness` | `float32` (`nullable`) | Opt | Continuous Tone targets in `[0.0, 1.0]` (`NaN`/`null` rows are masked out automatically). |

### Zero-Leakage Split Invariant

Before training begins, `schema.verify_disjoint_splits()` enforces:
1. `set(train_track_ids).isdisjoint(val_track_ids | test_track_ids)` and `set(val_track_ids).isdisjoint(test_track_ids)`.
2. `set(train_groups).isdisjoint(val_groups | test_groups)` and `set(val_groups).isdisjoint(test_groups)`.
3. Vocabulary selection, input z-score standardization (`mean`/`std`), class `pos_weight`, and post-hoc channel temperature calibration are fit **strictly on `train` / `val`**, never touching `test`.

## 2. Native-Rust DSP Feature Matrix (`features_285.f32` or `features_187.f32`)

To guarantee zero train-serve skew with Rune's runtime, extract features directly using the `semantic-tone` Rust crate (`semantic_tone::features::assemble_semantic_tone_285` or `assemble_semantic_tone_187` over 22,050 Hz loudness-preserving mono PCM):

- **Format**: Raw contiguous little-endian `float32` (`<f4`) binary file of shape `[N, D]` where `N == len(manifest)` and `D ∈ {285, 187}`.
- **Alternative**: `.npy` (`float32`, shape `[N, D]`) or `.safetensors` containing tensor `"features"` of shape `[N, D]`.
- **Integrity**: Must contain zero `NaN`/`Inf` values.

## 3. Optional Precomputed Teacher Embeddings (`teacher_layers.safetensors` / `audio_512d.safetensors`)

- **Multi-layer teacher input** (`train-teacher`): `.safetensors` (key `"embeddings"`) or `.npy` of shape `[N, L, D]` (e.g. `[N, 24, 1024]`, `float16` or `float32`) aligned row-for-row with `manifest.parquet`.
- **Distillation soft targets** (`train-student`): Produced automatically by `train-teacher` as `teacher_kd_targets.safetensors` containing:
  - `tones`: `[N, 6]` `float32` in `[0, 1]`
  - `channel_logits`: `[N, 13]` `float32`
  - `tag_logits`: `[N, 155]` `float32` (`59 + 64 + 32`)
  - `embedding`: `[N, E]` `float32` (`E ∈ {64, 128}`, L2-normalized)
- **Projector target embeddings** (`train-projector`): `.safetensors` (key `"embeddings"`) or `.npy` of shape `[N, 512]` (L2 unit-normalized `float16`/`float32`).

## 4. Canonical 13 Semantic Tone Channels & 6 Tone Axes

- **6 Continuous Tone Axes** (fixed index order `0..6`):
  `["valence", "arousal", "energy", "danceability", "acousticness", "instrumentalness"]`
- **13 Semantic Tone Channels** (fixed index order `0..13`):
  - Time-of-Day (`0..5`): `["morning", "daytime", "evening", "night", "midnight"]`
  - Mood (`5..13`): `["energetic", "relax", "upbeat", "mellow", "lounge", "emotional", "dance", "extreme"]`

## 5. Binary Artifact Compatibility

- **`RNST0001` (`semantic_tone_285d_fp16.bin` / `semantic_tone_student_*.bin`)**: Loaded directly by `semantic_tone::model::SemanticToneStudentModel::load_from_file()`. Ships with a companion `.meta.json` containing `"format": "semantic_tone_bin_v1"`, `"magic": "RNST0001"`, `"channel_slugs"`, `"sha256"`, `"input_dim"`, and `"embedding_dim"`.
- **`RNPJ0001` (`semantic_tone_projector.bin`)**: Loaded directly by `semantic_tone::sae::SemanticToneClapProjector::load_from_file()` for optional `BatchTopKSae` sparse dictionary steering.
