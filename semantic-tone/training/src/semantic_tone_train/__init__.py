"""Offline training, distillation, evaluation, and export toolkit for Rune Semantic Tone."""

from .distill import (
    DistillationConfig,
    StandardizedPruner,
    fit_channel_temperatures,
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
    verify_student_onnx_parity,
)
from .model import (
    CHANNEL_SLUGS,
    TONE_AXES,
    ClapProjectorMLP,
    DistillationTargets,
    MultiTaskTeacherProbe,
    SemanticToneStudentMLP,
    SemanticToneStudentNumpy,
    StudentOutputs,
    load_distillation_targets,
    save_distillation_targets,
)
from .schema import (
    ManifestDataset,
    VocabManifest,
    build_train_vocab,
    load_feature_matrix,
    load_manifest,
    verify_disjoint_splits,
)

__all__ = [
    "CHANNEL_SLUGS",
    "TONE_AXES",
    "ClapProjectorMLP",
    "DistillationConfig",
    "DistillationTargets",
    "ManifestDataset",
    "MultiTaskTeacherProbe",
    "SemanticToneStudentMLP",
    "SemanticToneStudentNumpy",
    "StandardizedPruner",
    "StudentOutputs",
    "VocabManifest",
    "build_train_vocab",
    "evaluate_knn_retrieval",
    "evaluate_multitask_predictions",
    "export_projector_bin",
    "export_projector_onnx",
    "export_student_bin",
    "export_student_onnx",
    "fit_channel_temperatures",
    "load_distillation_targets",
    "load_feature_matrix",
    "load_manifest",
    "load_student_bin",
    "save_distillation_targets",
    "train_projector_mlp",
    "train_student_distillation",
    "train_teacher_probe",
    "verify_disjoint_splits",
    "verify_student_onnx_parity",
]
