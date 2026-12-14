"""Regression tests for Stage 2 Python training, export, and unified evaluation fixes."""

from __future__ import annotations

import json
import math
from pathlib import Path

import numpy as np
import pyarrow as pa
import pyarrow.parquet as pq
import pytest
import torch

from semantic_tone_train.cli import dumps_strict_json, main as cli_main, sanitize_json_value
from semantic_tone_train.eval import (
    evaluate_knn_retrieval,
    evaluate_multitask_predictions,
    validate_evaluation_metrics,
)
from semantic_tone_train.export import (
    export_student_bin,
    verify_fp16_student_parity,
)
from semantic_tone_train.model import SemanticToneStudentMLP
from semantic_tone_train.schema import CHANNEL_SLUGS, TONE_AXES, load_manifest


def _strict_parse_json(raw: str) -> dict:
    def _reject_constant(token: str) -> None:
        raise ValueError(f"Non-standard JSON constant emitted: {token}")

    return json.loads(raw, parse_constant=_reject_constant)


def _make_eval_fixture(tmp_path: Path, *, empty_test_moods: bool = False):
    rng = np.random.default_rng(1234)
    n = 60
    splits = ["train"] * 30 + ["val"] * 12 + ["test"] * 18
    groups = [f"grp_{i // 2}" for i in range(n)]
    tids = [f"trk_{i:04d}" for i in range(n)]

    feats_285 = rng.standard_normal((n, 285)).astype(np.float32) * 0.25
    feats_61 = feats_285[:, :61].copy()

    mood_rows = []
    for i in range(n):
        if empty_test_moods and splits[i] == "test":
            mood_rows.append([])
        else:
            mood_rows.append([f"mood_{i % 4}", f"mood_{(i + 1) % 4}"])

    cols: dict[str, object] = {
        "track_id": tids,
        "group_key": groups,
        "split": splits,
        "channels_13": [[CHANNEL_SLUGS[i % 5], CHANNEL_SLUGS[5 + (i % 8)]] for i in range(n)],
        "mood_tags": mood_rows,
        "genres": [[f"genre_{i % 6}"] for i in range(n)],
        "instruments": [[f"inst_{i % 4}"] for i in range(n)],
    }
    for j, ax in enumerate(TONE_AXES):
        cols[ax] = np.clip(0.5 + 0.15 * feats_285[:, j], 0.0, 1.0).tolist()

    manifest_path = tmp_path / "manifest.parquet"
    pq.write_table(pa.table(cols), manifest_path)
    feat_285_path = tmp_path / "features_285.f32"
    feats_285.astype("<f4").tofile(feat_285_path)
    feat_61_path = tmp_path / "features_61.f32"
    feats_61.astype("<f4").tofile(feat_61_path)

    ds = load_manifest(manifest_path)
    vocab_path = ds.vocab.save_json(tmp_path / "vocab.json")

    torch.manual_seed(1234)
    model = SemanticToneStudentMLP(input_dim=285, hidden_dim_1=64, hidden_dim_2=64, embedding_dim=64)
    model.set_input_stats(feats_285[:30].mean(axis=0), feats_285[:30].std(axis=0))
    model.eval()
    bin_res = export_student_bin(model, tmp_path / "student_fp32.bin", dtype="float32")
    return manifest_path, feat_285_path, feat_61_path, vocab_path, bin_res.path


def test_non_finite_json_sanitization() -> None:
    payload = {
        "nan_py": float("nan"),
        "pos_inf_py": float("inf"),
        "neg_inf_py": float("-inf"),
        "nan_np": np.float32("nan"),
        "inf_np": np.float64("inf"),
        "nested": [1.5, float("nan"), {"ok": True, "count": np.int64(7), "arr": np.array([0.5, np.inf])}],
        "fp16_max_diff": float("nan"),
        "fp16_passed": False,
    }
    sanitized = sanitize_json_value(payload)
    assert sanitized["nan_py"] is None
    assert sanitized["pos_inf_py"] is None
    assert sanitized["neg_inf_py"] is None
    assert sanitized["nan_np"] is None
    assert sanitized["inf_np"] is None
    assert sanitized["nested"][0] == pytest.approx(1.5)
    assert sanitized["nested"][1] is None
    assert sanitized["nested"][2]["ok"] is True
    assert sanitized["nested"][2]["count"] == 7
    assert sanitized["nested"][2]["arr"] == [0.5, None]

    raw = dumps_strict_json(payload, indent=2)
    assert "NaN" not in raw and "Infinity" not in raw
    parsed = _strict_parse_json(raw)
    assert parsed["fp16_max_diff"] is None
    assert parsed["fp16_passed"] is False


def test_chcoh10_decoupled_from_zero_tag_idcg() -> None:
    # 12 tracks in 2 tight channel clusters (6 "energetic", 6 "relax"),
    # but EVERY track has unique/empty tag relevance so corpus-wide IDCG == 0.
    emb = np.zeros((12, 4), dtype=np.float32)
    prim_ch: list[str | None] = []
    rel_sets: list[set[str]] = []
    for i in range(6):
        emb[i] = [1.0, 0.01 * i, 0.0, 0.0]
        prim_ch.append("energetic")
        rel_sets.append(set())  # empty relevance -> IDCG == 0
    for i in range(6, 12):
        emb[i] = [-1.0, 0.01 * (i - 6), 0.0, 0.0]
        prim_ch.append("relax")
        rel_sets.append({f"unique_singleton_tag_{i}"})  # 0 other matching tracks -> IDCG == 0

    res = evaluate_knn_retrieval(emb, rel_sets, primary_channels=prim_ch, k_values=(5, 10))
    assert res["k=5"]["valid_samples"] == 0
    assert res["k=5"]["ndcg"] == 0.0
    assert res["k=5"]["channel_coherence_valid_samples"] == 12
    assert res["k=5"]["channel_coherence_valid_classes"] == 2
    assert res["k=5"]["channel_coherence"] == pytest.approx(1.0)

    assert res["k=10"]["valid_samples"] == 0
    assert res["k=10"]["channel_coherence_valid_samples"] == 12
    assert res["k=10"]["channel_coherence_valid_classes"] == 2
    # Each track has 5 same-channel neighbors among its 10 nearest neighbors -> 0.5 exact
    assert res["k=10"]["channel_coherence"] == pytest.approx(0.5)


def test_chcoh10_mixed_zero_and_nonzero_idcg_preserves_counts() -> None:
    # 6 tracks share tag "rock" (valid IDCG > 0), 6 tracks have empty tags (IDCG == 0),
    # all 12 have valid channel labels.
    emb = np.zeros((12, 4), dtype=np.float32)
    prim_ch: list[str | None] = []
    rel_sets: list[set[str]] = []
    for i in range(6):
        emb[i] = [1.0, 0.02 * i, 0.0, 0.0]
        prim_ch.append("energetic")
        rel_sets.append({"rock"})
    for i in range(6, 12):
        emb[i] = [-1.0, 0.02 * (i - 6), 0.0, 0.0]
        prim_ch.append("relax")
        rel_sets.append(set())

    res = evaluate_knn_retrieval(emb, rel_sets, primary_channels=prim_ch, k_values=(5, 10))
    assert res["k=5"]["valid_samples"] == 6
    assert res["k=5"]["ndcg"] == pytest.approx(1.0)
    assert res["k=5"]["channel_coherence_valid_samples"] == 12
    assert res["k=5"]["channel_coherence"] == pytest.approx(1.0)
    assert res["k=10"]["valid_samples"] == 6
    assert res["k=10"]["channel_coherence_valid_samples"] == 12
    assert res["k=10"]["channel_coherence"] == pytest.approx(0.5)


@pytest.mark.parametrize("head_name", ["mtg_tag_head", "genre_head", "instrument_head"])
def test_fp16_parity_catches_tag_logit_divergence(tmp_path: Path, head_name: str) -> None:
    torch.manual_seed(77)
    model = SemanticToneStudentMLP(input_dim=285, hidden_dim_1=32, hidden_dim_2=32, embedding_dim=64)
    model.eval()
    x = np.random.default_rng(77).standard_normal((8, 285)).astype(np.float32) * 0.2

    b32 = export_student_bin(model, tmp_path / "ok_f32.bin", dtype="float32")
    b16_ok = export_student_bin(model, tmp_path / "ok_f16.bin", dtype="float16")
    diff_ok, passed_ok = verify_fp16_student_parity(b32.path, b16_ok.path, x, atol=2e-3)
    assert passed_ok is True
    assert diff_ok < 2e-3

    # Perturb ONLY the specified tag head bias (tones, channels, embeddings remain identical)
    with torch.no_grad():
        getattr(model, head_name).bias[0] += 0.05
    b16_bad = export_student_bin(model, tmp_path / f"bad_{head_name}_f16.bin", dtype="float16")
    diff_bad, passed_bad = verify_fp16_student_parity(b32.path, b16_bad.path, x, atol=2e-3)
    assert passed_bad is False
    assert diff_bad >= 0.04

    # Corrupt ONLY tag head bias with NaN -> must report NaN and fail
    with torch.no_grad():
        getattr(model, head_name).bias[0] = float("nan")
    b16_nan = export_student_bin(model, tmp_path / f"nan_{head_name}_f16.bin", dtype="float16")
    diff_nan, passed_nan = verify_fp16_student_parity(b32.path, b16_nan.path, x, atol=2e-3)
    assert passed_nan is False
    assert math.isnan(diff_nan)


def test_cli_evaluate_unified_285d_and_61d(tmp_path: Path) -> None:
    manifest_p, feat_285_p, feat_61_p, vocab_p, bin_p = _make_eval_fixture(tmp_path)

    out_285 = tmp_path / "eval_285d.json"
    rc_285 = cli_main(
        [
            "evaluate",
            "--manifest",
            str(manifest_p),
            "--features",
            str(feat_285_p),
            "--input-dim",
            "285",
            "--model-bin",
            str(bin_p),
            "--vocab",
            str(vocab_p),
            "--out-json",
            str(out_285),
        ]
    )
    assert rc_285 == 0
    rep_285 = _strict_parse_json(out_285.read_text(encoding="utf-8"))
    for group in ("channels_13", "mood_tags_59", "genres_64", "instruments_32", "tones_6"):
        assert group in rep_285
        assert rep_285[group]["valid_samples"] > 0
        assert rep_285[group]["valid_classes"] > 0
    assert "knn_retrieval" in rep_285
    assert "k=5" in rep_285["knn_retrieval"] and "k=10" in rep_285["knn_retrieval"]
    assert rep_285["knn_retrieval"]["k=5"]["valid_samples"] > 0
    assert rep_285["knn_retrieval"]["k=10"]["channel_coherence_valid_samples"] > 0
    assert rep_285["evaluation_valid"] is True
    assert rep_285["evaluation_status"] == "PASS"
    assert rep_285["evaluation_meta"]["active_input_dim"] == 285
    assert rep_285["evaluation_meta"]["model_input_dim"] == 285

    # Evaluate 61-D via --eval-dim 61 on 285-D file
    out_61_slice = tmp_path / "eval_61d_slice.json"
    rc_61a = cli_main(
        [
            "evaluate",
            "--manifest",
            str(manifest_p),
            "--features",
            str(feat_285_p),
            "--input-dim",
            "285",
            "--eval-dim",
            "61",
            "--model-bin",
            str(bin_p),
            "--vocab",
            str(vocab_p),
            "--out-json",
            str(out_61_slice),
        ]
    )
    assert rc_61a == 0
    rep_61a = _strict_parse_json(out_61_slice.read_text(encoding="utf-8"))
    assert rep_61a["evaluation_meta"]["active_input_dim"] == 61
    assert rep_61a["evaluation_meta"]["model_input_dim"] == 285
    assert rep_61a["evaluation_valid"] is True

    # Evaluate 61-D via dedicated 61-D feature file -> exact parity with --eval-dim 61
    out_61_file = tmp_path / "eval_61d_file.json"
    rc_61b = cli_main(
        [
            "evaluate",
            "--manifest",
            str(manifest_p),
            "--features",
            str(feat_61_p),
            "--input-dim",
            "61",
            "--model-bin",
            str(bin_p),
            "--vocab",
            str(vocab_p),
            "--out-json",
            str(out_61_file),
        ]
    )
    assert rc_61b == 0
    rep_61b = _strict_parse_json(out_61_file.read_text(encoding="utf-8"))
    assert rep_61b["channels_13"] == rep_61a["channels_13"]
    assert rep_61b["knn_retrieval"] == rep_61a["knn_retrieval"]
    assert rep_61b["tones_6"] == rep_61a["tones_6"]


def test_cli_evaluate_flags_zero_valid_samples_as_fail(tmp_path: Path) -> None:
    manifest_p, feat_285_p, _, vocab_p, bin_p = _make_eval_fixture(tmp_path, empty_test_moods=True)
    out_fail = tmp_path / "eval_fail.json"

    rc = cli_main(
        [
            "evaluate",
            "--manifest",
            str(manifest_p),
            "--features",
            str(feat_285_p),
            "--input-dim",
            "285",
            "--model-bin",
            str(bin_p),
            "--vocab",
            str(vocab_p),
            "--out-json",
            str(out_fail),
        ]
    )
    assert rc == 1
    rep = _strict_parse_json(out_fail.read_text(encoding="utf-8"))
    assert rep["mood_tags_59"]["valid_samples"] == 0
    assert rep["mood_tags_59"]["valid_classes"] == 0
    assert rep["evaluation_valid"] is False
    assert rep["evaluation_status"] == "FAIL"
    assert any("mood_tags_59" in msg for msg in rep["validity"]["failures"])

    # With --allow-invalid, report still marks FAIL but exits 0
    out_allow = tmp_path / "eval_allow.json"
    rc_allow = cli_main(
        [
            "evaluate",
            "--manifest",
            str(manifest_p),
            "--features",
            str(feat_285_p),
            "--input-dim",
            "285",
            "--model-bin",
            str(bin_p),
            "--vocab",
            str(vocab_p),
            "--out-json",
            str(out_allow),
            "--allow-invalid",
        ]
    )
    assert rc_allow == 0
    rep_allow = _strict_parse_json(out_allow.read_text(encoding="utf-8"))
    assert rep_allow["evaluation_valid"] is False
    assert rep_allow["evaluation_status"] == "FAIL"


def test_validate_evaluation_metrics_detects_zero_valid_counts() -> None:
    mt = evaluate_multitask_predictions(
        tones_pred=np.zeros((4, 6), dtype=np.float32),
        channel_probs=np.full((4, 13), 0.5, dtype=np.float32),
        tag_logits=np.zeros((4, 155), dtype=np.float32),
        tone_true=np.zeros((4, 6), dtype=np.float32),
        tone_mask=np.zeros((4, 6), dtype=np.float32),
        channel_true=np.zeros((4, 13), dtype=np.float32),
        channel_mask=np.zeros((4, 13), dtype=np.float32),
        tag_true=np.zeros((4, 155), dtype=np.float32),
        tag_mask=np.zeros((4, 155), dtype=np.float32),
    )
    knn = evaluate_knn_retrieval(np.eye(4, dtype=np.float32), [set()] * 4, primary_channels=[None] * 4, k_values=(2,))
    val = validate_evaluation_metrics(mt, knn)
    assert val["valid"] is False
    assert val["status"] == "FAIL"
    assert len(val["failures"]) >= 6
