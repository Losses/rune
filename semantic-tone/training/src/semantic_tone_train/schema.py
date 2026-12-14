"""Manifest loading, zero-leakage split verification, vocab building, and feature loading."""

from __future__ import annotations

import hashlib
import json
import re
import unicodedata
from collections import Counter
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Sequence

import numpy as np
import pyarrow.parquet as pq
from safetensors.numpy import load_file as load_safetensors_numpy

TONE_AXES: tuple[str, ...] = (
    "valence",
    "arousal",
    "energy",
    "danceability",
    "acousticness",
    "instrumentalness",
)

CHANNEL_SLUGS: tuple[str, ...] = (
    "morning",
    "daytime",
    "evening",
    "night",
    "midnight",
    "energetic",
    "relax",
    "upbeat",
    "mellow",
    "lounge",
    "emotional",
    "dance",
    "extreme",
)

_SEP_RE = re.compile(r"[\s\-/]+")


def normalize_tag(raw: str) -> str:
    """Normalize a tag string using Unicode NFKC, lowercase, and underscore separators."""
    text = unicodedata.normalize("NFKC", str(raw)).strip().lower()
    text = _SEP_RE.sub("_", text)
    text = re.sub(r"_+", "_", text).strip("_")
    return text


def _normalize_tag_list(items: Any) -> list[str]:
    if items is None:
        return []
    if isinstance(items, str):
        parts = [p for p in re.split(r"[;,]", items) if p.strip()]
    else:
        parts = list(items)
    seen: set[str] = set()
    out: list[str] = []
    for p in parts:
        tok = normalize_tag(str(p))
        if tok and tok not in seen:
            seen.add(tok)
            out.append(tok)
    return out


@dataclass(frozen=True)
class VocabManifest:
    """Canonical tag vocabularies built strictly on the training split."""

    channels_13: tuple[str, ...] = CHANNEL_SLUGS
    mood_tags_59: tuple[str, ...] = ()
    genres_64: tuple[str, ...] = ()
    instruments_32: tuple[str, ...] = ()

    def to_dict(self) -> dict[str, Any]:
        return {
            "semantic_tone_channel_slugs": list(self.channels_13),
            "mood_tags_59": list(self.mood_tags_59),
            "genres_64": list(self.genres_64),
            "instruments_32": list(self.instruments_32),
        }

    def fingerprint(self) -> str:
        """Deterministic SHA-256 fingerprint of the ordered vocabulary layout."""
        payload = json.dumps(self.to_dict(), sort_keys=True, separators=(",", ":")).encode("utf-8")
        return hashlib.sha256(payload).hexdigest()

    def save_json(self, path: str | Path) -> Path:
        p = Path(path)
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(json.dumps(self.to_dict(), indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
        return p

    @classmethod
    def load_json(cls, path: str | Path) -> "VocabManifest":
        data = json.loads(Path(path).read_text(encoding="utf-8"))
        return cls(
            channels_13=tuple(data.get("semantic_tone_channel_slugs", data.get("semantic_tone_channels_13", CHANNEL_SLUGS))),
            mood_tags_59=tuple(data.get("mood_tags_59", data.get("mtg_59", []))),
            genres_64=tuple(data.get("genres_64", [])),
            instruments_32=tuple(data.get("instruments_32", [])),
        )


@dataclass
class ManifestDataset:
    """In-memory manifest with strictly verified train/val/test split indices and targets."""

    track_ids: list[str]
    group_keys: list[str]
    splits: list[str]
    train_idx: np.ndarray
    val_idx: np.ndarray
    test_idx: np.ndarray
    tone_y: np.ndarray  # [N, 6] float32
    tone_mask: np.ndarray  # [N, 6] float32
    channel_y: np.ndarray  # [N, 13] float32
    channel_mask: np.ndarray  # [N, 13] float32
    tag_y: np.ndarray  # [N, 155] float32
    tag_mask: np.ndarray  # [N, 155] float32
    vocab: VocabManifest
    channel_rows: list[list[str]]
    mood_rows: list[list[str]]
    genre_rows: list[list[str]]
    instrument_rows: list[list[str]]


def verify_disjoint_splits(
    track_ids: Sequence[str],
    group_keys: Sequence[str],
    splits: Sequence[str],
) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    """Assert strict zero-leakage disjointness across train, val, and test splits."""
    n = len(track_ids)
    if len(group_keys) != n or len(splits) != n:
        raise ValueError("track_ids, group_keys, and splits must have identical lengths.")
    if len(set(track_ids)) != n:
        raise ValueError("Duplicate track_id entries detected in manifest.")

    train_list: list[int] = []
    val_list: list[int] = []
    test_list: list[int] = []
    groups_by_split: dict[str, set[str]] = {"train": set(), "val": set(), "test": set()}

    for i, (gk, sp_raw) in enumerate(zip(group_keys, splits)):
        sp = str(sp_raw).strip().lower()
        if sp not in groups_by_split:
            raise ValueError(f"Unsupported split value {sp_raw!r} at row {i}; expected train/val/test.")
        groups_by_split[sp].add(str(gk))
        if sp == "train":
            train_list.append(i)
        elif sp == "val":
            val_list.append(i)
        else:
            test_list.append(i)

    for a, b in (("train", "val"), ("train", "test"), ("val", "test")):
        overlap = groups_by_split[a] & groups_by_split[b]
        if overlap:
            sample = sorted(overlap)[:5]
            raise ValueError(f"Split leakage detected between {a!r} and {b!r} on group_keys: {sample}")

    return (
        np.asarray(train_list, dtype=np.int64),
        np.asarray(val_list, dtype=np.int64),
        np.asarray(test_list, dtype=np.int64),
    )


def build_train_vocab(rows: Sequence[Sequence[str]], train_idx: np.ndarray, size: int) -> tuple[str, ...]:
    """Select the top-`size` normalized tags strictly from `train_idx` (deterministic tie-break)."""
    counts: Counter[str] = Counter()
    for i in train_idx:
        for tag in rows[int(i)]:
            counts[tag] += 1
    ranked = sorted(counts.items(), key=lambda kv: (-kv[1], kv[0]))
    vocab = [k for k, _ in ranked[:size]]
    while len(vocab) < size:
        vocab.append(f"__pad_{len(vocab)}")
    return tuple(vocab)


def _encode_multihot(
    rows: Sequence[Sequence[str]],
    vocab: Sequence[str],
    width: int,
) -> tuple[np.ndarray, np.ndarray]:
    index = {tok: j for j, tok in enumerate(vocab) if not tok.startswith("__pad_")}
    n = len(rows)
    y = np.zeros((n, width), dtype=np.float32)
    mask = np.zeros((n, width), dtype=np.float32)
    for i, items in enumerate(rows):
        matched = [index[t] for t in items if t in index]
        if matched:
            mask[i, :] = 1.0
            for j in matched:
                y[i, j] = 1.0
    return y, mask


def load_manifest(
    path: str | Path,
    *,
    vocab: VocabManifest | None = None,
) -> ManifestDataset:
    """Load a local Parquet or JSONL manifest and build strictly leak-free targets."""
    p = Path(path)
    if not p.exists():
        raise FileNotFoundError(f"Manifest file not found: {p}")

    if p.suffix.lower() == ".parquet":
        tbl = pq.read_table(p)
        cols = set(tbl.column_names)
        data = {c: tbl.column(c).to_pylist() for c in cols}
        n = tbl.num_rows
    elif p.suffix.lower() in {".jsonl", ".ndjson"}:
        records = [json.loads(line) for line in p.read_text(encoding="utf-8").splitlines() if line.strip()]
        n = len(records)
        cols = set().union(*(r.keys() for r in records)) if records else set()
        data = {c: [r.get(c) for r in records] for c in cols}
    else:
        raise ValueError(f"Unsupported manifest extension: {p.suffix}")

    for req in ("track_id", "group_key", "split"):
        if req not in data:
            raise KeyError(f"Manifest missing required column {req!r}")

    track_ids = [str(x) for x in data["track_id"]]
    group_keys = [str(x) for x in data["group_key"]]
    splits = [str(x).strip().lower() for x in data["split"]]
    train_idx, val_idx, test_idx = verify_disjoint_splits(track_ids, group_keys, splits)

    ch_col = "channels_13" if "channels_13" in data else None
    mood_col = "mood_tags" if "mood_tags" in data else None
    genre_col = "genres" if "genres" in data else None
    inst_col = "instruments" if "instruments" in data else None

    channel_rows = [_normalize_tag_list(x) for x in (data[ch_col] if ch_col else [None] * n)]
    mood_rows = [_normalize_tag_list(x) for x in (data[mood_col] if mood_col else [None] * n)]
    genre_rows = [_normalize_tag_list(x) for x in (data[genre_col] if genre_col else [None] * n)]
    instrument_rows = [_normalize_tag_list(x) for x in (data[inst_col] if inst_col else [None] * n)]

    if vocab is None:
        vocab = VocabManifest(
            channels_13=CHANNEL_SLUGS,
            mood_tags_59=build_train_vocab(mood_rows, train_idx, 59),
            genres_64=build_train_vocab(genre_rows, train_idx, 64),
            instruments_32=build_train_vocab(instrument_rows, train_idx, 32),
        )

    channel_y, channel_mask = _encode_multihot(channel_rows, vocab.channels_13, 13)
    mood_y, mood_mask = _encode_multihot(mood_rows, vocab.mood_tags_59, 59)
    genre_y, genre_mask = _encode_multihot(genre_rows, vocab.genres_64, 64)
    inst_y, inst_mask = _encode_multihot(instrument_rows, vocab.instruments_32, 32)
    tag_y = np.concatenate([mood_y, genre_y, inst_y], axis=1)
    tag_mask = np.concatenate([mood_mask, genre_mask, inst_mask], axis=1)

    tone_y = np.zeros((n, 6), dtype=np.float32)
    tone_mask = np.zeros((n, 6), dtype=np.float32)
    for j, axis in enumerate(TONE_AXES):
        if axis not in data:
            continue
        for i, val in enumerate(data[axis]):
            if val is not None:
                fv = float(val)
                if np.isfinite(fv):
                    tone_y[i, j] = np.clip(fv, 0.0, 1.0)
                    tone_mask[i, j] = 1.0

    return ManifestDataset(
        track_ids=track_ids,
        group_keys=group_keys,
        splits=splits,
        train_idx=train_idx,
        val_idx=val_idx,
        test_idx=test_idx,
        tone_y=tone_y,
        tone_mask=tone_mask,
        channel_y=channel_y,
        channel_mask=channel_mask,
        tag_y=tag_y,
        tag_mask=tag_mask,
        vocab=vocab,
        channel_rows=channel_rows,
        mood_rows=mood_rows,
        genre_rows=genre_rows,
        instrument_rows=instrument_rows,
    )


def load_feature_matrix(
    path: str | Path,
    *,
    num_rows: int,
    input_dim: int,
    safetensors_key: str = "features",
) -> np.ndarray:
    """Load contiguous native-Rust DSP feature matrix (`features_285.f32`, `.npy`, or `.safetensors`)."""
    p = Path(path)
    if not p.exists():
        raise FileNotFoundError(f"Feature matrix not found: {p}")

    suf = p.suffix.lower()
    if suf in {".f32", ".bin"}:
        arr = np.fromfile(p, dtype="<f4")
        if arr.size != num_rows * input_dim:
            raise ValueError(f"Expected {num_rows * input_dim} float32 values in {p}, got {arr.size}")
        mat = arr.reshape(num_rows, input_dim).astype(np.float32, copy=False)
    elif suf == ".npy":
        mat = np.load(p).astype(np.float32, copy=False)
        if mat.shape != (num_rows, input_dim):
            raise ValueError(f"Expected shape {(num_rows, input_dim)} in {p}, got {mat.shape}")
    elif suf == ".safetensors":
        tensors = load_safetensors_numpy(str(p))
        key = safetensors_key if safetensors_key in tensors else next(iter(tensors.keys()))
        mat = np.asarray(tensors[key], dtype=np.float32)
        if mat.shape != (num_rows, input_dim):
            raise ValueError(f"Expected shape {(num_rows, input_dim)} in {p}, got {mat.shape}")
    else:
        raise ValueError(f"Unsupported feature matrix format: {p.suffix}")

    if not np.all(np.isfinite(mat)):
        raise ValueError(f"Non-finite values detected in feature matrix: {p}")
    return np.ascontiguousarray(mat, dtype=np.float32)
