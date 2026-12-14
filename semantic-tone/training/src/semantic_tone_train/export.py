"""Exact RNST0001 / RNPJ0001 binary exporters, ONNX export, and numerical parity verification."""

from __future__ import annotations

import hashlib
import inspect
import json
import struct
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Literal

import numpy as np
import onnxruntime as ort
import torch

from .model import ClapProjectorMLP, SemanticToneStudentMLP, SemanticToneStudentNumpy
from .schema import CHANNEL_SLUGS

STUDENT_MAGIC = b"RNST0001"
PROJECTOR_MAGIC = b"RNPJ0001"
SCHEMA_VERSION = 1

_STUDENT_TENSOR_ORDER: tuple[str, ...] = (
    "input_mean",
    "input_std",
    "fc1.weight",
    "fc1.bias",
    "ln1.weight",
    "ln1.bias",
    "fc2.weight",
    "fc2.bias",
    "ln2.weight",
    "ln2.bias",
    "tone_head.weight",
    "tone_head.bias",
    "channel_head.weight",
    "channel_head.bias",
    "channel_temperatures",
    "mtg_tag_head.weight",
    "mtg_tag_head.bias",
    "genre_head.weight",
    "genre_head.bias",
    "instrument_head.weight",
    "instrument_head.bias",
    "embedding_head.weight",
    "embedding_head.bias",
)


@dataclass(frozen=True)
class ExportResult:
    """Metadata returned after exporting a binary artifact."""

    path: Path
    meta_path: Path | None
    size_bytes: int
    size_mb: float
    sha256: str
    dtype: str


@dataclass(frozen=True)
class ParityReport:
    """Numerical parity verification across PyTorch, NumPy (RNST0001), and ONNX Runtime."""

    max_abs_diff_numpy: float
    max_abs_diff_onnx: float
    passed: bool


def _pack_student_rnst(
    named_tensors: list[tuple[str, np.ndarray]],
    *,
    dtype: Literal["float32", "float16"] = "float32",
) -> bytes:
    """Pack RNST0001 binary matching `semantic-tone/src/model.rs` byte-for-byte.

    Layout:
      - 20-byte header: magic(8) + schema_version(u32) + num_tensors(u32) + dtype_code(u32)
      - Directory entries: name_len(u16) + utf8 name + ndim(u8) + shape(u32*ndim) + offset(u64) + byte_len(u64)
      - 8-byte aligned payload region with contiguous little-endian f32 (0) or f16 (1) tensors
    """
    dtype_code = 1 if dtype == "float16" else 0
    np_dt = "<f2" if dtype_code == 1 else "<f4"

    dir_size = sum(2 + len(name.encode("utf-8")) + 1 + 4 * arr.ndim + 16 for name, arr in named_tensors)
    payload_base = (20 + dir_size + 7) & ~7

    header = STUDENT_MAGIC + struct.pack("<III", SCHEMA_VERSION, len(named_tensors), dtype_code)
    directory = bytearray()
    payloads = bytearray()
    cur_offset = payload_base
    for name, arr in named_tensors:
        arr_c = np.ascontiguousarray(arr, dtype=np_dt)
        raw_t = arr_c.tobytes()
        name_b = name.encode("utf-8")
        directory.extend(struct.pack("<H", len(name_b)))
        directory.extend(name_b)
        directory.extend(struct.pack("<B", arr_c.ndim))
        for dim in arr_c.shape:
            directory.extend(struct.pack("<I", int(dim)))
        directory.extend(struct.pack("<QQ", cur_offset, len(raw_t)))
        payloads.extend(raw_t)
        cur_offset += len(raw_t)

    pad = b"\x00" * (payload_base - (20 + len(directory)))
    return header + bytes(directory) + pad + bytes(payloads)


def _unpack_student_rnst(data: bytes) -> dict[str, np.ndarray]:
    """Unpack RNST0001 binary matching `semantic-tone/src/model.rs` byte-for-byte."""
    if len(data) < 20 or data[:8] != STUDENT_MAGIC:
        raise ValueError(f"Invalid RNST0001 magic header: {data[:8]!r}")
    version, num_tensors, dtype_code = struct.unpack_from("<III", data, 8)
    if version != SCHEMA_VERSION:
        raise ValueError(f"Unsupported schema version: {version}")
    if dtype_code not in (0, 1):
        raise ValueError(f"Unsupported dtype_code: {dtype_code}")
    np_dt = "<f2" if dtype_code == 1 else "<f4"

    cursor = 20
    tensors: dict[str, np.ndarray] = {}
    for _ in range(num_tensors):
        (name_len,) = struct.unpack_from("<H", data, cursor)
        cursor += 2
        name = data[cursor : cursor + name_len].decode("utf-8")
        cursor += name_len
        (ndim,) = struct.unpack_from("<B", data, cursor)
        cursor += 1
        shape = tuple(struct.unpack_from(f"<{ndim}I", data, cursor))
        cursor += 4 * ndim
        offset, byte_len = struct.unpack_from("<QQ", data, cursor)
        cursor += 16
        payload = data[offset : offset + byte_len]
        tensors[name] = np.frombuffer(payload, dtype=np_dt).reshape(shape).astype(np.float32, copy=True)
    return tensors


def _pack_projector_rnpj(
    named_tensors: list[tuple[str, np.ndarray]],
    *,
    dtype: Literal["float32", "float16"] = "float32",
    keep_f32_names: set[str] | None = None,
) -> bytes:
    """Pack RNPJ0001 binary matching `semantic-tone/src/sae.rs` byte-for-byte."""
    keep_f32 = keep_f32_names or set()
    raw = bytearray()
    raw.extend(PROJECTOR_MAGIC)
    raw.extend(struct.pack("<II", SCHEMA_VERSION, len(named_tensors)))
    for name, arr in named_tensors:
        use_f16 = (dtype == "float16") and (name not in keep_f32) and arr.ndim >= 2
        dtype_code = 1 if use_f16 else 0
        arr_c = np.ascontiguousarray(arr, dtype="<f2" if use_f16 else "<f4")
        name_b = name.encode("utf-8")
        raw.extend(struct.pack("<H", len(name_b)))
        raw.extend(name_b)
        raw.extend(struct.pack("<B", arr_c.ndim))
        for dim in arr_c.shape:
            raw.extend(struct.pack("<I", int(dim)))
        payload = arr_c.tobytes()
        raw.extend(struct.pack("<BI", dtype_code, len(payload)))
        raw.extend(payload)
    return bytes(raw)


def export_student_bin(
    model: SemanticToneStudentMLP,
    out_path: str | Path,
    *,
    dtype: Literal["float32", "float16"] = "float32",
    max_bytes: int | None = None,
    extra_metadata: dict[str, Any] | None = None,
) -> ExportResult:
    """Export `SemanticToneStudentMLP` to `RNST0001` + companion `.meta.json`."""
    p = Path(out_path)
    p.parent.mkdir(parents=True, exist_ok=True)
    sd = {k: v.detach().cpu().numpy().astype(np.float32) for k, v in model.state_dict().items()}
    named = [(name, sd[name]) for name in _STUDENT_TENSOR_ORDER]
    raw = _pack_student_rnst(named, dtype=dtype)
    if max_bytes is not None and len(raw) > max_bytes:
        raise ValueError(f"Exported artifact {len(raw)} B exceeds max_bytes={max_bytes}")
    p.write_bytes(raw)
    sha = hashlib.sha256(raw).hexdigest()

    meta_p = p.with_suffix(".meta.json")
    meta_doc: dict[str, Any] = {
        "format": "semantic_tone_bin_v1",
        "magic": STUDENT_MAGIC.decode("ascii"),
        "schema_version": SCHEMA_VERSION,
        "dtype": dtype,
        "input_dim": model.input_dim,
        "hidden_dim_1": model.hidden_dim_1,
        "hidden_dim_2": model.hidden_dim_2,
        "embedding_dim": model.embedding_dim,
        "channel_slugs": list(CHANNEL_SLUGS),
        "size_bytes": len(raw),
        "sha256": sha,
    }
    if extra_metadata:
        meta_doc.update(extra_metadata)
    meta_p.write_text(json.dumps(meta_doc, indent=2) + "\n", encoding="utf-8")

    return ExportResult(
        path=p,
        meta_path=meta_p,
        size_bytes=len(raw),
        size_mb=round(len(raw) / (1024 * 1024), 4),
        sha256=sha,
        dtype=dtype,
    )


def load_student_bin(
    path: str | Path,
    *,
    verify_checksum: bool = True,
) -> tuple[SemanticToneStudentNumpy, dict[str, Any]]:
    """Load an `RNST0001` binary into `SemanticToneStudentNumpy` with SHA-256 check."""
    p = Path(path)
    raw = p.read_bytes()
    actual_sha = hashlib.sha256(raw).hexdigest()
    meta_p = p.with_suffix(".meta.json")
    meta: dict[str, Any] = {}
    if meta_p.exists():
        meta = json.loads(meta_p.read_text(encoding="utf-8"))
        if verify_checksum and "sha256" in meta and meta["sha256"] != actual_sha:
            raise ValueError(f"SHA-256 mismatch for {p}: expected {meta['sha256']}, got {actual_sha}")
    tensors = _unpack_student_rnst(raw)
    return SemanticToneStudentNumpy(tensors), meta


def export_projector_bin(
    model: ClapProjectorMLP,
    out_path: str | Path,
    *,
    dtype: Literal["float32", "float16"] = "float32",
    max_bytes: int | None = 1024 * 1024,
    extra_metadata: dict[str, Any] | None = None,
) -> ExportResult:
    """Export `ClapProjectorMLP` to `RNPJ0001` + companion `.meta.json` compatible with `semantic-tone/src/sae.rs`."""
    p = Path(out_path)
    p.parent.mkdir(parents=True, exist_ok=True)
    sd = {k: v.detach().cpu().numpy().astype(np.float32) for k, v in model.state_dict().items()}
    order = ("input_mean", "input_std", "fc1.weight", "fc1.bias", "ln1.weight", "ln1.bias", "fc2.weight", "fc2.bias")
    raw = _pack_projector_rnpj(
        [(k, sd[k]) for k in order],
        dtype=dtype,
        keep_f32_names={"input_mean", "input_std"},
    )
    if max_bytes is not None and len(raw) > max_bytes:
        raise ValueError(f"Projector artifact {len(raw)} B exceeds max_bytes={max_bytes}")
    p.write_bytes(raw)
    sha = hashlib.sha256(raw).hexdigest()

    meta_p = p.with_suffix(".meta.json")
    meta_doc: dict[str, Any] = {
        "format": "semantic_tone_clap_projector_v1",
        "magic": PROJECTOR_MAGIC.decode("ascii"),
        "schema_version": SCHEMA_VERSION,
        "dtype": dtype,
        "input_dim": model.input_dim,
        "hidden_dim": model.hidden_dim,
        "output_dim": model.output_dim,
        "encoder": "laion/clap-htsat-unfused",
        "preprocessing": "per_sample_mean_center_l2_norm",
        "size_bytes": len(raw),
        "sha256": sha,
    }
    if extra_metadata:
        meta_doc.update(extra_metadata)
    meta_p.write_text(json.dumps(meta_doc, indent=2) + "\n", encoding="utf-8")

    return ExportResult(
        path=p,
        meta_path=meta_p,
        size_bytes=len(raw),
        size_mb=round(len(raw) / (1024 * 1024), 4),
        sha256=sha,
        dtype=dtype,
    )


class _StudentOnnxWrapper(torch.nn.Module):
    def __init__(self, model: SemanticToneStudentMLP) -> None:
        super().__init__()
        self.model = model

    def forward(self, features: torch.Tensor) -> tuple[torch.Tensor, ...]:
        out = self.model(features)
        return (
            out["tones"],
            out["channel_probs"],
            out["channel_logits"],
            out["all_tag_logits"],
            out["embedding"],
        )


def _onnx_export_kwargs(opset_version: int) -> dict[str, Any]:
    kwargs: dict[str, Any] = {"opset_version": opset_version}
    if "dynamo" in inspect.signature(torch.onnx.export).parameters:
        kwargs["dynamo"] = False
    return kwargs


def export_student_onnx(
    model: SemanticToneStudentMLP,
    out_path: str | Path,
    *,
    opset_version: int = 17,
) -> Path:
    """Export `SemanticToneStudentMLP` to ONNX."""
    p = Path(out_path)
    p.parent.mkdir(parents=True, exist_ok=True)
    wrapper = _StudentOnnxWrapper(model.cpu().eval())
    dummy = torch.zeros((2, model.input_dim), dtype=torch.float32)
    torch.onnx.export(
        wrapper,
        (dummy,),
        str(p),
        input_names=["features"],
        output_names=["tones", "channel_probs", "channel_logits", "all_tag_logits", "embedding"],
        dynamic_axes={
            "features": {0: "batch"},
            "tones": {0: "batch"},
            "channel_probs": {0: "batch"},
            "channel_logits": {0: "batch"},
            "all_tag_logits": {0: "batch"},
            "embedding": {0: "batch"},
        },
        **_onnx_export_kwargs(opset_version),
    )
    return p


def export_projector_onnx(
    model: ClapProjectorMLP,
    out_path: str | Path,
    *,
    opset_version: int = 17,
) -> Path:
    """Export `ClapProjectorMLP` to ONNX."""
    p = Path(out_path)
    p.parent.mkdir(parents=True, exist_ok=True)
    m = model.cpu().eval()
    dummy = torch.zeros((2, m.input_dim), dtype=torch.float32)
    torch.onnx.export(
        m,
        (dummy,),
        str(p),
        input_names=["features"],
        output_names=["embedding_512"],
        dynamic_axes={"features": {0: "batch"}, "embedding_512": {0: "batch"}},
        **_onnx_export_kwargs(opset_version),
    )
    return p


def _all_finite(*arrays: np.ndarray) -> bool:
    return all(bool(np.all(np.isfinite(a))) for a in arrays)


def verify_student_onnx_parity(
    model: SemanticToneStudentMLP,
    bin_path: str | Path,
    onnx_path: str | Path,
    sample_features: np.ndarray,
    *,
    atol: float = 1e-5,
) -> ParityReport:
    """Verify `< atol` numerical parity across PyTorch, RNST0001 NumPy, and ONNX Runtime."""
    x = np.asarray(sample_features, dtype=np.float32)
    m = model.cpu().eval()
    with torch.no_grad():
        pt = m(torch.from_numpy(x))
    np_model, _ = load_student_bin(bin_path, verify_checksum=True)
    np_out = np_model.predict(x)

    so = ort.SessionOptions()
    so.intra_op_num_threads = 1
    sess = ort.InferenceSession(str(onnx_path), sess_options=so, providers=["CPUExecutionProvider"])
    ort_raw = sess.run(None, {"features": x})
    ort_map = {o.name: arr for o, arr in zip(sess.get_outputs(), ort_raw)}

    pt_t, pt_c, pt_g, pt_e = (
        pt["tones"].numpy(),
        pt["channel_probs"].numpy(),
        pt["all_tag_logits"].numpy(),
        pt["embedding"].numpy(),
    )
    if not _all_finite(
        pt_t, pt_c, pt_g, pt_e,
        np_out.tones, np_out.channel_probs, np_out.all_tag_logits, np_out.embedding,
        ort_map["tones"], ort_map["channel_probs"], ort_map["all_tag_logits"], ort_map["embedding"],
    ):
        return ParityReport(max_abs_diff_numpy=float("nan"), max_abs_diff_onnx=float("nan"), passed=False)

    diff_np = max(
        float(np.max(np.abs(pt_t - np_out.tones))),
        float(np.max(np.abs(pt_c - np_out.channel_probs))),
        float(np.max(np.abs(pt_g - np_out.all_tag_logits))),
        float(np.max(np.abs(pt_e - np_out.embedding))),
    )
    diff_onnx = max(
        float(np.max(np.abs(pt_t - ort_map["tones"]))),
        float(np.max(np.abs(pt_c - ort_map["channel_probs"]))),
        float(np.max(np.abs(pt_g - ort_map["all_tag_logits"]))),
        float(np.max(np.abs(pt_e - ort_map["embedding"]))),
    )
    return ParityReport(
        max_abs_diff_numpy=diff_np,
        max_abs_diff_onnx=diff_onnx,
        passed=bool(np.isfinite(diff_np) and np.isfinite(diff_onnx) and diff_np < atol and diff_onnx < atol),
    )


def verify_fp16_student_parity(
    fp32_bin_path: str | Path,
    fp16_bin_path: str | Path,
    sample_features: np.ndarray,
    *,
    atol: float = 2e-3,
) -> tuple[float, bool]:
    """Verify FP16 RNST0001 output finiteness, unit-norm embeddings, and `< atol` diff vs FP32.

    Checks all prediction heads including tones, calibrated channel probabilities,
    all tag logits (mood/genre/instrument/vocal heads), and L2-normalized embeddings.
    """
    x = np.asarray(sample_features, dtype=np.float32)
    m32, _ = load_student_bin(fp32_bin_path, verify_checksum=True)
    m16, _ = load_student_bin(fp16_bin_path, verify_checksum=True)
    o32 = m32.predict(x)
    o16 = m16.predict(x)
    if not _all_finite(
        o32.tones,
        o32.channel_probs,
        o32.all_tag_logits,
        o32.embedding,
        o16.tones,
        o16.channel_probs,
        o16.all_tag_logits,
        o16.embedding,
    ):
        return float("nan"), False
    norms = np.linalg.norm(o16.embedding, axis=-1)
    if not bool(np.all(np.abs(norms - 1.0) < 1e-3)):
        return float("inf"), False
    diff = max(
        float(np.max(np.abs(o32.tones - o16.tones))),
        float(np.max(np.abs(o32.channel_probs - o16.channel_probs))),
        float(np.max(np.abs(o32.all_tag_logits - o16.all_tag_logits))),
        float(np.max(np.abs(o32.embedding - o16.embedding))),
    )
    return diff, bool(np.isfinite(diff) and diff < atol)
