#!/usr/bin/env python3
"""Train and evaluate scene-specific (T0 -> T3) 2x upscaler prototypes.

Prototypes compared on the exact same held-out validation split (zero pair leakage):
- Baselines: Bilinear 2x, plus GPU-rendered SGSR1 and Anime4K x2 when present
- Prototype A: Y-Channel Residual SR-LUT (4-rotation 2x2 CNN teacher + baked
  17^4 x 4 int8 4-simplex tetrahedral LUT)
- Prototype B: Tiny 2-Layer Scene-Specific Residual CNN (conv0 + conv1_d2s,
  both 4-channel luma-residual and 12-channel RGB-residual variants)
"""

from __future__ import annotations

import argparse
import json
import math
import os
import time
from pathlib import Path
from typing import Dict, Optional, Tuple

os.environ.setdefault("TORCH_COMPILE_DISABLE", "1")

import numpy as np
import torch
import torch.nn as nn
import torch.nn.functional as F

BT709_R = 0.2126
BT709_G = 0.7152
BT709_B = 0.0722


def set_seed(seed: int) -> None:
    np.random.seed(seed)
    torch.manual_seed(seed)
    if torch.cuda.is_available():
        torch.cuda.manual_seed_all(seed)


def rgb_to_luma(x: torch.Tensor) -> torch.Tensor:
    """Convert NCHW RGB [0, 1] tensor to N1HW BT.709 luma."""
    return (
        BT709_R * x[:, 0:1]
        + BT709_G * x[:, 1:2]
        + BT709_B * x[:, 2:3]
    )


def bilinear_2x(lr: torch.Tensor) -> torch.Tensor:
    """Match OpenGL GL_LINEAR + CLAMP_TO_EDGE 2x upsampling."""
    return F.interpolate(lr, scale_factor=2, mode="bilinear", align_corners=False)


def _gaussian_window(window_size: int, sigma: float, device: torch.device) -> torch.Tensor:
    coords = torch.arange(window_size, dtype=torch.float32, device=device) - (window_size - 1) / 2.0
    g = torch.exp(-(coords ** 2) / (2.0 * sigma ** 2))
    g = g / g.sum()
    w2d = g[:, None] * g[None, :]
    return w2d.view(1, 1, window_size, window_size).repeat(3, 1, 1, 1)


@torch.no_grad()
def compute_ssim_batch(
    pred: torch.Tensor,
    target: torch.Tensor,
    window: torch.Tensor,
) -> torch.Tensor:
    """Per-frame RGB SSIM in [0, 1] range using 11x11 Gaussian window."""
    c1 = 0.01 ** 2
    c2 = 0.03 ** 2
    pad = window.shape[-1] // 2
    mu_x = F.conv2d(pred, window, padding=pad, groups=3)
    mu_y = F.conv2d(target, window, padding=pad, groups=3)
    mu_x2 = mu_x * mu_x
    mu_y2 = mu_y * mu_y
    mu_xy = mu_x * mu_y
    sigma_x2 = F.conv2d(pred * pred, window, padding=pad, groups=3) - mu_x2
    sigma_y2 = F.conv2d(target * target, window, padding=pad, groups=3) - mu_y2
    sigma_xy = F.conv2d(pred * target, window, padding=pad, groups=3) - mu_xy
    num = (2.0 * mu_xy + c1) * (2.0 * sigma_xy + c2)
    den = (mu_x2 + mu_y2 + c1) * (sigma_x2 + sigma_y2 + c2)
    ssim_map = num / den.clamp_min(1e-12)
    return ssim_map.mean(dim=(1, 2, 3))


@torch.no_grad()
def evaluate_predictions(
    pred_pairs: torch.Tensor,
    gt_pairs: torch.Tensor,
    device: torch.device,
    batch_pairs: int = 8,
) -> Dict[str, float]:
    """Compute consistent PSNR (dB), SSIM, and Temporal Diff L1 on [P, 2, 3, H, W] tensors."""
    num_pairs = pred_pairs.shape[0]
    window = _gaussian_window(11, 1.5, device)
    psnr_list = []
    ssim_list = []
    temp_l1_sum = 0.0
    mse_sum = 0.0
    frame_total = 0

    for start in range(0, num_pairs, batch_pairs):
        end = min(start + batch_pairs, num_pairs)
        p = pred_pairs[start:end].to(device=device, dtype=torch.float32).clamp(0.0, 1.0)
        g = gt_pairs[start:end].to(device=device, dtype=torch.float32).clamp(0.0, 1.0)

        p_flat = p.reshape(-1, 3, p.shape[-2], p.shape[-1])
        g_flat = g.reshape(-1, 3, g.shape[-2], g.shape[-1])

        mse_per_frame = ((p_flat - g_flat) ** 2).mean(dim=(1, 2, 3))
        psnr_per_frame = -10.0 * torch.log10(mse_per_frame.clamp_min(1e-12))
        ssim_per_frame = compute_ssim_batch(p_flat, g_flat, window)

        psnr_list.append(psnr_per_frame.cpu())
        ssim_list.append(ssim_per_frame.cpu())
        mse_sum += float(mse_per_frame.sum().item())
        frame_total += p_flat.shape[0]

        pred_diff = p[:, 1] - p[:, 0]
        gt_diff = g[:, 1] - g[:, 0]
        temp_l1_sum += float((pred_diff - gt_diff).abs().mean(dim=(1, 2, 3)).sum().item())

    psnr_all = torch.cat(psnr_list)
    ssim_all = torch.cat(ssim_list)
    global_psnr = -10.0 * math.log10(max(mse_sum / max(frame_total, 1), 1e-12))
    return {
        "psnr_db": float(psnr_all.mean().item()),
        "global_psnr_db": float(global_psnr),
        "ssim": float(ssim_all.mean().item()),
        "temporal_diff_l1": float(temp_l1_sum / max(num_pairs, 1)),
    }


def pair_l1_temporal_loss(
    pred_pairs: torch.Tensor,
    gt_pairs: torch.Tensor,
    temporal_weight: float = 0.1,
) -> torch.Tensor:
    """L1 + temporal_weight * temporal-diff L1 on [B, 2, 3, H, W] pairs."""
    spatial_l1 = F.l1_loss(pred_pairs, gt_pairs)
    pred_diff = pred_pairs[:, 1] - pred_pairs[:, 0]
    gt_diff = gt_pairs[:, 1] - gt_pairs[:, 0]
    temporal_l1 = F.l1_loss(pred_diff, gt_diff)
    return spatial_l1 + temporal_weight * temporal_l1


class SrLutNet(nn.Module):
    """2x2 receptive-field residual CNN for baking into a 4D SR-LUT (17^4 x 4)."""

    def __init__(self, hidden: int = 64, num_blocks: int = 4) -> None:
        super().__init__()
        self.conv_in = nn.Conv2d(1, hidden, kernel_size=2, padding=0)
        layers = []
        for _ in range(num_blocks):
            layers.append(nn.Conv2d(hidden, hidden, kernel_size=1))
            layers.append(nn.ReLU(inplace=True))
        self.body = nn.Sequential(*layers)
        self.conv_out = nn.Conv2d(hidden, 4, kernel_size=1)
        self.ps = nn.PixelShuffle(2)

    def forward_single_rot(self, y_lr: torch.Tensor) -> torch.Tensor:
        """Predict 2x Y residual for one orientation using replicate padding."""
        x = F.pad(y_lr, (0, 1, 0, 1), mode="replicate")
        x = F.relu(self.conv_in(x))
        x = self.body(x)
        x = self.conv_out(x)
        return self.ps(x)

    def forward_4rot_residual(self, y_lr: torch.Tensor) -> torch.Tensor:
        """Average 4-rotation ensemble to expand 2x2 RF symmetrically to 3x3."""
        acc = torch.zeros(
            (y_lr.shape[0], 1, y_lr.shape[2] * 2, y_lr.shape[3] * 2),
            device=y_lr.device,
            dtype=y_lr.dtype,
        )
        for k in range(4):
            rot_in = torch.rot90(y_lr, k=k, dims=(2, 3))
            rot_out = self.forward_single_rot(rot_in)
            acc = acc + torch.rot90(rot_out, k=(4 - k) % 4, dims=(2, 3))
        return acc * 0.25

    def forward(self, lr_rgb: torch.Tensor) -> torch.Tensor:
        base = bilinear_2x(lr_rgb)
        y_lr = rgb_to_luma(lr_rgb)
        res = self.forward_4rot_residual(y_lr)
        return (base + res).clamp(0.0, 1.0)

    @torch.no_grad()
    def bake_4d_lut(
        self,
        device: torch.device,
        grid_size: int = 17,
        chunk_size: int = 16384,
        sqrt_domain: bool = False,
    ) -> Tuple[np.ndarray, float]:
        """Bake exact 2x2 network into quantized int8 4D LUT [17, 17, 17, 17, 4]."""
        self.eval()
        vals = torch.linspace(0.0, 1.0, grid_size, device=device)
        if sqrt_domain:
            vals = vals * vals
        g0, g1, g2, g3 = torch.meshgrid(vals, vals, vals, vals, indexing="ij")
        # 2x2 patch layout: [[g0, g1], [g2, g3]]
        patches = torch.stack(
            [
                torch.stack([g0, g1], dim=-1),
                torch.stack([g2, g3], dim=-1),
            ],
            dim=-2,
        ).reshape(-1, 1, 2, 2)

        outs = []
        for start in range(0, patches.shape[0], chunk_size):
            batch = patches[start : start + chunk_size]
            x = F.relu(self.conv_in(batch))
            x = self.body(x)
            # Output channels [4] map via PixelShuffle(2) to:
            # ch0=(0,0), ch1=(0,1), ch2=(1,0), ch3=(1,1)
            y = self.conv_out(x).squeeze(-1).squeeze(-1)
            outs.append(y.cpu())

        lut_f32 = torch.cat(outs, dim=0).reshape(grid_size, grid_size, grid_size, grid_size, 4).numpy()
        max_abs = float(np.max(np.abs(lut_f32)))
        scale = max(max_abs / 127.0, 1e-6)
        lut_i8 = np.clip(np.rint(lut_f32 / scale), -127, 127).astype(np.int8)
        return lut_i8, scale


@torch.no_grad()
def eval_4simplex_lut_single_rot(
    y_lr: torch.Tensor,
    lut_flat: torch.Tensor,
    lut_scale: float,
    grid_size: int = 17,
) -> torch.Tensor:
    """Exact 4-simplex tetrahedral interpolation on [N, 1, H, W] luma input.

    lut_flat has shape [grid_size^4, 4] in float32 (already dequantized from int8).
    """
    n, _, h, w = y_lr.shape
    padded = F.pad(y_lr, (0, 1, 0, 1), mode="replicate")
    p00 = padded[:, 0, 0:h, 0:w]
    p01 = padded[:, 0, 0:h, 1 : w + 1]
    p10 = padded[:, 0, 1 : h + 1, 0:w]
    p11 = padded[:, 0, 1 : h + 1, 1 : w + 1]

    coords = torch.stack([p00, p01, p10, p11], dim=-1).clamp(0.0, 1.0) * (grid_size - 1)
    idx0 = torch.floor(coords).to(torch.long).clamp(0, grid_size - 2)
    frac = coords - idx0.to(coords.dtype)

    # Sort fractional coordinates descending to select the exact 4-simplex.
    sorted_frac, order = torch.sort(frac, dim=-1, descending=True)
    f0 = sorted_frac[..., 0:1]
    f1 = sorted_frac[..., 1:2]
    f2 = sorted_frac[..., 2:3]
    f3 = sorted_frac[..., 3:4]

    w0 = 1.0 - f0
    w1 = f0 - f1
    w2 = f1 - f2
    w3 = f2 - f3
    w4 = f3

    strides = torch.tensor(
        [grid_size ** 3, grid_size ** 2, grid_size, 1],
        device=y_lr.device,
        dtype=torch.long,
    )
    base_flat = (idx0 * strides).sum(dim=-1)

    step0 = strides[order[..., 0]]
    step1 = strides[order[..., 1]]
    step2 = strides[order[..., 2]]
    step3 = strides[order[..., 3]]

    i0 = base_flat
    i1 = i0 + step0
    i2 = i1 + step1
    i3 = i2 + step2
    i4 = i3 + step3

    out = (
        w0 * lut_flat[i0]
        + w1 * lut_flat[i1]
        + w2 * lut_flat[i2]
        + w3 * lut_flat[i3]
        + w4 * lut_flat[i4]
    ) * lut_scale

    # Rearrange [N, H, W, 4] -> [N, 1, 2H, 2W] matching PixelShuffle(2)
    out = out.permute(0, 3, 1, 2).contiguous()
    return F.pixel_shuffle(out, 2)


@torch.no_grad()
def predict_srlut_4rot(
    lr_rgb: torch.Tensor,
    lut_i8: np.ndarray,
    lut_scale: float,
    device: torch.device,
    grid_size: int = 17,
    sqrt_domain: bool = False,
) -> torch.Tensor:
    """Run 4-rotation 4-simplex quantized LUT inference on [N, 3, H, W] RGB."""
    lut_flat = torch.from_numpy(lut_i8.reshape(-1, 4).astype(np.float32)).to(device)
    x = lr_rgb.to(device=device, dtype=torch.float32)
    base = bilinear_2x(x)
    y_lr = rgb_to_luma(x)
    if sqrt_domain:
        y_lr = torch.sqrt(y_lr.clamp_min(0.0))
    acc = torch.zeros_like(base[:, 0:1])
    for k in range(4):
        rot_in = torch.rot90(y_lr, k=k, dims=(2, 3))
        rot_out = eval_4simplex_lut_single_rot(rot_in, lut_flat, lut_scale, grid_size)
        acc = acc + torch.rot90(rot_out, k=(4 - k) % 4, dims=(2, 3))
    return (base + acc * 0.25).clamp(0.0, 1.0)


class Tiny2LayerCnn(nn.Module):
    """Tiny 2-layer 3x3 residual CNN (conv0 + CReLU + conv1_d2s, half of Anime4K)."""

    def __init__(self, rgb_residual: bool = False) -> None:
        super().__init__()
        self.rgb_residual = rgb_residual
        out_channels = 12 if rgb_residual else 4
        self.conv0 = nn.Conv2d(3, 4, kernel_size=3, padding=0)
        self.conv1 = nn.Conv2d(8, out_channels, kernel_size=3, padding=0)
        self.ps = nn.PixelShuffle(2)

    def forward(self, lr_rgb: torch.Tensor) -> torch.Tensor:
        base = bilinear_2x(lr_rgb)
        x = F.pad(lr_rgb, (1, 1, 1, 1), mode="replicate")
        feat = self.conv0(x)
        crelu = torch.cat([F.relu(feat), F.relu(-feat)], dim=1)
        crelu = F.pad(crelu, (1, 1, 1, 1), mode="replicate")
        res = self.ps(self.conv1(crelu))
        return (base + res).clamp(0.0, 1.0)

    def param_count(self) -> int:
        return sum(p.numel() for p in self.parameters())


def load_dataset(
    data_dir: Path,
    val_pairs: int,
) -> Tuple[
    dict,
    torch.Tensor,
    torch.Tensor,
    torch.Tensor,
    torch.Tensor,
    Optional[torch.Tensor],
    Optional[torch.Tensor],
]:
    """Load binary dataset and split strictly by pair index (zero leakage)."""
    manifest = json.loads((data_dir / "manifest.json").read_text())
    pair_count = int(manifest["pair_count"])
    frame_count = int(manifest["frame_count"])
    lr_w, lr_h = manifest["lr_size"]
    hr_w, hr_h = manifest["hr_size"]

    if pair_count <= val_pairs:
        raise ValueError(f"pair_count ({pair_count}) must be > val_pairs ({val_pairs})")
    train_pairs = pair_count - val_pairs

    lr_np = np.fromfile(data_dir / "lr.bin", dtype=np.uint8).reshape(frame_count, lr_h, lr_w, 3)
    hr_np = np.fromfile(data_dir / "hr.bin", dtype=np.uint8).reshape(frame_count, hr_h, hr_w, 3)

    # Reshape into [pair_count, 2, 3, H, W] in float32 [0, 1]
    lr_t = torch.from_numpy(lr_np.copy()).permute(0, 3, 1, 2).reshape(pair_count, 2, 3, lr_h, lr_w)
    hr_t = torch.from_numpy(hr_np.copy()).permute(0, 3, 1, 2).reshape(pair_count, 2, 3, hr_h, hr_w)

    train_lr = lr_t[:train_pairs].float().div_(255.0)
    train_hr = hr_t[:train_pairs].float().div_(255.0)
    val_lr = lr_t[train_pairs:].float().div_(255.0)
    val_hr = hr_t[train_pairs:].float().div_(255.0)

    def load_optional_val(filename: str) -> Optional[torch.Tensor]:
        p = data_dir / filename
        if not p.exists():
            return None
        arr = np.fromfile(p, dtype=np.uint8).reshape(frame_count, hr_h, hr_w, 3)
        t = torch.from_numpy(arr[train_pairs * 2 :].copy()).permute(0, 3, 1, 2)
        return t.reshape(val_pairs, 2, 3, hr_h, hr_w).float().div_(255.0)

    val_sgsr1 = load_optional_val("sgsr1.bin")
    val_anime4k = load_optional_val("anime4k.bin")
    return manifest, train_lr, train_hr, val_lr, val_hr, val_sgsr1, val_anime4k


class SimpleAdamW:
    """Self-contained AdamW optimizer avoiding torch._dynamo/sympy imports."""

    def __init__(
        self,
        params,
        lr: float = 1e-3,
        betas: Tuple[float, float] = (0.9, 0.999),
        eps: float = 1e-8,
        weight_decay: float = 1e-4,
    ) -> None:
        self.params = [p for p in params if p.requires_grad]
        self.lr = lr
        self.beta1, self.beta2 = betas
        self.eps = eps
        self.weight_decay = weight_decay
        self.step_count = 0
        self.m = [torch.zeros_like(p) for p in self.params]
        self.v = [torch.zeros_like(p) for p in self.params]

    def zero_grad(self) -> None:
        for p in self.params:
            p.grad = None

    @torch.no_grad()
    def step(self) -> None:
        self.step_count += 1
        bc1 = 1.0 - self.beta1 ** self.step_count
        bc2 = 1.0 - self.beta2 ** self.step_count
        for p, m, v in zip(self.params, self.m, self.v):
            if p.grad is None:
                continue
            g = p.grad
            if self.weight_decay != 0.0:
                p.mul_(1.0 - self.lr * self.weight_decay)
            m.mul_(self.beta1).add_(g, alpha=1.0 - self.beta1)
            v.mul_(self.beta2).addcmul_(g, g, value=1.0 - self.beta2)
            m_hat = m / bc1
            v_hat = v / bc2
            p.addcdiv_(m_hat, v_hat.sqrt().add_(self.eps), value=-self.lr)


def train_model_on_pairs(
    model: nn.Module,
    train_lr: torch.Tensor,
    train_hr: torch.Tensor,
    device: torch.device,
    epochs: int,
    batch_pairs: int,
    lr_patch: int,
    lr_rate: float,
    temporal_weight: float = 0.1,
    steps_per_epoch: int = 80,
) -> float:
    """Train model on random aligned (t-1, t) pair patches and return wall seconds."""
    model.to(device)
    optimizer = SimpleAdamW(model.parameters(), lr=lr_rate, weight_decay=1e-4)
    lr_min = lr_rate * 0.02

    num_train, _, _, lr_h, lr_w = train_lr.shape
    hr_patch = lr_patch * 2

    # Keep entire training set on GPU if VRAM permits (400 frames is ~1.1 GB fp32).
    train_lr_gpu = train_lr.to(device)
    train_hr_gpu = train_hr.to(device)

    torch.cuda.synchronize() if device.type == "cuda" else None
    t0 = time.perf_counter()

    model.train()
    for epoch in range(epochs):
        cos_scale = 0.5 * (1.0 + math.cos(math.pi * epoch / max(epochs, 1)))
        optimizer.lr = lr_min + (lr_rate - lr_min) * cos_scale
        for _step in range(steps_per_epoch):
            p_idx = torch.randint(0, num_train, (batch_pairs,), device=device)
            ys = torch.randint(0, lr_h - lr_patch + 1, (batch_pairs,), device=device)
            xs = torch.randint(0, lr_w - lr_patch + 1, (batch_pairs,), device=device)

            lr_batch = torch.empty((batch_pairs, 2, 3, lr_patch, lr_patch), device=device)
            hr_batch = torch.empty((batch_pairs, 2, 3, hr_patch, hr_patch), device=device)
            for i in range(batch_pairs):
                pi = int(p_idx[i].item())
                y = int(ys[i].item())
                x = int(xs[i].item())
                lr_batch[i] = train_lr_gpu[pi, :, :, y : y + lr_patch, x : x + lr_patch]
                hr_batch[i] = train_hr_gpu[pi, :, :, y * 2 : y * 2 + hr_patch, x * 2 : x * 2 + hr_patch]

            lr_flat = lr_batch.reshape(-1, 3, lr_patch, lr_patch)
            pred_flat = model(lr_flat)
            pred_pairs = pred_flat.reshape(batch_pairs, 2, 3, hr_patch, hr_patch)

            loss = pair_l1_temporal_loss(pred_pairs, hr_batch, temporal_weight=temporal_weight)
            optimizer.zero_grad()
            loss.backward()
            optimizer.step()

    torch.cuda.synchronize() if device.type == "cuda" else None
    elapsed = time.perf_counter() - t0
    model.eval()
    return elapsed


@torch.no_grad()
def predict_model_pairs(
    model: nn.Module,
    val_lr: torch.Tensor,
    device: torch.device,
    batch_pairs: int = 8,
) -> torch.Tensor:
    model.eval()
    outs = []
    num_pairs = val_lr.shape[0]
    for start in range(0, num_pairs, batch_pairs):
        end = min(start + batch_pairs, num_pairs)
        x = val_lr[start:end].to(device)
        b, _, c, h, w = x.shape
        pred = model(x.reshape(b * 2, c, h, w)).reshape(b, 2, c, h * 2, w * 2)
        outs.append(pred.cpu())
    return torch.cat(outs, dim=0)


def export_tiny_cnn_weights(model: Tiny2LayerCnn, out_path: Path) -> None:
    payload = {
        "rgb_residual": model.rgb_residual,
        "param_count": model.param_count(),
        "conv0_weight": model.conv0.weight.detach().cpu().tolist(),
        "conv0_bias": model.conv0.bias.detach().cpu().tolist(),
        "conv1_weight": model.conv1.weight.detach().cpu().tolist(),
        "conv1_bias": model.conv1.bias.detach().cpu().tolist(),
    }
    out_path.write_text(json.dumps(payload, indent=2))


def main() -> None:
    parser = argparse.ArgumentParser(description="Train & evaluate scene-specific (T0 -> T3) upscaler prototypes.")
    parser.add_argument("--data-dir", type=Path, default=Path("/tmp/upscale_capture_armillary_240"))
    parser.add_argument("--out-dir", type=Path, default=Path("/tmp/upscale_train_armillary"))
    parser.add_argument("--val-pairs", type=int, default=40)
    parser.add_argument("--epochs-lut", type=int, default=60)
    parser.add_argument("--epochs-cnn", type=int, default=80)
    parser.add_argument("--batch-pairs", type=int, default=16)
    parser.add_argument("--lr-patch", type=int, default=64)
    parser.add_argument("--seed", type=int, default=42)
    args = parser.parse_args()

    set_seed(args.seed)
    device = torch.device("cuda" if torch.cuda.is_available() else "cpu")
    args.out_dir.mkdir(parents=True, exist_ok=True)

    print(f"Device: {device}" + (f" ({torch.cuda.get_device_name(0)})" if device.type == "cuda" else ""))
    manifest, train_lr, train_hr, val_lr, val_hr, val_sgsr1, val_anime4k = load_dataset(
        args.data_dir, args.val_pairs
    )
    print(
        f"Dataset: scene={manifest['scene']} | train_pairs={train_lr.shape[0]} "
        f"({train_lr.shape[0] * 2} frames) | val_pairs={val_lr.shape[0]} "
        f"({val_lr.shape[0] * 2} frames) | LR={manifest['lr_size']} -> HR={manifest['hr_size']}"
    )

    results: Dict[str, dict] = {}

    # 1. Baselines on held-out validation split
    val_bilinear = bilinear_2x(val_lr.reshape(-1, 3, val_lr.shape[-2], val_lr.shape[-1])).reshape_as(val_hr)
    results["bilinear"] = {
        **evaluate_predictions(val_bilinear, val_hr, device),
        "model_size_kb": 0.0,
        "train_sec": 0.0,
    }

    if val_sgsr1 is not None:
        results["sgsr1"] = {
            **evaluate_predictions(val_sgsr1, val_hr, device),
            "model_size_kb": 0.0,
            "train_sec": 0.0,
        }

    if val_anime4k is not None:
        results["anime4k_x2"] = {
            **evaluate_predictions(val_anime4k, val_hr, device),
            "model_size_kb": 2.4,
            "train_sec": 0.0,
        }

    # 2. Prototype A: Y-Channel Residual SR-LUT (4-rotation 2x2)
    print(f"\n[Prototype A] Training Y-Channel Residual SR-LUT ({args.epochs_lut} epochs)...")
    srlut_net = SrLutNet(hidden=64, num_blocks=4)
    t_srlut = train_model_on_pairs(
        srlut_net,
        train_lr,
        train_hr,
        device=device,
        epochs=args.epochs_lut,
        batch_pairs=args.batch_pairs,
        lr_patch=args.lr_patch,
        lr_rate=3e-3,
    )
    val_srlut_teacher = predict_model_pairs(srlut_net, val_lr, device)
    results["srlut_cnn_teacher"] = {
        **evaluate_predictions(val_srlut_teacher, val_hr, device),
        "model_size_kb": round(sum(p.numel() for p in srlut_net.parameters()) * 4 / 1024.0, 2),
        "train_sec": round(t_srlut, 2),
    }

    lut_i8, lut_scale = srlut_net.bake_4d_lut(device=device, grid_size=17)
    np.save(args.out_dir / "srlut_17x4_i8.npy", lut_i8)
    (args.out_dir / "srlut_meta.json").write_text(
        json.dumps({"grid_size": 17, "lut_scale": lut_scale, "raw_bytes": int(lut_i8.nbytes)}, indent=2)
    )

    val_srlut_baked_list = []
    for start in range(0, val_lr.shape[0], 4):
        end = min(start + 4, val_lr.shape[0])
        x = val_lr[start:end]
        b, _, c, h, w = x.shape
        pred = predict_srlut_4rot(x.reshape(b * 2, c, h, w), lut_i8, lut_scale, device)
        val_srlut_baked_list.append(pred.reshape(b, 2, c, h * 2, w * 2).cpu())
    val_srlut_baked = torch.cat(val_srlut_baked_list, dim=0)
    results["srlut_baked_4simplex"] = {
        **evaluate_predictions(val_srlut_baked, val_hr, device),
        "model_size_kb": round(lut_i8.nbytes / 1024.0, 2),
        "train_sec": round(t_srlut, 2),
        "lut_scale": lut_scale,
    }

    lut_sqrt_i8, lut_sqrt_scale = srlut_net.bake_4d_lut(device=device, grid_size=17, sqrt_domain=True)
    val_srlut_sqrt_list = []
    for start in range(0, val_lr.shape[0], 4):
        end = min(start + 4, val_lr.shape[0])
        x = val_lr[start:end]
        b, _, c, h, w = x.shape
        pred = predict_srlut_4rot(
            x.reshape(b * 2, c, h, w), lut_sqrt_i8, lut_sqrt_scale, device, sqrt_domain=True
        )
        val_srlut_sqrt_list.append(pred.reshape(b, 2, c, h * 2, w * 2).cpu())
    val_srlut_sqrt = torch.cat(val_srlut_sqrt_list, dim=0)
    results["srlut_baked_sqrt_4simplex"] = {
        **evaluate_predictions(val_srlut_sqrt, val_hr, device),
        "model_size_kb": round(lut_sqrt_i8.nbytes / 1024.0, 2),
        "train_sec": round(t_srlut, 2),
        "lut_scale": lut_sqrt_scale,
    }

    # 3. Prototype B1: Tiny 2-Layer CNN (Luma residual, Conv2d(8, 4, 3x3), 2 passes)
    print(f"\n[Prototype B1] Training Tiny 2-Layer Luma-Residual CNN ({args.epochs_cnn} epochs)...")
    tiny_luma = Tiny2LayerCnn(rgb_residual=False)
    t_b1 = train_model_on_pairs(
        tiny_luma,
        train_lr,
        train_hr,
        device=device,
        epochs=args.epochs_cnn,
        batch_pairs=args.batch_pairs,
        lr_patch=args.lr_patch,
        lr_rate=4e-3,
    )
    val_b1 = predict_model_pairs(tiny_luma, val_lr, device)
    export_tiny_cnn_weights(tiny_luma, args.out_dir / "tiny2_luma_weights.json")
    results["tiny2_cnn_luma"] = {
        **evaluate_predictions(val_b1, val_hr, device),
        "model_size_kb": round(tiny_luma.param_count() * 4 / 1024.0, 2),
        "param_count": tiny_luma.param_count(),
        "train_sec": round(t_b1, 2),
    }

    # 4. Prototype B2: Tiny 2-Layer CNN (RGB residual, Conv2d(8, 12, 3x3), 2 passes)
    print(f"\n[Prototype B2] Training Tiny 2-Layer RGB-Residual CNN ({args.epochs_cnn} epochs)...")
    tiny_rgb = Tiny2LayerCnn(rgb_residual=True)
    t_b2 = train_model_on_pairs(
        tiny_rgb,
        train_lr,
        train_hr,
        device=device,
        epochs=args.epochs_cnn,
        batch_pairs=args.batch_pairs,
        lr_patch=args.lr_patch,
        lr_rate=4e-3,
    )
    val_b2 = predict_model_pairs(tiny_rgb, val_lr, device)
    export_tiny_cnn_weights(tiny_rgb, args.out_dir / "tiny2_rgb_weights.json")
    results["tiny2_cnn_rgb"] = {
        **evaluate_predictions(val_b2, val_hr, device),
        "model_size_kb": round(tiny_rgb.param_count() * 4 / 1024.0, 2),
        "param_count": tiny_rgb.param_count(),
        "train_sec": round(t_b2, 2),
    }

    # Print summary table
    print("\n=== Held-Out Validation Results (armillary T0 -> T3, 40 pairs / 80 frames) ===")
    header = f"{'Method':<24} | {'PSNR (dB)':>9} | {'SSIM':>7} | {'TempDiff L1':>11} | {'Size (KB)':>9} | {'Train (s)':>9}"
    print(header)
    print("-" * len(header))
    for name, m in results.items():
        print(
            f"{name:<24} | {m['psnr_db']:>9.2f} | {m['ssim']:>7.4f} | "
            f"{m['temporal_diff_l1']:>11.5f} | {m['model_size_kb']:>9.2f} | {m['train_sec']:>9.2f}"
        )

    summary_path = args.out_dir / "summary.json"
    summary_path.write_text(json.dumps(results, indent=2))
    print(f"\nSaved summary and exported weights/LUT to {args.out_dir}")


if __name__ == "__main__":
    main()
