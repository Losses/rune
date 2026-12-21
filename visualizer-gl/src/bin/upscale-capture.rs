//! Headless dataset capture binary for training and evaluating Rune visualizer
//! neural upscalers.
//!
//! Generates deterministic, shader-feature-targeted synthetic audio excitations
//! across six acoustic regimes, steps the real `visualizer::Engine` and
//! `visualizer::BeatTracker`, and renders paired `(LR, HR)` clean
//! pre-stylization frames via `GlVisualizerRenderer`.
//!
//! Outputs a framework-agnostic binary dataset in `--out`:
//! - `manifest.json`: metadata, audio feature schema, and per-frame records
//! - `lr.bin`: tightly-packed `RGB8` low-resolution frames (bottom-to-top rows, OpenGL `glReadPixels` order)
//! - `hr.bin`: tightly-packed `RGB8` high-resolution frames (bottom-to-top rows, OpenGL `glReadPixels` order)
//! - `audio.f32`: little-endian `f32` audio feature matrix `[frame_count, F]`

use std::f32::consts::TAU;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use glow::{HasContext, PixelPackData};
use serde::Serialize;
use visualizer::{BeatTracker, DeviceTier, Engine, FrameSnapshot};
use visualizer_gl::fbo::{RenderTarget, TextureSampling};
use visualizer_gl::renderer::{GlVisualizerRenderer, TierRenderProfile};
use visualizer_gl::scenes::ActiveScene;
use visualizer_gl::upscale::{
    UpscaleAlgorithm, UpscalerPipeline, default_policy_for_scene, halfres_policy_for_scene,
};

const SAMPLE_RATE: u32 = 48_000;
const DT_PAIR: f64 = 1.0 / 30.0;
const SAMPLES_PER_STEP: usize = (SAMPLE_RATE as usize) / 30;
const SCHEMA_VERSION: u32 = 1;

const AUDIO_FEATURE_NAMES: &[&str] = &[
    "energy",
    "bass",
    "mids",
    "treble",
    "band_low",
    "band_mid",
    "band_high",
    "beat",
    "beat_confidence",
    "bpm",
    "hit",
    "impact",
    "drive",
    "intensity",
    "loudness",
    "brightness",
    "percussive",
    "pulse",
    "fft_band0",
    "fft_band1",
    "fft_band2",
    "fft_band3",
    "fft_band4",
    "fft_band5",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AudioRegime {
    Silence,
    SubBassDrone,
    TransientKicks,
    SpectralSweep,
    MidHighShimmer,
    FullSaturation,
}

impl AudioRegime {
    const ALL: &'static [Self] = &[
        Self::Silence,
        Self::SubBassDrone,
        Self::TransientKicks,
        Self::SpectralSweep,
        Self::MidHighShimmer,
        Self::FullSaturation,
    ];

    const fn as_str(self) -> &'static str {
        match self {
            Self::Silence => "silence",
            Self::SubBassDrone => "sub_bass_drone",
            Self::TransientKicks => "transient_kicks",
            Self::SpectralSweep => "spectral_sweep",
            Self::MidHighShimmer => "mid_high_shimmer",
            Self::FullSaturation => "full_saturation",
        }
    }
}

/// Deterministic SplitMix64 PRNG for reproducible audio excitation and jumps.
struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self {
            state: seed.wrapping_add(0x9E37_79B9_7F4A_7C15),
        }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform float in `[-1.0, 1.0)`.
    fn next_bipolar(&mut self) -> f32 {
        let unit = ((self.next_u64() >> 40) as f32) / ((1u32 << 24) as f32);
        unit * 2.0 - 1.0
    }

    /// Uniform integer in `[lo, hi]`.
    fn range_usize(&mut self, lo: usize, hi: usize) -> usize {
        if hi <= lo {
            return lo;
        }
        lo + (self.next_u64() as usize) % (hi - lo + 1)
    }
}

struct CaptureConfig {
    scene: ActiveScene,
    out_dir: PathBuf,
    pairs: usize,
    lr_size: (u32, u32),
    hr_size: (u32, u32),
    lr_tier: DeviceTier,
    hr_tier: DeviceTier,
    seed: u64,
    dump_baselines: bool,
    render_compare: bool,
}

fn parse_size(raw: &str, flag: &str) -> Result<(u32, u32)> {
    let (w_s, h_s) = raw
        .split_once('x')
        .or_else(|| raw.split_once('X'))
        .with_context(|| format!("{flag} expects WxH (e.g. 512x384), got '{raw}'"))?;
    let w: u32 = w_s
        .parse()
        .with_context(|| format!("invalid width in {flag}: '{w_s}'"))?;
    let h: u32 = h_s
        .parse()
        .with_context(|| format!("invalid height in {flag}: '{h_s}'"))?;
    if w < 16 || h < 16 {
        bail!("{flag} dimensions must be at least 16x16, got {w}x{h}");
    }
    Ok((w, h))
}

fn parse_tier(raw: &str, flag: &str) -> Result<DeviceTier> {
    let val: u32 = raw
        .parse()
        .with_context(|| format!("{flag} expects 0..3, got '{raw}'"))?;
    match val {
        0 => Ok(DeviceTier::T0),
        1 => Ok(DeviceTier::T1),
        2 => Ok(DeviceTier::T2),
        3 => Ok(DeviceTier::T3),
        _ => bail!("{flag} must be in 0..=3, got {val}"),
    }
}

fn tier_index(tier: DeviceTier) -> u8 {
    match tier {
        DeviceTier::T0 => 0,
        DeviceTier::T1 => 1,
        DeviceTier::T2 => 2,
        DeviceTier::T3 => 3,
    }
}

fn print_usage() {
    println!(
        "Usage: upscale-capture [OPTIONS]\n\
         \n\
         Options:\n\
         \x20 --scene <slug>     Scene slug (default: armillary)\n\
         \x20 --out <dir>        Output directory (default: /tmp/upscale_capture_<slug>)\n\
         \x20 --pairs <N>        Number of consecutive frame pairs (default: 200)\n\
         \x20 --lr-size <WxH>    Low-res capture size (default: 512x384)\n\
         \x20 --hr-size <WxH>    High-res capture size (default: 1024x768)\n\
         \x20 --lr-tier <0..3>   Device tier for LR frames (default: 0)\n\
         \x20 --hr-tier <0..3>   Device tier for HR frames (default: 3)\n\
         \x20 --seed <u64>       Deterministic PRNG seed (default: 42)\n\
         \x20 --dump-baselines   Also write sgsr1.bin and anime4k.bin RGB8 frames\n\
         \x20 --render-compare   Render Before/After/Target raw RGB8 frames for all 9 scenes\n\
         \x20 -h, --help         Show this help text"
    );
}

fn parse_args() -> Result<Option<CaptureConfig>> {
    let mut scene = ActiveScene::Armillary;
    let mut out_dir: Option<PathBuf> = None;
    let mut pairs: usize = 200;
    let mut lr_size = (512u32, 384u32);
    let mut hr_size = (1024u32, 768u32);
    let mut lr_tier = DeviceTier::T0;
    let mut hr_tier = DeviceTier::T3;
    let mut seed: u64 = 42;
    let mut dump_baselines = false;
    let mut render_compare = false;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_usage();
                return Ok(None);
            }
            "--scene" => {
                let raw = args.next().context("--scene requires a scene slug")?;
                scene =
                    ActiveScene::parse(&raw).with_context(|| format!("Unknown scene '{raw}'"))?;
                if scene == ActiveScene::Validation {
                    bail!("Validation scene is not supported for dataset capture");
                }
            }
            "--out" => {
                let raw = args.next().context("--out requires a directory path")?;
                out_dir = Some(PathBuf::from(raw));
            }
            "--pairs" => {
                let raw = args.next().context("--pairs requires a positive integer")?;
                pairs = raw
                    .parse()
                    .with_context(|| format!("invalid --pairs value: '{raw}'"))?;
                if pairs == 0 {
                    bail!("--pairs must be >= 1");
                }
            }
            "--lr-size" => {
                let raw = args.next().context("--lr-size requires WxH")?;
                lr_size = parse_size(&raw, "--lr-size")?;
            }
            "--hr-size" => {
                let raw = args.next().context("--hr-size requires WxH")?;
                hr_size = parse_size(&raw, "--hr-size")?;
            }
            "--lr-tier" => {
                let raw = args.next().context("--lr-tier requires 0..3")?;
                lr_tier = parse_tier(&raw, "--lr-tier")?;
            }
            "--hr-tier" => {
                let raw = args.next().context("--hr-tier requires 0..3")?;
                hr_tier = parse_tier(&raw, "--hr-tier")?;
            }
            "--seed" => {
                let raw = args.next().context("--seed requires an integer")?;
                seed = raw
                    .parse()
                    .with_context(|| format!("invalid --seed value: '{raw}'"))?;
            }
            "--dump-baselines" => {
                dump_baselines = true;
            }
            "--render-compare" => {
                render_compare = true;
            }
            other => bail!("Unknown argument: {other}"),
        }
    }

    let out_dir =
        out_dir.unwrap_or_else(|| PathBuf::from(format!("/tmp/upscale_capture_{}", scene.slug())));

    Ok(Some(CaptureConfig {
        scene,
        out_dir,
        pairs,
        lr_size,
        hr_size,
        lr_tier,
        hr_tier,
        seed,
        dump_baselines,
        render_compare,
    }))
}

/// Deterministic stereo PCM synthesizer targeting distinct visualizer audio
/// feature regimes.
struct SyntheticAudioGen {
    sample_index: u64,
    sweep_phase: f64,
    rng: SplitMix64,
}

impl SyntheticAudioGen {
    fn new(seed: u64) -> Self {
        Self {
            sample_index: 0,
            sweep_phase: 0.0,
            rng: SplitMix64::new(seed ^ 0xA5A5_5A5A_1234_5678),
        }
    }

    fn fill_interleaved_stereo(&mut self, regime: AudioRegime, frames: usize, out: &mut Vec<f32>) {
        out.clear();
        out.reserve(frames * 2);
        let sr = SAMPLE_RATE as f64;

        for _ in 0..frames {
            let t = self.sample_index as f64 / sr;
            let tf = t as f32;
            let noise = self.rng.next_bipolar();

            let (l, r) = match regime {
                AudioRegime::Silence => {
                    let drift = 0.0004 * (tf * 36.0 * TAU).sin();
                    let n = 0.0002 * noise;
                    (drift + n, drift - n)
                }
                AudioRegime::SubBassDrone => {
                    let lfo = 0.72 + 0.28 * (tf * 0.45 * TAU).sin();
                    let sub = 0.62 * (tf * 55.0 * TAU).sin()
                        + 0.28 * (tf * 82.4 * TAU).sin()
                        + 0.14 * (tf * 110.0 * TAU).sin();
                    let stereo = 0.08 * (tf * 55.5 * TAU).cos();
                    ((sub + stereo) * lfo, (sub - stereo) * lfo)
                }
                AudioRegime::TransientKicks => {
                    // 128 BPM sharp kick impulses with pitch-drop body + click transient.
                    let beats_per_sec = 128.0 / 60.0;
                    let phase = (t * beats_per_sec).fract() as f32;
                    let beat_time = phase / beats_per_sec as f32;
                    let env = (-beat_time * 18.0).exp();
                    let pitch_sweep = 48.0 + 140.0 * (-beat_time * 32.0).exp();
                    let kick = 0.85 * env * (beat_time * pitch_sweep * TAU).sin();
                    let click = 0.35
                        * (-beat_time * 95.0).exp()
                        * ((beat_time * 2400.0 * TAU).sin() + 0.5 * noise);
                    let offbeat_phase = ((t * beats_per_sec) + 0.5).fract() as f32;
                    let off_t = offbeat_phase / beats_per_sec as f32;
                    let hat = 0.18 * (-off_t * 55.0).exp() * noise;
                    let v = kick + click + hat;
                    (v, v * 0.96 + 0.04 * hat)
                }
                AudioRegime::SpectralSweep => {
                    // Logarithmic frequency sweep from 45 Hz to 13 kHz over a 6-second cycle.
                    let cycle = (t / 6.0).fract();
                    let tri = if cycle < 0.5 {
                        cycle * 2.0
                    } else {
                        (1.0 - cycle) * 2.0
                    };
                    let freq = 45.0 * (13_000.0_f64 / 45.0).powf(tri);
                    self.sweep_phase = (self.sweep_phase + (TAU as f64) * freq / sr) % (TAU as f64);
                    let tone = 0.72 * (self.sweep_phase as f32).sin();
                    let harmonic = 0.22 * ((self.sweep_phase * 2.0) as f32).sin();
                    (tone + harmonic, tone - harmonic * 0.5)
                }
                AudioRegime::MidHighShimmer => {
                    let shimmer = 0.65 + 0.35 * (tf * 3.2 * TAU).sin();
                    let mid = 0.24 * (tf * 660.0 * TAU).sin()
                        + 0.20 * (tf * 1320.0 * TAU).sin()
                        + 0.18 * (tf * 2637.0 * TAU).sin();
                    let hi = 0.16 * (tf * 5274.0 * TAU).sin()
                        + 0.14 * (tf * 7902.0 * TAU).sin()
                        + 0.12 * (tf * 10_548.0 * TAU).sin()
                        + 0.08 * noise;
                    let l = (mid + hi) * shimmer;
                    let r = (mid * 0.9 + hi * (0.7 + 0.3 * (tf * 2.1 * TAU).cos())) * shimmer;
                    (l, r)
                }
                AudioRegime::FullSaturation => {
                    let beats_per_sec = 136.0 / 60.0;
                    let phase = (t * beats_per_sec).fract() as f32;
                    let beat_time = phase / beats_per_sec as f32;
                    let kick = 0.55
                        * (-beat_time * 14.0).exp()
                        * (beat_time * (52.0 + 110.0 * (-beat_time * 28.0).exp()) * TAU).sin();
                    let bass = 0.30 * (tf * 65.4 * TAU).sin() + 0.20 * (tf * 130.8 * TAU).sin();
                    let mids = 0.22 * (tf * 523.25 * TAU).sin()
                        + 0.18 * (tf * 1046.5 * TAU).sin()
                        + 0.14 * (tf * 2093.0 * TAU).sin();
                    let highs = 0.16 * (tf * 6272.0 * TAU).sin()
                        + 0.12 * (tf * 9800.0 * TAU).sin()
                        + 0.14 * noise;
                    let l = (kick + bass + mids + highs).clamp(-1.0, 1.0);
                    let r = (kick + bass * 0.95 + mids * 1.05 - highs * 0.85).clamp(-1.0, 1.0);
                    (l, r)
                }
            };

            out.push(l.clamp(-1.0, 1.0));
            out.push(r.clamp(-1.0, 1.0));
            self.sample_index += 1;
        }
    }
}

/// Remove screen-space stylization (chromatic aberration, film grain, lens
/// flare, light leak, and scene transitions) so captured LR/HR pairs reflect
/// clean pre-stylization rendering.
fn sanitize_snapshot_for_capture(snapshot: &mut FrameSnapshot) {
    snapshot.transition = None;
    if snapshot.post.len() > 4 {
        snapshot.post[4] = 0.0;
    }
    if snapshot.post.len() > 6 {
        snapshot.post[6] = 0.0;
    }
    if snapshot.post.len() > 9 {
        snapshot.post[9] = 0.0;
    }
    if snapshot.post.len() > 12 {
        snapshot.post[12] = 0.0;
    }
}

fn mean_slice(slice: &[f32]) -> f32 {
    if slice.is_empty() {
        return 0.0;
    }
    slice.iter().copied().sum::<f32>() / slice.len() as f32
}

fn extract_audio_features(snapshot: &FrameSnapshot) -> Vec<f32> {
    let m = &snapshot.music;
    let spec = &snapshot.spectrum;
    let band = |start: usize, end: usize| -> f32 {
        if start >= spec.len() {
            return 0.0;
        }
        let hi = end.min(spec.len());
        mean_slice(&spec[start..hi])
    };
    vec![
        m.energy,
        m.bass,
        m.mids,
        m.treble,
        m.band_low,
        m.band_mid,
        m.band_high,
        m.beat,
        m.beat_confidence,
        m.bpm,
        m.hit,
        m.impact,
        m.drive,
        m.intensity,
        m.loudness,
        m.brightness,
        m.percussive,
        m.pulse,
        band(0, 8),
        band(8, 16),
        band(16, 24),
        band(24, 32),
        band(32, 48),
        band(48, 64),
    ]
}

unsafe fn readback_rgb8(
    gl: &glow::Context,
    fbo: glow::Framebuffer,
    size: (u32, u32),
    rgba_scratch: &mut Vec<u8>,
    rgb_out: &mut Vec<u8>,
) {
    let pixels = (size.0 as usize) * (size.1 as usize);
    rgba_scratch.resize(pixels * 4, 0);
    unsafe {
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
        gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
        gl.read_pixels(
            0,
            0,
            size.0 as i32,
            size.1 as i32,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            PixelPackData::Slice(Some(rgba_scratch.as_mut_slice())),
        );
    }
    rgb_out.clear();
    rgb_out.reserve(pixels * 3);
    for px in rgba_scratch.as_chunks::<4>().0 {
        rgb_out.push(px[0]);
        rgb_out.push(px[1]);
        rgb_out.push(px[2]);
    }
}

#[derive(Default)]
struct LumaAccumulator {
    count: u64,
    sum: f64,
    sum_sq: f64,
    min: f32,
    max: f32,
    non_black: u64,
}

impl LumaAccumulator {
    fn new() -> Self {
        Self {
            count: 0,
            sum: 0.0,
            sum_sq: 0.0,
            min: f32::INFINITY,
            max: f32::NEG_INFINITY,
            non_black: 0,
        }
    }

    fn update(&mut self, rgb: &[u8]) {
        for px in rgb.as_chunks::<3>().0 {
            let r = px[0] as f32 / 255.0;
            let g = px[1] as f32 / 255.0;
            let b = px[2] as f32 / 255.0;
            let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            self.count += 1;
            self.sum += luma as f64;
            self.sum_sq += (luma as f64) * (luma as f64);
            if luma < self.min {
                self.min = luma;
            }
            if luma > self.max {
                self.max = luma;
            }
            if px[0] > 2 || px[1] > 2 || px[2] > 2 {
                self.non_black += 1;
            }
        }
    }

    fn summary(&self) -> (f64, f64, f32, f32, f64) {
        if self.count == 0 {
            return (0.0, 0.0, 0.0, 0.0, 0.0);
        }
        let n = self.count as f64;
        let mean = self.sum / n;
        let var = (self.sum_sq / n - mean * mean).max(0.0);
        let non_black_pct = (self.non_black as f64 / n) * 100.0;
        (mean, var.sqrt(), self.min, self.max, non_black_pct)
    }
}

/// Compute bilinear-upscaled MSE between `lr_rgb` (`lr_size`) and `hr_rgb`
/// (`hr_size`) in `[0, 1]` RGB space.
fn bilinear_upscale_mse(
    lr_rgb: &[u8],
    lr_size: (u32, u32),
    hr_rgb: &[u8],
    hr_size: (u32, u32),
) -> f64 {
    let (lw, lh) = (lr_size.0 as usize, lr_size.1 as usize);
    let (hw, hh) = (hr_size.0 as usize, hr_size.1 as usize);
    let mut sum_sq = 0.0f64;

    for hy in 0..hh {
        let src_y = ((hy as f64 + 0.5) * (lh as f64 / hh as f64) - 0.5).clamp(0.0, (lh - 1) as f64);
        let y0 = src_y.floor() as usize;
        let y1 = (y0 + 1).min(lh - 1);
        let fy = src_y - y0 as f64;

        for hx in 0..hw {
            let src_x =
                ((hx as f64 + 0.5) * (lw as f64 / hw as f64) - 0.5).clamp(0.0, (lw - 1) as f64);
            let x0 = src_x.floor() as usize;
            let x1 = (x0 + 1).min(lw - 1);
            let fx = src_x - x0 as f64;

            let i00 = (y0 * lw + x0) * 3;
            let i10 = (y0 * lw + x1) * 3;
            let i01 = (y1 * lw + x0) * 3;
            let i11 = (y1 * lw + x1) * 3;
            let ih = (hy * hw + hx) * 3;

            let w00 = (1.0 - fx) * (1.0 - fy);
            let w10 = fx * (1.0 - fy);
            let w01 = (1.0 - fx) * fy;
            let w11 = fx * fy;

            for c in 0..3 {
                let pred = (lr_rgb[i00 + c] as f64 * w00
                    + lr_rgb[i10 + c] as f64 * w10
                    + lr_rgb[i01 + c] as f64 * w01
                    + lr_rgb[i11 + c] as f64 * w11)
                    / 255.0;
                let gt = hr_rgb[ih + c] as f64 / 255.0;
                let diff = pred - gt;
                sum_sq += diff * diff;
            }
        }
    }

    sum_sq / ((hw * hh * 3) as f64)
}

fn rgb8_mse(a: &[u8], b: &[u8]) -> f64 {
    debug_assert_eq!(a.len(), b.len());
    let mut sum_sq = 0.0_f64;
    for (&va, &vb) in a.iter().zip(b.iter()) {
        let d = (va as f64 - vb as f64) / 255.0;
        sum_sq += d * d;
    }
    sum_sq / (a.len().max(1) as f64)
}

#[derive(Serialize)]
struct FrameRecord {
    frame_idx: usize,
    pair_idx: usize,
    is_pair_second: bool,
    time_sec: f64,
    regime: &'static str,
    audio_features: Vec<f32>,
}

#[derive(Serialize)]
struct DatasetManifest {
    schema_version: u32,
    scene: &'static str,
    lr_size: [u32; 2],
    hr_size: [u32; 2],
    lr_tier: u8,
    hr_tier: u8,
    seed: u64,
    dt_pair_sec: f64,
    frame_count: usize,
    pair_count: usize,
    pixel_format: &'static str,
    audio_feature_names: Vec<&'static str>,
    frames: Vec<FrameRecord>,
}

const ACCENT_PALETTE: &[u32] = &[
    0xFF47_9EF5,
    0xFFF2_6457,
    0xFF56_D39A,
    0xFFF4_B942,
    0xFFB3_78F5,
    0xFF3A_D0E6,
];

fn run(cfg: CaptureConfig) -> Result<()> {
    let started = Instant::now();
    fs::create_dir_all(&cfg.out_dir)
        .with_context(|| format!("Failed to create output dir {}", cfg.out_dir.display()))?;

    let headless =
        platform::HeadlessGl::create().context("Failed to create headless EGL/GLES 3.0 context")?;
    let gl = headless.create_glow_context();

    let gl_renderer = unsafe { gl.get_parameter_string(glow::RENDERER) };
    let gl_version = unsafe { gl.get_parameter_string(glow::VERSION) };
    println!(
        "upscale-capture | scene={} | pairs={} (frames={}) | LR={}x{} (T{}) | HR={}x{} (T{}) | seed={}",
        cfg.scene.slug(),
        cfg.pairs,
        cfg.pairs * 2,
        cfg.lr_size.0,
        cfg.lr_size.1,
        tier_index(cfg.lr_tier),
        cfg.hr_size.0,
        cfg.hr_size.1,
        tier_index(cfg.hr_tier),
        cfg.seed,
    );
    println!("GL Renderer: {gl_renderer} | {gl_version}");

    // Keep separate LR and HR renderer instances so ping-pong trail and scope
    // buffers stay at their respective resolutions and are never wiped on resize.
    let mut lr_renderer = GlVisualizerRenderer::new(PathBuf::new(), PathBuf::new(), None);
    lr_renderer.set_internal_halfres_enabled(false);
    lr_renderer.set_render_scale_override(Some(cfg.lr_size.0 as f32 / cfg.hr_size.0.max(1) as f32));
    lr_renderer.set_scene(cfg.scene.slug())?;

    let mut hr_renderer = GlVisualizerRenderer::new(PathBuf::new(), PathBuf::new(), None);
    hr_renderer.set_internal_halfres_enabled(false);
    hr_renderer.set_scene(cfg.scene.slug())?;

    let lr_target = unsafe {
        RenderTarget::create(
            &gl,
            cfg.lr_size.0,
            cfg.lr_size.1,
            TextureSampling::linear_clamp(),
        )?
    };
    let hr_target = unsafe {
        RenderTarget::create(
            &gl,
            cfg.hr_size.0,
            cfg.hr_size.1,
            TextureSampling::linear_clamp(),
        )?
    };
    let sgsr_target = unsafe {
        RenderTarget::create(
            &gl,
            cfg.hr_size.0,
            cfg.hr_size.1,
            TextureSampling::linear_clamp(),
        )?
    };
    let mut upscaler = UpscalerPipeline::new();
    let scene_policy = default_policy_for_scene(cfg.scene.slug(), cfg.lr_tier);
    let sgsr_sharpness = if scene_policy.algorithm == UpscaleAlgorithm::Sgsr1 {
        scene_policy.sharpness
    } else {
        0.5
    };

    let mut engine = Engine::new(SAMPLE_RATE)?;
    engine.load_builtin(cfg.scene.display_name())?;
    engine.set_song_seed(Some((cfg.seed & 0xFFFF_FFFF) as u32));
    let hr_profile = TierRenderProfile::from_tier(cfg.hr_tier);
    engine.set_viewport(
        cfg.hr_size.0,
        cfg.hr_size.1,
        hr_profile.frame_quality,
        cfg.hr_tier,
    );
    engine.set_accent(ACCENT_PALETTE[(cfg.seed as usize) % ACCENT_PALETTE.len()]);

    let mut tracker = BeatTracker::new(SAMPLE_RATE);
    let mut audio_gen = SyntheticAudioGen::new(cfg.seed);
    let mut jump_rng = SplitMix64::new(cfg.seed ^ 0xDEAD_BEEF_CAFE_BABEu64);
    let mut pcm_buf = Vec::with_capacity(SAMPLES_PER_STEP * 2);

    let base_wall = Instant::now();
    let mut sim_time = 0.0_f64;

    let lr_path = cfg.out_dir.join("lr.bin");
    let hr_path = cfg.out_dir.join("hr.bin");
    let audio_path = cfg.out_dir.join("audio.f32");
    let manifest_path = cfg.out_dir.join("manifest.json");

    let mut lr_writer = BufWriter::new(File::create(&lr_path)?);
    let mut hr_writer = BufWriter::new(File::create(&hr_path)?);
    let mut audio_writer = BufWriter::new(File::create(&audio_path)?);
    let is_exact_2x = cfg.hr_size.0 == cfg.lr_size.0.saturating_mul(2)
        && cfg.hr_size.1 == cfg.lr_size.1.saturating_mul(2);
    let mut sgsr_writer = if cfg.dump_baselines {
        Some(BufWriter::new(File::create(cfg.out_dir.join("sgsr1.bin"))?))
    } else {
        None
    };
    let mut anime4k_writer = if cfg.dump_baselines && is_exact_2x {
        Some(BufWriter::new(File::create(
            cfg.out_dir.join("anime4k.bin"),
        )?))
    } else {
        None
    };

    let mut lr_rgba = Vec::new();
    let mut hr_rgba = Vec::new();
    let mut sgsr_rgba = Vec::new();
    let mut a4k_rgba = Vec::new();
    let mut lr_rgb = Vec::new();
    let mut hr_rgb = Vec::new();
    let mut sgsr_rgb = Vec::new();
    let mut a4k_rgb = Vec::new();

    let mut lr_luma = LumaAccumulator::new();
    let mut hr_luma = LumaAccumulator::new();
    let mut mse_sum = 0.0_f64;
    let mut sgsr_mse_sum = 0.0_f64;
    let mut a4k_mse_sum = 0.0_f64;

    let frame_count = cfg.pairs * 2;
    let mut records = Vec::with_capacity(frame_count);

    let step_sim = |engine: &mut Engine,
                    tracker: &mut BeatTracker,
                    audio_gen: &mut SyntheticAudioGen,
                    pcm_buf: &mut Vec<f32>,
                    regime: AudioRegime,
                    sim_time: &mut f64|
     -> Result<FrameSnapshot> {
        audio_gen.fill_interleaved_stereo(regime, SAMPLES_PER_STEP, pcm_buf);
        tracker.push(pcm_buf, 2);
        engine.push_pcm(pcm_buf, 2);
        engine.set_rhythm(&tracker.rhythm());
        *sim_time += DT_PAIR;
        engine.set_song(*sim_time, true);
        let wall = base_wall + Duration::from_secs_f64(*sim_time);
        engine.step_at(*sim_time, wall)
    };

    for pair_idx in 0..cfg.pairs {
        let regime = AudioRegime::ALL[pair_idx % AudioRegime::ALL.len()];

        // Deterministic accent rotation every 6 pairs for palette diversity.
        if pair_idx % AudioRegime::ALL.len() == 0 {
            let accent_idx =
                ((pair_idx / AudioRegime::ALL.len()) + (cfg.seed as usize)) % ACCENT_PALETTE.len();
            engine.set_accent(ACCENT_PALETTE[accent_idx]);
        }

        // Advance simulation across a deterministic jump between pairs so
        // camera poses, ring angles, and audio envelopes span diverse states.
        // Render the last 4 warmup frames into both renderers so ping-pong
        // trails and scope history settle cleanly before capturing each pair.
        let warmup_steps = if pair_idx == 0 {
            30
        } else {
            jump_rng.range_usize(18, 48)
        };
        let render_warmup_start = warmup_steps.saturating_sub(4);
        for step_idx in 0..warmup_steps {
            let mut warm_snap = step_sim(
                &mut engine,
                &mut tracker,
                &mut audio_gen,
                &mut pcm_buf,
                regime,
                &mut sim_time,
            )?;
            if step_idx >= render_warmup_start {
                sanitize_snapshot_for_capture(&mut warm_snap);
                let warm_arc = Arc::new(warm_snap);
                unsafe {
                    lr_renderer.render_snapshot_to_fbo(
                        &gl,
                        Arc::clone(&warm_arc),
                        cfg.lr_tier,
                        lr_target.fbo.0.get(),
                        cfg.lr_size.0,
                        cfg.lr_size.1,
                        false,
                    )?;
                    hr_renderer.render_snapshot_to_fbo(
                        &gl,
                        warm_arc,
                        cfg.hr_tier,
                        hr_target.fbo.0.get(),
                        cfg.hr_size.0,
                        cfg.hr_size.1,
                        false,
                    )?;
                }
            }
        }

        for sub in 0..2usize {
            let is_pair_second = sub == 1;
            let frame_idx = pair_idx * 2 + sub;
            let mut snap = step_sim(
                &mut engine,
                &mut tracker,
                &mut audio_gen,
                &mut pcm_buf,
                regime,
                &mut sim_time,
            )?;
            sanitize_snapshot_for_capture(&mut snap);

            let audio_features = extract_audio_features(&snap);
            debug_assert_eq!(audio_features.len(), AUDIO_FEATURE_NAMES.len());

            let snap_arc = Arc::new(snap);
            unsafe {
                lr_renderer.render_snapshot_to_fbo(
                    &gl,
                    Arc::clone(&snap_arc),
                    cfg.lr_tier,
                    lr_target.fbo.0.get(),
                    cfg.lr_size.0,
                    cfg.lr_size.1,
                    false,
                )?;
                hr_renderer.render_snapshot_to_fbo(
                    &gl,
                    Arc::clone(&snap_arc),
                    cfg.hr_tier,
                    hr_target.fbo.0.get(),
                    cfg.hr_size.0,
                    cfg.hr_size.1,
                    false,
                )?;
                upscaler
                    .draw(
                        &gl,
                        UpscaleAlgorithm::Sgsr1,
                        lr_target.texture,
                        cfg.lr_size,
                        cfg.hr_size,
                        Some(sgsr_target.fbo),
                        false,
                        sgsr_sharpness,
                    )
                    .map_err(|e| anyhow::anyhow!("SGSR1 upscale failed: {e}"))?;
                gl.finish();

                readback_rgb8(&gl, lr_target.fbo, cfg.lr_size, &mut lr_rgba, &mut lr_rgb);
                readback_rgb8(&gl, hr_target.fbo, cfg.hr_size, &mut hr_rgba, &mut hr_rgb);
                readback_rgb8(
                    &gl,
                    sgsr_target.fbo,
                    cfg.hr_size,
                    &mut sgsr_rgba,
                    &mut sgsr_rgb,
                );
                if anime4k_writer.is_some() {
                    upscaler
                        .draw(
                            &gl,
                            UpscaleAlgorithm::Anime4kX2,
                            lr_target.texture,
                            cfg.lr_size,
                            cfg.hr_size,
                            Some(sgsr_target.fbo),
                            false,
                            0.0,
                        )
                        .map_err(|e| anyhow::anyhow!("Anime4K upscale failed: {e}"))?;
                    gl.finish();
                    readback_rgb8(
                        &gl,
                        sgsr_target.fbo,
                        cfg.hr_size,
                        &mut a4k_rgba,
                        &mut a4k_rgb,
                    );
                }
            }

            lr_writer.write_all(&lr_rgb)?;
            hr_writer.write_all(&hr_rgb)?;
            if let Some(w) = sgsr_writer.as_mut() {
                w.write_all(&sgsr_rgb)?;
            }
            if let Some(w) = anime4k_writer.as_mut() {
                w.write_all(&a4k_rgb)?;
                a4k_mse_sum += rgb8_mse(&a4k_rgb, &hr_rgb);
            }
            for &feat in &audio_features {
                audio_writer.write_all(&feat.to_le_bytes())?;
            }

            lr_luma.update(&lr_rgb);
            hr_luma.update(&hr_rgb);
            mse_sum += bilinear_upscale_mse(&lr_rgb, cfg.lr_size, &hr_rgb, cfg.hr_size);
            sgsr_mse_sum += rgb8_mse(&sgsr_rgb, &hr_rgb);

            records.push(FrameRecord {
                frame_idx,
                pair_idx,
                is_pair_second,
                time_sec: sim_time,
                regime: regime.as_str(),
                audio_features,
            });
        }
    }

    lr_writer.flush()?;
    hr_writer.flush()?;
    audio_writer.flush()?;
    if let Some(mut w) = sgsr_writer {
        w.flush()?;
    }
    let has_anime4k = anime4k_writer.is_some();
    if let Some(mut w) = anime4k_writer {
        w.flush()?;
    }

    let manifest = DatasetManifest {
        schema_version: SCHEMA_VERSION,
        scene: cfg.scene.slug(),
        lr_size: [cfg.lr_size.0, cfg.lr_size.1],
        hr_size: [cfg.hr_size.0, cfg.hr_size.1],
        lr_tier: tier_index(cfg.lr_tier),
        hr_tier: tier_index(cfg.hr_tier),
        seed: cfg.seed,
        dt_pair_sec: DT_PAIR,
        frame_count,
        pair_count: cfg.pairs,
        pixel_format: "rgb8",
        audio_feature_names: AUDIO_FEATURE_NAMES.to_vec(),
        frames: records,
    };
    let manifest_json = serde_json::to_string_pretty(&manifest)?;
    fs::write(&manifest_path, manifest_json)?;

    unsafe {
        upscaler.destroy(&gl);
        sgsr_target.destroy(&gl);
        lr_target.destroy(&gl);
        hr_target.destroy(&gl);
        lr_renderer.destroy(&gl);
        hr_renderer.destroy(&gl);
    }

    let (lr_mean, lr_std, lr_min, lr_max, lr_nb) = lr_luma.summary();
    let (hr_mean, hr_std, hr_min, hr_max, hr_nb) = hr_luma.summary();
    let mean_mse = (mse_sum / frame_count as f64).max(1e-12);
    let bilinear_psnr = -10.0 * mean_mse.log10();
    let mean_sgsr_mse = (sgsr_mse_sum / frame_count as f64).max(1e-12);
    let sgsr_psnr = -10.0 * mean_sgsr_mse.log10();

    println!(
        "Captured {frame_count} frames ({} pairs) in {:.2}s -> {}",
        cfg.pairs,
        started.elapsed().as_secs_f64(),
        cfg.out_dir.display()
    );
    println!(
        "  LR luma: mean={lr_mean:.4} std={lr_std:.4} min={lr_min:.4} max={lr_max:.4} non_black={lr_nb:.2}%"
    );
    println!(
        "  HR luma: mean={hr_mean:.4} std={hr_std:.4} min={hr_min:.4} max={hr_max:.4} non_black={hr_nb:.2}%"
    );
    println!("  Baseline Bilinear PSNR (LR -> HR): {bilinear_psnr:.2} dB");
    println!("  Baseline SGSR1 PSNR    (LR -> HR): {sgsr_psnr:.2} dB");
    if has_anime4k {
        let mean_a4k_mse = (a4k_mse_sum / frame_count as f64).max(1e-12);
        let a4k_psnr = -10.0 * mean_a4k_mse.log10();
        println!("  Baseline Anime4K PSNR  (LR -> HR): {a4k_psnr:.2} dB");
    }

    Ok(())
}

#[derive(Serialize)]
struct CompareEntry {
    scene: &'static str,
    display_name: &'static str,
    tier_label: &'static str,
    target_label: &'static str,
    pixel_art: bool,
    policy_label: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    compare_note: Option<&'static str>,
    lr_size: [u32; 2],
    hr_size: [u32; 2],
    lr_path: String,
    before_path: String,
    after_path: String,
    target_path: String,
}

#[derive(Serialize)]
struct CompareManifest {
    lr_size: [u32; 2],
    hr_size: [u32; 2],
    seed: u64,
    entries: Vec<CompareEntry>,
}

const ALL_BUILTIN_SCENES: &[ActiveScene] = &[
    ActiveScene::Armillary,
    ActiveScene::Bellamy,
    ActiveScene::CrtWall,
    ActiveScene::EmojiTunnel,
    ActiveScene::Growth,
    ActiveScene::Meadow,
    ActiveScene::NeonStreet,
    ActiveScene::Paperclip,
    ActiveScene::ToriiSea,
];

fn run_render_compare(cfg: CaptureConfig) -> Result<()> {
    let started = Instant::now();
    let raw_root = cfg.out_dir.join("raw");
    fs::create_dir_all(&raw_root)
        .with_context(|| format!("Failed to create output dir {}", raw_root.display()))?;

    let headless =
        platform::HeadlessGl::create().context("Failed to create headless EGL/GLES 3.0 context")?;
    let gl = headless.create_glow_context();

    let mut renderer = GlVisualizerRenderer::new(PathBuf::new(), PathBuf::new(), None);
    renderer.set_ab_slicing_enabled(false);
    let mut upscaler = UpscalerPipeline::new();

    let lr_target = unsafe {
        RenderTarget::create(
            &gl,
            cfg.lr_size.0,
            cfg.lr_size.1,
            TextureSampling::linear_clamp(),
        )?
    };
    let hr_target = unsafe {
        RenderTarget::create(
            &gl,
            cfg.hr_size.0,
            cfg.hr_size.1,
            TextureSampling::linear_clamp(),
        )?
    };
    let before_target = unsafe {
        RenderTarget::create(
            &gl,
            cfg.hr_size.0,
            cfg.hr_size.1,
            TextureSampling::linear_clamp(),
        )?
    };
    let after_target = unsafe {
        RenderTarget::create(
            &gl,
            cfg.hr_size.0,
            cfg.hr_size.1,
            TextureSampling::linear_clamp(),
        )?
    };

    let mut rgba_scratch = Vec::new();
    let mut rgb_scratch = Vec::new();
    let mut entries = Vec::new();

    let tiers: &[(&'static str, DeviceTier)] = &[
        ("t0", DeviceTier::T0),
        ("t1", DeviceTier::T1),
        ("t2_halfres", DeviceTier::T2),
    ];

    for (scene_idx, &scene) in ALL_BUILTIN_SCENES.iter().enumerate() {
        let slug = scene.slug();
        let pixel_art = matches!(scene, ActiveScene::Paperclip | ActiveScene::Meadow);
        renderer.set_scene(slug)?;

        let mut engine = Engine::new(SAMPLE_RATE)?;
        engine.load_builtin(scene.display_name())?;
        engine.set_song_seed(Some(
            ((cfg.seed as usize + scene_idx * 7) & 0xFFFF_FFFF) as u32,
        ));
        let hr_profile = TierRenderProfile::from_tier(DeviceTier::T3);
        engine.set_viewport(
            cfg.hr_size.0,
            cfg.hr_size.1,
            hr_profile.frame_quality,
            DeviceTier::T3,
        );
        engine.set_accent(ACCENT_PALETTE[(cfg.seed as usize + scene_idx) % ACCENT_PALETTE.len()]);

        let mut tracker = BeatTracker::new(SAMPLE_RATE);
        let mut audio_gen = SyntheticAudioGen::new(cfg.seed + scene_idx as u64);
        let mut pcm_buf = Vec::with_capacity(SAMPLES_PER_STEP * 2);
        let base_wall = Instant::now();
        let mut sim_time = 0.0_f64;

        // Warm up with energetic audio so geometry, trails, and lighting are active.
        let mut snap = None;
        for step in 0..50usize {
            let regime = if step < 25 {
                AudioRegime::SpectralSweep
            } else {
                AudioRegime::FullSaturation
            };
            audio_gen.fill_interleaved_stereo(regime, SAMPLES_PER_STEP, &mut pcm_buf);
            tracker.push(&pcm_buf, 2);
            engine.push_pcm(&pcm_buf, 2);
            engine.set_rhythm(&tracker.rhythm());
            sim_time += DT_PAIR;
            engine.set_song(sim_time, true);
            let wall = base_wall + Duration::from_secs_f64(sim_time);
            snap = Some(engine.step_at(sim_time, wall)?);
        }
        let mut snap = snap.expect("at least one warmup step");
        sanitize_snapshot_for_capture(&mut snap);
        let snap_arc = Arc::new(snap);

        let scene_dir = raw_root.join(slug);
        fs::create_dir_all(&scene_dir)?;

        for &(tier_label, tier) in tiers {
            let (target_tier, target_label) = match tier {
                DeviceTier::T0 => (DeviceTier::T0, "T0 1.0x"),
                DeviceTier::T1 => (DeviceTier::T1, "T1 1.0x"),
                DeviceTier::T2 | DeviceTier::T3 => (DeviceTier::T3, "T3 1.0x"),
            };
            let policy = halfres_policy_for_scene(slug, tier);
            let (policy_label, compare_note): (&'static str, Option<&'static str>) = if pixel_art {
                (
                    "bypass / native nearest_blit",
                    Some("N/A (pixel-art bypass)"),
                )
            } else {
                (policy.algorithm.as_str(), None)
            };

            let tier_dir = scene_dir.join(tier_label);
            fs::create_dir_all(&tier_dir)?;

            // Target: same-tier 1.0x at hr_size (1024x768) for T0/T1, T3 1.0x for T2-halfres.
            renderer.set_internal_halfres_enabled(false);
            unsafe {
                renderer.render_snapshot_to_fbo(
                    &gl,
                    Arc::clone(&snap_arc),
                    target_tier,
                    hr_target.fbo.0.get(),
                    cfg.hr_size.0,
                    cfg.hr_size.1,
                    false,
                )?;
                gl.finish();
                readback_rgb8(
                    &gl,
                    hr_target.fbo,
                    cfg.hr_size,
                    &mut rgba_scratch,
                    &mut rgb_scratch,
                );
            }
            let target_rel = format!("raw/{slug}/{tier_label}/target.rgb");
            fs::write(cfg.out_dir.join(&target_rel), &rgb_scratch)?;

            // Render 512x384 LR at this tier (direct, no double halfres), reporting
            // the LR/HR scale in uTierInfo.z so scenes like torii-sea match runtime
            // half-res rendering.
            renderer.set_internal_halfres_enabled(false);
            renderer.set_render_scale_override(Some(
                cfg.lr_size.0 as f32 / cfg.hr_size.0.max(1) as f32,
            ));
            let lr_render_res = unsafe {
                renderer.render_snapshot_to_fbo(
                    &gl,
                    Arc::clone(&snap_arc),
                    tier,
                    lr_target.fbo.0.get(),
                    cfg.lr_size.0,
                    cfg.lr_size.1,
                    false,
                )
            };
            renderer.set_render_scale_override(None);
            lr_render_res?;
            unsafe {
                gl.finish();
                readback_rgb8(
                    &gl,
                    lr_target.fbo,
                    cfg.lr_size,
                    &mut rgba_scratch,
                    &mut rgb_scratch,
                );
            }
            let lr_rel = format!("raw/{slug}/{tier_label}/lr.rgb");
            fs::write(cfg.out_dir.join(&lr_rel), &rgb_scratch)?;

            // Before: for continuous scenes, Bilinear 2x from 512x384 -> 1024x768;
            // for pixel-art scenes (which bypass the upscaler), render the same native
            // nearest_blit path at hr_size rather than fabricating a Bilinear comparison.
            if pixel_art {
                renderer.set_internal_halfres_enabled(true);
                unsafe {
                    renderer.render_snapshot_to_fbo(
                        &gl,
                        Arc::clone(&snap_arc),
                        tier,
                        before_target.fbo.0.get(),
                        cfg.hr_size.0,
                        cfg.hr_size.1,
                        false,
                    )?;
                    gl.finish();
                    readback_rgb8(
                        &gl,
                        before_target.fbo,
                        cfg.hr_size,
                        &mut rgba_scratch,
                        &mut rgb_scratch,
                    );
                }
            } else {
                unsafe {
                    upscaler
                        .draw(
                            &gl,
                            UpscaleAlgorithm::Bilinear,
                            lr_target.texture,
                            cfg.lr_size,
                            cfg.hr_size,
                            Some(before_target.fbo),
                            false,
                            0.0,
                        )
                        .map_err(|e| {
                            anyhow::anyhow!("Bilinear failed for {slug}/{tier_label}: {e}")
                        })?;
                    gl.finish();
                    readback_rgb8(
                        &gl,
                        before_target.fbo,
                        cfg.hr_size,
                        &mut rgba_scratch,
                        &mut rgb_scratch,
                    );
                }
            }
            let before_rel = format!("raw/{slug}/{tier_label}/before.rgb");
            fs::write(cfg.out_dir.join(&before_rel), &rgb_scratch)?;

            // After: actual integrated GLSL policy.
            if pixel_art {
                // Pixel-art scenes preserve nearest_blit at full target size.
                renderer.set_internal_halfres_enabled(true);
                unsafe {
                    renderer.render_snapshot_to_fbo(
                        &gl,
                        Arc::clone(&snap_arc),
                        tier,
                        after_target.fbo.0.get(),
                        cfg.hr_size.0,
                        cfg.hr_size.1,
                        false,
                    )?;
                    gl.finish();
                    readback_rgb8(
                        &gl,
                        after_target.fbo,
                        cfg.hr_size,
                        &mut rgba_scratch,
                        &mut rgb_scratch,
                    );
                }
            } else {
                unsafe {
                    upscaler
                        .draw_for_scene(
                            &gl,
                            policy.algorithm,
                            slug,
                            tier,
                            lr_target.texture,
                            cfg.lr_size,
                            cfg.hr_size,
                            Some(after_target.fbo),
                            false,
                            policy.sharpness,
                        )
                        .map_err(|e| {
                            anyhow::anyhow!("After upscale failed for {slug}/{tier_label}: {e}")
                        })?;
                    gl.finish();
                    readback_rgb8(
                        &gl,
                        after_target.fbo,
                        cfg.hr_size,
                        &mut rgba_scratch,
                        &mut rgb_scratch,
                    );
                }
            }
            let after_rel = format!("raw/{slug}/{tier_label}/after.rgb");
            fs::write(cfg.out_dir.join(&after_rel), &rgb_scratch)?;

            entries.push(CompareEntry {
                scene: slug,
                display_name: scene.display_name(),
                tier_label,
                target_label,
                pixel_art,
                policy_label,
                compare_note,
                lr_size: [cfg.lr_size.0, cfg.lr_size.1],
                hr_size: [cfg.hr_size.0, cfg.hr_size.1],
                lr_path: lr_rel,
                before_path: before_rel,
                after_path: after_rel,
                target_path: target_rel,
            });
        }
        println!("Rendered compare frames for {slug}");
    }

    let manifest = CompareManifest {
        lr_size: [cfg.lr_size.0, cfg.lr_size.1],
        hr_size: [cfg.hr_size.0, cfg.hr_size.1],
        seed: cfg.seed,
        entries,
    };
    fs::write(
        cfg.out_dir.join("compare_manifest.json"),
        serde_json::to_string_pretty(&manifest)?,
    )?;

    unsafe {
        upscaler.destroy(&gl);
        after_target.destroy(&gl);
        before_target.destroy(&gl);
        lr_target.destroy(&gl);
        hr_target.destroy(&gl);
        renderer.destroy(&gl);
    }

    println!(
        "Rendered all 9 scenes (T0/T1/T2-halfres) in {:.2}s -> {}",
        started.elapsed().as_secs_f64(),
        cfg.out_dir.display()
    );
    Ok(())
}

fn main() -> ExitCode {
    match parse_args() {
        Ok(None) => ExitCode::SUCCESS,
        Ok(Some(cfg)) => {
            let res = if cfg.render_compare {
                run_render_compare(cfg)
            } else {
                run(cfg)
            };
            match res {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("upscale-capture error: {err:#}");
                    ExitCode::FAILURE
                }
            }
        }
        Err(err) => {
            eprintln!("upscale-capture argument error: {err:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
    use std::mem::transmute;
    use std::ptr;

    use anyhow::{Result, bail};

    type EglBoolean = c_uint;
    type EglEnum = c_uint;
    type EglInt = i32;
    type EglDisplay = *mut c_void;
    type EglConfig = *mut c_void;
    type EglSurface = *mut c_void;
    type EglContext = *mut c_void;
    type EglNativeDisplayType = *mut c_void;

    const RTLD_LAZY: c_int = 0x0001;
    const RTLD_LOCAL: c_int = 0x0000;
    const RTLD_DEFAULT: *mut c_void = ptr::null_mut();

    const EGL_TRUE: EglBoolean = 1;
    const EGL_NO_DISPLAY: EglDisplay = ptr::null_mut();
    const EGL_NO_SURFACE: EglSurface = ptr::null_mut();
    const EGL_NO_CONTEXT: EglContext = ptr::null_mut();
    const EGL_DEFAULT_DISPLAY: EglNativeDisplayType = ptr::null_mut();

    const EGL_NONE: EglInt = 0x3038;
    const EGL_RED_SIZE: EglInt = 0x3024;
    const EGL_GREEN_SIZE: EglInt = 0x3023;
    const EGL_BLUE_SIZE: EglInt = 0x3022;
    const EGL_ALPHA_SIZE: EglInt = 0x3021;
    const EGL_SURFACE_TYPE: EglInt = 0x3033;
    const EGL_PBUFFER_BIT: EglInt = 0x0001;
    const EGL_RENDERABLE_TYPE: EglInt = 0x3040;
    const EGL_OPENGL_ES3_BIT: EglInt = 0x0040;
    const EGL_WIDTH: EglInt = 0x3057;
    const EGL_HEIGHT: EglInt = 0x3056;
    const EGL_EXTENSIONS: EglInt = 0x3055;
    const EGL_CONTEXT_MAJOR_VERSION: EglInt = 0x3098;
    const EGL_CONTEXT_MINOR_VERSION: EglInt = 0x30FB;
    const EGL_OPENGL_ES_API: EglEnum = 0x30A0;
    const EGL_PLATFORM_SURFACELESS_MESA: EglEnum = 0x31DD;

    type FnEglGetDisplay = unsafe extern "C" fn(EglNativeDisplayType) -> EglDisplay;
    type FnEglGetPlatformDisplay =
        unsafe extern "C" fn(EglEnum, *mut c_void, *const isize) -> EglDisplay;
    type FnEglInitialize = unsafe extern "C" fn(EglDisplay, *mut EglInt, *mut EglInt) -> EglBoolean;
    type FnEglTerminate = unsafe extern "C" fn(EglDisplay) -> EglBoolean;
    type FnEglBindApi = unsafe extern "C" fn(EglEnum) -> EglBoolean;
    type FnEglChooseConfig = unsafe extern "C" fn(
        EglDisplay,
        *const EglInt,
        *mut EglConfig,
        EglInt,
        *mut EglInt,
    ) -> EglBoolean;
    type FnEglCreateContext =
        unsafe extern "C" fn(EglDisplay, EglConfig, EglContext, *const EglInt) -> EglContext;
    type FnEglDestroyContext = unsafe extern "C" fn(EglDisplay, EglContext) -> EglBoolean;
    type FnEglCreatePbufferSurface =
        unsafe extern "C" fn(EglDisplay, EglConfig, *const EglInt) -> EglSurface;
    type FnEglDestroySurface = unsafe extern "C" fn(EglDisplay, EglSurface) -> EglBoolean;
    type FnEglMakeCurrent =
        unsafe extern "C" fn(EglDisplay, EglSurface, EglSurface, EglContext) -> EglBoolean;
    type FnEglGetError = unsafe extern "C" fn() -> EglInt;
    type FnEglGetProcAddress = unsafe extern "C" fn(*const c_char) -> *const c_void;
    type FnEglQueryString = unsafe extern "C" fn(EglDisplay, EglInt) -> *const c_char;
    type FnEglReleaseThread = unsafe extern "C" fn() -> EglBoolean;

    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> c_int;
    }

    unsafe fn load_sym(handle: *mut c_void, name: &str) -> Result<*mut c_void> {
        let c_name = CString::new(name)?;
        let ptr = unsafe { dlsym(handle, c_name.as_ptr()) };
        if ptr.is_null() {
            bail!("Missing required EGL symbol '{name}'");
        }
        Ok(ptr)
    }

    struct EglProcs {
        get_display: FnEglGetDisplay,
        get_platform_display: Option<FnEglGetPlatformDisplay>,
        initialize: FnEglInitialize,
        terminate: FnEglTerminate,
        bind_api: FnEglBindApi,
        choose_config: FnEglChooseConfig,
        create_context: FnEglCreateContext,
        destroy_context: FnEglDestroyContext,
        create_pbuffer_surface: FnEglCreatePbufferSurface,
        destroy_surface: FnEglDestroySurface,
        make_current: FnEglMakeCurrent,
        get_error: FnEglGetError,
        get_proc_address: FnEglGetProcAddress,
        query_string: FnEglQueryString,
        release_thread: Option<FnEglReleaseThread>,
    }

    pub struct HeadlessGl {
        egl_lib: *mut c_void,
        gles_lib: *mut c_void,
        procs: EglProcs,
        display: EglDisplay,
        surface: EglSurface,
        context: EglContext,
    }

    impl HeadlessGl {
        pub fn create() -> Result<Self> {
            let egl_lib = unsafe {
                let primary = CString::new("libEGL.so.1")?;
                let mut h = dlopen(primary.as_ptr(), RTLD_LAZY | RTLD_LOCAL);
                if h.is_null() {
                    let fallback = CString::new("libEGL.so")?;
                    h = dlopen(fallback.as_ptr(), RTLD_LAZY | RTLD_LOCAL);
                }
                h
            };
            if egl_lib.is_null() {
                bail!("Could not dynamically open libEGL.so.1 or libEGL.so");
            }

            let gles_lib = unsafe {
                let primary = CString::new("libGLESv2.so.2")?;
                let mut h = dlopen(primary.as_ptr(), RTLD_LAZY | RTLD_LOCAL);
                if h.is_null() {
                    let fallback = CString::new("libGLESv2.so")?;
                    h = dlopen(fallback.as_ptr(), RTLD_LAZY | RTLD_LOCAL);
                }
                h
            };

            let procs = unsafe {
                let get_platform_sym =
                    dlsym(egl_lib, CString::new("eglGetPlatformDisplay")?.as_ptr());
                let release_sym = dlsym(egl_lib, CString::new("eglReleaseThread")?.as_ptr());
                EglProcs {
                    get_display: transmute::<*mut c_void, FnEglGetDisplay>(load_sym(
                        egl_lib,
                        "eglGetDisplay",
                    )?),
                    get_platform_display: (!get_platform_sym.is_null()).then(|| {
                        transmute::<*mut c_void, FnEglGetPlatformDisplay>(get_platform_sym)
                    }),
                    initialize: transmute::<*mut c_void, FnEglInitialize>(load_sym(
                        egl_lib,
                        "eglInitialize",
                    )?),
                    terminate: transmute::<*mut c_void, FnEglTerminate>(load_sym(
                        egl_lib,
                        "eglTerminate",
                    )?),
                    bind_api: transmute::<*mut c_void, FnEglBindApi>(load_sym(
                        egl_lib,
                        "eglBindAPI",
                    )?),
                    choose_config: transmute::<*mut c_void, FnEglChooseConfig>(load_sym(
                        egl_lib,
                        "eglChooseConfig",
                    )?),
                    create_context: transmute::<*mut c_void, FnEglCreateContext>(load_sym(
                        egl_lib,
                        "eglCreateContext",
                    )?),
                    destroy_context: transmute::<*mut c_void, FnEglDestroyContext>(load_sym(
                        egl_lib,
                        "eglDestroyContext",
                    )?),
                    create_pbuffer_surface: transmute::<*mut c_void, FnEglCreatePbufferSurface>(
                        load_sym(egl_lib, "eglCreatePbufferSurface")?,
                    ),
                    destroy_surface: transmute::<*mut c_void, FnEglDestroySurface>(load_sym(
                        egl_lib,
                        "eglDestroySurface",
                    )?),
                    make_current: transmute::<*mut c_void, FnEglMakeCurrent>(load_sym(
                        egl_lib,
                        "eglMakeCurrent",
                    )?),
                    get_error: transmute::<*mut c_void, FnEglGetError>(load_sym(
                        egl_lib,
                        "eglGetError",
                    )?),
                    get_proc_address: transmute::<*mut c_void, FnEglGetProcAddress>(load_sym(
                        egl_lib,
                        "eglGetProcAddress",
                    )?),
                    query_string: transmute::<*mut c_void, FnEglQueryString>(load_sym(
                        egl_lib,
                        "eglQueryString",
                    )?),
                    release_thread: (!release_sym.is_null())
                        .then(|| transmute::<*mut c_void, FnEglReleaseThread>(release_sym)),
                }
            };

            let mut display = unsafe { (procs.get_display)(EGL_DEFAULT_DISPLAY) };
            let mut initialized = false;
            if display != EGL_NO_DISPLAY {
                let mut major = 0;
                let mut minor = 0;
                if unsafe { (procs.initialize)(display, &mut major, &mut minor) } == EGL_TRUE {
                    initialized = true;
                } else {
                    display = EGL_NO_DISPLAY;
                }
            }

            if !initialized && let Some(get_platform) = procs.get_platform_display {
                let surfaceless = unsafe {
                    get_platform(
                        EGL_PLATFORM_SURFACELESS_MESA,
                        EGL_DEFAULT_DISPLAY,
                        ptr::null(),
                    )
                };
                if surfaceless != EGL_NO_DISPLAY {
                    let mut major = 0;
                    let mut minor = 0;
                    if unsafe { (procs.initialize)(surfaceless, &mut major, &mut minor) }
                        == EGL_TRUE
                    {
                        display = surfaceless;
                        initialized = true;
                    }
                }
            }

            if !initialized || display == EGL_NO_DISPLAY {
                let err = unsafe { (procs.get_error)() };
                unsafe {
                    if !gles_lib.is_null() {
                        dlclose(gles_lib);
                    }
                    dlclose(egl_lib);
                }
                bail!("Failed to initialize EGL display (EGL error 0x{err:04X})");
            }

            let mut state = Self {
                egl_lib,
                gles_lib,
                procs,
                display,
                surface: EGL_NO_SURFACE,
                context: EGL_NO_CONTEXT,
            };

            if unsafe { (state.procs.bind_api)(EGL_OPENGL_ES_API) } != EGL_TRUE {
                let err = unsafe { (state.procs.get_error)() };
                bail!("eglBindAPI(EGL_OPENGL_ES_API) failed (EGL error 0x{err:04X})");
            }

            let exts_ptr = unsafe { (state.procs.query_string)(state.display, EGL_EXTENSIONS) };
            let has_surfaceless = if exts_ptr.is_null() {
                false
            } else {
                unsafe { CStr::from_ptr(exts_ptr) }
                    .to_string_lossy()
                    .contains("EGL_KHR_surfaceless_context")
            };

            let pbuffer_cfg_attribs = [
                EGL_SURFACE_TYPE,
                EGL_PBUFFER_BIT,
                EGL_RENDERABLE_TYPE,
                EGL_OPENGL_ES3_BIT,
                EGL_RED_SIZE,
                8,
                EGL_GREEN_SIZE,
                8,
                EGL_BLUE_SIZE,
                8,
                EGL_ALPHA_SIZE,
                8,
                EGL_NONE,
            ];
            let mut config: EglConfig = ptr::null_mut();
            let mut num_configs: EglInt = 0;
            let mut use_pbuffer = unsafe {
                (state.procs.choose_config)(
                    state.display,
                    pbuffer_cfg_attribs.as_ptr(),
                    &mut config,
                    1,
                    &mut num_configs,
                ) == EGL_TRUE
                    && num_configs >= 1
                    && !config.is_null()
            };

            if !use_pbuffer && has_surfaceless {
                let surfaceless_cfg_attribs = [
                    EGL_RENDERABLE_TYPE,
                    EGL_OPENGL_ES3_BIT,
                    EGL_RED_SIZE,
                    8,
                    EGL_GREEN_SIZE,
                    8,
                    EGL_BLUE_SIZE,
                    8,
                    EGL_ALPHA_SIZE,
                    8,
                    EGL_NONE,
                ];
                let ok = unsafe {
                    (state.procs.choose_config)(
                        state.display,
                        surfaceless_cfg_attribs.as_ptr(),
                        &mut config,
                        1,
                        &mut num_configs,
                    ) == EGL_TRUE
                        && num_configs >= 1
                        && !config.is_null()
                };
                if !ok {
                    let err = unsafe { (state.procs.get_error)() };
                    bail!("eglChooseConfig (ES 3.0) failed (EGL error 0x{err:04X})");
                }
            } else if !use_pbuffer {
                let err = unsafe { (state.procs.get_error)() };
                bail!("eglChooseConfig (ES 3.0 Pbuffer) failed (EGL error 0x{err:04X})");
            }

            let ctx_attribs = [
                EGL_CONTEXT_MAJOR_VERSION,
                3,
                EGL_CONTEXT_MINOR_VERSION,
                0,
                EGL_NONE,
            ];
            state.context = unsafe {
                (state.procs.create_context)(
                    state.display,
                    config,
                    EGL_NO_CONTEXT,
                    ctx_attribs.as_ptr(),
                )
            };
            if state.context == EGL_NO_CONTEXT {
                let err = unsafe { (state.procs.get_error)() };
                bail!("eglCreateContext (ES 3.0) failed (EGL error 0x{err:04X})");
            }

            if use_pbuffer {
                let pbuffer_attribs = [EGL_WIDTH, 1, EGL_HEIGHT, 1, EGL_NONE];
                state.surface = unsafe {
                    (state.procs.create_pbuffer_surface)(
                        state.display,
                        config,
                        pbuffer_attribs.as_ptr(),
                    )
                };
                if state.surface == EGL_NO_SURFACE {
                    if has_surfaceless {
                        use_pbuffer = false;
                    } else {
                        let err = unsafe { (state.procs.get_error)() };
                        bail!("eglCreatePbufferSurface (1x1) failed (EGL error 0x{err:04X})");
                    }
                }
            }

            let target_surface = if use_pbuffer {
                state.surface
            } else {
                EGL_NO_SURFACE
            };
            if unsafe {
                (state.procs.make_current)(
                    state.display,
                    target_surface,
                    target_surface,
                    state.context,
                )
            } != EGL_TRUE
            {
                let err = unsafe { (state.procs.get_error)() };
                bail!("eglMakeCurrent failed (EGL error 0x{err:04X})");
            }

            Ok(state)
        }

        pub fn create_glow_context(&self) -> glow::Context {
            let get_proc = self.procs.get_proc_address;
            let gles_lib = self.gles_lib;
            unsafe {
                glow::Context::from_loader_function(|name| {
                    let Ok(c_name) = CString::new(name) else {
                        return ptr::null();
                    };
                    let proc = get_proc(c_name.as_ptr());
                    if !proc.is_null() {
                        return proc;
                    }
                    if !gles_lib.is_null() {
                        let sym = dlsym(gles_lib, c_name.as_ptr());
                        if !sym.is_null() {
                            return sym.cast_const();
                        }
                    }
                    dlsym(RTLD_DEFAULT, c_name.as_ptr()).cast_const()
                })
            }
        }
    }

    impl Drop for HeadlessGl {
        fn drop(&mut self) {
            unsafe {
                if self.display != EGL_NO_DISPLAY {
                    (self.procs.make_current)(
                        self.display,
                        EGL_NO_SURFACE,
                        EGL_NO_SURFACE,
                        EGL_NO_CONTEXT,
                    );
                    if self.surface != EGL_NO_SURFACE {
                        (self.procs.destroy_surface)(self.display, self.surface);
                    }
                    if self.context != EGL_NO_CONTEXT {
                        (self.procs.destroy_context)(self.display, self.context);
                    }
                    (self.procs.terminate)(self.display);
                }
                if let Some(release_thread) = self.procs.release_thread {
                    release_thread();
                }
                if !self.gles_lib.is_null() {
                    dlclose(self.gles_lib);
                }
                if !self.egl_lib.is_null() {
                    dlclose(self.egl_lib);
                }
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod platform {
    use anyhow::{Result, bail};

    pub struct HeadlessGl;

    impl HeadlessGl {
        pub fn create() -> Result<Self> {
            bail!("upscale-capture headless EGL loader is only implemented for Linux")
        }

        pub fn create_glow_context(&self) -> glow::Context {
            unreachable!()
        }
    }
}
