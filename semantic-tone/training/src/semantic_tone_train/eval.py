"""Masked MIR evaluation metrics: ROC-AUC, PR-AUC, ECE, Tone R^2/r/MAE, and k-NN retrieval."""

from __future__ import annotations

from typing import Any, Sequence

import numpy as np
from scipy.stats import pearsonr
from sklearn.metrics import average_precision_score, r2_score, roc_auc_score


def _sigmoid(x: np.ndarray) -> np.ndarray:
    return 1.0 / (1.0 + np.exp(-np.clip(x, -60.0, 60.0)))


def _expected_calibration_error(y_true: np.ndarray, y_prob: np.ndarray, n_bins: int = 15) -> float:
    if y_true.size == 0:
        return 0.0
    edges = np.linspace(0.0, 1.0, n_bins + 1)
    ece = 0.0
    n = float(y_true.size)
    for b in range(n_bins):
        lo, hi = edges[b], edges[b + 1]
        in_bin = (y_prob >= lo) & (y_prob <= hi if b == n_bins - 1 else y_prob < hi)
        cnt = int(np.sum(in_bin))
        if cnt == 0:
            continue
        acc = float(np.mean(y_true[in_bin]))
        conf = float(np.mean(y_prob[in_bin]))
        ece += (cnt / n) * abs(acc - conf)
    return float(ece)


def _eval_multilabel_block(
    y_true: np.ndarray,
    y_prob: np.ndarray,
    mask: np.ndarray,
) -> dict[str, Any]:
    rocs: list[float] = []
    prs: list[float] = []
    eces: list[float] = []
    flat_t: list[np.ndarray] = []
    flat_p: list[np.ndarray] = []
    for c in range(y_true.shape[1]):
        m = mask[:, c] > 0.5
        if int(m.sum()) < 2:
            continue
        yt = y_true[m, c]
        yp = y_prob[m, c]
        flat_t.append(yt)
        flat_p.append(yp)
        eces.append(_expected_calibration_error(yt, yp))
        if yt.min() == yt.max():
            continue
        rocs.append(float(roc_auc_score(yt, yp)))
        prs.append(float(average_precision_score(yt, yp)))

    micro_roc = 0.0
    micro_pr = 0.0
    if flat_t:
        ft = np.concatenate(flat_t)
        fp = np.concatenate(flat_p)
        if ft.min() != ft.max():
            micro_roc = float(roc_auc_score(ft, fp))
            micro_pr = float(average_precision_score(ft, fp))

    return {
        "macro_roc_auc": round(float(np.mean(rocs)), 4) if rocs else 0.0,
        "micro_roc_auc": round(micro_roc, 4),
        "macro_pr_auc": round(float(np.mean(prs)), 4) if prs else 0.0,
        "micro_pr_auc": round(micro_pr, 4),
        "macro_ece": round(float(np.mean(eces)), 4) if eces else 0.0,
        "evaluated_classes": len(rocs),
    }


def evaluate_multitask_predictions(
    *,
    tones_pred: np.ndarray,
    channel_probs: np.ndarray,
    tag_logits: np.ndarray,
    tone_true: np.ndarray,
    tone_mask: np.ndarray,
    channel_true: np.ndarray,
    channel_mask: np.ndarray,
    tag_true: np.ndarray,
    tag_mask: np.ndarray,
) -> dict[str, Any]:
    """Evaluate 13 channels (incl. ToD-5 & Mood-8), 155 tags, and 6 continuous Tone axes."""
    tag_probs = _sigmoid(tag_logits)
    ch13 = _eval_multilabel_block(channel_true, channel_probs, channel_mask)
    tod5 = _eval_multilabel_block(channel_true[:, :5], channel_probs[:, :5], channel_mask[:, :5])
    mood8 = _eval_multilabel_block(channel_true[:, 5:], channel_probs[:, 5:], channel_mask[:, 5:])
    ch13["tod5_macro_roc_auc"] = tod5["macro_roc_auc"]
    ch13["mood8_macro_roc_auc"] = mood8["macro_roc_auc"]

    mood59 = _eval_multilabel_block(tag_true[:, :59], tag_probs[:, :59], tag_mask[:, :59])
    gen64 = _eval_multilabel_block(tag_true[:, 59:123], tag_probs[:, 59:123], tag_mask[:, 59:123])
    inst32 = _eval_multilabel_block(tag_true[:, 123:155], tag_probs[:, 123:155], tag_mask[:, 123:155])

    maes, r2s, rs = [], [], []
    for j in range(tone_true.shape[1]):
        m = tone_mask[:, j] > 0.5
        if int(m.sum()) < 3:
            continue
        yt = tone_true[m, j]
        yp = tones_pred[m, j]
        maes.append(float(np.mean(np.abs(yt - yp))))
        ss_tot = float(np.sum((yt - np.mean(yt)) ** 2))
        if ss_tot > 1e-12:
            r2s.append(float(r2_score(yt, yp)))
        if np.std(yt) > 1e-6 and np.std(yp) > 1e-6:
            rs.append(float(pearsonr(yt, yp).statistic))

    return {
        "channels_13": ch13,
        "mood_tags_59": mood59,
        "genres_64": gen64,
        "instruments_32": inst32,
        "tones_6": {
            "macro_mae": round(float(np.mean(maes)), 4) if maes else 0.0,
            "macro_r2": round(float(np.mean(r2s)), 4) if r2s else 0.0,
            "macro_pearson_r": round(float(np.mean(rs)), 4) if rs else 0.0,
        },
    }


def evaluate_knn_retrieval(
    embeddings: np.ndarray,
    relevance_sets: Sequence[set[str]],
    *,
    primary_channels: Sequence[str | None] | None = None,
    k_values: Sequence[int] = (5, 10),
) -> dict[str, dict[str, float]]:
    """Evaluate L2-normalized k-NN retrieval (nDCG@K, Precision@K, ChannelCoherence@K)."""
    n = embeddings.shape[0]
    if n < 2:
        return {}
    emb = embeddings / np.maximum(np.linalg.norm(embeddings, axis=1, keepdims=True), 1e-8)
    sim = emb @ emb.T
    np.fill_diagonal(sim, -np.inf)

    max_k = min(max(k_values), n - 1)
    top_idx = np.argsort(-sim, axis=1)[:, :max_k]

    # Precompute corpus-wide relevant counts per query for exact IDCG@K
    inv_index: dict[str, set[int]] = {}
    for idx_j, rel_j in enumerate(relevance_sets):
        for tag in rel_j:
            inv_index.setdefault(tag, set()).add(idx_j)

    total_relevant = np.zeros((n,), dtype=np.int64)
    for i, rel_i in enumerate(relevance_sets):
        if not rel_i:
            continue
        union_hits: set[int] = set()
        for tag in rel_i:
            union_hits.update(inv_index[tag])
        union_hits.discard(i)
        total_relevant[i] = len(union_hits)

    out: dict[str, dict[str, float]] = {}
    for k in k_values:
        ke = min(int(k), max_k)
        ndcgs, precs, cohs = [], [], []
        discounts = 1.0 / np.log2(np.arange(2, ke + 2, dtype=np.float64))
        for i in range(n):
            rel_i = relevance_sets[i]
            n_rel = int(total_relevant[i])
            if not rel_i or n_rel == 0:
                continue
            nbrs = top_idx[i, :ke]
            hits = np.array([1.0 if (rel_i & relevance_sets[int(j)]) else 0.0 for j in nbrs], dtype=np.float64)
            precs.append(float(np.mean(hits)))
            dcg = float(np.sum(hits * discounts))
            ideal_hits = min(ke, n_rel)
            idcg = float(np.sum(discounts[:ideal_hits]))
            ndcgs.append(dcg / idcg if idcg > 0 else 0.0)
            if primary_channels is not None and primary_channels[i] is not None:
                c_hits = [1.0 if primary_channels[int(j)] == primary_channels[i] else 0.0 for j in nbrs]
                cohs.append(float(np.mean(c_hits)))
        out[f"k={ke}"] = {
            "ndcg": round(float(np.mean(ndcgs)), 4) if ndcgs else 0.0,
            "precision": round(float(np.mean(precs)), 4) if precs else 0.0,
            "channel_coherence": round(float(np.mean(cohs)), 4) if cohs else 0.0,
        }
    return out
