"""Command-line interface for Semantic Tone offline training, distillation, export, and evaluation."""

from __future__ import annotations

import argparse
import json
import time
from pathlib import Path
from typing import Any, Sequence

import numpy as np
import pyarrow as pa
import pyarrow.parquet as pq
import torch
from safetensors.torch import load_file

from .distill import (
    DistillationConfig,
    train_projector_mlp,
    train_student_distillation,
    train_teacher_probe,
)
from .eval import evaluate_knn_retrieval, evaluate_multitask_predictions
from .export import (
    export_projector_bin,
    export_projector_onnx,
    export_student_bin,
    export_student_onnx,
    load_student_bin,
    verify_fp16_student_parity,
    verify_student_onnx_parity,
)
from .model import load_distillation_targets, save_distillation_targets
from .schema import CHANNEL_SLUGS, TONE_AXES, VocabManifest, load_feature_matrix, load_manifest


def _load_array(path: Path, key: str = "embeddings") -> np.ndarray:
    if path.suffix.lower() == ".safetensors":
        tensors = load_file(str(path))
        k = key if key in tensors else next(iter(tensors.keys()))
        return tensors[k].numpy().astype(np.float32)
    if path.suffix.lower() == ".npy":
        return np.load(path).astype(np.float32)
    raise ValueError(f"Unsupported tensor format: {path}")


def run_synthetic_smoke(out_dir: Path) -> dict[str, Any]:
    """Run a complete offline Teacher -> Student KD -> Export -> Parity -> Eval smoke pipeline (< 5s)."""
    t0 = time.perf_counter()
    out_dir.mkdir(parents=True, exist_ok=True)
    rng = np.random.default_rng(2027)

    n = 96
    splits = ["train"] * 64 + ["val"] * 16 + ["test"] * 16
    groups = [f"g_{i // 2}" for i in range(n)]
    tids = [f"track_{i:04d}" for i in range(n)]

    latent = rng.standard_normal((n, 16)).astype(np.float32)
    features_285 = (latent @ rng.standard_normal((16, 285)).astype(np.float32) * 0.4 + rng.standard_normal((n, 285)).astype(np.float32) * 0.1).astype(np.float32)
    teacher_layers = (latent[:, None, :] @ rng.standard_normal((16, 64)).astype(np.float32) + rng.standard_normal((n, 4, 64)).astype(np.float32) * 0.1).astype(np.float32)
    target_512 = latent @ rng.standard_normal((16, 512)).astype(np.float32)
    target_512 = (target_512 / np.maximum(np.linalg.norm(target_512, axis=1, keepdims=True), 1e-8)).astype(np.float32)

    ch_rows = [[CHANNEL_SLUGS[i % 5], CHANNEL_SLUGS[5 + (i % 8)]] for i in range(n)]
    mood_rows = [[f"mood_{i % 6}", f"mood_{(i + 1) % 6}"] for i in range(n)]
    genre_rows = [[f"genre_{i % 8}"] for i in range(n)]
    inst_rows = [[f"inst_{i % 5}"] for i in range(n)]
    tones = (1.0 / (1.0 + np.exp(-latent[:, :6]))).astype(np.float32)

    cols: dict[str, Any] = {
        "track_id": tids,
        "group_key": groups,
        "split": splits,
        "channels_13": ch_rows,
        "mood_tags": mood_rows,
        "genres": genre_rows,
        "instruments": inst_rows,
    }
    for j, ax in enumerate(TONE_AXES):
        cols[ax] = tones[:, j].tolist()

    manifest_path = out_dir / "synthetic_manifest.parquet"
    pq.write_table(pa.table(cols), manifest_path)
    feat_path = out_dir / "features_285.f32"
    features_285.astype("<f4").tofile(feat_path)

    ds = load_manifest(manifest_path)
    feats = load_feature_matrix(feat_path, num_rows=n, input_dim=285)
    dev = torch.device("cpu")
    cfg = DistillationConfig(epochs=6, batch_size=32, lr=3e-3, seed=2027)

    _, kd_targets, t_info = train_teacher_probe(teacher_layers, ds, embedding_dim=64, config=cfg, device=dev)
    kd_path = save_distillation_targets(out_dir / "teacher_kd_targets.safetensors", kd_targets)
    kd_loaded = load_distillation_targets(kd_path)

    student, s_info = train_student_distillation(feats, ds, teacher_targets=kd_loaded, embedding_dim=64, hidden_dim=128, config=cfg, device=dev)
    bin_f32 = export_student_bin(student, out_dir / "semantic_tone_student_fp32.bin", dtype="float32")
    bin_f16 = export_student_bin(student, out_dir / "semantic_tone_student_fp16.bin", dtype="float16")
    onnx_p = export_student_onnx(student, out_dir / "semantic_tone_student.onnx")
    parity = verify_student_onnx_parity(student, bin_f32.path, onnx_p, feats[ds.test_idx], atol=1e-5)
    if not parity.passed:
        raise RuntimeError(f"Parity failed: {parity}")

    proj, p_info = train_projector_mlp(feats, target_512, ds, hidden_dim=128, config=cfg, device=dev)
    proj_bin = export_projector_bin(proj, out_dir / "semantic_tone_projector.bin", dtype="float32")
    proj_onnx = export_projector_onnx(proj, out_dir / "semantic_tone_projector.onnx")

    np_stu, _ = load_student_bin(bin_f32.path, verify_checksum=True)
    pred = np_stu.predict(feats[ds.test_idx])
    metrics = evaluate_multitask_predictions(
        tones_pred=pred.tones,
        channel_probs=pred.channel_probs,
        tag_logits=pred.all_tag_logits,
        tone_true=ds.tone_y[ds.test_idx],
        tone_mask=ds.tone_mask[ds.test_idx],
        channel_true=ds.channel_y[ds.test_idx],
        channel_mask=ds.channel_mask[ds.test_idx],
        tag_true=ds.tag_y[ds.test_idx],
        tag_mask=ds.tag_mask[ds.test_idx],
    )
    rel_sets = [set(ds.genre_rows[int(i)] + ds.channel_rows[int(i)]) for i in ds.test_idx]
    prim_ch = [ds.channel_rows[int(i)][0] if ds.channel_rows[int(i)] else None for i in ds.test_idx]
    knn = evaluate_knn_retrieval(pred.embedding, rel_sets, primary_channels=prim_ch, k_values=(5, 10))
    ds.vocab.save_json(out_dir / "vocab.json")

    summary = {
        "mode": "synthetic_smoke",
        "elapsed_sec": round(time.perf_counter() - t0, 2),
        "teacher": t_info,
        "student": s_info,
        "projector": p_info,
        "exports": {
            "student_fp32_mb": bin_f32.size_mb,
            "student_fp16_mb": bin_f16.size_mb,
            "projector_mb": proj_bin.size_mb,
            "projector_onnx": str(proj_onnx),
        },
        "parity": {
            "max_abs_diff_numpy": parity.max_abs_diff_numpy,
            "max_abs_diff_onnx": parity.max_abs_diff_onnx,
            "passed": parity.passed,
        },
        "test_metrics": metrics,
        "test_knn": knn,
    }
    (out_dir / "smoke_report.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
    return summary


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Rune Semantic Tone offline training & export CLI")
    parser.add_argument("--synthetic-smoke", action="store_true", help="Run a complete offline synthetic smoke test")
    parser.add_argument("--out-dir", type=Path, default=Path("./tmp_semantic_tone_smoke"))

    sub = parser.add_subparsers(dest="command")

    p_t = sub.add_parser("train-teacher", help="Train MultiTaskTeacherProbe and export soft KD targets")
    p_t.add_argument("--manifest", type=Path, required=True)
    p_t.add_argument("--teacher-embeddings", type=Path, required=True)
    p_t.add_argument("--out-dir", type=Path, required=True)
    p_t.add_argument("--epochs", type=int, default=40)
    p_t.add_argument("--embedding-dim", type=int, default=64)

    p_s = sub.add_parser("train-student", help="Train Semantic Tone DSP student and export RNST0001 + ONNX")
    p_s.add_argument("--manifest", type=Path, required=True)
    p_s.add_argument("--features", type=Path, required=True)
    p_s.add_argument("--input-dim", type=int, default=285)
    p_s.add_argument("--teacher-targets", type=Path, default=None)
    p_s.add_argument("--out-dir", type=Path, required=True)
    p_s.add_argument("--epochs", type=int, default=65)
    p_s.add_argument("--embedding-dim", type=int, default=64)

    p_p = sub.add_parser("train-projector", help="Train 285-D -> 512-D CLAP projector (RNPJ0001)")
    p_p.add_argument("--manifest", type=Path, required=True)
    p_p.add_argument("--features", type=Path, required=True)
    p_p.add_argument("--input-dim", type=int, default=285)
    p_p.add_argument("--target-embeddings", type=Path, required=True)
    p_p.add_argument("--out-dir", type=Path, required=True)
    p_p.add_argument("--epochs", type=int, default=80)

    p_e = sub.add_parser("evaluate", help="Evaluate an exported RNST0001 student on test split")
    p_e.add_argument("--manifest", type=Path, required=True)
    p_e.add_argument("--features", type=Path, required=True)
    p_e.add_argument("--input-dim", type=int, default=285)
    p_e.add_argument("--model-bin", type=Path, required=True)
    p_e.add_argument("--vocab", type=Path, default=None)
    p_e.add_argument("--out-json", type=Path, required=True)

    p_x = sub.add_parser("export", help="Re-export a saved PyTorch student checkpoint to RNST0001 + ONNX")
    p_x.add_argument("--checkpoint", type=Path, required=True)
    p_x.add_argument("--out-dir", type=Path, required=True)
    p_x.add_argument("--input-dim", type=int, default=285)
    p_x.add_argument("--embedding-dim", type=int, default=64)

    args = parser.parse_args(list(argv) if argv is not None else None)

    if args.synthetic_smoke:
        summary = run_synthetic_smoke(args.out_dir)
        print(json.dumps(summary, indent=2))
        return 0

    if args.command == "train-teacher":
        args.out_dir.mkdir(parents=True, exist_ok=True)
        ds = load_manifest(args.manifest)
        layers = _load_array(args.teacher_embeddings)
        model, kd, info = train_teacher_probe(
            layers, ds, embedding_dim=args.embedding_dim, config=DistillationConfig(epochs=args.epochs)
        )
        torch.save(model.state_dict(), args.out_dir / "teacher_probe.pt")
        save_distillation_targets(args.out_dir / "teacher_kd_targets.safetensors", kd)
        ds.vocab.save_json(args.out_dir / "vocab.json")
        (args.out_dir / "teacher_report.json").write_text(json.dumps(info, indent=2) + "\n", encoding="utf-8")
        print(json.dumps(info, indent=2))
        return 0

    if args.command == "train-student":
        args.out_dir.mkdir(parents=True, exist_ok=True)
        ds = load_manifest(args.manifest)
        feats = load_feature_matrix(args.features, num_rows=len(ds.track_ids), input_dim=args.input_dim)
        kd = load_distillation_targets(args.teacher_targets) if args.teacher_targets else None
        student, info = train_student_distillation(
            feats, ds, teacher_targets=kd, embedding_dim=args.embedding_dim, config=DistillationConfig(epochs=args.epochs)
        )
        torch.save(student.state_dict(), args.out_dir / "student.pt")
        b32 = export_student_bin(student, args.out_dir / "semantic_tone_student_fp32.bin", dtype="float32")
        b16 = export_student_bin(student, args.out_dir / "semantic_tone_student_fp16.bin", dtype="float16")
        onnx_p = export_student_onnx(student, args.out_dir / "semantic_tone_student.onnx")
        sample_idx = ds.test_idx[:32] if ds.test_idx.size > 0 else ds.val_idx[:32]
        par = verify_student_onnx_parity(student, b32.path, onnx_p, feats[sample_idx], atol=1e-5)
        fp16_diff, fp16_ok = verify_fp16_student_parity(b32.path, b16.path, feats[sample_idx], atol=2e-3)
        ds.vocab.save_json(args.out_dir / "vocab.json")
        out = {
            **info,
            "fp32_mb": b32.size_mb,
            "fp16_mb": b16.size_mb,
            "parity_passed": par.passed,
            "fp16_max_diff": fp16_diff,
            "fp16_passed": fp16_ok,
        }
        (args.out_dir / "student_report.json").write_text(json.dumps(out, indent=2) + "\n", encoding="utf-8")
        print(json.dumps(out, indent=2))
        if not par.passed or not fp16_ok:
            return 1
        return 0

    if args.command == "train-projector":
        args.out_dir.mkdir(parents=True, exist_ok=True)
        ds = load_manifest(args.manifest)
        feats = load_feature_matrix(args.features, num_rows=len(ds.track_ids), input_dim=args.input_dim)
        tgt = _load_array(args.target_embeddings)
        proj, info = train_projector_mlp(feats, tgt, ds, config=DistillationConfig(epochs=args.epochs))
        res = export_projector_bin(proj, args.out_dir / "semantic_tone_projector.bin", dtype="float32")
        export_projector_onnx(proj, args.out_dir / "semantic_tone_projector.onnx")
        out = {**info, "bin_mb": res.size_mb, "sha256": res.sha256}
        (args.out_dir / "projector_report.json").write_text(json.dumps(out, indent=2) + "\n", encoding="utf-8")
        print(json.dumps(out, indent=2))
        return 0

    if args.command == "evaluate":
        vocab_path = args.vocab
        if vocab_path is None:
            for cand in (args.model_bin.parent / "semantic_tone_vocab.json", args.model_bin.parent / "vocab.json"):
                if cand.exists():
                    vocab_path = cand
                    break
        if vocab_path is None or not Path(vocab_path).exists():
            raise FileNotFoundError(
                "Evaluation requires --vocab (or a sibling semantic_tone_vocab.json / vocab.json next to --model-bin) "
                "to prevent rebuilding label column order from evaluation manifest frequencies."
            )
        vocab = VocabManifest.load_json(vocab_path)
        ds = load_manifest(args.manifest, vocab=vocab)
        feats = load_feature_matrix(args.features, num_rows=len(ds.track_ids), input_dim=args.input_dim)
        stu, _ = load_student_bin(args.model_bin, verify_checksum=True)
        pred = stu.predict(feats[ds.test_idx])
        metrics = evaluate_multitask_predictions(
            tones_pred=pred.tones,
            channel_probs=pred.channel_probs,
            tag_logits=pred.all_tag_logits,
            tone_true=ds.tone_y[ds.test_idx],
            tone_mask=ds.tone_mask[ds.test_idx],
            channel_true=ds.channel_y[ds.test_idx],
            channel_mask=ds.channel_mask[ds.test_idx],
            tag_true=ds.tag_y[ds.test_idx],
            tag_mask=ds.tag_mask[ds.test_idx],
        )
        args.out_json.parent.mkdir(parents=True, exist_ok=True)
        args.out_json.write_text(json.dumps(metrics, indent=2) + "\n", encoding="utf-8")
        print(json.dumps(metrics, indent=2))
        return 0

    if args.command == "export":
        from .model import SemanticToneStudentMLP

        args.out_dir.mkdir(parents=True, exist_ok=True)
        m = SemanticToneStudentMLP(input_dim=args.input_dim, embedding_dim=args.embedding_dim)
        m.load_state_dict(torch.load(args.checkpoint, map_location="cpu", weights_only=True))
        b32 = export_student_bin(m, args.out_dir / "semantic_tone_student_fp32.bin", dtype="float32")
        b16 = export_student_bin(m, args.out_dir / "semantic_tone_student_fp16.bin", dtype="float16")
        export_student_onnx(m, args.out_dir / "semantic_tone_student.onnx")
        print(json.dumps({"fp32_mb": b32.size_mb, "fp16_mb": b16.size_mb}, indent=2))
        return 0

    parser.print_help()
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
