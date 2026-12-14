"""Deterministic Stage 1 taxonomy loader, acoustic-gate validator, and DAG verifier.

Implements the clean-room statistical and structural gates specified for Semantic Tone V2:
  - Strictly separates raw uncentered unit-sphere concentration R = ||mean(e)||_2,
    centered centroid cosine (`centered_cos`), and regularized covariance-whitened cosine.
  - Enforces `centered_cos >= 0.80` on all N >= 30 hard merges and `R > R_global + 0.04`
    on all retained N >= 30 vocabulary buckets.
  - Routes all N < 30 buckets into a dedicated `small_sample_n_lt_30` audit group without
    ever marking them `acoustic_gate_passed`.
  - Separates Audit Coverage, Effective Mapping Rate (unresolved kept in denominator) +
    Raw Retention Rate, and Erroneous Drops (`count >= 20 == 0`).
  - Verifies pure acyclic DAG `synonym_hierarchy.json` (zero float weights) and exact
    `(59, 64, 32)` `semantic_tone_vocab.json` slots with zero stock-music noise tags.
"""

from __future__ import annotations

import json
from collections import defaultdict
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Mapping, Sequence

import numpy as np

MIN_ACOUSTIC_GATE_N = 30
HARD_MERGE_CENTERED_COS_THRESHOLD = 0.80
CONCENTRATION_MARGIN_DELTA = 0.04
ERRONEOUS_DROP_MIN_COUNT = 20
AUDIT_COVERAGE_ALL_MIN = 0.990
AUDIT_COVERAGE_NON_ASCII_MIN = 0.985

STOCK_MUSIC_NOISE_TAGS: frozenset[str] = frozenset(
    {
        "corporate",
        "advertising",
        "commercial",
        "trailer",
        "documentary",
        "background",
    }
)

EXPECTED_VOCAB_SLOTS: dict[str, int] = {
    "mtg_59": 59,
    "genres_64": 64,
    "instruments_32": 32,
}

LEGACY_V1_TAG_ALIASES: dict[str, str] = {
    "movie": "film",
    "mood:movie": "mood:film",
    "ambiental": "ambient",
    "mood:ambiental": "genre:ambient",
    "mood:game": "genre:game",
}


def raw_spherical_concentration(unit_vectors: np.ndarray) -> float:
    """Compute von Mises-Fisher resultant length R = ||mean(e_i)||_2 on UNCENTERED unit vectors."""
    arr = np.asarray(unit_vectors, dtype=np.float64)
    if arr.ndim == 1:
        arr = arr[None, :]
    if arr.shape[0] == 0:
        return 0.0
    norms = np.linalg.norm(arr, axis=1, keepdims=True)
    unit = np.divide(arr, norms, out=np.zeros_like(arr), where=norms > 0.0)
    return float(np.linalg.norm(np.mean(unit, axis=0)))


def centered_centroid_cosine(
    centroid_a: np.ndarray,
    centroid_b: np.ndarray,
    global_mean: np.ndarray,
) -> float:
    """Compute cosine similarity after subtracting the corpus global mean vector."""
    ca = np.asarray(centroid_a, dtype=np.float64) - np.asarray(global_mean, dtype=np.float64)
    cb = np.asarray(centroid_b, dtype=np.float64) - np.asarray(global_mean, dtype=np.float64)
    na = float(np.linalg.norm(ca))
    nb = float(np.linalg.norm(cb))
    if na == 0.0 or nb == 0.0:
        return 0.0
    return float(np.dot(ca, cb) / (na * nb))


def fit_zca_whitening(
    samples: np.ndarray,
    global_mean: np.ndarray,
    reg_lambda: float = 1e-3,
) -> np.ndarray:
    """Fit regularized ZCA whitening matrix (Sigma + lambda I)^(-1/2)."""
    centered = np.asarray(samples, dtype=np.float64) - np.asarray(global_mean, dtype=np.float64)[None, :]
    cov = (centered.T @ centered) / max(centered.shape[0] - 1, 1)
    eigvals, eigvecs = np.linalg.eigh(cov)
    eigvals = np.maximum(eigvals, 0.0)
    inv_sqrt = 1.0 / np.sqrt(eigvals + float(reg_lambda))
    return (eigvecs * inv_sqrt[None, :]) @ eigvecs.T


def whitened_centroid_cosine(
    centroid_a: np.ndarray,
    centroid_b: np.ndarray,
    global_mean: np.ndarray,
    whitening_matrix: np.ndarray,
) -> float:
    """Compute covariance-whitened cosine similarity using a pre-fit ZCA matrix."""
    wa = whitening_matrix @ (np.asarray(centroid_a, dtype=np.float64) - np.asarray(global_mean, dtype=np.float64))
    wb = whitening_matrix @ (np.asarray(centroid_b, dtype=np.float64) - np.asarray(global_mean, dtype=np.float64))
    na = float(np.linalg.norm(wa))
    nb = float(np.linalg.norm(wb))
    if na == 0.0 or nb == 0.0:
        return 0.0
    return float(np.dot(wa, wb) / (na * nb))


@dataclass(frozen=True)
class BucketStats:
    """Precomputed acoustic statistics for a single (kind, term, origin) bucket."""

    kind: str
    term: str
    origin: str
    row_count: int
    emb_track_count: int
    raw_R: float
    centered_cos_to_target: float | None = None


class EquivalenceTable:
    """Deterministic lookup table compiled from `equivalence_map.json`."""

    def __init__(self, rules: Sequence[Mapping[str, Any]]) -> None:
        self._by_kto: dict[tuple[str, str, str], dict[str, Any]] = {}
        self._by_kt: dict[tuple[str, str], dict[str, Any]] = {}
        for r in rules:
            entry = dict(r)
            k, t, o = str(entry["kind"]), str(entry["term"]), entry.get("origin")
            if o is not None:
                self._by_kto[(k, t, str(o))] = entry
            else:
                self._by_kt[(k, t)] = entry

    @classmethod
    def load_json(cls, path: str | Path) -> "EquivalenceTable":
        data = json.loads(Path(path).read_text(encoding="utf-8"))
        return cls(data.get("rules", []))

    def lookup(self, kind: str, term: str, origin: str | None = None) -> dict[str, Any] | None:
        if origin is not None:
            hit = self._by_kto.get((kind, term, origin))
            if hit is not None:
                return hit
        return self._by_kt.get((kind, term))

    def resolve_target(self, kind: str, term: str, origin: str | None = None) -> str | None:
        """Return canonical 'kind:slug' target if action == 'MAP', else None."""
        rule = self.lookup(kind, term, origin)
        if rule and rule.get("action") == "MAP":
            target = rule.get("target")
            return str(target) if target else None
        return None


def validate_synonym_hierarchy(hierarchy: Mapping[str, Any]) -> dict[str, Any]:
    """Validate `synonym_hierarchy.json` is a pure acyclic DAG with zero float weights or noise tags."""
    errors: list[str] = []
    families = hierarchy.get("families", hierarchy)
    if not isinstance(families, Mapping):
        return {"passed": False, "family_count": 0, "errors": ["synonym_hierarchy must be a mapping"]}

    def _check_no_floats(obj: Any, path: str) -> None:
        if isinstance(obj, float):
            errors.append(f"Forbidden floating-point weight at {path}: {obj}")
        elif isinstance(obj, Mapping):
            for k, v in obj.items():
                _check_no_floats(v, f"{path}.{k}")
        elif isinstance(obj, list):
            for i, v in enumerate(obj):
                _check_no_floats(v, f"{path}[{i}]")

    _check_no_floats(families, "families")

    adj: dict[str, list[str]] = {}
    for parent, children in families.items():
        if not isinstance(children, list) or not all(isinstance(c, str) for c in children):
            errors.append(f"Family '{parent}' must map to list[str]")
            continue
        for c in children:
            slug = c.split(":")[-1]
            if slug in STOCK_MUSIC_NOISE_TAGS:
                errors.append(f"Family '{parent}' contains forbidden stock-music noise tag '{c}'")
        adj[str(parent)] = list(children)

    white, gray, black = 0, 1, 2
    color: dict[str, int] = defaultdict(int)

    def _dfs(u: str) -> None:
        color[u] = gray
        for v in adj.get(u, []):
            if color[v] == gray:
                errors.append(f"Cycle detected involving '{u}' -> '{v}'")
            elif color[v] == white and v in adj:
                _dfs(v)
        color[u] = black

    for node in list(adj.keys()):
        if color[node] == white:
            _dfs(node)

    return {"passed": len(errors) == 0, "family_count": len(adj), "errors": errors}


def validate_vocab_manifest(vocab: Mapping[str, Any]) -> dict[str, Any]:
    """Validate frozen `semantic_tone_vocab.json` has exact (59, 64, 32) slots and zero noise tags."""
    errors: list[str] = []
    counts: dict[str, int] = {}
    for key, expected in EXPECTED_VOCAB_SLOTS.items():
        items = vocab.get(key, vocab.get("mood_tags_59", []) if key == "mtg_59" else [])
        counts[key] = len(items)
        if len(items) != expected:
            errors.append(f"{key}: expected {expected} slots, got {len(items)}")
        if len(items) != len(set(items)):
            errors.append(f"{key}: contains duplicate slugs")
        noise = sorted(set(items) & STOCK_MUSIC_NOISE_TAGS)
        if noise:
            errors.append(f"{key}: contains forbidden stock-music noise tags: {noise}")

    instruments = vocab.get("instruments_32", [])
    if "vocals" not in instruments:
        errors.append("instruments_32: missing required 'vocals' slot")

    moods = vocab.get("mtg_59", vocab.get("mood_tags_59", []))
    if "drama" not in moods or "dramatic" not in moods:
        errors.append("mtg_59: both 'drama' and 'dramatic' must be preserved as separate leaves")

    return {"passed": len(errors) == 0, "slot_counts": counts, "errors": errors}


def evaluate_taxonomy_gates(
    buckets: Sequence[BucketStats],
    table: EquivalenceTable,
    *,
    r_global: float,
    min_acoustic_n: int = MIN_ACOUSTIC_GATE_N,
    hard_merge_cos_threshold: float = HARD_MERGE_CENTERED_COS_THRESHOLD,
    concentration_margin: float = CONCENTRATION_MARGIN_DELTA,
    audit_coverage_all_min: float = AUDIT_COVERAGE_ALL_MIN,
    audit_coverage_non_ascii_min: float = AUDIT_COVERAGE_NON_ASCII_MIN,
) -> dict[str, Any]:
    """Evaluate deterministic Stage 1 acoustic gates and separated coverage metrics."""
    r_gate = float(r_global) + float(concentration_margin)

    total_rows = 0
    non_ascii_total_rows = 0
    mapped_rows = 0
    non_ascii_mapped_rows = 0
    evidenced_drop_rows = 0
    non_ascii_evidenced_drop_rows = 0
    unresolved_rows = 0
    non_ascii_unresolved_rows = 0

    gate_failures: list[dict[str, Any]] = []
    drops_ge_20_missing_reason: list[dict[str, Any]] = []
    erroneous_drops_ge_20: list[dict[str, Any]] = []
    small_sample = {
        "total_buckets": 0,
        "total_rows": 0,
        "mapped_buckets": 0,
        "mapped_rows": 0,
        "dropped_buckets": 0,
        "dropped_rows": 0,
        "unresolved_buckets": 0,
        "unresolved_rows": 0,
        "acoustic_gate_passed_count": 0,  # Invariant: must always remain 0
    }

    for b in buckets:
        nrows = int(b.row_count)
        is_non_ascii = not b.term.isascii()
        is_small = nrows < min_acoustic_n or int(b.emb_track_count) < min_acoustic_n

        total_rows += nrows
        if is_non_ascii:
            non_ascii_total_rows += nrows
        if is_small:
            small_sample["total_buckets"] += 1
            small_sample["total_rows"] += nrows

        rule = table.lookup(b.kind, b.term, b.origin)
        if rule is None:
            unresolved_rows += nrows
            if is_non_ascii:
                non_ascii_unresolved_rows += nrows
            if is_small:
                small_sample["unresolved_buckets"] += 1
                small_sample["unresolved_rows"] += nrows
            continue

        action = rule.get("action")
        if action == "DROP":
            reason = str(rule.get("evidence_reason") or "").strip()
            if nrows >= ERRONEOUS_DROP_MIN_COUNT and not reason:
                drops_ge_20_missing_reason.append(
                    {"kind": b.kind, "term": b.term, "origin": b.origin, "row_count": nrows}
                )
            if rule.get("erroneous_drop", False) and nrows >= ERRONEOUS_DROP_MIN_COUNT:
                erroneous_drops_ge_20.append(
                    {"kind": b.kind, "term": b.term, "origin": b.origin, "row_count": nrows}
                )
            if reason or nrows < ERRONEOUS_DROP_MIN_COUNT:
                evidenced_drop_rows += nrows
                if is_non_ascii:
                    non_ascii_evidenced_drop_rows += nrows
                if is_small:
                    small_sample["dropped_buckets"] += 1
                    small_sample["dropped_rows"] += nrows
            else:
                unresolved_rows += nrows
                if is_non_ascii:
                    non_ascii_unresolved_rows += nrows
        elif action == "MAP":
            target = str(rule.get("target") or "")
            if is_small:
                small_sample["mapped_buckets"] += 1
                small_sample["mapped_rows"] += nrows
            else:
                is_self = f"{b.kind}:{b.term}" == target
                ccos = 1.0 if is_self else b.centered_cos_to_target
                passes_cos = ccos is not None and float(ccos) >= hard_merge_cos_threshold
                passes_r = float(b.raw_R) > r_gate
                if not (passes_cos and passes_r):
                    gate_failures.append(
                        {
                            "kind": b.kind,
                            "term": b.term,
                            "origin": b.origin,
                            "target": target,
                            "row_count": nrows,
                            "centered_cos": ccos,
                            "raw_R": b.raw_R,
                            "R_gate": r_gate,
                            "passes_cos": passes_cos,
                            "passes_R": passes_r,
                        }
                    )
            mapped_rows += nrows
            if is_non_ascii:
                non_ascii_mapped_rows += nrows
        else:
            unresolved_rows += nrows
            if is_non_ascii:
                non_ascii_unresolved_rows += nrows
            if is_small:
                small_sample["unresolved_buckets"] += 1
                small_sample["unresolved_rows"] += nrows

    audit_cov_all = (mapped_rows + evidenced_drop_rows) / max(total_rows, 1)
    audit_cov_na = (
        (non_ascii_mapped_rows + non_ascii_evidenced_drop_rows) / non_ascii_total_rows
        if non_ascii_total_rows > 0
        else 1.0
    )
    eff_all = mapped_rows / max(total_rows - evidenced_drop_rows, 1)
    eff_na = (
        non_ascii_mapped_rows / max(non_ascii_total_rows - non_ascii_evidenced_drop_rows, 1)
        if non_ascii_total_rows > 0
        else 1.0
    )
    raw_ret_all = mapped_rows / max(total_rows, 1)
    raw_ret_na = non_ascii_mapped_rows / non_ascii_total_rows if non_ascii_total_rows > 0 else 1.0

    passed = (
        len(gate_failures) == 0
        and len(drops_ge_20_missing_reason) == 0
        and len(erroneous_drops_ge_20) == 0
        and audit_cov_all >= audit_coverage_all_min
        and audit_cov_na >= audit_coverage_non_ascii_min
        and small_sample["acoustic_gate_passed_count"] == 0
    )

    return {
        "passed": passed,
        "metrics": {
            "audit_coverage_all": round(audit_cov_all, 6),
            "audit_coverage_non_ascii": round(audit_cov_na, 6),
            "effective_mapping_rate_all": round(eff_all, 6),
            "effective_mapping_rate_non_ascii": round(eff_na, 6),
            "raw_retention_rate_all": round(raw_ret_all, 6),
            "raw_retention_rate_non_ascii": round(raw_ret_na, 6),
            "erroneous_drops_count_ge_20": len(erroneous_drops_ge_20),
            "drops_ge_20_missing_reason_count": len(drops_ge_20_missing_reason),
        },
        "small_sample_n_lt_30": small_sample,
        "acoustic_gate_failures": gate_failures,
        "drops_ge_20_missing_reason": drops_ge_20_missing_reason,
        "erroneous_drops_ge_20": erroneous_drops_ge_20,
    }
