#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = [
#   "numpy>=1.26",
#   "scipy>=1.11",
# ]
# ///
"""Single-file audio meter-tree, tempo-change, and three-state rhythm analyzer.

Usage:
    uv run scripts/analyze_meter_tree.py song.flac
    uv run scripts/analyze_meter_tree.py /path/to/album_dir -o result.json
    uv run scripts/analyze_meter_tree.py dir1/ dir2/ --workers 4

Implements:
  1. Multi-scale (4s + 8s) Viterbi tempo tracker with relaxed octave anchor to capture
     both abrupt step tempo changes and gradual accelerando/ritardando.
  2. Smooth tempo-following eighth-note grid (no 16-beat half-flip glitches).
  3. Phase-slip-immune Lag-L bar-repetition similarity (rhythmic + harmonic excess).
  4. Three-state optimal partitioning DP:
       - "meter": steady periodic bar / irreducible composite cycle + 2-level Meter Tree
       - "shifting": strong pulse with rapid bar-by-bar meter shifts / free accent displacement
       - "free": genuinely unpulsed / ambient / sparse / silent stretches
"""

from __future__ import annotations

import argparse
import concurrent.futures
import json
import math
import os
import re
import shutil
import subprocess
import sys
import time
import wave
from pathlib import Path
from typing import Any

import numpy as np
from scipy.ndimage import gaussian_filter1d, maximum_filter1d, median_filter, uniform_filter1d
from scipy.signal import resample_poly

SR = 22050
N = 1024
HOP = 220
FPS = SR / HOP
CN = 4096
CHOP = 1102
CFPS = SR / CHOP
EPS = 1e-9
EPS32 = np.float32(1e-9)

AUDIO_EXTS = {".flac", ".wav", ".mp3", ".m4a", ".aac", ".ogg", ".opus", ".aiff", ".aif"}

# Candidate cycle lengths in eighth notes:
# 5..24 (5/8 through 12/4) + longer irreducible/composite phrase cycles
CAND_L = list(range(5, 25)) + [26, 28, 30, 32, 34, 36, 42]


def format_meter(L: int) -> str:
    if L == -1:
        return "SHIFTING"
    if L == 0:
        return "FREE"
    if L % 2 == 0:
        return f"{L // 2}/4"
    return f"{L}/8"


def decode_audio(path: str) -> np.ndarray:
    """Decode any audio file to mono 22050 Hz float32 via ffmpeg, with WAV fallback."""
    if shutil.which("ffmpeg"):
        raw = subprocess.check_output([
            "ffmpeg", "-v", "error", "-i", path,
            "-ar", str(SR), "-ac", "1", "-f", "f32le", "-",
        ])
        return np.frombuffer(raw, dtype=np.float32).copy()

    if path.lower().endswith(".wav"):
        with wave.open(path, "rb") as wf:
            ch = wf.getnchannels()
            sw = wf.getsampwidth()
            sr = wf.getframerate()
            raw = wf.readframes(wf.getnframes())
        if sw == 2:
            x = np.frombuffer(raw, dtype=np.int16).astype(np.float32) / 32768.0
        elif sw == 4:
            x = np.frombuffer(raw, dtype=np.int32).astype(np.float32) / 2147483648.0
        else:
            raise RuntimeError(f"Unsupported WAV sample width {sw} without ffmpeg")
        if ch > 1:
            x = x.reshape(-1, ch).mean(axis=1)
        if sr != SR:
            g = math.gcd(sr, SR)
            x = resample_poly(x, SR // g, sr // g).astype(np.float32)
        return x

    raise RuntimeError("ffmpeg is required to decode non-WAV audio files")


def stft(x: np.ndarray, n: int, hop: int) -> np.ndarray:
    pad = np.pad(x, (n // 2, n - n // 2))
    windows = np.lib.stride_tricks.sliding_window_view(pad, n)[::hop]
    frames = len(windows)
    win = np.hanning(n).astype(np.float32)
    bins = n // 2 + 1
    out = np.empty((frames, bins), dtype=np.float32)
    scale = np.float32(n // 4)
    # Bound temporary FFT storage by sample count, independent of window length.
    block = max(1, (1 << 20) // n)
    for start in range(0, frames, block):
        end = min(frames, start + block)
        seg = (windows[start:end] * win).astype(np.float64)
        out[start:end] = np.abs(np.fft.rfft(seg, axis=1)).astype(np.float32) / scale
    return out


def hz_bin(f: float, n: int) -> int:
    return int(round(f * n / SR))


def superflux(L: np.ndarray, lo: float, hi: float, lag: int) -> np.ndarray:
    b0, b1 = hz_bin(lo, N), hz_bin(hi, N)
    sub = L[:, b0:b1]
    ref = maximum_filter1d(sub, size=3, axis=1)
    out = np.zeros(L.shape[0], dtype=np.float64)
    out[lag:] = np.mean(np.maximum(sub[lag:] - ref[:-lag], 0.0), axis=1)
    return out


def scale01(x: np.ndarray, q: float = 98.0) -> np.ndarray:
    ref = np.percentile(x, q) if np.any(x > 0) else 1.0
    return np.minimum(x / (ref + EPS), 1.5)


def _windowed_acf(odf: np.ndarray, win_sec: float, step_sec: float, max_lag: int):
    w = int(win_sec * FPS)
    step = int(step_sec * FPS)
    acfs, centers, act = [], [], []
    last = max(1, len(odf) - w + 1)
    for s in range(0, last, step):
        seg = odf[s : min(s + w, len(odf))]
        m = len(seg)
        c = seg - np.mean(seg)
        n = 2 * m
        sp = np.fft.rfft(c, n=n)
        ac = np.fft.irfft(sp.real**2 + sp.imag**2, n=n)
        row = np.zeros(max_lag + 1)
        if ac[0] > EPS:
            # The second half of the zero-padded FFT result wraps to negative lags.
            lim = min(m, max_lag + 1)
            # Gentle sqrt-tapered overlap compensation: keeps slower tempos fair at 2x-4x
            # lags without amplifying tail variance at large lags.
            overlap = np.maximum(1.0 - np.arange(lim) / max(m, 1), 0.50) ** 0.5
            row[:lim] = np.clip(ac[:lim] / (ac[0] * overlap + EPS), -1.0, 1.0)
        acfs.append(row)
        centers.append((s + m / 2.0) / FPS)
        act.append(np.std(c))
    return np.array(acfs), np.array(centers), np.array(act)


def compute_tempo_path(odf: np.ndarray, flux: np.ndarray):
    """
    Multi-scale (4s agile + 8s steady) Viterbi tempo tracker at 0.5s hop.
    Uses tapered-unbiased ACF with lag-adaptive 4s/8s blending and duple/triple
    subdivision support (Klapuri 2006 / Gouyon & Herrera 2003) so abrupt tempo jumps,
    gradual accelerando/ritardando, and 12/8 triplet grooves stay accurately locked.
    """
    # Perceived speed (feel) for fast-double disambiguation
    w_f = int(8.0 * FPS)
    step_f = int(2.0 * FPS)
    freqs = np.fft.rfftfreq(w_f, 1.0 / FPS)
    mask = (freqs >= 0.5) & (freqs <= 12.0)
    win = np.hanning(w_f)
    fvals, fact = [], []
    for s0 in range(0, max(1, len(flux) - w_f + 1), step_f):
        seg = np.zeros(w_f)
        ch = flux[s0 : min(s0 + w_f, len(flux))]
        seg[:len(ch)] = ch
        seg = (seg - np.mean(seg)) * win
        p = (np.abs(np.fft.rfft(seg)) ** 2)[mask]
        fvals.append(math.exp(np.sum(p * np.log(freqs[mask])) / (np.sum(p) + EPS)))
        fact.append(np.std(seg))
    song_feel = float(np.sum(np.array(fvals) * np.array(fact)) / (np.sum(fact) + EPS))

    max_lag = int(4.0 * 60.0 / 50.0 * FPS) + 4
    # Fine 0.5s step grid: 4.0s agile window blended with 8.0s steady window interpolated to same centers
    acfs_4, centers, act_4 = _windowed_acf(odf, 4.0, 0.5, max_lag)
    acfs_8, centers_8, act_8 = _windowed_acf(odf, 8.0, 0.5, max_lag)

    # Align 8s ACF onto 4s centers with lag-adaptive blending:
    # lags <= 1.8s use 0.55 agile (4s) + 0.45 steady (8s); longer lags (> 2.6s) transition
    # smoothly to pure 8s so 3x/4x harmonics of slower tempos have full window overlap.
    idx_8 = np.clip(np.searchsorted(centers_8, centers), 0, len(centers_8) - 1)
    acfs_8_aligned = acfs_8[idx_8]
    lag_sec = np.arange(max_lag + 1) / FPS
    w4 = 0.55 * np.clip((2.6 - lag_sec) / 0.8, 0.0, 1.0)
    acfs = acfs_4 * w4[None, :] + acfs_8_aligned * (1.0 - w4[None, :])
    act = 0.55 * act_4 + 0.45 * act_8[idx_8]

    lags = np.arange(int(60.0 / 220.0 * FPS), int(60.0 / 50.0 * FPS) + 1)
    scores = np.zeros((len(acfs), len(lags)))

    def peak_col(c_float: float, half_w: int) -> np.ndarray:
        c = int(round(c_float))
        lo = max(0, c - half_w)
        hi = min(acfs.shape[1], c + half_w + 1)
        if lo < hi:
            return np.max(acfs[:, lo:hi], axis=1)
        return np.zeros(len(acfs))

    # Duple (p/2) vs. Triple (p/3 & 2p/3) subdivision support (Klapuri 2006 / Gouyon & Herrera 2003):
    # Triple credit is strictly gated on lag p itself beating 2p/3 AND p/3 beating p/2 so
    # genuine 12/8 & 6/8 triplet grooves lock onto their true beat without letting 2/3
    # subharmonics steal fast duple grooves (e.g. 180 BPM duple -> false 120 BPM).
    for j, lag in enumerate(lags):
        a1 = peak_col(lag, 0)
        a13 = peak_col(lag / 3.0, 1)
        a23 = peak_col(2.0 * lag / 3.0, 1)
        sub2 = peak_col(0.5 * lag, 1)
        sub3 = 0.5 * (a13 + a23)
        triple_gate = (a1 >= 0.95 * a23) & (a13 > 1.25 * np.maximum(sub2, 0.05))
        scores[:, j] += 0.5 * np.where(triple_gate, sub3, sub2)

    for m, wgt in [(1.0, 1.0), (2.0, 1.0), (3.0, 0.8), (4.0, 0.6)]:
        s = int(0.5 * (m - 1.0)) if m > 1.0 else 0
        for j, lag in enumerate(lags):
            scores[:, j] += wgt * peak_col(m * lag, s)

    bpm = 60.0 * FPS / lags
    prior = np.exp(-0.5 * (np.log2(bpm / 140.0)) ** 2)
    total = (scores * act[:, None]).sum(axis=0) / (act.sum() + EPS)
    j_home = int(np.argmax(total * prior))
    if song_feel >= 5.8 and bpm[j_home] < 108.0:
        dbl = int(np.argmin(np.abs(lags - lags[j_home] / 2.0)))
        if abs(bpm[dbl] / bpm[j_home] - 2.0) < 0.1:
            j_home = dbl

    # Gentle global octave anchor (1.8 octaves) paired with strong Viterbi 2:1 flip damping
    # prevents a fast global home tempo from dragging slow ramps (165->105) up an octave.
    home = math.log2(bpm[j_home])
    anchor = np.exp(-0.5 * ((np.log2(bpm) - home) / 1.8) ** 2)
    ev = scores * prior[None, :] * anchor[None, :]
    top = np.max(ev, axis=1, keepdims=True)
    emit = np.log(np.maximum(ev / (top + EPS), 1e-3)) * (act[:, None] / (np.max(act) + EPS))

    # Transition penalty calibrated for 0.5s hop:
    # Quadratic for smooth ramps, capped for clean abrupt non-octave jumps,
    # plus strong damping near exact 2:1 octave flips to prevent spurious half/double-time jumps during ramps.
    log_bpm = np.log2(bpm)
    diff_oct = np.abs(log_bpm[:, None] - log_bpm[None, :])
    octave_flip_extra = 4.2 * np.exp(-((diff_oct - 1.0) / 0.08) ** 2)
    trans = -np.minimum(32.0 * (diff_oct ** 2), 2.8 + 2.2 * diff_oct) - octave_flip_extra

    W, L = emit.shape
    best = emit[0].copy()
    back = np.zeros((W, L), dtype=int)
    for ww in range(1, W):
        cand = best[:, None] + trans
        back[ww] = np.argmax(cand, axis=0)
        best = cand[back[ww], np.arange(L)] + emit[ww]
    path = np.zeros(W, dtype=int)
    path[-1] = int(np.argmax(best))
    for ww in range(W - 1, 0, -1):
        path[ww - 1] = back[ww, path[ww]]
    periods = lags[path].astype(float)

    def at(a: np.ndarray, l: int) -> float:
        lo = max(0, l - 2)
        hi = min(len(a), l + 3)
        return float(np.max(a[lo:hi])) if lo < hi else 0.0

    # Pulse clarity takes the strongest beat or subdivision peak in either ACF.
    clarity = 0.94 * np.array([
        max(
            at(a4, int(l) // 3), at(a4, int(l) // 2), at(a4, int(l)), at(a4, 2 * int(l)),
            at(am, int(l) // 3), at(am, int(l) // 2), at(am, int(l)), at(am, 2 * int(l)),
        )
        for a4, am, l in zip(acfs_4, acfs, periods)
    ])
    # Subdivisions alone cannot establish a beat longer than the observed span.
    clarity[periods >= len(odf)] = 0.0
    return centers, periods, clarity, acfs


def extract_tempo_segments(
    centers: np.ndarray, periods: np.ndarray, clarity: np.ndarray, duration: float
) -> list[dict[str, Any]]:
    """Summarize tempo path into clean steady / accelerando / ritardando / unpulsed regions."""
    bpms = 60.0 * FPS / periods
    n = len(bpms)
    if n == 0:
        return []
    edges = np.r_[0.0, (centers[:-1] + centers[1:]) / 2.0, duration]

    # Median-smooth tiny 1-hop quantization jitter (1.5s = 3 hops)
    smooth_bpm = median_filter(bpms, size=3)
    smooth_clr = median_filter(clarity, size=5)
    log_b = np.log2(np.maximum(smooth_bpm, 1.0))

    # Step 1: label each 0.5s hop as unpulsed / steady / accelerando / ritardando,
    # and mark abrupt step-change boundaries (> 7.5% jump within 1.0s = 2 hops).
    hop_dt = float(np.median(np.diff(centers))) if n > 1 else 0.5
    win_h = max(2, int(round(2.5 / max(hop_dt, 0.1))))  # ~2.5s half-window for slope
    step_cut = np.zeros(n, dtype=bool)
    for i in range(1, n):
        # Compare 1-hop or 2-hop jump
        j1 = abs(smooth_bpm[i] - smooth_bpm[i - 1]) / (smooth_bpm[i - 1] + EPS)
        j2 = abs(smooth_bpm[i] - smooth_bpm[max(0, i - 2)]) / (smooth_bpm[max(0, i - 2)] + EPS)
        if j1 > 0.065 or j2 > 0.095:
            step_cut[i] = True

    # Break into continuous chunks separated by abrupt step jumps or pulsed/unpulsed transitions
    pulsed = smooth_clr >= 0.17
    chunks: list[tuple[int, int, bool]] = []
    cur_a = 0
    for i in range(1, n):
        if pulsed[i] != pulsed[i - 1] or (pulsed[i] and step_cut[i]):
            chunks.append((cur_a, i - 1, bool(pulsed[cur_a])))
            cur_a = i
    chunks.append((cur_a, n - 1, bool(pulsed[cur_a])))

    # Within each pulsed chunk, classify sub-intervals as steady / accelerando / ritardando by local slope
    raw_items: list[dict[str, Any]] = []
    for a, b, is_p in chunks:
        if not is_p:
            raw_items.append({"a": a, "b": b, "kind": "unpulsed", "step_before": False})
            continue
        m = b - a + 1
        if m < 4:
            raw_items.append({"a": a, "b": b, "kind": "steady", "step_before": bool(step_cut[a])})
            continue
        labels: list[str] = []
        for idx in range(a, b + 1):
            lo = max(a, idx - win_h)
            hi = min(b, idx + win_h)
            dt = float(centers[hi] - centers[lo])
            slope_oct = (float(log_b[hi] - log_b[lo]) / dt) if dt > 0.5 else 0.0
            if slope_oct > 0.014:  # > ~1% BPM/sec sustained rise
                labels.append("accelerando")
            elif slope_oct < -0.014:
                labels.append("ritardando")
            else:
                labels.append("steady")
        # Group consecutive labels inside this chunk
        sub_a = 0
        for k in range(1, len(labels) + 1):
            if k == len(labels) or labels[k] != labels[sub_a]:
                raw_items.append({
                    "a": a + sub_a,
                    "b": a + k - 1,
                    "kind": labels[sub_a],
                    "step_before": (sub_a == 0 and bool(step_cut[a])),
                })
                sub_a = k

    # Absorb tiny micro-segments (< 2.5s = 5 hops) into previous region unless preceded by an abrupt step jump
    cleaned: list[dict[str, Any]] = []
    for item in raw_items:
        dur_hops = item["b"] - item["a"] + 1
        if cleaned and dur_hops < 5 and not item["step_before"]:
            cleaned[-1]["b"] = item["b"]
        else:
            cleaned.append(item)

    # Convert to dicts and recompute accurate stats & kinds
    out: list[dict[str, Any]] = []
    for item in cleaned:
        a, b = item["a"], item["b"]
        seg_b = smooth_bpm[a : b + 1]
        seg_c = clarity[a : b + 1]
        b_med = float(np.median(seg_b))
        # Use ~15% ends (at least 2 hops, excluding outermost 1 hop on long segments) so
        # transition edges before a step jump don't turn a long steady plateau into a false ramp.
        trim = 1 if len(seg_b) >= 12 else 0
        inner = seg_b[trim : len(seg_b) - trim] if trim else seg_b
        q = max(1, len(inner) // 6)
        b0 = float(np.median(inner[:q]))
        b1 = float(np.median(inner[-q:]))
        rel = (b1 - b0) / (b0 + EPS)
        if item["kind"] == "unpulsed" or float(np.mean(seg_c)) < 0.17:
            kind = "unpulsed"
            b0 = b1 = b_med = 0.0
        elif rel > 0.055:
            kind = "accelerando"
        elif rel < -0.055:
            kind = "ritardando"
        else:
            kind = "steady"
        out.append({
            "t0": round(float(edges[a]), 2),
            "t1": round(float(edges[b + 1]), 2),
            "bpm_start": round(b0, 1),
            "bpm_end": round(b1, 1),
            "bpm_median": round(b_med, 1),
            "kind": kind,
            "_a": a,
            "_b": b,
            "_step": item["step_before"],
        })

    # Coalesce adjacent unpulsed, adjacent steady within 4.5% BPM, or adjacent same-direction ramps without step
    coalesced: list[dict[str, Any]] = []
    for item in out:
        if coalesced:
            prev = coalesced[-1]
            same_unpulsed = prev["kind"] == item["kind"] == "unpulsed"
            same_steady = (
                prev["kind"] == item["kind"] == "steady"
                and abs(prev["bpm_median"] - item["bpm_median"]) / (prev["bpm_median"] + EPS) < 0.045
            )
            same_ramp = (
                prev["kind"] == item["kind"] in ("accelerando", "ritardando")
                and not item["_step"]
                and abs(item["bpm_start"] - prev["bpm_end"]) / (prev["bpm_end"] + EPS) < 0.10
            )
            if same_unpulsed or same_steady or same_ramp:
                prev["_b"] = item["_b"]
                seg_b = smooth_bpm[prev["_a"] : prev["_b"] + 1]
                prev["t1"] = item["t1"]
                prev["bpm_end"] = item["bpm_end"]
                prev["bpm_median"] = 0.0 if same_unpulsed else round(float(np.median(seg_b)), 1)
                continue
        coalesced.append(item)

    return [
        {k: v for k, v in item.items() if not k.startswith("_")}
        for item in coalesced
    ]


def dp_grid(odf: np.ndarray, period_frames: np.ndarray, tightness: float = 200.0) -> np.ndarray:
    """Smooth tempo-following eighth-note grid (tightness=200 tracks ramps while staying lock-steady)."""
    n = len(odf)
    score = odf.copy()
    back = np.full(n, -1, dtype=int)
    max_off = min(n - 1, int(round(1.6 * np.max(period_frames))))
    ln_off = np.zeros(max_off + 1)
    ln_off[1:] = np.log(np.arange(1, max_off + 1))
    for t in range(n):
        p = period_frames[t]
        lo = max(1, int(round(0.65 * p)))
        if t < lo:
            continue
        hi = min(int(round(1.5 * p)), t)
        offs = np.arange(lo, hi + 1)
        cands = t - offs
        vals = score[cands] - tightness * (ln_off[offs] - math.log(p)) ** 2
        idx = int(np.argmax(vals))
        if vals[idx] > 0.0:
            score[t] += vals[idx]
            back[t] = cands[idx]
    tail = max(0, n - int(1.6 * period_frames[-1]))
    t = tail + int(np.argmax(score[tail:]))
    pts = [t]
    while back[t] != -1:
        t = int(back[t])
        pts.append(t)
    # Backtracking stops at the first onset. Keep the lead-in on the grid so
    # its own loudness and pulse clarity determine the state before the onset.
    while len(pts) > 1 and t > 1.6 * period_frames[t]:
        t -= int(round(period_frames[t]))
        pts.append(t)
    pts.reverse()
    return np.array(pts, dtype=int)


def local_zscore(v: np.ndarray, win: int = 24) -> np.ndarray:
    m = uniform_filter1d(v, win)
    d = v - m
    # Rolling sums can drift slightly below zero in silent windows.
    variance = np.maximum(uniform_filter1d(d * d, win), 0.0)
    sd = np.sqrt(variance) + 0.12 * np.std(v) + EPS
    return np.clip(d / sd, -3.5, 3.5)


def compute_lag_similarity_prefixes(X_norm: np.ndarray, f_ch: np.ndarray, is_pulsed: np.ndarray):
    T = X_norm.shape[0]
    raw_ch = {}
    ch_stack = []
    for L in CAND_L:
        arr = np.zeros(T)
        if L < T:
            arr[L:] = np.sum(f_ch[L:] * f_ch[:-L], axis=1)
        raw_ch[L] = arr
        if L <= 24:
            ch_stack.append(arr)
    ch_baseline = np.mean(np.stack(ch_stack, axis=0), axis=0)

    w_ch = np.array([1.2, 1.1, 1.0, 0.4, 0.8])
    w_ch = w_ch / np.sum(w_ch)

    csim: dict[int, np.ndarray] = {}
    csim_r: dict[int, np.ndarray] = {}
    for L in CAND_L:
        s = np.zeros(T)
        sr = np.zeros(T)
        if L < T:
            r_dot = np.sum((X_norm[L:] * X_norm[:-L]) * w_ch[None, :], axis=1)
            n1 = np.sqrt(np.sum((X_norm[L:] ** 2) * w_ch[None, :], axis=1)) + 0.3
            n2 = np.sqrt(np.sum((X_norm[:-L] ** 2) * w_ch[None, :], axis=1)) + 0.3
            r_corr = r_dot / (n1 * n2)
            c_exc = np.clip((raw_ch[L][L:] - ch_baseline[L:]) * 2.0, -0.5, 0.5)
            comb = np.clip(0.82 * r_corr + 0.18 * c_exc, -1.0, 1.0)
            pair = is_pulsed[L:] * is_pulsed[:-L]
            s[L:] = comb * pair
            sr[L:] = np.clip(r_corr, -1.0, 1.0) * pair
        csim[L] = np.concatenate([[0.0], np.cumsum(s)])
        csim_r[L] = np.concatenate([[0.0], np.cumsum(sr)])
    return csim, csim_r


def query_lag_sim(csim_L: np.ndarray, L: int, a: int, b: int) -> float:
    n = b - a
    if n < 2 * L:
        return -1.0
    return float((csim_L[b] - csim_L[a + L]) / (n - L))


def local_loo_r2(X_norm: np.ndarray, a: int, b: int, L: int) -> float:
    """Compute exact Leave-One-Out R^2 on a coherent sub-window [a, b) for reference reporting."""
    n = b - a
    if L <= 0 or n < 2 * L:
        return 0.0
    sub = X_norm[a:b]
    mean_all = np.mean(sub, axis=0)
    v_tot = float(np.sum((sub - mean_all) ** 2))
    if v_tot < 1e-5:
        return 0.0
    sse0 = ((n / (n - 1.0)) ** 2) * v_tot
    sse_loo = 0.0
    for r in range(L):
        pts = sub[r::L]
        k = len(pts)
        if k < 2:
            return 0.0
        mu = np.mean(pts, axis=0)
        sse_loo += ((k / (k - 1.0)) ** 2) * float(np.sum((pts - mu) ** 2))
    return max(0.0, 1.0 - sse_loo / (sse0 + EPS))


def reduce_fundamental_lag(
    L: int,
    csim: dict[int, np.ndarray],
    csim_r: dict[int, np.ndarray],
    a: int,
    b: int,
) -> int:
    """
    Recursively reduce multi-bar phrase cycles to their fundamental bar length
    (e.g. 32 -> 16 -> 8 = 4/4 4bar, 28 -> 14 = 7/4 2bar).
    Uses both combined (rhythm + chroma) and rhythm-only Lag-L similarity so a 2-bar
    harmonic progression over a 1-bar 4/4 drum groove is reduced to 4/4, while genuinely
    asymmetric 8/4 grooves (e.g. 3+5 or 5/8+5/8+3/4, low Lag-8 rhythm correlation) stay 8/4.
    """
    if L <= 0:
        return L
    cur = L
    cur_sim = query_lag_sim(csim[L], L, a, b)
    while True:
        cur_rsim = query_lag_sim(csim_r[cur], cur, a, b)
        reduced = False
        for mult in [4, 3, 2]:
            if cur % mult != 0:
                continue
            d = cur // mult
            if d not in csim:
                continue
            sim_d = query_lag_sim(csim[d], d, a, b)
            rsim_d = query_lag_sim(csim_r[d], d, a, b)
            comb_ok = sim_d >= 0.16 and sim_d >= 0.65 * cur_sim
            rhythm_ok = rsim_d >= 0.18 and rsim_d >= 0.72 * cur_rsim and sim_d >= 0.10
            four_four_ok = (
                cur == 16
                and d == 8
                and (
                    (sim_d >= 0.12 and sim_d >= 0.45 * cur_sim)
                    or (rsim_d >= 0.15 and rsim_d >= 0.55 * cur_rsim and sim_d >= 0.10)
                )
            )
            if comb_ok or rhythm_ok or four_four_ok:
                cur = d
                cur_sim = sim_d
                reduced = True
                break
        if not reduced:
            break
    return cur


def decompose_small_unit(sal: np.ndarray) -> str | None:
    n_u = len(sal)
    if n_u <= 4:
        return None
    s_min, s_max = float(np.min(sal)), float(np.max(sal))
    if s_max - s_min < 1e-6:
        return None
    A = (sal - s_min) / (s_max - s_min)
    tau = float(np.mean(A[1:])) + 0.10 * float(np.std(A[1:]))
    NEG = -1e9
    dp = np.full(n_u + 1, NEG)
    back = np.full(n_u + 1, -1, dtype=int)
    dp[0] = 0.0
    for i in range(1, n_u + 1):
        for g in [2, 3, 4, 1]:
            st = i - g
            if st < 0 or dp[st] < NEG * 0.5:
                continue
            if g == 1 and i != n_u:
                continue
            bnd = (A[st] - tau) if st > 0 else 0.0
            pen = {2: 0.02, 3: 0.0, 4: 0.06, 1: 0.25}[g]
            val = dp[st] + bnd - pen
            if val > dp[i]:
                dp[i] = val
                back[i] = st
    if back[n_u] == -1:
        return None
    groups = []
    cur = n_u
    while cur > 0:
        st = int(back[cur])
        groups.append(cur - st)
        cur = st
    groups.reverse()
    return "+".join(str(g) for g in groups) if len(groups) > 1 else None


def best_coherent_subwindow(csim_L: np.ndarray, L: int, a: int, b: int):
    win = min(b - a, max(3 * L, 6 * L))
    if b - a <= win:
        return a, b
    best_a, best_s = a, -1e9
    for st in range(a, b - win + 1, max(1, L // 2)):
        sc = query_lag_sim(csim_L, L, st, st + win)
        if sc > best_s:
            best_s, best_a = sc, st
    return best_a, best_a + win


def fold_profile(arr: np.ndarray, a: int, b: int, L: int) -> np.ndarray:
    if b - a < L:
        return np.zeros(L)
    idx = np.arange(a, b) % L
    cnt = np.bincount(idx, minlength=L) + EPS
    return np.bincount(idx, weights=arr[a:b], minlength=L) / cnt


def build_meter_tree(L, csim, X_norm, f_kick, f_snare, f_odf, f_hchg, f_loud, a, b):
    if L <= 0:
        return {"tree": format_meter(L), "sync": 0.0, "rest": 0.0, "r2_local": 0.0}

    sa, sb = best_coherent_subwindow(csim[L], L, a, b)
    r2_loc = local_loo_r2(X_norm, sa, sb, L)

    pk = fold_profile(f_kick, sa, sb, L)
    ps = fold_profile(f_snare, sa, sb, L)
    po = fold_profile(f_odf, sa, sb, L)
    ph = fold_profile(f_hchg, sa, sb, L)
    pl = fold_profile(f_loud, sa, sb, L)

    def n01(v: np.ndarray) -> np.ndarray:
        lo, hi = float(np.min(v)), float(np.max(v))
        return (v - lo) / (hi - lo + EPS)

    db_raw = 1.0 * n01(pk) + 1.2 * n01(ph) + 0.6 * n01(po) - 0.25 * n01(ps)
    rot = int(np.argmax(db_raw))
    pk, ps, po, ph, pl = [np.roll(v, -rot) for v in (pk, ps, po, ph, pl)]
    acc = 0.9 * n01(pk) + 0.8 * n01(ph) + 0.8 * n01(po) + 0.4 * n01(ps)

    sync = 0.0
    if L % 2 == 0:
        even_e = float(np.mean(po[0::2] + pk[0::2]))
        odd_e = float(np.mean(po[1::2] + pk[1::2]))
        sync = odd_e / (even_e + odd_e + EPS)
    rest = float(np.mean(pl < 0.35 * (float(np.max(pl)) + EPS)))

    root_name = format_meter(L)
    tree_str = root_name

    if L == 8:
        tres = (acc[3] + acc[6]) / 2.0
        reg = (acc[2] + acc[4]) / 2.0
        if sync >= 0.42 and tres > reg + 0.10:
            tree_str = "4/4[套拍 3+3+2]"
        elif sync >= 0.46:
            tree_str = "4/4[强切分]"
    elif L <= 14:
        if L % 2 == 1:
            grp = decompose_small_unit(acc)
            if grp:
                tree_str = f"{root_name}[{grp}]"
        elif L >= 10:
            if sync >= 0.47:
                grp = decompose_small_unit(acc)
                if grp:
                    tree_str = f"{root_name}({L}/8:{grp})"
            else:
                grp = decompose_small_unit(acc[0::2])
                if grp:
                    tree_str = f"{root_name}[{grp}]"
    else:
        db_sub = 1.0 * n01(pk) + 1.2 * n01(ph) + 0.5 * n01(po) - 0.15 * n01(ps)
        tau = float(np.mean(db_sub[1:])) + 0.15 * float(np.std(db_sub[1:]))
        SUB_G = [5, 6, 7, 8, 9, 10, 12, 14]
        NEG = -1e9
        SG = len(SUB_G)
        dp = np.full((L + 1, SG), NEG)
        back_p = np.full((L + 1, SG), -1, dtype=int)
        back_g = np.full((L + 1, SG), -1, dtype=int)
        for gi, g in enumerate(SUB_G):
            if g <= L:
                dp[g, gi] = 0.0
                back_p[g, gi] = 0
                back_g[g, gi] = -1
        for i in range(1, L + 1):
            for gi, g in enumerate(SUB_G):
                st = i - g
                if st <= 0:
                    continue
                bnd = db_sub[st] - tau
                pen = 0.05 if (L % 2 == 0 and g % 2 == 1) else 0.0
                for pgi in range(SG):
                    if dp[st, pgi] < NEG * 0.5:
                        continue
                    repeat_bonus = 0.18 if pgi == gi else 0.0
                    val = dp[st, pgi] + bnd + repeat_bonus - pen
                    if val > dp[i, gi]:
                        dp[i, gi] = val
                        back_p[i, gi] = st
                        back_g[i, gi] = pgi
        best_gi = int(np.argmax(dp[L]))
        if dp[L, best_gi] > NEG * 0.5:
            subs = []
            cur_i, cur_g = L, best_gi
            while cur_i > 0:
                st = int(back_p[cur_i, cur_g])
                subs.append(cur_i - st)
                cur_g = int(back_g[cur_i, cur_g])
                cur_i = st
            subs.reverse()
            if len(subs) >= 2:
                if all(s % 2 == 0 for s in subs):
                    sub_str = "+".join(str(s // 2) for s in subs)
                else:
                    sub_str = "+".join(format_meter(s) for s in subs)
                tree_str = f"{root_name}[{sub_str}]"

    return {
        "tree": tree_str,
        "sync": round(sync, 2),
        "rest": round(rest, 2),
        "r2_local": round(r2_loc, 2),
    }


def detect_subdivision_and_polyrhythm(
    acfs: np.ndarray, centers: np.ndarray, periods_w: np.ndarray, t0: float, t1: float
) -> tuple[str, str]:
    """
    Compare duple (p/2) vs. triple (p/3, 2p/3) subdivision energy (Gouyon & Herrera 2003)
    and flag concurrent cross-rhythms (2:3, 5:6).
    """
    sel = np.where((centers >= t0) & (centers < t1))[0]
    if len(sel) < 2:
        return "duple", ""
    mean_acf = np.mean(acfs[sel], axis=0)
    p = float(np.median(periods_w[sel]))

    def peak_at(lag: float) -> float:
        l = int(round(lag))
        if l < 3 or l + 2 >= len(mean_acf):
            return 0.0
        return float(np.max(mean_acf[l - 2 : l + 3]))

    p1 = peak_at(p)
    sub2 = peak_at(p * 0.5)
    p_13 = peak_at(p / 3.0)
    p_23 = peak_at(p * 2.0 / 3.0)
    sub3 = 0.5 * (p_13 + p_23)
    subdivision = "triple" if (sub3 > 0.22 and sub3 > 1.25 * max(sub2, 0.05)) else "duple"

    p_43 = peak_at(p * 4.0 / 3.0)
    p_56 = peak_at(p * 5.0 / 6.0)
    p_65 = peak_at(p * 6.0 / 5.0)
    hints = []
    if p1 > 0.15 and max(p_23, p_43) > 0.78 * p1 and max(p_23, p_43) > 0.25 and subdivision == "duple":
        hints.append("2:3")
    if p1 > 0.15 and max(p_56, p_65) > 0.78 * p1 and max(p_56, p_65) > 0.25:
        hints.append("5:6")
    return subdivision, ",".join(hints)


def segment_three_state_dp(
    csim,
    csim_r,
    X_norm,
    is_pulsed,
    grid_t,
    f_kick,
    f_snare,
    f_odf,
    f_hchg,
    f_loud,
    acfs,
    centers,
    periods_w,
    duration,
    switch_penalty: float = 3.6,
    shifting_baseline: float = 0.13,
):
    T = len(grid_t)
    step = 2 if T <= 1500 else 4
    cuts = np.r_[0:T:step, T]
    edges = np.r_[0.0, grid_t[1:], duration]
    M = len(cuts)
    max_span_cuts = max(55, int(200 // step))
    min_cuts = min(M - 1, max(2, 10 // step))

    cp = np.concatenate([[0.0], np.cumsum(is_pulsed)])
    ALL_MODELS = [0, -1] + CAND_L
    K = len(ALL_MODELS)

    priors = np.zeros(K)
    for idx, L in enumerate(ALL_MODELS):
        if L > 6:
            priors[idx] = 0.010 * math.log2(L / 6.0)

    NEG = -1e18
    dp = np.full((M, K), NEG)
    dp[0, :] = 0.0
    back_j = np.full((M, K), -1, dtype=int)
    back_k = np.full((M, K), -1, dtype=int)

    best_any_val = np.full(M, NEG)
    best_any_k = np.zeros(M, dtype=int)
    best_any_val[0] = 0.0

    for j in range(1, M):
        b = int(cuts[j])
        i_lo = max(0, j - max_span_cuts)
        i_hi = j - min_cuts
        if i_hi < 0:
            continue
        i_idx = np.arange(i_lo, i_hi + 1)
        a_arr = cuts[i_idx]
        n_arr = (b - a_arr).astype(np.float64)
        p_cnt = cp[b] - cp[a_arr]
        u_cnt = n_arr - p_cnt
        p_frac = p_cnt / np.maximum(n_arr, 1.0)
        prev_any = best_any_val[i_idx]
        prev_any_k = best_any_k[i_idx]

        # State 0: FREE (strictly unpulsed / ambient / silence)
        sc_free = 0.22 * u_cnt - 0.45 * p_cnt
        c_same = dp[i_idx, 0] + sc_free
        c_sw = prev_any - switch_penalty + sc_free
        use_same = c_same >= c_sw
        c_best = np.where(use_same, c_same, c_sw)
        bp = int(np.argmax(c_best))
        if c_best[bp] > dp[j, 0]:
            dp[j, 0] = float(c_best[bp])
            back_j[j, 0] = int(i_idx[bp])
            back_k[j, 0] = 0 if use_same[bp] else int(prev_any_k[bp])

        # State 1: SHIFTING (pulsed, rapid bar-by-bar meter shifts)
        sc_sh = shifting_baseline * p_cnt - 0.30 * u_cnt
        c_same = dp[i_idx, 1] + sc_sh
        c_sw = prev_any - switch_penalty + sc_sh
        use_same = c_same >= c_sw
        c_best = np.where(use_same, c_same, c_sw)
        bp = int(np.argmax(c_best))
        if c_best[bp] > dp[j, 1]:
            dp[j, 1] = float(c_best[bp])
            back_j[j, 1] = int(i_idx[bp])
            back_k[j, 1] = 1 if use_same[bp] else int(prev_any_k[bp])

        # States 2..K-1: Periodic meter L
        for k in range(2, K):
            L = ALL_MODELS[k]
            valid = (n_arr >= 2 * L) & (p_frac >= 0.55)
            if not np.any(valid):
                continue
            cs = csim[L]
            a_plus = np.minimum(a_arr + L, T)
            sim_arr = (cs[b] - cs[a_plus]) / np.maximum(n_arr - L, 1.0)
            ok = valid & (sim_arr > 0.10)
            if not np.any(ok):
                continue
            sc_L = p_cnt * (sim_arr - priors[k]) - 0.25 * u_cnt
            c_same = dp[i_idx, k] + sc_L
            c_sw = prev_any - switch_penalty + sc_L
            use_same = c_same >= c_sw
            c_best = np.where(ok, np.where(use_same, c_same, c_sw), NEG)
            bp = int(np.argmax(c_best))
            if c_best[bp] > dp[j, k]:
                dp[j, k] = float(c_best[bp])
                back_j[j, k] = int(i_idx[bp])
                back_k[j, k] = k if use_same[bp] else int(prev_any_k[bp])

        best_any_k[j] = int(np.argmax(dp[j]))
        best_any_val[j] = float(dp[j, best_any_k[j]])

    cur_j = M - 1
    cur_k = int(np.argmax(dp[cur_j]))
    merged = []
    while cur_j > 0 and back_j[cur_j, cur_k] >= 0:
        pj = int(back_j[cur_j, cur_k])
        pk = int(back_k[cur_j, cur_k])
        a, b = int(cuts[pj]), int(cuts[cur_j])
        L = ALL_MODELS[cur_k]
        fund_L = reduce_fundamental_lag(L, csim, csim_r, a, b)
        if merged and merged[-1]["fund_L"] == fund_L:
            merged[-1]["a"] = a
            merged[-1]["cycles"].add(L)
        else:
            merged.append({"a": a, "b": b, "fund_L": fund_L, "cycles": {L}})
        cur_j, cur_k = pj, pk
    merged.reverse()

    # Split merged segments across major abrupt tempo steps (> 10% jump between steady plateaus)
    # so e.g. 5/4@120 -> 5/4@160 appears as two distinct meter+tempo segments rather than a fake ramp.
    bpms_w = 60.0 * FPS / periods_w
    tempo_step_times: list[float] = []
    for idx_w in range(2, len(bpms_w)):
        jump = abs(bpms_w[idx_w] - bpms_w[idx_w - 2]) / (bpms_w[idx_w - 2] + EPS)
        if jump > 0.10:
            t_jump = float(centers[idx_w])
            if not tempo_step_times or (t_jump - tempo_step_times[-1]) > 3.0:
                tempo_step_times.append(t_jump)

    split_merged = []
    for m in merged:
        a, b = m["a"], m["b"]
        # Both sides of a tempo cut must still support a lag comparison.
        min_steps = max(4, 2 * m["fund_L"])
        for tj in tempo_step_times:
            if m["fund_L"] != 0 and edges[a] + 3.0 < tj < edges[b] - 3.0:
                cut = int(np.searchsorted(grid_t, tj))
                if min_steps <= cut - a and min_steps <= b - cut:
                    split_merged.append((a, cut, m))
                    a = cut
        split_merged.append((a, b, m))

    final_segs = []
    for a, b, m in split_merged:
        fund_L = m["fund_L"]
        t0, t1 = float(edges[a]), float(edges[b])
        # Compare only cycles supported by this exact interval. Prefer the
        # shorter cycle on a tie and derive the phrase from the same choice.
        cycle, sim = 0, 0.0
        if fund_L > 0:
            cycle = fund_L
            sim = query_lag_sim(csim[fund_L], fund_L, a, b)
            for L in sorted(m["cycles"] - {fund_L}):
                candidate = query_lag_sim(csim[L], L, a, b)
                if candidate > sim:
                    cycle, sim = L, candidate

        # Compute unbiased BPM from total span (avoids ±3 BPM integer-frame quantization bias)
        seg_dt = np.diff(grid_t[a:b]) if fund_L != 0 else []
        loc_bpm = float(60.0 * len(seg_dt) / (2.0 * np.sum(seg_dt) + EPS)) if len(seg_dt) >= 2 else 0.0
        b_start, b_end, tempo_kind = loc_bpm, loc_bpm, "steady"
        if len(seg_dt) >= 12:
            q_len = max(4, len(seg_dt) // 4)
            b_start = float(60.0 * q_len / (2.0 * np.sum(seg_dt[:q_len]) + EPS))
            b_end = float(60.0 * q_len / (2.0 * np.sum(seg_dt[-q_len:]) + EPS))
            rel = (b_end - b_start) / (b_start + EPS)
            if abs(rel) > 0.06:
                # Distinguish abrupt step change inside segment vs gradual ramp
                w_mask = (centers >= t0) & (centers < t1)
                wb = bpms_w[w_mask]
                max_step = float(np.max(np.abs(np.diff(wb)))) if len(wb) >= 2 else 0.0
                if max_step > 0.55 * abs(b_end - b_start) and abs(b_end - b_start) > 8.0:
                    tempo_kind = "step_change"
                elif rel > 0.06:
                    tempo_kind = "accelerando"
                else:
                    tempo_kind = "ritardando"

        state = "meter" if fund_L > 0 else ("shifting" if fund_L == -1 else "free")
        tree_info = build_meter_tree(fund_L, csim, X_norm, f_kick, f_snare, f_odf, f_hchg, f_loud, a, b)
        if fund_L != 0:
            subdiv, poly_hint = detect_subdivision_and_polyrhythm(acfs, centers, periods_w, t0, t1)
        else:
            subdiv, poly_hint = "", ""

        final_segs.append({
            "t0": round(t0, 2),
            "t1": round(t1, 2),
            "state": state,
            "meter": format_meter(fund_L),
            "subdivision": subdiv,
            "cycle_eighths": cycle,
            "fundamental_eighths": fund_L if fund_L > 0 else 0,
            "phrase": f"{cycle // fund_L}bar" if cycle > fund_L > 0 else "",
            "tree": tree_info["tree"],
            "bpm_start": round(b_start, 1),
            "bpm_end": round(b_end, 1),
            "bpm_median": round(loc_bpm, 1),
            "tempo_kind": tempo_kind if state != "free" else "unpulsed",
            "sim": round(sim, 3),
            "r2_local": tree_info["r2_local"],
            "syncopation": tree_info["sync"],
            "rest_ratio": tree_info["rest"],
            "polyrhythm": poly_hint,
        })
    return final_segs


def analyze_file(
    path: str,
    switch_penalty: float = 3.6,
    shifting_baseline: float = 0.13,
    include_tempo_curve: bool = False,
) -> dict[str, Any]:
    t_start = time.time()
    x = decode_audio(path)
    dur = len(x) / SR

    S = stft(x, N, HOP)
    # Filter each time or frequency trace using SciPy's 1-D median kernel.
    Hm = np.apply_along_axis(median_filter, 0, S, size=17, mode="reflect")
    Pm = np.apply_along_axis(median_filter, 1, S, size=17, mode="reflect")
    Hm *= Hm
    Pm *= Pm
    mask = Hm / (Hm + Pm + EPS32)
    del Hm, Pm
    LP = np.log1p(1000.0 * S * (1.0 - mask))
    del mask
    kick = scale01(gaussian_filter1d(superflux(LP, 30, 160, 2), 1.0))
    snare = scale01(gaussian_filter1d(superflux(LP, 160, 4000, 2), 1.0))
    hat = scale01(gaussian_filter1d(superflux(LP, 5000, 11000, 2), 1.0))
    del LP

    L_spec = np.log1p(1000.0 * S)
    del S
    s = np.zeros(len(kick))
    for lo, hi in [(30, 160), (160, 4000), (5000, 11000)]:
        b = superflux(L_spec, lo, hi, 2)
        loc = uniform_filter1d(b, int(3.0 * FPS))
        s += b / np.maximum(loc, 0.1 * np.mean(b) + EPS)
    odf = np.sqrt(s)
    odf = odf / (np.std(odf) + EPS)
    flux = np.zeros(L_spec.shape[0])
    flux[2:] = np.sum(np.maximum(L_spec[2:] - L_spec[:-2], 0.0), axis=1)
    del L_spec

    C = stft(x, CN, CHOP)
    freqs = np.arange(C.shape[1]) * SR / CN
    chroma = np.zeros((C.shape[0], 12), dtype=np.float64)
    for b, hz in enumerate(freqs):
        if 80 <= hz <= 5000:
            pc = int(round(12.0 * math.log2(hz / 440.0) + 69.0)) % 12
            chroma[:, pc] += np.log1p(100.0 * (C[:, b] ** 2))
    chroma /= (np.linalg.norm(chroma, axis=1, keepdims=True) + EPS)
    power = np.sum(C * C, axis=1)
    del C
    loud = 10.0 * np.log10(power + 1e-10)
    top = np.percentile(loud, 99.0)
    fl = max(np.percentile(loud, 5.0), top - 40.0)
    loud01 = np.clip((loud - fl) / (top - fl + EPS), 0.0, 1.0)
    ctimes = np.arange(len(chroma)) / CFPS

    centers, periods_w, clarity_w, acfs = compute_tempo_path(odf, flux)
    tempo_segs = extract_tempo_segments(centers, periods_w, clarity_w, dur)

    periods_f = np.interp(np.arange(len(odf)) / FPS, centers, periods_w)
    clarity_f = np.interp(np.arange(len(odf)) / FPS, centers, clarity_w)

    e8_grid_idx = dp_grid(odf, periods_f / 2.0, tightness=200.0)
    grid_t = e8_grid_idx / FPS
    T = len(grid_t)

    gi = np.clip(e8_grid_idx, 1, max(1, len(odf) - 2))
    f_kick = np.array([np.max(kick[i - 1 : i + 2]) for i in gi])
    f_snare = np.array([np.max(snare[i - 1 : i + 2]) for i in gi])
    f_hat = np.array([np.max(hat[i - 1 : i + 2]) for i in gi])
    f_odf = np.array([np.max(odf[i - 1 : i + 2]) for i in gi])
    ci = np.clip(np.searchsorted(ctimes, grid_t), 0, len(chroma) - 1)
    f_ch = chroma[ci]
    f_loud = loud01[ci]
    f_clarity = clarity_f[e8_grid_idx]

    f_hchg = np.zeros(T)
    for i in range(2, T - 2):
        p_c = np.mean(f_ch[i - 2 : i], axis=0)
        n_c = np.mean(f_ch[i : i + 2], axis=0)
        p_c /= (np.linalg.norm(p_c) + EPS)
        n_c /= (np.linalg.norm(n_c) + EPS)
        f_hchg[i] = 1.0 - float(np.dot(p_c, n_c))

    X_norm = np.column_stack([
        local_zscore(f_kick, 24),
        local_zscore(f_snare, 24),
        local_zscore(f_odf, 24),
        local_zscore(f_hat, 24),
        local_zscore(f_hchg, 24),
    ])

    is_pulsed = ((f_loud >= 0.12) & (f_clarity >= 0.17)).astype(np.float64)
    csim, csim_r = compute_lag_similarity_prefixes(X_norm, f_ch, is_pulsed)
    segs = segment_three_state_dp(
        csim, csim_r, X_norm, is_pulsed, grid_t, f_kick, f_snare, f_odf, f_hchg, f_loud,
        acfs, centers, periods_w, dur,
        switch_penalty=switch_penalty,
        shifting_baseline=shifting_baseline,
    )

    met_dur = sum(s["t1"] - s["t0"] for s in segs if s["state"] == "meter")
    sh_dur = sum(s["t1"] - s["t0"] for s in segs if s["state"] == "shifting")
    fr_dur = sum(s["t1"] - s["t0"] for s in segs if s["state"] == "free")
    tot = max(EPS, round(dur, 2))
    meters_found = sorted({s["meter"] for s in segs if s["state"] == "meter"})

    pulsed_regions = [r for r in tempo_segs if r["kind"] != "unpulsed"]
    bpms_w = np.where(clarity_w >= 0.17, 60.0 * FPS / periods_w, 0.0)
    pulsed_bpms = bpms_w[bpms_w > 0] if pulsed_regions else np.array([0.0])
    has_tempo_change = any(r["kind"] in ("accelerando", "ritardando") for r in pulsed_regions) or (
        len(pulsed_regions) > 1
        and (
            max(r["bpm_median"] for r in pulsed_regions)
            / max(EPS, min(r["bpm_median"] for r in pulsed_regions))
            > 1.07
        )
    )

    result: dict[str, Any] = {
        "file": os.path.basename(path),
        "path": os.path.abspath(path),
        "duration": round(dur, 2),
        "elapsed_sec": round(time.time() - t_start, 2),
        "tempo": {
            "median_bpm": round(float(np.median(pulsed_bpms)), 1),
            "min_bpm": round(float(np.min(pulsed_bpms)), 1),
            "max_bpm": round(float(np.max(pulsed_bpms)), 1),
            "has_tempo_change": has_tempo_change,
            "regions": tempo_segs,
        },
        "summary": {
            "steady_meter_pct": round(met_dur / tot * 100.0, 1),
            "shifting_pct": round(sh_dur / tot * 100.0, 1),
            "free_pct": round(fr_dur / tot * 100.0, 1),
            "pulsed_pct": round((met_dur + sh_dur) / tot * 100.0, 1),
            "meters_found": meters_found,
        },
        "segments": segs,
    }
    if include_tempo_curve:
        result["tempo"]["curve"] = [
            {"t": round(float(t), 2), "bpm": round(float(b), 1), "clarity": round(float(c), 2)}
            for t, b, c in zip(centers, bpms_w, clarity_w)
        ]
    return result


def natural_key(path: str):
    base = os.path.basename(path)
    m = re.match(r"^(\d+)\s*", base)
    return (int(m.group(1)) if m else 999999, base.lower())


def collect_inputs(inputs: list[str]) -> list[str]:
    files: list[str] = []
    for inp in inputs:
        p = Path(inp)
        if p.is_file():
            files.append(str(p))
        elif p.is_dir():
            found = [
                str(child)
                for child in p.iterdir()
                if child.is_file() and child.suffix.lower() in AUDIO_EXTS
            ]
            files.extend(sorted(found, key=natural_key))
        else:
            raise FileNotFoundError(f"Input not found: {inp}")
    return files


def _worker(args):
    path, switch_penalty, shifting_baseline, include_tempo_curve = args
    res = analyze_file(
        path,
        switch_penalty=switch_penalty,
        shifting_baseline=shifting_baseline,
        include_tempo_curve=include_tempo_curve,
    )
    sys.stderr.write(
        f"Done {res['file']} ({res['duration']:.0f}s, {res['elapsed_sec']:.1f}s) | "
        f"bpm={res['tempo']['median_bpm']} | pulsed={res['summary']['pulsed_pct']}% | "
        f"meters={res['summary']['meters_found']}\n"
    )
    sys.stderr.flush()
    return res


def main() -> None:
    ap = argparse.ArgumentParser(
        description="Analyze audio files for variable tempo, three-state rhythm, and meter trees (JSON output)."
    )
    ap.add_argument("inputs", nargs="+", help="Audio file(s) or directory(ies) to analyze")
    ap.add_argument("-o", "--output", help="Write JSON output to this file (default: stdout)")
    ap.add_argument("-w", "--workers", type=int, default=min(4, os.cpu_count() or 1), help="Parallel workers")
    ap.add_argument("--switch-penalty", type=float, default=3.6, help="DP penalty per meter/state switch")
    ap.add_argument("--shifting-baseline", type=float, default=0.13, help="Min Lag-L sim to beat SHIFTING state")
    ap.add_argument("--include-tempo-curve", action="store_true", help="Include 0.5s tempo+clarity curve in JSON")
    ap.add_argument("--compact", action="store_true", help="Output compact single-line JSON")
    args = ap.parse_args()

    files = collect_inputs(args.inputs)
    if not files:
        sys.stderr.write("No audio files found.\n")
        sys.exit(1)

    tasks = [(f, args.switch_penalty, args.shifting_baseline, args.include_tempo_curve) for f in files]
    if len(tasks) == 1 or args.workers <= 1:
        results = [_worker(t) for t in tasks]
    else:
        with concurrent.futures.ProcessPoolExecutor(max_workers=args.workers) as ex:
            results = list(ex.map(_worker, tasks))

    payload: Any = results[0] if (len(args.inputs) == 1 and Path(args.inputs[0]).is_file()) else results
    text = json.dumps(payload, ensure_ascii=False, indent=None if args.compact else 2) + "\n"
    if args.output:
        Path(args.output).write_text(text, encoding="utf-8")
    else:
        sys.stdout.write(text)


if __name__ == "__main__":
    main()
