"""Multi-task Teacher Probe, Knowledge Distillation Student, Projector trainers, and StandardizedPruner."""

from __future__ import annotations

from dataclasses import dataclass
from typing import Any, Sequence

import numpy as np
import torch
import torch.nn as nn
import torch.nn.functional as F
from scipy.optimize import minimize_scalar

from .model import (
    Clap4SuperTeacherMLP,
    ClapProjectorMLP,
    DistillationTargets,
    MultiTaskTeacherProbe,
    SemanticToneStudentMLP,
)
from .schema import ManifestDataset


@dataclass(frozen=True)
class DistillationConfig:
    """Hyperparameters for offline Teacher Probe and Student KD training."""

    epochs: int = 60
    batch_size: int = 192
    lr: float = 1.5e-3
    weight_decay: float = 1e-4
    kd_temperature: float = 2.0
    kd_logit_weight: float = 0.65
    kd_tone_weight: float = 0.60
    kd_emb_cos_weight: float = 1.0
    kd_emb_gram_weight: float = 0.5
    feature_jitter_std: float = 0.04
    ema_decay: float = 0.96
    seed: int = 2027
    modality_dropout_prob: float = 0.0  # V2 recommended: 0.15-0.20 (e.g. 0.175) on [61..285]
    fallback_kl_weight: float = 0.5
    fallback_kl_temp: float = 2.0  # Explicit T_train for 61-D stop-gradient self-consistency KL
    use_fp16_amp: bool = False  # Strictly torch.float16 on CUDA (NEVER bfloat16)


class StandardizedPruner:
    """Scale-invariant feature importance ranking using `|w_i| * sigma_i`."""

    def __init__(
        self,
        weights: np.ndarray,
        sigmas: np.ndarray,
        feature_names: Sequence[str] | None = None,
    ) -> None:
        w = np.asarray(weights, dtype=np.float64)
        s = np.asarray(sigmas, dtype=np.float64)
        if w.shape != s.shape or w.ndim != 1:
            raise ValueError("weights and sigmas must be 1-D arrays of identical shape.")
        self.weights = w
        self.sigmas = s
        self.names = list(feature_names) if feature_names is not None else [f"f_{i}" for i in range(w.size)]

    def importance(self) -> np.ndarray:
        return np.abs(self.weights) * np.maximum(self.sigmas, 1e-12)

    def ranking(self) -> list[dict[str, Any]]:
        imp = self.importance()
        order = np.argsort(-imp)
        return [
            {
                "rank": int(r + 1),
                "index": int(idx),
                "name": self.names[int(idx)],
                "standardized_importance": float(imp[int(idx)]),
            }
            for r, idx in enumerate(order)
        ]


def _compute_pos_weights(y: np.ndarray, mask: np.ndarray, max_weight: float = 5.0) -> torch.Tensor:
    pos = (y * mask).sum(axis=0)
    tot = mask.sum(axis=0)
    neg = np.maximum(tot - pos, 0.0)
    ratio = np.where(pos > 0, np.sqrt(neg / np.maximum(pos, 1.0)), 1.0)
    return torch.from_numpy(np.clip(ratio, 1.0, max_weight).astype(np.float32))


def _masked_bce(
    logits: torch.Tensor,
    targets: torch.Tensor,
    mask: torch.Tensor,
    pos_weight: torch.Tensor,
) -> torch.Tensor:
    loss = F.binary_cross_entropy_with_logits(logits, targets, pos_weight=pos_weight, reduction="none")
    denom = mask.sum().clamp_min(1.0)
    return (loss * mask).sum() / denom


def _soft_logit_kl(student_logits: torch.Tensor, teacher_logits: torch.Tensor, temp: float) -> torch.Tensor:
    p_t = torch.sigmoid(teacher_logits / temp)
    loss = F.binary_cross_entropy_with_logits(student_logits / temp, p_t, reduction="mean")
    return loss * (temp * temp)


def fit_channel_temperatures(
    val_logits: np.ndarray,
    val_y: np.ndarray,
    val_mask: np.ndarray,
) -> np.ndarray:
    """Fit per-channel post-hoc temperature scaling strictly on the validation split."""
    n_ch = val_logits.shape[1]
    temps = np.ones((n_ch,), dtype=np.float32)
    for c in range(n_ch):
        m = val_mask[:, c] > 0.5
        if m.sum() < 10:
            continue
        zc = val_logits[m, c].astype(np.float64)
        yc = val_y[m, c].astype(np.float64)

        def _nll(t: float) -> float:
            p = 1.0 / (1.0 + np.exp(-np.clip(zc / t, -30.0, 30.0)))
            p = np.clip(p, 1e-7, 1.0 - 1e-7)
            return float(-np.mean(yc * np.log(p) + (1.0 - yc) * np.log(1.0 - p)))

        res = minimize_scalar(_nll, bounds=(0.25, 4.0), method="bounded")
        if res.success and np.isfinite(res.x):
            temps[c] = float(res.x)
    return temps


def _supcon_cosine_loss(emb: torch.Tensor, labels: torch.Tensor) -> torch.Tensor:
    """Lightweight multi-label cosine alignment loss using label overlap affinity."""
    sim = emb @ emb.T
    aff = labels @ labels.T
    pos = (aff > 0.5).float()
    eye = torch.eye(emb.shape[0], device=emb.device)
    pos = pos * (1.0 - eye)
    if pos.sum() < 1.0:
        return emb.new_tensor(0.0)
    return ((1.0 - sim) * pos).sum() / pos.sum().clamp_min(1.0)


def _require_non_empty_splits(dataset: ManifestDataset) -> tuple[np.ndarray, np.ndarray]:
    if dataset.train_idx.size == 0:
        raise ValueError("Manifest train split is empty; at least 1 training sample is required.")
    if dataset.val_idx.size == 0:
        raise ValueError("Manifest val split is empty; at least 1 validation sample is required.")
    return dataset.train_idx, dataset.val_idx


def _batched_val_loss(
    model: nn.Module,
    x_all: np.ndarray,
    val_idx: np.ndarray,
    dataset: ManifestDataset,
    pw_ch: torch.Tensor,
    pw_tg: torch.Tensor,
    *,
    tag_key: str,
    batch_size: int,
    device: torch.device,
) -> float:
    """Compute exact batched validation loss (tone + channel + tag) without loading full val tensor onto GPU."""
    tone_num, tone_den = 0.0, 0.0
    ch_num, ch_den = 0.0, 0.0
    tg_num, tg_den = 0.0, 0.0
    with torch.no_grad():
        for i in range(0, len(val_idx), batch_size):
            idx = val_idx[i : i + batch_size]
            xb = torch.from_numpy(x_all[idx]).to(device, dtype=torch.float32)
            ty = torch.from_numpy(dataset.tone_y[idx]).to(device)
            tm = torch.from_numpy(dataset.tone_mask[idx]).to(device)
            cy = torch.from_numpy(dataset.channel_y[idx]).to(device)
            cm = torch.from_numpy(dataset.channel_mask[idx]).to(device)
            gy = torch.from_numpy(dataset.tag_y[idx]).to(device)
            gm = torch.from_numpy(dataset.tag_mask[idx]).to(device)
            vo = model(xb)

            tone_num += float((F.smooth_l1_loss(vo["tones"], ty, reduction="none") * tm).sum().item())
            tone_den += float(tm.sum().item())
            ch_l = F.binary_cross_entropy_with_logits(vo["channel_logits"], cy, pos_weight=pw_ch, reduction="none")
            ch_num += float((ch_l * cm).sum().item())
            ch_den += float(cm.sum().item())
            tg_l = F.binary_cross_entropy_with_logits(vo[tag_key], gy, pos_weight=pw_tg, reduction="none")
            tg_num += float((tg_l * gm).sum().item())
            tg_den += float(gm.sum().item())

    return (
        (tone_num / max(tone_den, 1.0))
        + (ch_num / max(ch_den, 1.0))
        + (tg_num / max(tg_den, 1.0))
    )


def _batched_val_channel_logits(
    model: nn.Module,
    x_all: np.ndarray,
    val_idx: np.ndarray,
    *,
    batch_size: int,
    device: torch.device,
) -> np.ndarray:
    """Collect `[N_val, 13]` channel logits in batches to keep GPU memory bounded."""
    chunks: list[np.ndarray] = []
    with torch.no_grad():
        for i in range(0, len(val_idx), batch_size):
            idx = val_idx[i : i + batch_size]
            xb = torch.from_numpy(x_all[idx]).to(device, dtype=torch.float32)
            chunks.append(model(xb)["channel_logits"].detach().cpu().numpy().astype(np.float32))
    return np.concatenate(chunks, axis=0)


def train_teacher_probe(
    layer_embeddings: np.ndarray,
    dataset: ManifestDataset,
    *,
    embedding_dim: int = 64,
    config: DistillationConfig | None = None,
    device: torch.device | None = None,
) -> tuple[MultiTaskTeacherProbe, DistillationTargets, dict[str, Any]]:
    """Train MultiTaskTeacherProbe on `[N, L, D]` embeddings and export soft targets."""
    cfg = config or DistillationConfig()
    dev = device or torch.device("cuda" if torch.cuda.is_available() else "cpu")
    torch.manual_seed(cfg.seed)
    rng = np.random.default_rng(cfg.seed)

    tr, va = _require_non_empty_splits(dataset)
    _, n_layers, hidden_dim = layer_embeddings.shape
    model = MultiTaskTeacherProbe(
        num_layers=n_layers,
        hidden_dim=hidden_dim,
        proj_dim=min(512, hidden_dim),
        embedding_dim=embedding_dim,
    ).to(dev)

    pw_ch = _compute_pos_weights(dataset.channel_y[tr], dataset.channel_mask[tr]).to(dev)
    pw_tg = _compute_pos_weights(dataset.tag_y[tr], dataset.tag_mask[tr]).to(dev)

    opt = torch.optim.AdamW(model.parameters(), lr=cfg.lr, weight_decay=cfg.weight_decay)
    sched = torch.optim.lr_scheduler.CosineAnnealingLR(opt, T_max=max(cfg.epochs, 1), eta_min=1e-5)

    best_loss = float("inf")
    best_sd: dict[str, torch.Tensor] | None = None

    for _ in range(cfg.epochs):
        model.train()
        perm = rng.permutation(tr)
        for i in range(0, len(perm), cfg.batch_size):
            idx = perm[i : i + cfg.batch_size]
            xb = torch.from_numpy(layer_embeddings[idx]).to(dev, dtype=torch.float32)
            ty = torch.from_numpy(dataset.tone_y[idx]).to(dev)
            tm = torch.from_numpy(dataset.tone_mask[idx]).to(dev)
            cy = torch.from_numpy(dataset.channel_y[idx]).to(dev)
            cm = torch.from_numpy(dataset.channel_mask[idx]).to(dev)
            gy = torch.from_numpy(dataset.tag_y[idx]).to(dev)
            gm = torch.from_numpy(dataset.tag_mask[idx]).to(dev)

            out = model(xb)
            loss_tone = (F.smooth_l1_loss(out["tones"], ty, reduction="none") * tm).sum() / tm.sum().clamp_min(1.0)
            loss_ch = _masked_bce(out["channel_logits"], cy, cm, pw_ch)
            loss_tg = _masked_bce(out["tag_logits"], gy, gm, pw_tg)
            loss_sup = _supcon_cosine_loss(out["embedding"], cy)
            loss = loss_tone + loss_ch + loss_tg + 0.25 * loss_sup

            opt.zero_grad(set_to_none=True)
            loss.backward()
            torch.nn.utils.clip_grad_norm_(model.parameters(), 2.0)
            opt.step()
        sched.step()

        model.eval()
        val_loss = _batched_val_loss(
            model,
            layer_embeddings,
            va,
            dataset,
            pw_ch,
            pw_tg,
            tag_key="tag_logits",
            batch_size=cfg.batch_size,
            device=dev,
        )
        if val_loss < best_loss:
            best_loss = val_loss
            best_sd = {k: v.detach().cpu().clone() for k, v in model.state_dict().items()}

    if best_sd is not None:
        model.load_state_dict(best_sd)
    model.eval()

    # Fit post-hoc channel temperatures strictly on validation split (batched)
    va_logits = _batched_val_channel_logits(model, layer_embeddings, va, batch_size=cfg.batch_size, device=dev)
    temps = fit_channel_temperatures(va_logits, dataset.channel_y[va], dataset.channel_mask[va])
    model.set_channel_temperatures(temps)

    # Export soft targets for all rows with track_id & vocab fingerprint binding
    tones_list, ch_list, tg_list, emb_list = [], [], [], []
    with torch.no_grad():
        for i in range(0, len(dataset.track_ids), cfg.batch_size):
            xb = torch.from_numpy(layer_embeddings[i : i + cfg.batch_size]).to(dev, dtype=torch.float32)
            o = model(xb)
            tones_list.append(o["tones"].cpu())
            ch_list.append((o["channel_logits"] / model.channel_temperatures).cpu())
            tg_list.append(o["tag_logits"].cpu())
            emb_list.append(o["embedding"].cpu())

    kd_targets = DistillationTargets(
        tones=torch.cat(tones_list, dim=0),
        channel_logits=torch.cat(ch_list, dim=0),
        tag_logits=torch.cat(tg_list, dim=0),
        embedding=torch.cat(emb_list, dim=0),
        temperature=cfg.kd_temperature,
        track_ids=tuple(dataset.track_ids),
        vocab_fingerprint=dataset.vocab.fingerprint(),
        vocab_file_sha256=dataset.vocab_file_sha256,
    )
    return model.cpu(), kd_targets, {
        "best_val_loss": round(best_loss, 5),
        "channel_temps": [round(float(x), 4) for x in temps],
        "vocab_fingerprint": dataset.vocab.fingerprint(),
        "vocab_file_sha256": dataset.vocab_file_sha256,
        "hierarchy_file_sha256": dataset.hierarchy_file_sha256,
    }


def train_student_distillation(
    features: np.ndarray,
    dataset: ManifestDataset,
    *,
    teacher_targets: DistillationTargets | None = None,
    embedding_dim: int = 64,
    hidden_dim: int = 384,
    config: DistillationConfig | None = None,
    device: torch.device | None = None,
) -> tuple[SemanticToneStudentMLP, dict[str, Any]]:
    """Train Semantic Tone DSP Student MLP with optional Dual-Teacher Knowledge Distillation + EMA."""
    cfg = config or DistillationConfig()
    dev = device or torch.device("cuda" if torch.cuda.is_available() else "cpu")
    torch.manual_seed(cfg.seed)
    rng = np.random.default_rng(cfg.seed)

    tr, va = _require_non_empty_splits(dataset)
    if teacher_targets is not None:
        if teacher_targets.tones.shape[0] != len(dataset.track_ids):
            raise ValueError(
                f"Teacher target row count ({teacher_targets.tones.shape[0]}) != manifest row count ({len(dataset.track_ids)})"
            )
        if teacher_targets.track_ids and teacher_targets.track_ids != tuple(dataset.track_ids):
            raise ValueError("Teacher target track_ids do not match manifest track_id order.")
        if teacher_targets.vocab_fingerprint and teacher_targets.vocab_fingerprint != dataset.vocab.fingerprint():
            raise ValueError("Teacher target vocabulary fingerprint does not match dataset vocabulary.")
        if (
            teacher_targets.vocab_file_sha256
            and dataset.vocab_file_sha256
            and teacher_targets.vocab_file_sha256 != dataset.vocab_file_sha256
        ):
            raise ValueError("Teacher target vocab_file_sha256 does not match frozen dataset vocab_file_sha256.")

    model = SemanticToneStudentMLP(
        input_dim=features.shape[1],
        hidden_dim_1=hidden_dim,
        hidden_dim_2=hidden_dim,
        embedding_dim=embedding_dim,
    ).to(dev)

    mean = features[tr].mean(axis=0)
    std = np.maximum(features[tr].std(axis=0), 1e-5)
    model.set_input_stats(mean, std)

    pw_ch = _compute_pos_weights(dataset.channel_y[tr], dataset.channel_mask[tr]).to(dev)
    pw_tg = _compute_pos_weights(dataset.tag_y[tr], dataset.tag_mask[tr]).to(dev)

    opt = torch.optim.AdamW(model.parameters(), lr=cfg.lr, weight_decay=cfg.weight_decay)
    sched = torch.optim.lr_scheduler.CosineAnnealingLR(opt, T_max=max(cfg.epochs, 1), eta_min=1e-5)
    ema_sd = {k: v.detach().clone() for k, v in model.state_dict().items()}

    best_loss = float("inf")
    best_sd: dict[str, torch.Tensor] | None = None

    for _ in range(cfg.epochs):
        model.train()
        perm = rng.permutation(tr)
        for i in range(0, len(perm), cfg.batch_size):
            idx = perm[i : i + cfg.batch_size]
            xb = torch.from_numpy(features[idx]).to(dev, dtype=torch.float32)
            if cfg.feature_jitter_std > 0.0:
                xb = xb + torch.randn_like(xb) * (model.input_std * cfg.feature_jitter_std)
            ty = torch.from_numpy(dataset.tone_y[idx]).to(dev)
            tm = torch.from_numpy(dataset.tone_mask[idx]).to(dev)
            cy = torch.from_numpy(dataset.channel_y[idx]).to(dev)
            cm = torch.from_numpy(dataset.channel_mask[idx]).to(dev)
            gy = torch.from_numpy(dataset.tag_y[idx]).to(dev)
            gm = torch.from_numpy(dataset.tag_mask[idx]).to(dev)

            out = model(xb)
            loss = (
                (F.smooth_l1_loss(out["tones"], ty, reduction="none") * tm).sum() / tm.sum().clamp_min(1.0)
                + _masked_bce(out["channel_logits"], cy, cm, pw_ch)
                + _masked_bce(out["all_tag_logits"], gy, gm, pw_tg)
            )
            if teacher_targets is not None:
                t_tones = teacher_targets.tones[idx].to(dev)
                t_ch = teacher_targets.channel_logits[idx].to(dev)
                t_tg = teacher_targets.tag_logits[idx].to(dev)
                t_emb = teacher_targets.embedding[idx].to(dev)

                loss_kd_tone = F.smooth_l1_loss(out["tones"], t_tones)
                loss_kd_ch = _soft_logit_kl(out["channel_logits"], t_ch, cfg.kd_temperature)
                loss_kd_tg = _soft_logit_kl(out["all_tag_logits"], t_tg, cfg.kd_temperature)
                loss_cos = (1.0 - (out["embedding"] * t_emb).sum(dim=-1)).mean()
                loss_gram = F.mse_loss(out["embedding"] @ out["embedding"].T, t_emb @ t_emb.T)
                loss = (
                    loss
                    + cfg.kd_tone_weight * loss_kd_tone
                    + cfg.kd_logit_weight * (loss_kd_ch + loss_kd_tg)
                    + cfg.kd_emb_cos_weight * loss_cos
                    + cfg.kd_emb_gram_weight * loss_gram
                )
            else:
                loss = loss + 0.25 * _supcon_cosine_loss(out["embedding"], cy)

            # S3-04: Stop-Gradient Self-Consistency KL 61-D fallback (15-20% modality dropout on [61..285])
            if cfg.modality_dropout_prob > 0.0 and features.shape[1] == 285:
                drop_mask = torch.rand((xb.shape[0],), device=dev) < cfg.modality_dropout_prob
                if bool(drop_mask.any().item()):
                    xb_61 = xb[drop_mask].clone()
                    xb_61[:, 61:] = model.input_mean[61:]
                    out_61 = model(xb_61)
                    # Explicit stop-gradient on full 285-D branch so 61-D never contaminates 285-D
                    loss_61d_ch = _soft_logit_kl(
                        out_61["channel_logits"],
                        out["channel_logits"][drop_mask].detach(),
                        cfg.fallback_kl_temp,
                    )
                    loss_61d_tg = _soft_logit_kl(
                        out_61["all_tag_logits"],
                        out["all_tag_logits"][drop_mask].detach(),
                        cfg.fallback_kl_temp,
                    )
                    loss_61d_tone = F.smooth_l1_loss(out_61["tones"], out["tones"][drop_mask].detach())
                    loss = loss + cfg.fallback_kl_weight * (loss_61d_ch + 0.5 * loss_61d_tg + 0.5 * loss_61d_tone)

            opt.zero_grad(set_to_none=True)
            loss.backward()
            torch.nn.utils.clip_grad_norm_(model.parameters(), 2.0)
            opt.step()

            with torch.no_grad():
                for k, v in model.state_dict().items():
                    if v.is_floating_point():
                        ema_sd[k].mul_(cfg.ema_decay).add_(v.detach(), alpha=1.0 - cfg.ema_decay)
                    else:
                        ema_sd[k].copy_(v)
        sched.step()

        # Evaluate EMA weights on val split (batched, including tone loss)
        cur_sd = {k: v.detach().clone() for k, v in model.state_dict().items()}
        model.load_state_dict(ema_sd)
        model.eval()
        val_loss = _batched_val_loss(
            model,
            features,
            va,
            dataset,
            pw_ch,
            pw_tg,
            tag_key="all_tag_logits",
            batch_size=cfg.batch_size,
            device=dev,
        )
        if val_loss < best_loss:
            best_loss = val_loss
            best_sd = {k: v.detach().cpu().clone() for k, v in ema_sd.items()}
        model.load_state_dict(cur_sd)

    if best_sd is not None:
        model.load_state_dict(best_sd)
    model.eval()

    va_logits = _batched_val_channel_logits(model, features, va, batch_size=cfg.batch_size, device=dev)
    temps = fit_channel_temperatures(va_logits, dataset.channel_y[va], dataset.channel_mask[va])
    model.set_channel_temperatures(temps)

    w1 = model.fc1.weight.detach().cpu().numpy().astype(np.float64)
    sigmas = model.input_std.detach().cpu().numpy().astype(np.float64)
    pruner = StandardizedPruner(weights=np.linalg.norm(w1, axis=0) / np.maximum(sigmas, 1e-8), sigmas=sigmas)
    return model.cpu(), {
        "best_val_loss": round(best_loss, 5),
        "channel_temps": [round(float(x), 4) for x in temps],
        "top5_features": pruner.ranking()[:5],
        "modality_dropout_prob": float(cfg.modality_dropout_prob),
        "fallback_kl_weight": float(cfg.fallback_kl_weight),
        "fallback_kl_temp": float(cfg.fallback_kl_temp),
        "vocab_fingerprint": dataset.vocab.fingerprint(),
        "vocab_file_sha256": dataset.vocab_file_sha256,
        "hierarchy_file_sha256": dataset.hierarchy_file_sha256,
    }


def train_projector_mlp(
    features: np.ndarray,
    target_embeddings_512: np.ndarray,
    dataset: ManifestDataset,
    *,
    hidden_dim: int = 256,
    config: DistillationConfig | None = None,
    device: torch.device | None = None,
) -> tuple[ClapProjectorMLP, dict[str, Any]]:
    """Train the compact `285-D -> 512-D` unit-norm projector (`RNPJ0001`)."""
    cfg = config or DistillationConfig()
    dev = device or torch.device("cuda" if torch.cuda.is_available() else "cpu")
    torch.manual_seed(cfg.seed)
    rng = np.random.default_rng(cfg.seed)

    tr, va = _require_non_empty_splits(dataset)
    model = ClapProjectorMLP(input_dim=features.shape[1], hidden_dim=hidden_dim, output_dim=target_embeddings_512.shape[1]).to(dev)
    model.set_input_stats(features[tr].mean(axis=0), np.maximum(features[tr].std(axis=0), 1e-5))

    opt = torch.optim.AdamW(model.parameters(), lr=cfg.lr, weight_decay=cfg.weight_decay)
    sched = torch.optim.lr_scheduler.CosineAnnealingLR(opt, T_max=max(cfg.epochs, 1), eta_min=1e-5)

    best_cos = -1.0
    best_sd: dict[str, torch.Tensor] | None = None
    for _ in range(cfg.epochs):
        model.train()
        perm = rng.permutation(tr)
        for i in range(0, len(perm), cfg.batch_size):
            idx = perm[i : i + cfg.batch_size]
            xb = torch.from_numpy(features[idx]).to(dev, dtype=torch.float32)
            yb = F.normalize(torch.from_numpy(target_embeddings_512[idx]).to(dev, dtype=torch.float32), dim=-1)
            pred = model(xb)
            loss = (1.0 - (pred * yb).sum(dim=-1)).mean() + 0.5 * F.mse_loss(pred @ pred.T, yb @ yb.T)
            opt.zero_grad(set_to_none=True)
            loss.backward()
            opt.step()
        sched.step()

        model.eval()
        with torch.no_grad():
            xb = torch.from_numpy(features[va]).to(dev, dtype=torch.float32)
            yb = F.normalize(torch.from_numpy(target_embeddings_512[va]).to(dev, dtype=torch.float32), dim=-1)
            val_cos = float((model(xb) * yb).sum(dim=-1).mean().item())
        if val_cos > best_cos:
            best_cos = val_cos
            best_sd = {k: v.detach().cpu().clone() for k, v in model.state_dict().items()}

    if best_sd is not None:
        model.load_state_dict(best_sd)
    return model.cpu().eval(), {"best_val_cos": round(best_cos, 5)}


def preprocess_htsat_projector_targets(embeddings: np.ndarray) -> np.ndarray:
    """Apply per-sample mean-centering + L2 unit normalization for laion/clap-htsat-unfused SAE space."""
    x = np.asarray(embeddings, dtype=np.float32)
    centered = x - x.mean(axis=-1, keepdims=True)
    norms = np.linalg.norm(centered, axis=-1, keepdims=True)
    return (centered / np.maximum(norms, 1e-8)).astype(np.float32)


def train_clap_super_teacher(
    clap_embeddings: np.ndarray,
    dataset: ManifestDataset,
    *,
    avail_mask: np.ndarray | None = None,
    quarantined_track_ids: set[str] | None = None,
    quarantined_group_keys: set[str] | None = None,
    embedding_dim: int = 64,
    config: DistillationConfig | None = None,
    device: torch.device | None = None,
) -> tuple[Clap4SuperTeacherMLP, DistillationTargets, dict[str, Any]]:
    """Train 4-CLAP SuperTeacher MLP with strict val/test quarantine enforcement."""
    cfg = config or DistillationConfig()
    dev = device or torch.device("cuda" if torch.cuda.is_available() else "cpu")
    torch.manual_seed(cfg.seed)
    rng = np.random.default_rng(cfg.seed)

    tr, va = _require_non_empty_splits(dataset)
    if quarantined_track_ids:
        leaked_tids = [dataset.track_ids[int(i)] for i in tr if dataset.track_ids[int(i)] in quarantined_track_ids]
        if leaked_tids:
            raise ValueError(f"Quarantine leakage in 4-CLAP SuperTeacher train split (track_ids): {leaked_tids[:5]}")
    if quarantined_group_keys:
        leaked_gks = [dataset.group_keys[int(i)] for i in tr if dataset.group_keys[int(i)] in quarantined_group_keys]
        if leaked_gks:
            raise ValueError(f"Quarantine leakage in 4-CLAP SuperTeacher train split (group_keys): {leaked_gks[:5]}")

    arr = np.asarray(clap_embeddings, dtype=np.float32)
    if arr.ndim == 3:
        num_enc, enc_dim = arr.shape[1], arr.shape[2]
        if avail_mask is not None:
            m_arr = np.asarray(avail_mask, dtype=np.float32)
            arr = arr * m_arr[:, :, None]
        x_flat = arr.reshape(arr.shape[0], num_enc * enc_dim)
    elif arr.ndim == 2:
        if avail_mask is not None:
            m_arr = np.asarray(avail_mask, dtype=np.float32)
            if m_arr.ndim != 2 or m_arr.shape[0] != arr.shape[0]:
                raise ValueError(
                    f"avail_mask shape {m_arr.shape} incompatible with 2-D clap_embeddings shape {arr.shape}"
                )
            num_enc = int(m_arr.shape[1])
            if num_enc <= 0 or arr.shape[1] % num_enc != 0:
                raise ValueError(
                    f"2-D clap_embeddings width {arr.shape[1]} is not divisible by avail_mask num_encoders={num_enc}"
                )
            enc_dim = arr.shape[1] // num_enc
            arr_3d = arr.reshape(arr.shape[0], num_enc, enc_dim)
            x_flat = (arr_3d * m_arr[:, :, None]).reshape(arr.shape[0], num_enc * enc_dim)
        else:
            if arr.shape[1] % 4 != 0:
                raise ValueError(f"2-D clap_embeddings width {arr.shape[1]} must be divisible by 4")
            num_enc, enc_dim = 4, arr.shape[1] // 4
            x_flat = arr
    else:
        raise ValueError(f"Expected 2-D or 3-D clap_embeddings, got shape {arr.shape}")

    model = Clap4SuperTeacherMLP(
        num_encoders=num_enc,
        encoder_dim=enc_dim,
        embedding_dim=embedding_dim,
    ).to(dev)

    pw_ch = _compute_pos_weights(dataset.channel_y[tr], dataset.channel_mask[tr]).to(dev)
    pw_tg = _compute_pos_weights(dataset.tag_y[tr], dataset.tag_mask[tr]).to(dev)
    opt = torch.optim.AdamW(model.parameters(), lr=cfg.lr, weight_decay=cfg.weight_decay)
    sched = torch.optim.lr_scheduler.CosineAnnealingLR(opt, T_max=max(cfg.epochs, 1), eta_min=1e-5)

    best_loss = float("inf")
    best_sd: dict[str, torch.Tensor] | None = None
    use_amp = bool(cfg.use_fp16_amp and dev.type == "cuda")
    scaler = torch.amp.GradScaler("cuda", enabled=use_amp) if dev.type == "cuda" else None

    for _ in range(cfg.epochs):
        model.train()
        perm = rng.permutation(tr)
        for i in range(0, len(perm), cfg.batch_size):
            idx = perm[i : i + cfg.batch_size]
            xb = torch.from_numpy(x_flat[idx]).to(dev, dtype=torch.float32)
            ty = torch.from_numpy(dataset.tone_y[idx]).to(dev)
            tm = torch.from_numpy(dataset.tone_mask[idx]).to(dev)
            cy = torch.from_numpy(dataset.channel_y[idx]).to(dev)
            cm = torch.from_numpy(dataset.channel_mask[idx]).to(dev)
            gy = torch.from_numpy(dataset.tag_y[idx]).to(dev)
            gm = torch.from_numpy(dataset.tag_mask[idx]).to(dev)

            opt.zero_grad(set_to_none=True)
            # STRICTLY FP16 AMP on CUDA (NEVER BF16)
            with torch.amp.autocast("cuda", dtype=torch.float16, enabled=use_amp):
                out = model(xb)
                loss_tone = (F.smooth_l1_loss(out["tones"], ty, reduction="none") * tm).sum() / tm.sum().clamp_min(1.0)
                loss_ch = _masked_bce(out["channel_logits"], cy, cm, pw_ch)
                loss_tg = _masked_bce(out["tag_logits"], gy, gm, pw_tg)
                loss_sup = _supcon_cosine_loss(out["embedding"], cy)
                loss = loss_tone + loss_ch + loss_tg + 0.25 * loss_sup

            if scaler is not None and use_amp:
                scaler.scale(loss).backward()
                scaler.unscale_(opt)
                torch.nn.utils.clip_grad_norm_(model.parameters(), 2.0)
                scaler.step(opt)
                scaler.update()
            else:
                loss.backward()
                torch.nn.utils.clip_grad_norm_(model.parameters(), 2.0)
                opt.step()
        sched.step()

        model.eval()
        val_loss = _batched_val_loss(
            model,
            x_flat,
            va,
            dataset,
            pw_ch,
            pw_tg,
            tag_key="tag_logits",
            batch_size=cfg.batch_size,
            device=dev,
        )
        if val_loss < best_loss:
            best_loss = val_loss
            best_sd = {k: v.detach().cpu().clone() for k, v in model.state_dict().items()}

    if best_sd is not None:
        model.load_state_dict(best_sd)
    model.eval()

    va_logits = _batched_val_channel_logits(model, x_flat, va, batch_size=cfg.batch_size, device=dev)
    temps = fit_channel_temperatures(va_logits, dataset.channel_y[va], dataset.channel_mask[va])
    model.set_channel_temperatures(temps)

    tones_list, ch_list, tg_list, emb_list = [], [], [], []
    with torch.no_grad():
        for i in range(0, len(dataset.track_ids), cfg.batch_size):
            xb = torch.from_numpy(x_flat[i : i + cfg.batch_size]).to(dev, dtype=torch.float32)
            o = model(xb)
            tones_list.append(o["tones"].cpu())
            ch_list.append((o["channel_logits"] / model.channel_temperatures).cpu())
            tg_list.append(o["tag_logits"].cpu())
            emb_list.append(o["embedding"].cpu())

    kd_targets = DistillationTargets(
        tones=torch.cat(tones_list, dim=0),
        channel_logits=torch.cat(ch_list, dim=0),
        tag_logits=torch.cat(tg_list, dim=0),
        embedding=torch.cat(emb_list, dim=0),
        temperature=cfg.kd_temperature,
        track_ids=tuple(dataset.track_ids),
        vocab_fingerprint=dataset.vocab.fingerprint(),
        vocab_file_sha256=dataset.vocab_file_sha256,
    )
    return model.cpu(), kd_targets, {
        "best_val_loss": round(best_loss, 5),
        "channel_temps": [round(float(x), 4) for x in temps],
        "vocab_fingerprint": dataset.vocab.fingerprint(),
        "vocab_file_sha256": dataset.vocab_file_sha256,
        "fp16_amp": use_amp,
    }


def fuse_dual_teacher_targets(
    mert_targets: DistillationTargets,
    clap_targets: DistillationTargets,
    *,
    alpha_tone: float = 0.5,
    alpha_channel: float = 0.5,
    alpha_tag: float = 0.5,
    alpha_embedding: float = 0.5,
) -> tuple[DistillationTargets, dict[str, Any]]:
    """Fuse calibrated MERT-v2-30s and 4-CLAP teacher soft targets with strict alignment checks."""
    if mert_targets.tones.shape != clap_targets.tones.shape:
        raise ValueError(f"MERT vs CLAP target row mismatch: {mert_targets.tones.shape} vs {clap_targets.tones.shape}")
    if mert_targets.track_ids and clap_targets.track_ids and mert_targets.track_ids != clap_targets.track_ids:
        raise ValueError("MERT and CLAP teacher target track_ids do not match in order.")
    if (
        mert_targets.vocab_fingerprint
        and clap_targets.vocab_fingerprint
        and mert_targets.vocab_fingerprint != clap_targets.vocab_fingerprint
    ):
        raise ValueError("MERT and CLAP teacher target vocab_fingerprint mismatch.")
    if (
        mert_targets.vocab_file_sha256
        and clap_targets.vocab_file_sha256
        and mert_targets.vocab_file_sha256 != clap_targets.vocab_file_sha256
    ):
        raise ValueError("MERT and CLAP teacher target vocab_file_sha256 mismatch.")

    fused_tones = (alpha_tone * mert_targets.tones + (1.0 - alpha_tone) * clap_targets.tones).clamp(0.0, 1.0)
    fused_ch = alpha_channel * mert_targets.channel_logits + (1.0 - alpha_channel) * clap_targets.channel_logits
    fused_tg = alpha_tag * mert_targets.tag_logits + (1.0 - alpha_tag) * clap_targets.tag_logits
    fused_emb = F.normalize(
        alpha_embedding * mert_targets.embedding + (1.0 - alpha_embedding) * clap_targets.embedding,
        p=2,
        dim=-1,
        eps=1e-8,
    )

    fused = DistillationTargets(
        tones=fused_tones,
        channel_logits=fused_ch,
        tag_logits=fused_tg,
        embedding=fused_emb,
        temperature=mert_targets.temperature,
        track_ids=mert_targets.track_ids or clap_targets.track_ids,
        vocab_fingerprint=mert_targets.vocab_fingerprint or clap_targets.vocab_fingerprint,
        vocab_file_sha256=mert_targets.vocab_file_sha256 or clap_targets.vocab_file_sha256,
    )
    info = {
        "num_tracks": int(fused_tones.shape[0]),
        "alpha_tone": float(alpha_tone),
        "alpha_channel": float(alpha_channel),
        "alpha_tag": float(alpha_tag),
        "alpha_embedding": float(alpha_embedding),
        "vocab_fingerprint": fused.vocab_fingerprint,
        "vocab_file_sha256": fused.vocab_file_sha256,
    }
    return fused, info
