"""Regression tests for Stage 3 V2 training pipeline upgrades (S3-01 .. S3-05)."""

from __future__ import annotations

import hashlib
import json
from pathlib import Path

import numpy as np
import pytest
import torch
from safetensors.torch import save_file

from semantic_tone_train.cli import main as cli_main
from semantic_tone_train.distill import (
    DistillationConfig,
    fuse_dual_teacher_targets,
    preprocess_htsat_projector_targets,
    train_clap_super_teacher,
    train_projector_mlp,
    train_student_distillation,
    train_teacher_probe,
)
from semantic_tone_train.eval import evaluate_energetic_diagnostics
from semantic_tone_train.export import export_projector_bin, export_student_bin
from semantic_tone_train.model import SemanticToneStudentMLP, save_distillation_targets
from semantic_tone_train.schema import (
    CHANNEL_SLUGS,
    ENERGETIC_CHANNEL_INDEX,
    TONE_AXES,
    UPBEAT_CHANNEL_INDEX,
    VocabManifest,
    apply_positive_only_unknown_mask,
    load_manifest,
    load_sibling_adjacency,
)


def _make_frozen_vocab(tmp_path: Path) -> tuple[Path, str, VocabManifest]:
    vocab = VocabManifest(
        channels_13=CHANNEL_SLUGS,
        mood_tags_59=("calm", "meditative", "relaxing", "happy", "dark") + tuple(f"mood_{i}" for i in range(5, 59)),
        genres_64=("rock", "electronic", "jazz") + tuple(f"genre_{i}" for i in range(3, 64)),
        instruments_32=("piano", "guitar", "vocals") + tuple(f"inst_{i}" for i in range(3, 32)),
    )
    p = tmp_path / "semantic_tone_vocab.json"
    vocab.save_json(p)
    sha = hashlib.sha256(p.read_bytes()).hexdigest()
    return p, sha, vocab


def _write_manifest(tmp_path: Path, rows: list[dict]) -> Path:
    p = tmp_path / "manifest.jsonl"
    p.write_text("\n".join(json.dumps(r) for r in rows) + "\n", encoding="utf-8")
    return p


def test_s3_01_frozen_vocab_sha256_verification(tmp_path: Path) -> None:
    vocab_path, sha, _ = _make_frozen_vocab(tmp_path)
    loaded, got_sha = VocabManifest.load_verified(vocab_path, expected_sha256=sha)
    assert got_sha == sha
    assert len(loaded.mood_tags_59) == 59
    assert len(loaded.genres_64) == 64
    assert len(loaded.instruments_32) == 32

    with pytest.raises(ValueError, match="SHA-256 mismatch"):
        VocabManifest.load_verified(vocab_path, expected_sha256="0" * 64)


def test_s3_02_positive_only_unknown_masking_and_conflict_detection(tmp_path: Path) -> None:
    vocab_path, sha, vocab = _make_frozen_vocab(tmp_path)
    hier_path = tmp_path / "synonym_hierarchy.json"
    hier_path.write_text(
        json.dumps({"relaxation_cluster": ["mood:calm", "mood:meditative", "mood:relaxing"]}) + "\n",
        encoding="utf-8",
    )
    a_sib, h_sha = load_sibling_adjacency(hier_path, vocab)
    assert len(h_sha) == 64
    assert a_sib.shape == (155, 155)
    assert a_sib[0, 1] == 1.0 and a_sib[1, 0] == 1.0 and a_sib[0, 0] == 0.0

    # Row 0: calm=1, meditative unannotated -> meditative masked to 0
    # Row 1: calm=1, meditative=1 -> BOTH preserved (mask=1)
    # Row 2: calm=1, meditative=explicit_neg -> meditative preserved (mask=1)
    y_pos = np.zeros((3, 155), dtype=np.float32)
    y_neg = np.zeros((3, 155), dtype=np.float32)
    m_bce = np.ones((3, 155), dtype=np.float32)
    y_pos[0, 0] = 1.0
    y_pos[1, 0] = 1.0
    y_pos[1, 1] = 1.0
    y_pos[2, 0] = 1.0
    y_neg[2, 1] = 1.0

    m_out = apply_positive_only_unknown_mask(y_pos, y_neg, m_bce, a_sib, track_ids=["t0", "t1", "t2"])
    assert m_out[0, 0] == 1.0 and m_out[0, 1] == 0.0 and m_out[0, 2] == 0.0 and m_out[0, 3] == 1.0
    assert m_out[1, 0] == 1.0 and m_out[1, 1] == 1.0 and m_out[1, 2] == 0.0
    assert m_out[2, 0] == 1.0 and m_out[2, 1] == 1.0 and m_out[2, 2] == 0.0

    # Positive + explicit negative conflict MUST raise ValueError with details
    y_neg_conflict = y_neg.copy()
    y_neg_conflict[0, 0] = 1.0
    with pytest.raises(ValueError, match="conflict"):
        apply_positive_only_unknown_mask(
            y_pos, y_neg_conflict, m_bce, a_sib, track_ids=["t0", "t1", "t2"], tag_names=vocab.all_tag_names()
        )


def test_s3_03_energetic_acoustic_drive_mask_and_3group_diagnostics(tmp_path: Path) -> None:
    vocab_path, sha, vocab = _make_frozen_vocab(tmp_path)
    # Topical tags (children/funny/playful/cute) must NOT modify energetic/upbeat labels or masks
    rows = [
        {
            "track_id": "t0",
            "group_key": "g0",
            "split": "train",
            "channels_13": ["energetic"],
            "mood_tags": ["children", "playful"],
            "energetic_hard_mask": True,
        },
        {
            "track_id": "t1",
            "group_key": "g1",
            "split": "val",
            "channels_13": ["upbeat"],
            "mood_tags": ["funny", "cute"],
            "energetic_hard_mask": False,  # Insufficient evidence -> mask hard BCE for energetic only
        },
    ]
    ds = load_manifest(_write_manifest(tmp_path, rows), vocab=vocab, vocab_file_sha256=sha)
    assert ds.channel_y[0, ENERGETIC_CHANNEL_INDEX] == 1.0
    assert ds.channel_y[0, UPBEAT_CHANNEL_INDEX] == 0.0
    assert ds.channel_mask[0, ENERGETIC_CHANNEL_INDEX] == 1.0
    assert ds.channel_mask[1, ENERGETIC_CHANNEL_INDEX] == 0.0
    assert ds.channel_mask[1, UPBEAT_CHANNEL_INDEX] == 1.0

    # 3-group cross-genre diagnostic evaluation
    p285 = np.zeros((4, 13), dtype=np.float32)
    p61 = np.zeros((4, 13), dtype=np.float32)
    # 0, 1: lighthearted_low_drive (row 0 has upbeat positive, row 1 does not)
    p285[0, ENERGETIC_CHANNEL_INDEX] = 0.20
    p285[0, UPBEAT_CHANNEL_INDEX] = 0.80
    p61[0, ENERGETIC_CHANNEL_INDEX] = 0.30
    p61[0, UPBEAT_CHANNEL_INDEX] = 0.70
    p285[1, ENERGETIC_CHANNEL_INDEX] = 0.40
    p61[1, ENERGETIC_CHANNEL_INDEX] = 0.45
    # 2: high_drive_positive
    p285[2, ENERGETIC_CHANNEL_INDEX] = 0.85
    p61[2, ENERGETIC_CHANNEL_INDEX] = 0.75
    # 3: co_firing_dual_positive
    p285[3, ENERGETIC_CHANNEL_INDEX] = 0.90
    p285[3, UPBEAT_CHANNEL_INDEX] = 0.82
    p61[3, ENERGETIC_CHANNEL_INDEX] = 0.70
    p61[3, UPBEAT_CHANNEL_INDEX] = 0.65

    diag = evaluate_energetic_diagnostics(
        p285,
        p61,
        ["lighthearted_low_drive", "lighthearted_low_drive", "high_drive_positive", "co_firing_dual_positive"],
        upbeat_pos_flags=[True, False, False, True],
        threshold=0.55,
    )
    assert diag["lighthearted_low_drive"]["path_285d"]["all_below_threshold"] is True
    assert diag["lighthearted_low_drive"]["path_61d"]["all_below_threshold"] is True
    assert diag["lighthearted_low_drive"]["path_285d"]["upbeat_labeled_count"] == 1
    assert diag["lighthearted_low_drive"]["path_285d"]["upbeat_hit_rate"] == 1.0
    assert diag["high_drive_positive"]["path_285d"]["recall"] == 1.0
    assert diag["co_firing_dual_positive"]["path_285d"]["dual_hit_rate"] == 1.0


def test_s3_04_stop_gradient_self_consistency_kl_and_61d_eval(tmp_path: Path) -> None:
    # Verify stop-gradient property directly on tensor graph
    model = SemanticToneStudentMLP(input_dim=285, hidden_dim_1=64, hidden_dim_2=64, embedding_dim=32)
    x = torch.randn(8, 285, requires_grad=True)
    out_285 = model(x)
    x_61 = x.detach().clone()
    x_61[:, 61:] = model.input_mean[61:]
    out_61 = model(x_61)
    # Loss uses out_285["channel_logits"].detach() -> zero grad wrt x
    p_t = torch.sigmoid(out_285["channel_logits"].detach() / 2.0)
    loss_61 = torch.nn.functional.binary_cross_entropy_with_logits(out_61["channel_logits"] / 2.0, p_t)
    loss_61.backward()
    assert x.grad is None

    # End-to-end training with modality_dropout_prob=0.20 + single channel_temperatures
    vocab_path, sha, vocab = _make_frozen_vocab(tmp_path)
    rng = np.random.default_rng(7)
    n = 36
    rows = [
        {
            "track_id": f"t_{i:03d}",
            "group_key": f"g_{i // 2}",
            "split": "train" if i < 24 else ("val" if i < 30 else "test"),
            "channels_13": [CHANNEL_SLUGS[i % 5], CHANNEL_SLUGS[5 + (i % 8)]],
            "mood_tags": ["calm" if i % 2 == 0 else "dark"],
            "genres": ["rock"],
            "instruments": ["piano"],
            **{ax: float(rng.uniform(0.1, 0.9)) for ax in TONE_AXES},
        }
        for i in range(n)
    ]
    ds = load_manifest(_write_manifest(tmp_path, rows), vocab=vocab, vocab_file_sha256=sha)
    feats = rng.standard_normal((n, 285)).astype(np.float32)
    cfg = DistillationConfig(epochs=4, batch_size=12, modality_dropout_prob=0.20, fallback_kl_temp=2.0, seed=7)
    stu, info = train_student_distillation(feats, ds, embedding_dim=64, hidden_dim=64, config=cfg, device=torch.device("cpu"))
    assert info["modality_dropout_prob"] == 0.20
    assert info["fallback_kl_temp"] == 2.0
    assert info["vocab_file_sha256"] == sha
    assert stu.channel_temperatures.shape == (13,)


def test_s3_05_dual_teacher_quarantine_fusion_and_projector_lock(tmp_path: Path) -> None:
    vocab_path, sha, vocab = _make_frozen_vocab(tmp_path)
    rng = np.random.default_rng(11)
    n = 30
    rows = [
        {
            "track_id": f"t_{i:03d}",
            "group_key": f"g_{i // 2}",
            "split": "train" if i < 20 else ("val" if i < 26 else "test"),
            "channels_13": [CHANNEL_SLUGS[i % 5], CHANNEL_SLUGS[5 + (i % 8)]],
            "mood_tags": ["calm"],
            "genres": ["rock"],
            "instruments": ["piano"],
            **{ax: float(rng.uniform(0.1, 0.9)) for ax in TONE_AXES},
        }
        for i in range(n)
    ]
    manifest_p = _write_manifest(tmp_path, rows)
    ds = load_manifest(manifest_p, vocab=vocab, vocab_file_sha256=sha)
    mert = rng.standard_normal((n, 24, 64)).astype(np.float32)
    clap = rng.standard_normal((n, 4, 64)).astype(np.float32)
    cfg = DistillationConfig(epochs=3, batch_size=10, seed=11)

    # Quarantine enforcement: passing a train track_id must raise ValueError
    with pytest.raises(ValueError, match="Quarantine leakage"):
        train_clap_super_teacher(clap, ds, quarantined_track_ids={"t_000"}, config=cfg, device=torch.device("cpu"))

    _, mert_kd, _ = train_teacher_probe(mert, ds, embedding_dim=64, config=cfg, device=torch.device("cpu"))
    _, clap_kd, _ = train_clap_super_teacher(
        clap, ds, quarantined_track_ids={"t_025"}, config=cfg, device=torch.device("cpu")
    )
    fused_kd, f_info = fuse_dual_teacher_targets(mert_kd, clap_kd, alpha_channel=0.6)
    assert f_info["num_tracks"] == n
    assert fused_kd.vocab_file_sha256 == sha
    assert np.allclose(torch.linalg.norm(fused_kd.embedding, dim=-1).numpy(), 1.0, atol=1e-5)

    # HTSAT projector preprocessing & metadata lock
    raw_512 = rng.standard_normal((n, 512)).astype(np.float32) + 3.0
    centered_l2 = preprocess_htsat_projector_targets(raw_512)
    assert np.allclose(centered_l2.mean(axis=-1), 0.0, atol=1e-5)
    assert np.allclose(np.linalg.norm(centered_l2, axis=-1), 1.0, atol=1e-5)

    feats = rng.standard_normal((n, 285)).astype(np.float32)
    proj, _ = train_projector_mlp(feats, centered_l2, ds, hidden_dim=64, config=cfg, device=torch.device("cpu"))
    res = export_projector_bin(
        proj, tmp_path / "proj.bin", extra_metadata={"paired_sae_sha256": "deadbeef" * 8}
    )
    assert res.meta_path is not None and res.meta_path.exists()
    meta = json.loads(res.meta_path.read_text(encoding="utf-8"))
    assert meta["encoder"] == "laion/clap-htsat-unfused"
    assert meta["paired_sae_sha256"] == "deadbeef" * 8

    # CLI train-projector must reject wrong encoder metadata
    bad_tgt = tmp_path / "bad_tgt.safetensors"
    save_file({"embeddings": torch.from_numpy(centered_l2)}, str(bad_tgt), metadata={"encoder": "laion/larger_clap_general"})
    feat_p = tmp_path / "f285.f32"
    feats.astype("<f4").tofile(feat_p)
    with pytest.raises(ValueError, match="encoder mismatch"):
        cli_main(
            [
                "train-projector",
                "--manifest",
                str(manifest_p),
                "--features",
                str(feat_p),
                "--target-embeddings",
                str(bad_tgt),
                "--out-dir",
                str(tmp_path / "proj_out"),
                "--epochs",
                "1",
            ]
        )
