"""Self-contained CI unit tests for Stage 1 taxonomy oracle, acoustic gates, DAG, and vocab."""

from __future__ import annotations

import json
from pathlib import Path

import numpy as np
import pytest

from semantic_tone_train.taxonomy import (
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


def test_raw_spherical_concentration_uncentered_vs_centered() -> None:
    """R = ||mean(e_i)||_2 must be computed on uncentered unit vectors (centered global mean is 0)."""
    rng = np.random.default_rng(7)
    base = np.zeros(16, dtype=np.float64)
    base[0] = 1.0
    vecs = base[None, :] + 0.35 * rng.normal(size=(200, 16))
    vecs /= np.linalg.norm(vecs, axis=1, keepdims=True)

    r_val = raw_spherical_concentration(vecs)
    assert 0.4 < r_val < 1.0

    # Subtracting global mean before computing mean norm collapses to ~0
    centered = vecs - np.mean(vecs, axis=0, keepdims=True)
    assert float(np.linalg.norm(np.mean(centered, axis=0))) < 1e-12


def test_centered_and_whitened_centroid_cosine_separation() -> None:
    """Centered and ZCA-whitened cosines distinguish true equivalents from orthogonal cones."""
    rng = np.random.default_rng(42)
    mu = np.zeros(8, dtype=np.float64)
    mu[0] = 0.6

    # Two vectors sharing the cone direction mu[0], identical in residual dim 1 -> high centered_cos
    a = mu + np.array([0.0, 0.5, 0.05, 0.0, 0.0, 0.0, 0.0, 0.0])
    b = mu + np.array([0.0, 0.48, 0.06, 0.0, 0.0, 0.0, 0.0, 0.0])
    # A third vector sharing cone mu[0] but orthogonal residual dim 2 -> low centered_cos
    c = mu + np.array([0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0])

    assert centered_centroid_cosine(a, b, mu) > 0.99
    assert abs(centered_centroid_cosine(a, c, mu)) < 0.05

    samples = mu[None, :] + 0.2 * rng.normal(size=(500, 8))
    w = fit_zca_whitening(samples, mu, reg_lambda=1e-3)
    assert whitened_centroid_cosine(a, b, mu, w) > 0.95
    assert abs(whitened_centroid_cosine(a, c, mu, w)) < 0.2


def test_acoustic_gates_block_drama_merge_and_low_r_sfx_trap() -> None:
    """N >= 30 gates must block centered_cos < 0.80 merges and R <= R_global + 0.04 buckets."""
    r_global = 0.5691
    buckets = [
        BucketStats("tag", "穏やか", "dova", 4936, 4936, raw_R=0.7396, centered_cos_to_target=0.9824),
        BucketStats("tag", "drama", "dova", 1907, 1907, raw_R=0.7100, centered_cos_to_target=0.3689),
        BucketStats("genre", "기타음악", "gongu", 6894, 6894, raw_R=0.4426, centered_cos_to_target=0.0166),
        BucketStats("mood", "calm", "ccmixter", 4, 4, raw_R=0.7000, centered_cos_to_target=0.4847),
    ]

    # Bad table: merges drama -> dramatic and maps gongu:기타음악 -> instrument:guitar
    bad_table = EquivalenceTable(
        [
            {"kind": "tag", "term": "穏やか", "origin": "dova", "action": "MAP", "target": "mood:calm"},
            {"kind": "tag", "term": "drama", "origin": "dova", "action": "MAP", "target": "mood:dramatic"},
            {"kind": "genre", "term": "기타음악", "origin": "gongu", "action": "MAP", "target": "instrument:guitar"},
            {"kind": "mood", "term": "calm", "origin": "ccmixter", "action": "MAP", "target": "mood:calm"},
        ]
    )
    bad_res = evaluate_taxonomy_gates(buckets, bad_table, r_global=r_global)
    assert not bad_res["passed"]
    failed_terms = {f["term"] for f in bad_res["acoustic_gate_failures"]}
    assert failed_terms == {"drama", "기타음악"}
    # Small-sample bucket (N=4) must NEVER be counted as acoustic_gate_passed
    assert bad_res["small_sample_n_lt_30"]["total_buckets"] == 1
    assert bad_res["small_sample_n_lt_30"]["acoustic_gate_passed_count"] == 0

    # Good table: keeps drama distinct, drops gongu:기타음악 with explicit evidence
    good_table = EquivalenceTable(
        [
            {"kind": "tag", "term": "穏やか", "origin": "dova", "action": "MAP", "target": "mood:calm"},
            {"kind": "tag", "term": "drama", "origin": "dova", "action": "MAP", "target": "tag:drama"},
            {
                "kind": "genre",
                "term": "기타음악",
                "origin": "gongu",
                "action": "DROP",
                "target": None,
                "evidence_reason": "Low-R SFX trap (R=0.4426 <= 0.6091, guitar cos=+0.0166)",
            },
            {"kind": "mood", "term": "calm", "origin": "ccmixter", "action": "MAP", "target": "mood:calm"},
        ]
    )
    good_res = evaluate_taxonomy_gates(buckets, good_table, r_global=r_global)
    assert good_res["passed"]
    assert good_res["metrics"]["audit_coverage_all"] == 1.0
    assert good_res["metrics"]["effective_mapping_rate_all"] == 1.0
    # Raw retention rate excludes evidenced DROP (6894 rows) while audit coverage includes it
    assert good_res["metrics"]["raw_retention_rate_all"] < 0.60
    assert good_res["metrics"]["erroneous_drops_count_ge_20"] == 0
    assert good_res["small_sample_n_lt_30"]["acoustic_gate_passed_count"] == 0


def test_drop_ge_20_without_reason_fails_and_unresolved_stays_in_effective_denom() -> None:
    """Missing reason on count >= 20 DROP fails, and unresolved rows reduce Effective Mapping Rate."""
    buckets = [
        BucketStats("tag", "calm", "dova", 1000, 1000, raw_R=0.75, centered_cos_to_target=1.0),
        BucketStats("tag", "noise_meta", "archive_cc", 50, 50, raw_R=0.70),
        BucketStats("tag", "unmapped_term", "archive_cc", 100, 100, raw_R=0.70),
    ]
    table = EquivalenceTable(
        [
            {"kind": "tag", "term": "calm", "origin": "dova", "action": "MAP", "target": "tag:calm"},
            {"kind": "tag", "term": "noise_meta", "origin": "archive_cc", "action": "DROP", "evidence_reason": ""},
        ]
    )
    res = evaluate_taxonomy_gates(buckets, table, r_global=0.5691)
    assert not res["passed"]
    assert res["metrics"]["drops_ge_20_missing_reason_count"] == 1
    assert res["metrics"]["effective_mapping_rate_all"] < 0.90


def test_synonym_hierarchy_dag_rejects_floats_cycles_and_stock_noise() -> None:
    """Synonym hierarchy must be an acyclic DAG with zero floats and zero stock-music noise tags."""
    ok = validate_synonym_hierarchy({"families": {"relaxation": ["calm", "peaceful", "meditative"]}})
    assert ok["passed"] and ok["family_count"] == 1

    bad_float = validate_synonym_hierarchy({"families": {"relaxation": {"calm": 0.75}}})
    assert not bad_float["passed"]

    bad_cycle = validate_synonym_hierarchy({"families": {"a": ["b"], "b": ["a"]}})
    assert not bad_cycle["passed"]

    bad_noise = validate_synonym_hierarchy({"families": {"work": ["corporate", "calm"]}})
    assert not bad_noise["passed"]


def test_vocab_manifest_exact_slots_and_hygiene() -> None:
    """Frozen vocab must enforce exact (59, 64, 32), zero noise tags, vocals, and separate drama/dramatic."""
    moods = ["drama", "dramatic"] + [f"mood_{i}" for i in range(57)]
    genres = [f"genre_{i}" for i in range(64)]
    instruments = ["vocals"] + [f"inst_{i}" for i in range(31)]
    valid = {"mtg_59": moods, "genres_64": genres, "instruments_32": instruments}
    assert validate_vocab_manifest(valid)["passed"]

    # Inject a stock-music noise tag -> must fail
    noisy_moods = [next(iter(STOCK_MUSIC_NOISE_TAGS))] + moods[1:]
    assert not validate_vocab_manifest({"mtg_59": noisy_moods, "genres_64": genres, "instruments_32": instruments})["passed"]

    # Remove drama -> must fail
    no_drama = ["other_mood"] + moods[1:]
    assert not validate_vocab_manifest({"mtg_59": no_drama, "genres_64": genres, "instruments_32": instruments})["passed"]

    # Wrong slot count -> must fail
    assert not validate_vocab_manifest({"mtg_59": moods[:-1], "genres_64": genres, "instruments_32": instruments})["passed"]


_LOCAL_FINAL_DIR = Path(r"C:\Projects\Rune-pj\docs\v2_artifacts\stage1_taxonomy\final")


@pytest.mark.skipif(not _LOCAL_FINAL_DIR.is_dir(), reason="Local Stage 1 final artifacts not present in CI")
def test_local_frozen_stage1_artifacts_integration() -> None:
    """Optional local integration check against frozen Stage 1 deliverables."""
    vocab = json.loads((_LOCAL_FINAL_DIR / "semantic_tone_vocab.json").read_text(encoding="utf-8"))
    hier = json.loads((_LOCAL_FINAL_DIR / "synonym_hierarchy.json").read_text(encoding="utf-8"))
    audit = json.loads((_LOCAL_FINAL_DIR / "stage1_taxonomy_audit.json").read_text(encoding="utf-8"))

    assert validate_vocab_manifest(vocab)["passed"]
    assert validate_synonym_hierarchy(hier)["passed"]
    assert audit["overall_passed"] is True
    assert audit["equivalence_map_audit"]["metrics"]["audit_coverage_all"] >= 0.990
    assert audit["equivalence_map_audit"]["metrics"]["audit_coverage_non_ascii"] >= 0.985
    assert audit["equivalence_map_audit"]["metrics"]["erroneous_drops_count_ge_20"] == 0
    assert audit["equivalence_map_audit"]["small_sample_n_lt_30"]["acoustic_gate_passed_count"] == 0
