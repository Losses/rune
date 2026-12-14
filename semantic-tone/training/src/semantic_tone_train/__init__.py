"""Offline training, distillation, evaluation, and export toolkit for Rune Semantic Tone.

Uses PEP 562 lazy attribute loading so base-only installations (without optional `torch`
or `onnxruntime` extras) can import schema and evaluation utilities cleanly.
"""

from __future__ import annotations

import importlib
from typing import Any

from .eval import (
    evaluate_energetic_diagnostics,
    evaluate_knn_retrieval,
    evaluate_multitask_predictions,
    validate_evaluation_metrics,
)
from .schema import (
    CHANNEL_SLUGS,
    ENERGETIC_CHANNEL_INDEX,
    ENERGETIC_EXCLUDED_TOPICAL_TAGS,
    TONE_AXES,
    UPBEAT_CHANNEL_INDEX,
    ManifestDataset,
    VocabManifest,
    apply_positive_only_unknown_mask,
    build_train_vocab,
    load_feature_matrix,
    load_manifest,
    load_sibling_adjacency,
    verify_disjoint_splits,
)
from .taxonomy import (
    CONCENTRATION_MARGIN_DELTA,
    HARD_MERGE_CENTERED_COS_THRESHOLD,
    LEGACY_V1_TAG_ALIASES,
    MIN_ACOUSTIC_GATE_N,
    STOCK_MUSIC_NOISE_TAGS,
    BucketStats,
    EquivalenceTable,
    centered_centroid_cosine,
    evaluate_taxonomy_gates,
    fit_zca_whitening,
    raw_spherical_concentration,
    validate_synonym_hierarchy,
    validate_vocab_manifest,
    whitened_centroid_cosine,
)

_LAZY_EXPORTS: dict[str, tuple[str, str]] = {
    "DistillationConfig": (".distill", "DistillationConfig"),
    "StandardizedPruner": (".distill", "StandardizedPruner"),
    "fit_channel_temperatures": (".distill", "fit_channel_temperatures"),
    "fuse_dual_teacher_targets": (".distill", "fuse_dual_teacher_targets"),
    "preprocess_htsat_projector_targets": (".distill", "preprocess_htsat_projector_targets"),
    "train_clap_super_teacher": (".distill", "train_clap_super_teacher"),
    "train_projector_mlp": (".distill", "train_projector_mlp"),
    "train_student_distillation": (".distill", "train_student_distillation"),
    "train_teacher_probe": (".distill", "train_teacher_probe"),
    "export_projector_bin": (".export", "export_projector_bin"),
    "export_projector_onnx": (".export", "export_projector_onnx"),
    "export_student_bin": (".export", "export_student_bin"),
    "export_student_onnx": (".export", "export_student_onnx"),
    "load_student_bin": (".export", "load_student_bin"),
    "verify_student_onnx_parity": (".export", "verify_student_onnx_parity"),
    "CLAP_4_ENCODERS": (".model", "CLAP_4_ENCODERS"),
    "Clap4SuperTeacherMLP": (".model", "Clap4SuperTeacherMLP"),
    "ClapProjectorMLP": (".model", "ClapProjectorMLP"),
    "DistillationTargets": (".model", "DistillationTargets"),
    "MultiTaskTeacherProbe": (".model", "MultiTaskTeacherProbe"),
    "PROJECTOR_TARGET_ENCODER": (".model", "PROJECTOR_TARGET_ENCODER"),
    "SemanticToneStudentMLP": (".model", "SemanticToneStudentMLP"),
    "SemanticToneStudentNumpy": (".model", "SemanticToneStudentNumpy"),
    "StudentOutputs": (".model", "StudentOutputs"),
    "load_distillation_targets": (".model", "load_distillation_targets"),
    "save_distillation_targets": (".model", "save_distillation_targets"),
}

__all__ = [
    "CHANNEL_SLUGS",
    "ENERGETIC_CHANNEL_INDEX",
    "ENERGETIC_EXCLUDED_TOPICAL_TAGS",
    "TONE_AXES",
    "UPBEAT_CHANNEL_INDEX",
    "ManifestDataset",
    "VocabManifest",
    "apply_positive_only_unknown_mask",
    "build_train_vocab",
    "evaluate_energetic_diagnostics",
    "evaluate_knn_retrieval",
    "evaluate_multitask_predictions",
    "validate_evaluation_metrics",
    "load_feature_matrix",
    "load_manifest",
    "load_sibling_adjacency",
    "verify_disjoint_splits",
    "CONCENTRATION_MARGIN_DELTA",
    "HARD_MERGE_CENTERED_COS_THRESHOLD",
    "LEGACY_V1_TAG_ALIASES",
    "MIN_ACOUSTIC_GATE_N",
    "STOCK_MUSIC_NOISE_TAGS",
    "BucketStats",
    "EquivalenceTable",
    "centered_centroid_cosine",
    "evaluate_taxonomy_gates",
    "fit_zca_whitening",
    "raw_spherical_concentration",
    "validate_synonym_hierarchy",
    "validate_vocab_manifest",
    "whitened_centroid_cosine",
    *_LAZY_EXPORTS.keys(),
]


def __getattr__(name: str) -> Any:
    if name in _LAZY_EXPORTS:
        mod_rel, attr = _LAZY_EXPORTS[name]
        mod = importlib.import_module(mod_rel, __name__)
        return getattr(mod, attr)
    raise AttributeError(f"module {__name__!r} has no attribute {name!r}")
