"""PyTorch and pure-NumPy reference models for Rune Semantic Tone."""

from __future__ import annotations

import json
from dataclasses import dataclass
from pathlib import Path
from typing import Any

import numpy as np
import torch
import torch.nn as nn
import torch.nn.functional as F
from safetensors import safe_open
from safetensors.torch import save_file

from .schema import CHANNEL_SLUGS, TONE_AXES

LAYER_NORM_EPS = 1e-5
EMBEDDING_NORM_EPS = 1e-8
PROJECTOR_TARGET_ENCODER = "laion/clap-htsat-unfused"
CLAP_4_ENCODERS: tuple[str, ...] = (
    "laion/clap-htsat-unfused",
    "laion/larger_clap_general",
    "laion/larger_clap_music_and_speech",
    "laion_clap:music_audioset_epoch_15_esc_90.14",
)


@dataclass(frozen=True)
class StudentOutputs:
    """Multi-task prediction outputs mirroring `semantic-tone/src/model.rs::StudentPrediction`."""

    tones: np.ndarray  # [..., 6]
    channel_logits: np.ndarray  # [..., 13]
    channel_probs: np.ndarray  # [..., 13]
    mtg_tag_logits: np.ndarray  # [..., 59]
    genre_logits: np.ndarray  # [..., 64]
    instrument_logits: np.ndarray  # [..., 32]
    all_tag_logits: np.ndarray  # [..., 155]
    embedding: np.ndarray  # [..., E]


@dataclass(frozen=True)
class DistillationTargets:
    """Offline teacher soft targets exported for student knowledge distillation."""

    tones: torch.Tensor  # [N, 6]
    channel_logits: torch.Tensor  # [N, 13]
    tag_logits: torch.Tensor  # [N, 155]
    embedding: torch.Tensor  # [N, E]
    temperature: float = 2.0
    track_ids: tuple[str, ...] = ()
    vocab_fingerprint: str = ""
    vocab_file_sha256: str = ""


def save_distillation_targets(
    path: str | Path,
    targets: DistillationTargets,
    *,
    metadata: dict[str, str] | None = None,
) -> Path:
    p = Path(path)
    p.parent.mkdir(parents=True, exist_ok=True)
    meta: dict[str, str] = {"temperature": str(targets.temperature)}
    if targets.track_ids:
        meta["track_ids_json"] = json.dumps(list(targets.track_ids), separators=(",", ":"))
    if targets.vocab_fingerprint:
        meta["vocab_fingerprint"] = targets.vocab_fingerprint
    if targets.vocab_file_sha256:
        meta["vocab_file_sha256"] = targets.vocab_file_sha256
    if metadata:
        meta.update({str(k): str(v) for k, v in metadata.items()})
    save_file(
        {
            "tones": targets.tones.detach().cpu().float().contiguous(),
            "channel_logits": targets.channel_logits.detach().cpu().float().contiguous(),
            "tag_logits": targets.tag_logits.detach().cpu().float().contiguous(),
            "embedding": targets.embedding.detach().cpu().float().contiguous(),
        },
        str(p),
        metadata=meta,
    )
    return p


def load_distillation_targets(path: str | Path) -> DistillationTargets:
    with safe_open(str(path), framework="pt", device="cpu") as f:
        meta = f.metadata() or {}
        tones = f.get_tensor("tones").float()
        channel_logits = f.get_tensor("channel_logits").float()
        tag_logits = f.get_tensor("tag_logits").float()
        embedding = f.get_tensor("embedding").float()
    temp = float(meta.get("temperature", 2.0))
    tids = tuple(json.loads(meta["track_ids_json"])) if "track_ids_json" in meta else ()
    vfp = str(meta.get("vocab_fingerprint", ""))
    vfsha = str(meta.get("vocab_file_sha256", ""))
    return DistillationTargets(
        tones=tones,
        channel_logits=channel_logits,
        tag_logits=tag_logits,
        embedding=embedding,
        temperature=temp,
        track_ids=tids,
        vocab_fingerprint=vfp,
        vocab_file_sha256=vfsha,
    )


class SemanticToneStudentMLP(nn.Module):
    """Compact DSP student MLP matching `semantic-tone/src/model.rs` (`RNST0001`)."""

    def __init__(
        self,
        *,
        input_dim: int = 285,
        hidden_dim_1: int = 384,
        hidden_dim_2: int = 384,
        embedding_dim: int = 64,
        dropout: float = 0.15,
    ) -> None:
        super().__init__()
        self.input_dim = int(input_dim)
        self.hidden_dim_1 = int(hidden_dim_1)
        self.hidden_dim_2 = int(hidden_dim_2)
        self.embedding_dim = int(embedding_dim)

        self.register_buffer("input_mean", torch.zeros(self.input_dim, dtype=torch.float32))
        self.register_buffer("input_std", torch.ones(self.input_dim, dtype=torch.float32))
        self.register_buffer("channel_temperatures", torch.ones(13, dtype=torch.float32))

        self.fc1 = nn.Linear(self.input_dim, self.hidden_dim_1)
        self.ln1 = nn.LayerNorm(self.hidden_dim_1, eps=LAYER_NORM_EPS)
        self.fc2 = nn.Linear(self.hidden_dim_1, self.hidden_dim_2)
        self.ln2 = nn.LayerNorm(self.hidden_dim_2, eps=LAYER_NORM_EPS)
        self.drop = nn.Dropout(dropout)

        self.tone_head = nn.Linear(self.hidden_dim_2, 6)
        self.channel_head = nn.Linear(self.hidden_dim_2, 13)
        self.mtg_tag_head = nn.Linear(self.hidden_dim_2, 59)
        self.genre_head = nn.Linear(self.hidden_dim_2, 64)
        self.instrument_head = nn.Linear(self.hidden_dim_2, 32)
        self.embedding_head = nn.Linear(self.hidden_dim_2, self.embedding_dim)

    def set_input_stats(self, mean: np.ndarray, std: np.ndarray) -> None:
        mean_arr = np.asarray(mean, dtype=np.float32)
        std_arr = np.asarray(std, dtype=np.float32)
        std_safe = np.where(np.isfinite(std_arr) & (std_arr > 1e-6), std_arr, 1.0).astype(np.float32)
        self.input_mean.copy_(torch.from_numpy(mean_arr))
        self.input_std.copy_(torch.from_numpy(std_safe))

    def set_channel_temperatures(self, temps: np.ndarray) -> None:
        self.channel_temperatures.copy_(torch.from_numpy(np.clip(np.asarray(temps, dtype=np.float32), 0.1, 10.0)))

    def forward(self, features: torch.Tensor) -> dict[str, torch.Tensor]:
        if not torch.jit.is_tracing():
            if features.shape[-1] != self.input_dim:
                raise ValueError(f"Expected input_dim={self.input_dim}, got {features.shape[-1]}")
        x = (features - self.input_mean) / self.input_std
        h1 = self.drop(F.silu(self.ln1(self.fc1(x))))
        h2 = self.drop(F.silu(self.ln2(self.fc2(h1))))

        tones = torch.sigmoid(self.tone_head(h2))
        channel_logits = self.channel_head(h2)
        channel_probs = torch.sigmoid(channel_logits / self.channel_temperatures)
        mtg_tag_logits = self.mtg_tag_head(h2)
        genre_logits = self.genre_head(h2)
        instrument_logits = self.instrument_head(h2)
        all_tag_logits = torch.cat([mtg_tag_logits, genre_logits, instrument_logits], dim=-1)
        embedding = F.normalize(self.embedding_head(h2), p=2, dim=-1, eps=EMBEDDING_NORM_EPS)

        return {
            "tones": tones,
            "channel_logits": channel_logits,
            "channel_probs": channel_probs,
            "mtg_tag_logits": mtg_tag_logits,
            "genre_logits": genre_logits,
            "instrument_logits": instrument_logits,
            "all_tag_logits": all_tag_logits,
            "embedding": embedding,
        }


class SemanticToneStudentNumpy:
    """Exact pure-NumPy reference implementation mirroring `semantic-tone/src/model.rs`."""

    def __init__(self, tensors: dict[str, np.ndarray]) -> None:
        self.t = {k: np.asarray(v, dtype=np.float32) for k, v in tensors.items()}
        self.input_dim = int(self.t["input_mean"].shape[0])
        self.embedding_dim = int(self.t["embedding_head.bias"].shape[0])

    @staticmethod
    def _sigmoid(x: np.ndarray) -> np.ndarray:
        x_c = np.clip(x, -60.0, 60.0)
        return 1.0 / (1.0 + np.exp(-x_c))

    @staticmethod
    def _silu(x: np.ndarray) -> np.ndarray:
        return x * SemanticToneStudentNumpy._sigmoid(x)

    @staticmethod
    def _layer_norm(x: np.ndarray, w: np.ndarray, b: np.ndarray) -> np.ndarray:
        mean = x.mean(axis=-1, keepdims=True)
        var = ((x - mean) ** 2).mean(axis=-1, keepdims=True)
        return ((x - mean) / np.sqrt(var + LAYER_NORM_EPS)) * w + b

    def predict(self, features: np.ndarray) -> StudentOutputs:
        x = np.asarray(features, dtype=np.float32)
        single = x.ndim == 1
        if single:
            x = x[None, :]
        x = np.where(np.isfinite(x), x, 0.0)
        std = np.maximum(self.t["input_std"], 1e-12)
        xn = (x - self.t["input_mean"]) / std

        h1 = self._silu(self._layer_norm(xn @ self.t["fc1.weight"].T + self.t["fc1.bias"], self.t["ln1.weight"], self.t["ln1.bias"]))
        h2 = self._silu(self._layer_norm(h1 @ self.t["fc2.weight"].T + self.t["fc2.bias"], self.t["ln2.weight"], self.t["ln2.bias"]))

        tones = self._sigmoid(h2 @ self.t["tone_head.weight"].T + self.t["tone_head.bias"])
        channel_logits = h2 @ self.t["channel_head.weight"].T + self.t["channel_head.bias"]
        temps = np.maximum(self.t["channel_temperatures"], 1e-6)
        channel_probs = self._sigmoid(channel_logits / temps)
        mtg = h2 @ self.t["mtg_tag_head.weight"].T + self.t["mtg_tag_head.bias"]
        genre = h2 @ self.t["genre_head.weight"].T + self.t["genre_head.bias"]
        inst = h2 @ self.t["instrument_head.weight"].T + self.t["instrument_head.bias"]
        all_tags = np.concatenate([mtg, genre, inst], axis=-1)

        emb_raw = h2 @ self.t["embedding_head.weight"].T + self.t["embedding_head.bias"]
        norms = np.linalg.norm(emb_raw, axis=-1, keepdims=True)
        embedding = emb_raw / np.maximum(norms, EMBEDDING_NORM_EPS)

        if single:
            return StudentOutputs(
                tones=tones[0],
                channel_logits=channel_logits[0],
                channel_probs=channel_probs[0],
                mtg_tag_logits=mtg[0],
                genre_logits=genre[0],
                instrument_logits=inst[0],
                all_tag_logits=all_tags[0],
                embedding=embedding[0],
            )
        return StudentOutputs(
            tones=tones,
            channel_logits=channel_logits,
            channel_probs=channel_probs,
            mtg_tag_logits=mtg,
            genre_logits=genre,
            instrument_logits=inst,
            all_tag_logits=all_tags,
            embedding=embedding,
        )


class MultiTaskTeacherProbe(nn.Module):
    """Multi-task Teacher Probe with learnable per-task softmax layer pooling over `[B, L, D]`."""

    def __init__(
        self,
        *,
        num_layers: int = 24,
        hidden_dim: int = 1024,
        proj_dim: int = 512,
        embedding_dim: int = 64,
        dropout: float = 0.2,
    ) -> None:
        super().__init__()
        self.num_layers = int(num_layers)
        self.hidden_dim = int(hidden_dim)
        self.embedding_dim = int(embedding_dim)

        self.layer_weights = nn.ParameterDict(
            {
                "tone": nn.Parameter(torch.zeros(num_layers)),
                "channel": nn.Parameter(torch.zeros(num_layers)),
                "tag": nn.Parameter(torch.zeros(num_layers)),
                "embedding": nn.Parameter(torch.zeros(num_layers)),
            }
        )
        self.register_buffer("channel_temperatures", torch.ones(13, dtype=torch.float32))

        def _mlp(out_dim: int) -> nn.Sequential:
            return nn.Sequential(
                nn.LayerNorm(hidden_dim),
                nn.Linear(hidden_dim, proj_dim),
                nn.GELU(),
                nn.Dropout(dropout),
                nn.Linear(proj_dim, out_dim),
            )

        self.tone_head = _mlp(6)
        self.channel_head = _mlp(13)
        self.tag_head = _mlp(155)
        self.embedding_head = _mlp(embedding_dim)

    def _pool(self, x: torch.Tensor, key: str) -> torch.Tensor:
        w = torch.softmax(self.layer_weights[key], dim=0)  # [L]
        return torch.einsum("l,bld->bd", w, x)

    def set_channel_temperatures(self, temps: np.ndarray) -> None:
        self.channel_temperatures.copy_(torch.from_numpy(np.clip(np.asarray(temps, dtype=np.float32), 0.1, 10.0)))

    def forward(self, layer_summary: torch.Tensor) -> dict[str, torch.Tensor]:
        tones = torch.sigmoid(self.tone_head(self._pool(layer_summary, "tone")))
        channel_logits = self.channel_head(self._pool(layer_summary, "channel"))
        channel_probs = torch.sigmoid(channel_logits / self.channel_temperatures)
        tag_logits = self.tag_head(self._pool(layer_summary, "tag"))
        embedding = F.normalize(self.embedding_head(self._pool(layer_summary, "embedding")), p=2, dim=-1, eps=EMBEDDING_NORM_EPS)
        return {
            "tones": tones,
            "channel_logits": channel_logits,
            "channel_probs": channel_probs,
            "tag_logits": tag_logits,
            "embedding": embedding,
        }


class Clap4SuperTeacherMLP(nn.Module):
    """Multi-task 4-CLAP SuperTeacher MLP over `[B, 4, 512]` (or `[B, 2048]`) + availability mask."""

    def __init__(
        self,
        *,
        num_encoders: int = 4,
        encoder_dim: int = 512,
        hidden_dim: int = 1024,
        proj_dim: int = 512,
        embedding_dim: int = 64,
        dropout: float = 0.2,
    ) -> None:
        super().__init__()
        self.num_encoders = int(num_encoders)
        self.encoder_dim = int(encoder_dim)
        self.input_dim = self.num_encoders * self.encoder_dim
        self.embedding_dim = int(embedding_dim)
        self.register_buffer("channel_temperatures", torch.ones(13, dtype=torch.float32))

        self.backbone = nn.Sequential(
            nn.LayerNorm(self.input_dim),
            nn.Linear(self.input_dim, hidden_dim),
            nn.GELU(),
            nn.Dropout(dropout),
            nn.Linear(hidden_dim, proj_dim),
            nn.GELU(),
            nn.Dropout(dropout),
        )
        self.tone_head = nn.Linear(proj_dim, 6)
        self.channel_head = nn.Linear(proj_dim, 13)
        self.tag_head = nn.Linear(proj_dim, 155)
        self.embedding_head = nn.Linear(proj_dim, self.embedding_dim)

    def set_channel_temperatures(self, temps: np.ndarray) -> None:
        self.channel_temperatures.copy_(torch.from_numpy(np.clip(np.asarray(temps, dtype=np.float32), 0.1, 10.0)))

    def forward(
        self,
        clap_embeddings: torch.Tensor,
        avail_mask: torch.Tensor | None = None,
    ) -> dict[str, torch.Tensor]:
        if clap_embeddings.ndim == 3:
            x = clap_embeddings
            if avail_mask is not None:
                x = x * avail_mask.to(dtype=x.dtype).unsqueeze(-1)
            x = x.reshape(x.shape[0], -1)
        elif clap_embeddings.ndim == 2:
            x = clap_embeddings
            if avail_mask is not None:
                if x.shape[1] != self.num_encoders * self.encoder_dim:
                    raise ValueError(
                        f"Expected 2-D CLAP input width {self.num_encoders * self.encoder_dim}, got {x.shape[1]}"
                    )
                x = x.reshape(x.shape[0], self.num_encoders, self.encoder_dim)
                x = x * avail_mask.to(dtype=x.dtype).unsqueeze(-1)
                x = x.reshape(x.shape[0], -1)
        else:
            raise ValueError(f"Expected 2-D or 3-D CLAP tensor, got shape {tuple(clap_embeddings.shape)}")
        h = self.backbone(x)
        tones = torch.sigmoid(self.tone_head(h))
        channel_logits = self.channel_head(h)
        channel_probs = torch.sigmoid(channel_logits / self.channel_temperatures)
        tag_logits = self.tag_head(h)
        embedding = F.normalize(self.embedding_head(h), p=2, dim=-1, eps=EMBEDDING_NORM_EPS)
        return {
            "tones": tones,
            "channel_logits": channel_logits,
            "channel_probs": channel_probs,
            "tag_logits": tag_logits,
            "embedding": embedding,
        }


class ClapProjectorMLP(nn.Module):
    """Compact `285-D -> 512-D` unit-norm projector matching `semantic-tone/src/sae.rs` (`RNPJ0001`)."""

    def __init__(self, *, input_dim: int = 285, hidden_dim: int = 256, output_dim: int = 512) -> None:
        super().__init__()
        self.input_dim = int(input_dim)
        self.hidden_dim = int(hidden_dim)
        self.output_dim = int(output_dim)
        self.register_buffer("input_mean", torch.zeros(self.input_dim, dtype=torch.float32))
        self.register_buffer("input_std", torch.ones(self.input_dim, dtype=torch.float32))
        self.fc1 = nn.Linear(self.input_dim, self.hidden_dim)
        self.ln1 = nn.LayerNorm(self.hidden_dim, eps=LAYER_NORM_EPS)
        self.fc2 = nn.Linear(self.hidden_dim, self.output_dim)

    def set_input_stats(self, mean: np.ndarray, std: np.ndarray) -> None:
        mean_arr = np.asarray(mean, dtype=np.float32)
        std_arr = np.asarray(std, dtype=np.float32)
        std_safe = np.where(np.isfinite(std_arr) & (std_arr > 1e-6), std_arr, 1.0).astype(np.float32)
        self.input_mean.copy_(torch.from_numpy(mean_arr))
        self.input_std.copy_(torch.from_numpy(std_safe))

    def forward(self, features: torch.Tensor) -> torch.Tensor:
        xn = (features - self.input_mean) / self.input_std
        h = F.gelu(self.ln1(self.fc1(xn)))
        return F.normalize(self.fc2(h), p=2, dim=-1, eps=EMBEDDING_NORM_EPS)
