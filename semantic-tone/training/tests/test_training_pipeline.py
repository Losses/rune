"""Offline unit & E2E smoke tests for semantic-tone-training."""

from __future__ import annotations

import json
import struct
from pathlib import Path

import numpy as np
import onnxruntime as ort
import pyarrow as pa
import pyarrow.parquet as pq
import pytest
import torch

from semantic_tone_train.cli import run_synthetic_smoke
from semantic_tone_train.distill import (
    DistillationConfig,
    StandardizedPruner,
    train_projector_mlp,
    train_student_distillation,
    train_teacher_probe,
)
from semantic_tone_train.eval import evaluate_knn_retrieval, evaluate_multitask_predictions
from semantic_tone_train.export import (
    export_projector_bin,
    export_projector_onnx,
    export_student_bin,
    export_student_onnx,
    load_student_bin,
    verify_student_onnx_parity,
)
from semantic_tone_train.schema import (
    CHANNEL_SLUGS,
    TONE_AXES,
    load_feature_matrix,
    load_manifest,
    verify_disjoint_splits,
)


def _make_synthetic_dataset(tmp_path: Path, n: int = 80, input_dim: int = 285):
    rng = np.random.default_rng(42)
    splits = ["train"] * 48 + ["val"] * 16 + ["test"] * 16
    groups = [f"grp_{i // 2}" for i in range(n)]
    tids = [f"t_{i:04d}" for i in range(n)]

    latent = rng.standard_normal((n, 12)).astype(np.float32)
    feats = (latent @ rng.standard_normal((12, input_dim)).astype(np.float32) * 0.3).astype(np.float32)
    layers = rng.standard_normal((n, 4, 32)).astype(np.float32)
    emb512 = rng.standard_normal((n, 512)).astype(np.float32)
    emb512 /= np.linalg.norm(emb512, axis=1, keepdims=True)

    cols = {
        "track_id": tids,
        "group_key": groups,
        "split": splits,
        "channels_13": [[CHANNEL_SLUGS[i % 5], CHANNEL_SLUGS[5 + (i % 8)]] for i in range(n)],
        "mood_tags": [[f"mood-{i % 5}"] for i in range(n)],
        "genres": [[f"Lo-Fi", f"genre_{i % 6}"] for i in range(n)],
        "instruments": [[f"inst_{i % 4}"] for i in range(n)],
    }
    for j, ax in enumerate(TONE_AXES):
        cols[ax] = np.clip(0.5 + 0.1 * latent[:, j], 0.0, 1.0).tolist()

    mp = tmp_path / "manifest.parquet"
    pq.write_table(pa.table(cols), mp)
    fp = tmp_path / f"features_{input_dim}.f32"
    feats.astype("<f4").tofile(fp)
    return load_manifest(mp), load_feature_matrix(fp, num_rows=n, input_dim=input_dim), layers, emb512


def test_schema_zero_leakage_and_vocab_normalization(tmp_path: Path) -> None:
    ds, feats, _, _ = _make_synthetic_dataset(tmp_path)
    assert feats.shape == (80, 285)
    assert "lo_fi" in ds.vocab.genres_64

    with pytest.raises(ValueError, match="Split leakage"):
        verify_disjoint_splits(["a", "b"], ["same_album", "same_album"], ["train", "test"])

    with pytest.raises(ValueError, match="Duplicate track_id"):
        verify_disjoint_splits(["dup", "dup"], ["g1", "g2"], ["train", "val"])


def test_standardized_pruner_scale_invariance() -> None:
    # Feature 1 has tiny raw weight but huge sigma -> higher standardized importance than feature 0
    weights = np.array([10.0, 0.5], dtype=np.float64)
    sigmas = np.array([0.01, 5.0], dtype=np.float64)
    pruner = StandardizedPruner(weights, sigmas, ["small_var", "large_var"])
    ranked = pruner.ranking()
    assert ranked[0]["name"] == "large_var"
    assert ranked[0]["standardized_importance"] == pytest.approx(2.5)


def test_teacher_student_kd_export_and_parity(tmp_path: Path) -> None:
    ds, feats, layers, emb512 = _make_synthetic_dataset(tmp_path)
    cfg = DistillationConfig(epochs=4, batch_size=32, lr=2e-3)
    dev = torch.device("cpu")

    _, kd, t_info = train_teacher_probe(layers, ds, embedding_dim=64, config=cfg, device=dev)
    assert len(t_info["channel_temps"]) == 13

    student, s_info = train_student_distillation(feats, ds, teacher_targets=kd, embedding_dim=64, hidden_dim=96, config=cfg, device=dev)
    assert len(s_info["top5_features"]) == 5

    b32 = export_student_bin(student, tmp_path / "stu_f32.bin", dtype="float32")
    b16 = export_student_bin(student, tmp_path / "stu_f16.bin", dtype="float16")
    onnx_p = export_student_onnx(student, tmp_path / "stu.onnx")

    # Verify RNST0001 header and clean slug-only channel metadata
    assert b32.path.read_bytes()[:8] == b"RNST0001"
    assert b16.path.read_bytes()[:8] == b"RNST0001"
    meta_text = b32.meta_path.read_text(encoding="utf-8")
    meta = json.loads(meta_text)
    assert meta["format"] == "semantic_tone_bin_v1"
    assert meta["magic"] == "RNST0001"
    assert meta["channel_slugs"] == list(CHANNEL_SLUGS)
    assert {"format", "magic", "channel_slugs", "sha256", "input_dim", "embedding_dim"} <= set(meta.keys())
    assert not any(k.endswith("_ids") for k in meta)

    vocab_path = ds.vocab.save_json(tmp_path / "vocab.json")
    vocab_text = vocab_path.read_text(encoding="utf-8")
    vocab_doc = json.loads(vocab_text)
    assert set(vocab_doc.keys()) == {"semantic_tone_channel_slugs", "mood_tags_59", "genres_64", "instruments_32"}
    assert vocab_doc["semantic_tone_channel_slugs"] == list(CHANNEL_SLUGS)
    assert all(isinstance(s, str) and s.islower() for s in vocab_doc["semantic_tone_channel_slugs"])

    parity = verify_student_onnx_parity(student, b32.path, onnx_p, feats[ds.test_idx], atol=1e-5)
    assert parity.passed, f"Parity failed: {parity}"

    np32, _ = load_student_bin(b32.path, verify_checksum=True)
    np16, _ = load_student_bin(b16.path, verify_checksum=True)
    o32 = np32.predict(feats[ds.test_idx])
    o16 = np16.predict(feats[ds.test_idx])
    assert float(np.max(np.abs(o32.tones - o16.tones))) < 2e-3

    # Verify RNPJ0001 projector export & ONNX parity
    proj, _ = train_projector_mlp(feats, emb512, ds, hidden_dim=96, config=cfg, device=dev)
    p_bin = export_projector_bin(proj, tmp_path / "proj.bin", dtype="float32")
    p_onnx = export_projector_onnx(proj, tmp_path / "proj.onnx")
    raw_p = p_bin.path.read_bytes()
    assert raw_p[:8] == b"RNPJ0001"
    assert struct.unpack_from("<II", raw_p, 8) == (1, 8)

    sess = ort.InferenceSession(str(p_onnx), providers=["CPUExecutionProvider"])
    ort_out = sess.run(None, {"features": feats[ds.test_idx]})[0]
    with torch.no_grad():
        pt_out = proj(torch.from_numpy(feats[ds.test_idx])).numpy()
    assert float(np.max(np.abs(pt_out - ort_out))) < 1e-5


def test_eval_metrics_and_knn_retrieval(tmp_path: Path) -> None:
    ds, feats, _, _ = _make_synthetic_dataset(tmp_path)
    rng = np.random.default_rng(7)
    n_te = ds.test_idx.size
    m = evaluate_multitask_predictions(
        tones_pred=rng.uniform(0.0, 1.0, size=(n_te, 6)).astype(np.float32),
        channel_probs=rng.uniform(0.0, 1.0, size=(n_te, 13)).astype(np.float32),
        tag_logits=rng.standard_normal((n_te, 155)).astype(np.float32),
        tone_true=ds.tone_y[ds.test_idx],
        tone_mask=ds.tone_mask[ds.test_idx],
        channel_true=ds.channel_y[ds.test_idx],
        channel_mask=ds.channel_mask[ds.test_idx],
        tag_true=ds.tag_y[ds.test_idx],
        tag_mask=ds.tag_mask[ds.test_idx],
    )
    assert 0.0 <= m["channels_13"]["macro_ece"] <= 1.0

    rel = [set(ds.genre_rows[int(i)]) for i in ds.test_idx]
    knn = evaluate_knn_retrieval(feats[ds.test_idx, :64], rel, k_values=(5,))
    assert 0.0 <= knn["k=5"]["ndcg"] <= 1.0


def test_cli_synthetic_smoke_e2e(tmp_path: Path) -> None:
    summary = run_synthetic_smoke(tmp_path / "smoke")
    assert summary["parity"]["passed"] is True
    assert summary["parity"]["max_abs_diff_numpy"] < 1e-5
    assert summary["parity"]["max_abs_diff_onnx"] < 1e-5
    assert (tmp_path / "smoke" / "semantic_tone_student_fp32.bin").exists()
    assert (tmp_path / "smoke" / "semantic_tone_student_fp16.bin").exists()
    assert (tmp_path / "smoke" / "semantic_tone_projector.bin").exists()


def test_load_shipped_weights_if_present() -> None:
    weights_path = Path(__file__).resolve().parents[2] / "weights" / "semantic_tone_285d_fp16.bin"
    if not weights_path.exists():
        pytest.skip("Shipped weights file not present")
    head = weights_path.read_bytes()[:200]
    if b"oid sha256:" in head:
        pytest.skip("Shipped weights file is an unmaterialized LFS pointer")
    model, meta = load_student_bin(weights_path, verify_checksum=True)
    assert model.input_dim == 285
    assert model.embedding_dim == 64
    assert meta.get("magic") == "RNST0001"
    out = model.predict(np.zeros((285,), dtype=np.float32))
    assert out.tones.shape == (6,)
    assert out.channel_probs.shape == (13,)
    assert out.embedding.shape == (64,)
    assert np.all(np.isfinite(out.embedding))
    assert abs(float(np.linalg.norm(out.embedding)) - 1.0) < 1e-5


def test_knn_idcg_uses_full_corpus_relevance() -> None:
    # Query 0 has 5 relevant tracks in corpus (indices 1..5), but nearest 5 neighbors are 6,7,8,9,1
    # (only 1 relevant hit at rank 5). Corpus-wide IDCG@5 must use 5 ideal hits, NOT 1!
    emb = np.zeros((10, 4), dtype=np.float32)
    emb[0] = [1.0, 0.0, 0.0, 0.0]
    for j in range(6, 10):  # 4 non-relevant items closest to query 0
        emb[j] = [0.99 - 0.01 * (j - 6), 0.1, 0.0, 0.0]
    emb[1] = [0.5, 0.86, 0.0, 0.0]  # 1 relevant hit at rank 5
    for j in range(2, 6):  # 4 other relevant items further away
        emb[j] = [-1.0, 0.0, 0.0, 0.0]
    rel = [{"rock"} if i <= 5 else {"jazz"} for i in range(10)]
    res = evaluate_knn_retrieval(emb, rel, k_values=(5,))
    # For query 0 specifically, exact nDCG@5 is (1/log2(6)) / sum(1/log2(2..6)) = 0.1312;
    # overall mean across all 10 queries must be strictly < 0.90 (old buggy IDCG inflated query 0 to 0.387)
    assert res["k=5"]["ndcg"] < 0.85


def test_tone_r2_computed_on_constant_predictions() -> None:
    y_true = np.linspace(0.0, 1.0, 20, dtype=np.float32)[:, None] * np.ones((1, 6), dtype=np.float32)
    y_pred = np.full((20, 6), 0.9, dtype=np.float32)  # constant biased prediction -> negative R^2
    m = evaluate_multitask_predictions(
        tones_pred=y_pred,
        channel_probs=np.full((20, 13), 0.5, dtype=np.float32),
        tag_logits=np.zeros((20, 155), dtype=np.float32),
        tone_true=y_true,
        tone_mask=np.ones((20, 6), dtype=np.float32),
        channel_true=np.zeros((20, 13), dtype=np.float32),
        channel_mask=np.zeros((20, 13), dtype=np.float32),
        tag_true=np.zeros((20, 155), dtype=np.float32),
        tag_mask=np.zeros((20, 155), dtype=np.float32),
    )
    assert m["tones_6"]["macro_r2"] < -1.0
    assert m["tones_6"]["macro_pearson_r"] == 0.0


def test_empty_split_rejected_up_front(tmp_path: Path) -> None:
    ds, feats, layers, emb512 = _make_synthetic_dataset(tmp_path)
    ds.val_idx = np.array([], dtype=np.int64)
    cfg = DistillationConfig(epochs=1, batch_size=16)
    with pytest.raises(ValueError, match="val split is empty"):
        train_teacher_probe(layers, ds, config=cfg, device=torch.device("cpu"))
    with pytest.raises(ValueError, match="val split is empty"):
        train_student_distillation(feats, ds, config=cfg, device=torch.device("cpu"))
    with pytest.raises(ValueError, match="val split is empty"):
        train_projector_mlp(feats, emb512, ds, config=cfg, device=torch.device("cpu"))


def test_cli_evaluate_requires_vocab(tmp_path: Path) -> None:
    from semantic_tone_train.cli import main as cli_main

    ds, feats, _, _ = _make_synthetic_dataset(tmp_path)
    mp = tmp_path / "manifest.parquet"
    fp = tmp_path / "features_285.f32"
    dummy_bin = tmp_path / "isolated" / "model.bin"
    dummy_bin.parent.mkdir(parents=True, exist_ok=True)
    dummy_bin.write_bytes(b"RNST0001")
    with pytest.raises(FileNotFoundError, match="requires --vocab"):
        cli_main(
            [
                "evaluate",
                "--manifest",
                str(mp),
                "--features",
                str(fp),
                "--input-dim",
                "285",
                "--model-bin",
                str(dummy_bin),
                "--out-json",
                str(tmp_path / "eval.json"),
            ]
        )


def test_nan_parity_rejected(tmp_path: Path) -> None:
    from semantic_tone_train.export import verify_fp16_student_parity
    from semantic_tone_train.model import SemanticToneStudentMLP

    model = SemanticToneStudentMLP(input_dim=285, hidden_dim_1=32, hidden_dim_2=32, embedding_dim=64)
    b32 = export_student_bin(model, tmp_path / "m32.bin", dtype="float32")
    b16 = export_student_bin(model, tmp_path / "m16.bin", dtype="float16")
    onnx_p = export_student_onnx(model, tmp_path / "m.onnx")

    x_ok = np.zeros((4, 285), dtype=np.float32)
    diff_f16, ok_f16 = verify_fp16_student_parity(b32.path, b16.path, x_ok, atol=2e-3)
    assert ok_f16 and diff_f16 < 2e-3

    # Corrupt model bias with NaN after export -> PyTorch output has NaN -> parity MUST fail
    with torch.no_grad():
        model.tone_head.bias.fill_(float("nan"))
    par = verify_student_onnx_parity(model, b32.path, onnx_p, x_ok, atol=1e-5)
    assert par.passed is False


def test_base_package_lazy_import_without_torch() -> None:
    import subprocess
    import sys

    src_dir = str(Path(__file__).resolve().parents[1] / "src")
    code = (
        "import sys\n"
        "class _Block:\n"
        "    def find_spec(self, name, path=None, target=None):\n"
        "        if name in ('torch', 'onnxruntime') or name.startswith(('torch.', 'onnxruntime.')):\n"
        "            raise ImportError(f'blocked {name}')\n"
        "sys.meta_path.insert(0, _Block())\n"
        f"sys.path.insert(0, {src_dir!r})\n"
        "import semantic_tone_train as st\n"
        "assert len(st.CHANNEL_SLUGS) == 13\n"
        "assert 'torch' not in sys.modules and 'onnxruntime' not in sys.modules\n"
    )
    proc = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True)
    assert proc.returncode == 0, proc.stderr


def test_input_std_floor_parity_at_boundary(tmp_path: Path) -> None:
    from semantic_tone_train.model import SemanticToneStudentMLP

    model = SemanticToneStudentMLP(input_dim=8, hidden_dim_1=16, hidden_dim_2=16, embedding_dim=64)
    mean = np.zeros(8, dtype=np.float32)
    std = np.array([0.0, 1e-6, 1e-5, 0.5, 1.0, 2.0, -1.0, float("nan")], dtype=np.float32)
    model.set_input_stats(mean, std)
    model.eval()

    # Exact 0.0 / 1e-6 / negative / NaN stds normalize safely to 1.0 in both PyTorch and NumPy
    assert float(model.input_std[0]) == 1.0
    assert float(model.input_std[1]) == 1.0
    assert abs(float(model.input_std[2]) - 1e-5) < 1e-10
    assert float(model.input_std[6]) == 1.0
    assert float(model.input_std[7]) == 1.0

    b32 = export_student_bin(model, tmp_path / "std_edge.bin", dtype="float32")
    np_model, _ = load_student_bin(b32.path, verify_checksum=True)
    x = np.linspace(-1.0, 1.0, 24, dtype=np.float32).reshape(3, 8)
    with torch.no_grad():
        pt_out = model(torch.from_numpy(x))["tones"].numpy()
    np_out = np_model.predict(x).tones
    assert float(np.max(np.abs(pt_out - np_out))) < 1e-6



