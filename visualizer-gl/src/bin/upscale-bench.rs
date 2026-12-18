//! Headless GPU benchmark for Rune's spatial upscaling algorithms.
//!
//! Creates a headless EGL/GLES 3.0 context (matching `rune-shader-warmup`),
//! generates a realistic synthetic music-visualizer frame (~60-70% smooth dark
//! gradients, ~30-40% crisp diagonal neon lines, bright edges, fine noise, and
//! high-contrast text-like blocks), and measures GPU time per algorithm across
//! target 2x resolution pairs.

use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use glow::{HasContext, PixelPackData, PixelUnpackData};
use visualizer::DeviceTier;
use visualizer_gl::fbo::{RenderTarget, TextureSampling};
use visualizer_gl::upscale::{UpscaleAlgorithm, UpscalerPipeline};

const GPU_CLOCK_WARMUP_FRAMES: usize = 200;
const WARMUP_FRAMES: usize = 30;
const MEASURED_FRAMES: usize = 120;
const DEFAULT_SHARPNESS: f32 = 0.75;
const SCENE_CNN_BENCH_SCENE: &str = "torii-sea";

struct BenchConfig {
    algo_filter: Option<Vec<String>>,
    pair_filter: Option<(u32, u32)>,
    verify: bool,
    save_ref_dir: Option<PathBuf>,
    check_ref_dir: Option<PathBuf>,
    skip_bench: bool,
    no_fixed_2x: bool,
    flip_y: bool,
}

fn print_usage() {
    println!(
        "Usage: upscale-bench [OPTIONS]\n\
         \n\
         Options:\n\
           --algo <LIST>       Comma-separated algorithms to run (e.g. sgsr1,scene_cnn)\n\
           --pair <WxH>        Filter by input resolution (e.g. 512x384)\n\
           --verify            Read back and verify output luma/alpha\n\
           --verify-only       Run verification without benchmark timing\n\
           --save-ref <DIR>    Save reference RGBA readbacks into DIR (implies --verify)\n\
           --check-ref <DIR>   Compare output against reference DIR (implies --verify)\n\
           --no-fixed-2x       Disable fixed-2x shader specialization\n\
           --flip-y            Vertically flip upscaled output\n\
           -h, --help          Show this help message and exit"
    );
}

fn parse_args() -> Result<Option<BenchConfig>> {
    let mut cfg = BenchConfig {
        algo_filter: None,
        pair_filter: None,
        verify: false,
        save_ref_dir: None,
        check_ref_dir: None,
        skip_bench: false,
        no_fixed_2x: false,
        flip_y: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_usage();
                return Ok(None);
            }
            "--algo" => {
                let val = args.next().context("--algo requires a value")?;
                let list: Vec<String> = val
                    .split(',')
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect();
                if list.is_empty() {
                    bail!("--algo value cannot be empty");
                }
                cfg.algo_filter = Some(list);
            }
            "--pair" => {
                let val = args.next().context("--pair requires WxH (input size)")?;
                let (w_s, h_s) = val
                    .split_once('x')
                    .context("--pair expects WxH (e.g. 512x384)")?;
                let w: u32 = w_s.parse().context("invalid width in --pair")?;
                let h: u32 = h_s.parse().context("invalid height in --pair")?;
                cfg.pair_filter = Some((w, h));
            }
            "--verify" => {
                cfg.verify = true;
            }
            "--verify-only" => {
                cfg.verify = true;
                cfg.skip_bench = true;
            }
            "--save-ref" => {
                let dir = args.next().context("--save-ref requires a directory")?;
                cfg.save_ref_dir = Some(PathBuf::from(dir));
                cfg.verify = true;
            }
            "--check-ref" => {
                let dir = args.next().context("--check-ref requires a directory")?;
                cfg.check_ref_dir = Some(PathBuf::from(dir));
                cfg.verify = true;
            }
            "--no-fixed-2x" => {
                cfg.no_fixed_2x = true;
            }
            "--flip-y" => {
                cfg.flip_y = true;
            }
            other => {
                bail!("Unknown argument: {other}");
            }
        }
    }
    Ok(Some(cfg))
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_bench_algo(
    pipeline: &mut UpscalerPipeline,
    gl: &glow::Context,
    algo: UpscaleAlgorithm,
    src_tex: glow::Texture,
    in_size: (u32, u32),
    out_size: (u32, u32),
    target_fbo: Option<glow::Framebuffer>,
    flip_y: bool,
) -> Result<()> {
    let res = if algo == UpscaleAlgorithm::SceneCnn {
        unsafe {
            pipeline.draw_for_scene(
                gl,
                algo,
                SCENE_CNN_BENCH_SCENE,
                DeviceTier::T0,
                src_tex,
                in_size,
                out_size,
                target_fbo,
                flip_y,
                DEFAULT_SHARPNESS,
            )
        }
    } else {
        unsafe {
            pipeline.draw(
                gl,
                algo,
                src_tex,
                in_size,
                out_size,
                target_fbo,
                flip_y,
                DEFAULT_SHARPNESS,
            )
        }
    };
    res.map_err(|e| anyhow::anyhow!("{} failed: {e}", algo.as_str()))
}

struct VerifySummary {
    fnv1a_64: u64,
    min_luma: f32,
    max_luma: f32,
    mean_luma: f32,
    bad_alpha: usize,
    max_channel_diff: Option<u8>,
    diff_pixels: Option<usize>,
    mean_abs_diff: Option<f64>,
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

unsafe fn readback_and_verify(
    gl: &glow::Context,
    fbo: glow::Framebuffer,
    out_size: (u32, u32),
    algo_name: &str,
    in_size: (u32, u32),
    cfg: &BenchConfig,
) -> Result<VerifySummary> {
    let pixel_count = (out_size.0 as usize) * (out_size.1 as usize);
    let mut rgba = vec![0u8; pixel_count * 4];
    unsafe {
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
        gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
        gl.read_pixels(
            0,
            0,
            out_size.0 as i32,
            out_size.1 as i32,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            PixelPackData::Slice(Some(&mut rgba)),
        );
    }

    let hash = fnv1a_64(&rgba);
    let mut min_luma = f32::INFINITY;
    let mut max_luma = f32::NEG_INFINITY;
    let mut sum_luma = 0.0f64;
    let mut bad_alpha = 0usize;

    for px in rgba.as_chunks::<4>().0 {
        let r = px[0] as f32 / 255.0;
        let g = px[1] as f32 / 255.0;
        let b = px[2] as f32 / 255.0;
        if px[3] != 255 {
            bad_alpha += 1;
        }
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        if luma < min_luma {
            min_luma = luma;
        }
        if luma > max_luma {
            max_luma = luma;
        }
        sum_luma += luma as f64;
    }

    let ref_filename = format!(
        "{algo_name}_{}x{}_{}x{}.rgba",
        in_size.0, in_size.1, out_size.0, out_size.1
    );
    if let Some(dir) = &cfg.save_ref_dir {
        fs::create_dir_all(dir)?;
        fs::write(dir.join(&ref_filename), &rgba)?;
    }

    let (mut max_channel_diff, mut diff_pixels, mut mean_abs_diff) = (None, None, None);
    if let Some(dir) = &cfg.check_ref_dir {
        let ref_path = dir.join(&ref_filename);
        let ref_bytes = fs::read(&ref_path)
            .with_context(|| format!("Missing reference image {}", ref_path.display()))?;
        if ref_bytes.len() != rgba.len() {
            bail!(
                "Reference length mismatch for {algo_name}: {} vs {}",
                ref_bytes.len(),
                rgba.len()
            );
        }
        let mut max_d = 0u8;
        let mut diff_px = 0usize;
        let mut sum_d = 0u64;
        for (a, b) in rgba
            .as_chunks::<4>()
            .0
            .iter()
            .zip(ref_bytes.as_chunks::<4>().0.iter())
        {
            let dr = a[0].abs_diff(b[0]);
            let dg = a[1].abs_diff(b[1]);
            let db = a[2].abs_diff(b[2]);
            let da = a[3].abs_diff(b[3]);
            let d = dr.max(dg).max(db).max(da);
            if d > max_d {
                max_d = d;
            }
            if d > 0 {
                diff_px += 1;
            }
            sum_d += dr as u64 + dg as u64 + db as u64 + da as u64;
        }
        max_channel_diff = Some(max_d);
        diff_pixels = Some(diff_px);
        mean_abs_diff = Some(sum_d as f64 / (pixel_count as f64 * 4.0));
    }

    Ok(VerifySummary {
        fnv1a_64: hash,
        min_luma,
        max_luma,
        mean_luma: (sum_luma / pixel_count as f64) as f32,
        bad_alpha,
        max_channel_diff,
        diff_pixels,
        mean_abs_diff,
    })
}

type ResolutionPair = ((u32, u32), (u32, u32), &'static str);

const RESOLUTION_PAIRS: &[ResolutionPair] = &[
    ((224, 168), (448, 336), "2x T0 Radxa"),
    ((256, 192), (512, 384), "2x T0 compact"),
    ((352, 264), (704, 528), "2x T1"),
    ((512, 384), (1024, 768), "2x target A133P"),
];

/// Generate an RGBA8 synthetic frame with ~60-70% smooth dark gradient area
/// and ~30-40% crisp high-contrast edges (diagonal neon lines, bars, text-like
/// blocks, and subtle grain) to reflect real music visualizer SGSR early-out rates.
fn generate_synthetic_rgba(width: u32, height: u32) -> Vec<u8> {
    let mut pixels = vec![0u8; (width * height * 4) as usize];
    let w = width as f32;
    let h = height as f32;

    let mut lcg_state: u32 = 0x1357_9BDF;
    let mut next_noise = || -> f32 {
        lcg_state = lcg_state
            .wrapping_mul(1_664_525)
            .wrapping_add(1_013_904_223);
        let byte = (lcg_state >> 24) as f32;
        (byte / 255.0) - 0.5
    };

    for y in 0..height {
        for x in 0..width {
            let u = x as f32 / w;
            let v = y as f32 / h;

            // Smooth dark night gradient background (flat/gradient region).
            let mut r = 0.04 + 0.08 * (1.0 - v) + 0.03 * u;
            let mut g = 0.05 + 0.06 * (1.0 - v) + 0.04 * (u * (1.0 - u) * 4.0);
            let mut b = 0.10 + 0.14 * (1.0 - v) + 0.05 * u;

            // Fine subtle film grain (stays below SGSR 8/255 threshold on flat bg).
            let grain = next_noise() * 0.015;
            r += grain;
            g += grain;
            b += grain;

            // Crisp diagonal neon lines (~15% coverage).
            let d1 = ((u * 0.8 + v * 1.1) * 14.0).fract();
            if d1 < 0.07 {
                r = 0.12;
                g = 0.96;
                b = 0.88;
            }
            let d2 = ((u * 1.2 - v * 0.9 + 10.0) * 11.0).fract();
            if d2 < 0.055 {
                r = 0.98;
                g = 0.22;
                b = 0.72;
            }

            // Bright horizontal horizon / edge bands.
            if (v - 0.62).abs() < 0.012 || (v - 0.655).abs() < 0.008 {
                r = 1.0;
                g = 0.86;
                b = 0.28;
            }

            // Vertical spectrum-like bars in lower third.
            if v > 0.68 && v < 0.94 {
                let bar_idx = (u * 24.0) as u32;
                let bar_frac = (u * 24.0).fract();
                let bar_h = 0.06 + (((bar_idx.wrapping_mul(37) + 11) % 19) as f32 / 19.0) * 0.20;
                if bar_frac > 0.22 && bar_frac < 0.78 && (0.94 - v) < bar_h {
                    r = 0.30 + 0.65 * u;
                    g = 0.92 - 0.35 * u;
                    b = 1.0;
                }
            }

            // High-contrast text-like glyph blocks in upper-left corner.
            if u > 0.06 && u < 0.44 && v > 0.08 && v < 0.26 {
                let gx = ((x / 2) % 5) != 0;
                let gy = ((y / 2) % 6) != 0;
                let sub = ((x + y * 3) % 7) > 2;
                if gx && gy && sub {
                    r = 0.96;
                    g = 0.97;
                    b = 1.0;
                }
            }

            let idx = ((y * width + x) * 4) as usize;
            pixels[idx] = (r.clamp(0.0, 1.0) * 255.0) as u8;
            pixels[idx + 1] = (g.clamp(0.0, 1.0) * 255.0) as u8;
            pixels[idx + 2] = (b.clamp(0.0, 1.0) * 255.0) as u8;
            pixels[idx + 3] = 255;
        }
    }

    pixels
}

unsafe fn create_input_texture(
    gl: &glow::Context,
    width: u32,
    height: u32,
) -> Result<glow::Texture> {
    let data = generate_synthetic_rgba(width, height);
    let tex = unsafe { gl.create_texture() }
        .map_err(|e| anyhow::anyhow!("glCreateTexture failed: {e}"))?;
    unsafe {
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MIN_FILTER,
            glow::LINEAR as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MAG_FILTER,
            glow::LINEAR as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_WRAP_S,
            glow::CLAMP_TO_EDGE as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_WRAP_T,
            glow::CLAMP_TO_EDGE as i32,
        );
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::RGBA8 as i32,
            width as i32,
            height as i32,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            PixelUnpackData::Slice(Some(&data)),
        );
    }
    Ok(tex)
}

struct Stats {
    avg_us: f64,
    p50_us: f64,
    p95_us: f64,
    min_us: f64,
    max_us: f64,
}

fn compute_stats(samples_ns: &mut [u64]) -> Stats {
    samples_ns.sort_unstable();
    let n = samples_ns.len();
    let sum: f64 = samples_ns.iter().map(|&v| v as f64).sum();
    let avg_us = (sum / n as f64) / 1000.0;
    let p50_us = samples_ns[n / 2] as f64 / 1000.0;
    let p95_idx = ((n as f64 * 0.95).ceil() as usize)
        .saturating_sub(1)
        .min(n - 1);
    let p95_us = samples_ns[p95_idx] as f64 / 1000.0;
    let min_us = samples_ns[0] as f64 / 1000.0;
    let max_us = samples_ns[n - 1] as f64 / 1000.0;
    Stats {
        avg_us,
        p50_us,
        p95_us,
        min_us,
        max_us,
    }
}

unsafe fn probe_gpu_timer_query(gl: &glow::Context) -> bool {
    let query = match unsafe { gl.create_query() } {
        Ok(q) => q,
        Err(_) => return false,
    };
    // Clear any pre-existing GL error state.
    while unsafe { gl.get_error() } != glow::NO_ERROR {}
    unsafe {
        gl.begin_query(glow::TIME_ELAPSED, query);
    }
    let err = unsafe { gl.get_error() };
    let supported = err == glow::NO_ERROR;
    if supported {
        unsafe {
            gl.end_query(glow::TIME_ELAPSED);
            gl.finish();
        }
    }
    unsafe {
        gl.delete_query(query);
    }
    while unsafe { gl.get_error() } != glow::NO_ERROR {}
    supported
}

fn run_bench() -> Result<()> {
    let Some(cfg) = parse_args()? else {
        return Ok(());
    };
    let headless = platform::HeadlessGl::create()?;
    let gl = headless.create_glow_context();

    let renderer_str = unsafe { gl.get_parameter_string(glow::RENDERER) };
    let version_str = unsafe { gl.get_parameter_string(glow::VERSION) };
    let gl_ver = gl.version();
    let es31_capable =
        gl_ver.is_embedded && (gl_ver.major > 3 || (gl_ver.major == 3 && gl_ver.minor >= 1));
    let r11g11b10f_renderable = unsafe { UpscalerPipeline::probe_r11g11b10f_renderable(&gl) };
    let use_gpu_timer = unsafe { probe_gpu_timer_query(&gl) };
    let timer_method = if use_gpu_timer {
        "GL_TIME_ELAPSED GPU query"
    } else {
        "glFinish() wall-clock fallback"
    };

    println!("# Rune Upscaler Benchmark");
    println!();
    println!("- **GL_RENDERER**: `{renderer_str}`");
    println!("- **GL_VERSION**: `{version_str}` (ES 3.1+ gather capable: `{es31_capable}`)");
    println!("- **R11G11B10F renderable**: `{r11g11b10f_renderable}`");
    println!("- **Timer method**: {timer_method}");
    println!(
        "- **Clock warmup / per-algo warmup / measured frames**: {GPU_CLOCK_WARMUP_FRAMES} / {WARMUP_FRAMES} / {MEASURED_FRAMES}"
    );
    println!("- **Sharpness**: {DEFAULT_SHARPNESS:.2}");
    println!(
        "- **Fixed-2x specialization**: `{}` (flip_y: `{}`)",
        !cfg.no_fixed_2x, cfg.flip_y
    );
    println!();

    let mut pipeline = UpscalerPipeline::new();
    if cfg.no_fixed_2x {
        pipeline.set_fixed_2x_enabled(false);
    }
    let timer_query = if use_gpu_timer {
        Some(unsafe { gl.create_query() }.map_err(|e| anyhow::anyhow!("glCreateQuery: {e}"))?)
    } else {
        None
    };

    // Stabilize GPU DVFS clocks with a 200-frame workload before measuring.
    if !cfg.skip_bench {
        let warm_in = (512, 384);
        let warm_out = (1024, 768);
        let warm_src = unsafe { create_input_texture(&gl, warm_in.0, warm_in.1) }?;
        let warm_dst = unsafe {
            RenderTarget::create(&gl, warm_out.0, warm_out.1, TextureSampling::linear_clamp())
        }?;
        for _ in 0..GPU_CLOCK_WARMUP_FRAMES {
            unsafe {
                pipeline
                    .draw(
                        &gl,
                        UpscaleAlgorithm::Sgsr1,
                        warm_src,
                        warm_in,
                        warm_out,
                        Some(warm_dst.fbo),
                        false,
                        DEFAULT_SHARPNESS,
                    )
                    .map_err(|e| anyhow::anyhow!("clock warmup failed: {e}"))?;
            }
        }
        unsafe {
            gl.finish();
            warm_dst.destroy(&gl);
            gl.delete_texture(warm_src);
        }
    }

    if !cfg.skip_bench {
        println!(
            "| Pair | Label | Algorithm | Passes | Avg (ms / us) | P50 (ms / us) | P95 (ms / us) | Min (ms / us) | Max (ms / us) |"
        );
        println!("| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |");
    }

    let mut verify_failures = Vec::new();

    for &(in_size, out_size, label) in RESOLUTION_PAIRS {
        if let Some(pf) = cfg.pair_filter
            && in_size != pf
        {
            continue;
        }
        let src_tex = unsafe { create_input_texture(&gl, in_size.0, in_size.1) }?;
        let dst_target = unsafe {
            RenderTarget::create(&gl, out_size.0, out_size.1, TextureSampling::linear_clamp())
        }?;
        let is_2x = out_size.0 == in_size.0 * 2 && out_size.1 == in_size.1 * 2;

        for &algo in UpscaleAlgorithm::ALL {
            if algo.requires_fixed_2x() && !is_2x {
                continue;
            }
            if let Some(ref filter) = cfg.algo_filter
                && !filter.iter().any(|f| f == algo.as_str())
            {
                continue;
            }

            // Warmup (includes lazy shader compilation and FBO allocation).
            let warm_count = if cfg.skip_bench { 2 } else { WARMUP_FRAMES };
            for _ in 0..warm_count {
                unsafe {
                    draw_bench_algo(
                        &mut pipeline,
                        &gl,
                        algo,
                        src_tex,
                        in_size,
                        out_size,
                        Some(dst_target.fbo),
                        cfg.flip_y,
                    )?;
                }
            }
            unsafe { gl.finish() };

            if cfg.verify {
                let v = unsafe {
                    readback_and_verify(&gl, dst_target.fbo, out_size, algo.as_str(), in_size, &cfg)
                }?;
                let sanity_ok = v.min_luma.is_finite()
                    && v.max_luma.is_finite()
                    && v.max_luma > v.min_luma + 0.1;
                let diff_str = match (v.max_channel_diff, v.diff_pixels, v.mean_abs_diff) {
                    (Some(md), Some(dp), Some(mad)) => {
                        if md > 1 {
                            verify_failures.push(format!(
                                "{} ({}x{}): max_channel_diff={} (>1), diff_pixels={}, mean_abs_diff={:.5}",
                                algo.as_str(),
                                in_size.0,
                                in_size.1,
                                md,
                                dp,
                                mad
                            ));
                        }
                        format!(" max_diff={md}/255 diff_px={dp} mad={mad:.5}")
                    }
                    _ => String::new(),
                };
                if !sanity_ok {
                    verify_failures.push(format!(
                        "{} ({}x{}): sanity check failed (min={:.4}, max={:.4}, bad_alpha={})",
                        algo.as_str(),
                        in_size.0,
                        in_size.1,
                        v.min_luma,
                        v.max_luma,
                        v.bad_alpha
                    ));
                }
                eprintln!(
                    "[verify] {} {}x{}->{}x{} fnv1a=0x{:016x} luma=[{:.4}..{:.4} mean={:.4}] bad_a={}{}",
                    algo.as_str(),
                    in_size.0,
                    in_size.1,
                    out_size.0,
                    out_size.1,
                    v.fnv1a_64,
                    v.min_luma,
                    v.max_luma,
                    v.mean_luma,
                    v.bad_alpha,
                    diff_str,
                );
            }

            if cfg.skip_bench {
                continue;
            }

            let mut samples_ns = Vec::with_capacity(MEASURED_FRAMES);
            for _ in 0..MEASURED_FRAMES {
                if let Some(q) = timer_query {
                    unsafe {
                        gl.begin_query(glow::TIME_ELAPSED, q);
                        draw_bench_algo(
                            &mut pipeline,
                            &gl,
                            algo,
                            src_tex,
                            in_size,
                            out_size,
                            Some(dst_target.fbo),
                            cfg.flip_y,
                        )?;
                        gl.end_query(glow::TIME_ELAPSED);
                        gl.finish();
                        let elapsed_ns = gl.get_query_parameter_u32(q, glow::QUERY_RESULT) as u64;
                        samples_ns.push(elapsed_ns);
                    }
                } else {
                    let start = Instant::now();
                    unsafe {
                        draw_bench_algo(
                            &mut pipeline,
                            &gl,
                            algo,
                            src_tex,
                            in_size,
                            out_size,
                            Some(dst_target.fbo),
                            cfg.flip_y,
                        )?;
                        gl.finish();
                    }
                    samples_ns.push(start.elapsed().as_nanos() as u64);
                }
            }

            let stats = compute_stats(&mut samples_ns);
            println!(
                "| {}x{} -> {}x{} | {} | `{}` | {} | {:.4} / {:.1} | {:.4} / {:.1} | {:.4} / {:.1} | {:.4} / {:.1} | {:.4} / {:.1} |",
                in_size.0,
                in_size.1,
                out_size.0,
                out_size.1,
                label,
                algo.as_str(),
                algo.pass_count(),
                stats.avg_us / 1000.0,
                stats.avg_us,
                stats.p50_us / 1000.0,
                stats.p50_us,
                stats.p95_us / 1000.0,
                stats.p95_us,
                stats.min_us / 1000.0,
                stats.min_us,
                stats.max_us / 1000.0,
                stats.max_us,
            );
        }

        unsafe {
            dst_target.destroy(&gl);
            gl.delete_texture(src_tex);
        }
    }

    if let Some(q) = timer_query {
        unsafe { gl.delete_query(q) };
    }
    unsafe { pipeline.destroy(&gl) };
    drop(headless);

    if !verify_failures.is_empty() {
        bail!("Verification failed:\n  {}", verify_failures.join("\n  "));
    }
    Ok(())
}

fn main() -> ExitCode {
    if let Err(err) = run_bench() {
        eprintln!("error: {err:#}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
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

            let ctx_attribs_31 = [
                EGL_CONTEXT_MAJOR_VERSION,
                3,
                EGL_CONTEXT_MINOR_VERSION,
                1,
                EGL_NONE,
            ];
            let ctx_attribs_30 = [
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
                    ctx_attribs_31.as_ptr(),
                )
            };
            if state.context == EGL_NO_CONTEXT {
                state.context = unsafe {
                    (state.procs.create_context)(
                        state.display,
                        config,
                        EGL_NO_CONTEXT,
                        ctx_attribs_30.as_ptr(),
                    )
                };
            }
            if state.context == EGL_NO_CONTEXT {
                let err = unsafe { (state.procs.get_error)() };
                bail!("eglCreateContext (ES 3.1/3.0) failed (EGL error 0x{err:04X})");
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

#[cfg(target_os = "windows")]
mod platform {
    use std::ffi::{CString, c_char, c_uint, c_void};
    use std::mem::transmute;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr;

    use anyhow::{Result, bail};

    type Hmodule = *mut c_void;
    type Handle = *mut c_void;
    type Dword = u32;
    type Bool = i32;
    type Hresult = i32;

    type EglBoolean = c_uint;
    type EglEnum = c_uint;
    type EglInt = i32;
    type EglAttrib = isize;
    type EglDisplay = *mut c_void;
    type EglConfig = *mut c_void;
    type EglSurface = *mut c_void;
    type EglContext = *mut c_void;
    type EglClientBuffer = *mut c_void;
    type EglDeviceExt = *mut c_void;
    type EglNativeDisplayType = *mut c_void;

    const LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR: Dword = 0x0000_0100;
    const LOAD_LIBRARY_SEARCH_DEFAULT_DIRS: Dword = 0x0000_1000;

    const D3D_DRIVER_TYPE_HARDWARE: u32 = 1;
    const D3D11_CREATE_DEVICE_BGRA_SUPPORT: u32 = 0x0000_0020;
    const D3D11_SDK_VERSION: u32 = 7;
    const D3D_FEATURE_LEVEL_11_1: u32 = 0xb100;
    const D3D_FEATURE_LEVEL_11_0: u32 = 0xb000;
    const D3D_FEATURE_LEVEL_10_1: u32 = 0xa100;
    const D3D_FEATURE_LEVEL_10_0: u32 = 0xa000;

    const DXGI_FORMAT_B8G8R8A8_UNORM: u32 = 87;
    const D3D11_USAGE_DEFAULT: u32 = 0;
    const D3D11_BIND_SHADER_RESOURCE: u32 = 0x8;
    const D3D11_BIND_RENDER_TARGET: u32 = 0x20;
    const D3D11_RESOURCE_MISC_SHARED: u32 = 0x2;

    const EGL_TRUE: EglBoolean = 1;
    const EGL_NO_DISPLAY: EglDisplay = ptr::null_mut();
    const EGL_NO_SURFACE: EglSurface = ptr::null_mut();
    const EGL_NO_CONTEXT: EglContext = ptr::null_mut();
    const EGL_NO_DEVICE_EXT: EglDeviceExt = ptr::null_mut();
    const EGL_DEFAULT_DISPLAY: EglNativeDisplayType = ptr::null_mut();

    const EGL_NONE: EglInt = 0x3038;
    const EGL_RED_SIZE: EglInt = 0x3024;
    const EGL_GREEN_SIZE: EglInt = 0x3023;
    const EGL_BLUE_SIZE: EglInt = 0x3022;
    const EGL_ALPHA_SIZE: EglInt = 0x3021;
    const EGL_SURFACE_TYPE: EglInt = 0x3033;
    const EGL_PBUFFER_BIT: EglInt = 0x0001;
    const EGL_BIND_TO_TEXTURE_RGBA: EglInt = 0x303A;
    const EGL_RENDERABLE_TYPE: EglInt = 0x3040;
    const EGL_OPENGL_ES3_BIT: EglInt = 0x0040;
    const EGL_WIDTH: EglInt = 0x3057;
    const EGL_HEIGHT: EglInt = 0x3056;
    const EGL_TEXTURE_FORMAT: EglInt = 0x3080;
    const EGL_TEXTURE_TARGET: EglInt = 0x3081;
    const EGL_TEXTURE_RGBA: EglInt = 0x305E;
    const EGL_TEXTURE_2D: EglInt = 0x305F;
    const EGL_CONTEXT_MAJOR_VERSION: EglInt = 0x3098;
    const EGL_CONTEXT_MINOR_VERSION: EglInt = 0x30FB;

    const EGL_PLATFORM_DEVICE_EXT: EglEnum = 0x313F;
    const EGL_D3D11_DEVICE_ANGLE: EglInt = 0x33A1;
    const EGL_PLATFORM_ANGLE_ANGLE: EglEnum = 0x3202;
    const EGL_PLATFORM_ANGLE_TYPE_ANGLE: EglInt = 0x3203;
    const EGL_PLATFORM_ANGLE_TYPE_D3D11_ANGLE: EglInt = 0x3208;
    const EGL_PLATFORM_ANGLE_TYPE_VULKAN_ANGLE: EglInt = 0x3450;
    const EGL_D3D_TEXTURE_2D_SHARE_HANDLE_ANGLE: EglEnum = 0x3200;

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    // IID_IDXGIResource = {035f3ab4-482e-4e50-b41f-8a7f8bd8960b}
    const IID_IDXGI_RESOURCE: Guid = Guid {
        data1: 0x035f_3ab4,
        data2: 0x482e,
        data3: 0x4e50,
        data4: [0xb4, 0x1f, 0x8a, 0x7f, 0x8b, 0xd8, 0x96, 0x0b],
    };

    #[repr(C)]
    struct D3d11Texture2dDesc {
        width: u32,
        height: u32,
        mip_levels: u32,
        array_size: u32,
        format: u32,
        sample_count: u32,
        sample_quality: u32,
        usage: u32,
        bind_flags: u32,
        cpu_access_flags: u32,
        misc_flags: u32,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum AngleBackendPreference {
        Auto,
        Vulkan,
        D3d11,
    }

    fn read_angle_backend_preference() -> (AngleBackendPreference, &'static str) {
        let raw = std::env::var("RUNE_ANGLE_BACKEND").unwrap_or_default();
        let trimmed = raw.trim().to_ascii_lowercase();
        match trimmed.as_str() {
            "" | "auto" => (AngleBackendPreference::Auto, "auto"),
            "vulkan" => (AngleBackendPreference::Vulkan, "vulkan"),
            "d3d11" => (AngleBackendPreference::D3d11, "d3d11"),
            other => {
                eprintln!(
                    "[upscale-bench] Unknown RUNE_ANGLE_BACKEND='{other}', defaulting to auto"
                );
                (AngleBackendPreference::Auto, "auto")
            }
        }
    }

    type FnD3d11CreateDevice = unsafe extern "system" fn(
        *mut c_void,
        u32,
        Hmodule,
        u32,
        *const u32,
        u32,
        u32,
        *mut *mut c_void,
        *mut u32,
        *mut *mut c_void,
    ) -> Hresult;

    type FnEglGetDisplay = unsafe extern "system" fn(EglNativeDisplayType) -> EglDisplay;
    type FnEglGetPlatformDisplayExt =
        unsafe extern "system" fn(EglEnum, *mut c_void, *const EglInt) -> EglDisplay;
    type FnEglCreateDeviceAngle =
        unsafe extern "system" fn(EglInt, *mut c_void, *const EglAttrib) -> EglDeviceExt;
    type FnEglReleaseDeviceAngle = unsafe extern "system" fn(EglDeviceExt) -> EglBoolean;
    type FnEglInitialize =
        unsafe extern "system" fn(EglDisplay, *mut EglInt, *mut EglInt) -> EglBoolean;
    type FnEglTerminate = unsafe extern "system" fn(EglDisplay) -> EglBoolean;
    type FnEglChooseConfig = unsafe extern "system" fn(
        EglDisplay,
        *const EglInt,
        *mut EglConfig,
        EglInt,
        *mut EglInt,
    ) -> EglBoolean;
    type FnEglCreateContext =
        unsafe extern "system" fn(EglDisplay, EglConfig, EglContext, *const EglInt) -> EglContext;
    type FnEglDestroyContext = unsafe extern "system" fn(EglDisplay, EglContext) -> EglBoolean;
    type FnEglCreatePbufferSurface =
        unsafe extern "system" fn(EglDisplay, EglConfig, *const EglInt) -> EglSurface;
    type FnEglCreatePbufferFromClientBuffer = unsafe extern "system" fn(
        EglDisplay,
        EglEnum,
        EglClientBuffer,
        EglConfig,
        *const EglInt,
    ) -> EglSurface;
    type FnEglDestroySurface = unsafe extern "system" fn(EglDisplay, EglSurface) -> EglBoolean;
    type FnEglMakeCurrent =
        unsafe extern "system" fn(EglDisplay, EglSurface, EglSurface, EglContext) -> EglBoolean;
    type FnEglGetError = unsafe extern "system" fn() -> EglInt;
    type FnEglGetProcAddress = unsafe extern "system" fn(*const c_char) -> *const c_void;
    type FnEglReleaseThread = unsafe extern "system" fn() -> EglBoolean;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleFileNameW(hmodule: Hmodule, filename: *mut u16, size: Dword) -> Dword;
        fn LoadLibraryExW(filename: *const u16, file: Handle, flags: Dword) -> Hmodule;
        fn LoadLibraryW(filename: *const u16) -> Hmodule;
        fn GetProcAddress(module: Hmodule, proc_name: *const c_char) -> *const c_void;
        fn FreeLibrary(module: Hmodule) -> Bool;
    }

    fn to_wide_nul(path: &Path) -> Vec<u16> {
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        wide.push(0);
        wide
    }

    fn load_dll_near_exe(dll_name: &str) -> Hmodule {
        let mut buf = vec![0u16; 4096];
        let len = unsafe { GetModuleFileNameW(ptr::null_mut(), buf.as_mut_ptr(), buf.len() as u32) }
            as usize;
        if len > 0 && len < buf.len() {
            let exe_str = String::from_utf16_lossy(&buf[..len]);
            if let Some(parent) = Path::new(&exe_str).parent() {
                let candidate = parent.join(dll_name);
                let wide = to_wide_nul(&candidate);
                let mod_handle = unsafe {
                    LoadLibraryExW(
                        wide.as_ptr(),
                        ptr::null_mut(),
                        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
                    )
                };
                if !mod_handle.is_null() {
                    return mod_handle;
                }
            }
        }
        let wide = to_wide_nul(Path::new(dll_name));
        unsafe { LoadLibraryW(wide.as_ptr()) }
    }

    unsafe fn load_proc(module: Hmodule, name: &str) -> Result<*const c_void> {
        let c_name = CString::new(name)?;
        let ptr = unsafe { GetProcAddress(module, c_name.as_ptr()) };
        if ptr.is_null() {
            bail!("Missing required ANGLE/Windows export '{name}'");
        }
        Ok(ptr)
    }

    unsafe fn com_release(obj: *mut c_void) {
        if obj.is_null() {
            return;
        }
        unsafe {
            let vtable = *(obj as *const *const *const c_void);
            let release_fn: unsafe extern "system" fn(*mut c_void) -> u32 =
                transmute(*vtable.add(2));
            release_fn(obj);
        }
    }

    unsafe fn d3d11_create_shared_1x1_texture(
        d3d_device: *mut c_void,
    ) -> std::result::Result<(*mut c_void, Handle), String> {
        let desc = D3d11Texture2dDesc {
            width: 1,
            height: 1,
            mip_levels: 1,
            array_size: 1,
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            sample_count: 1,
            sample_quality: 0,
            usage: D3D11_USAGE_DEFAULT,
            bind_flags: D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE,
            cpu_access_flags: 0,
            misc_flags: D3D11_RESOURCE_MISC_SHARED,
        };

        let mut tex: *mut c_void = ptr::null_mut();
        let hr = unsafe {
            let vtable = *(d3d_device as *const *const *const c_void);
            // ID3D11Device::CreateTexture2D is vtable slot 5.
            let create_tex_fn: unsafe extern "system" fn(
                *mut c_void,
                *const D3d11Texture2dDesc,
                *const c_void,
                *mut *mut c_void,
            ) -> Hresult = transmute(*vtable.add(5));
            create_tex_fn(d3d_device, &desc, ptr::null(), &mut tex)
        };
        if hr < 0 || tex.is_null() {
            return Err(format!(
                "1x1 probe CreateTexture2D failed (HRESULT 0x{:08X})",
                hr as u32
            ));
        }

        let mut dxgi_resource: *mut c_void = ptr::null_mut();
        let hr = unsafe {
            let vtable = *(tex as *const *const *const c_void);
            // IUnknown::QueryInterface is vtable slot 0.
            let qi_fn: unsafe extern "system" fn(
                *mut c_void,
                *const Guid,
                *mut *mut c_void,
            ) -> Hresult = transmute(*vtable);
            qi_fn(tex, &IID_IDXGI_RESOURCE, &mut dxgi_resource)
        };
        if hr < 0 || dxgi_resource.is_null() {
            unsafe { com_release(tex) };
            return Err(format!(
                "1x1 probe QueryInterface(IDXGIResource) failed (HRESULT 0x{:08X})",
                hr as u32
            ));
        }

        let mut shared_handle: Handle = ptr::null_mut();
        let hr = unsafe {
            let vtable = *(dxgi_resource as *const *const *const c_void);
            // IDXGIResource::GetSharedHandle is vtable slot 8.
            let get_handle_fn: unsafe extern "system" fn(*mut c_void, *mut Handle) -> Hresult =
                transmute(*vtable.add(8));
            get_handle_fn(dxgi_resource, &mut shared_handle)
        };
        unsafe { com_release(dxgi_resource) };
        if hr < 0 || shared_handle.is_null() {
            unsafe { com_release(tex) };
            return Err(format!(
                "1x1 probe IDXGIResource::GetSharedHandle failed (HRESULT 0x{:08X})",
                hr as u32
            ));
        }

        Ok((tex, shared_handle))
    }

    struct AngleProcs {
        get_display: FnEglGetDisplay,
        get_platform_display_ext: Option<FnEglGetPlatformDisplayExt>,
        create_device_angle: Option<FnEglCreateDeviceAngle>,
        release_device_angle: Option<FnEglReleaseDeviceAngle>,
        initialize: FnEglInitialize,
        terminate: FnEglTerminate,
        choose_config: FnEglChooseConfig,
        create_context: FnEglCreateContext,
        destroy_context: FnEglDestroyContext,
        create_pbuffer_surface: FnEglCreatePbufferSurface,
        create_pbuffer_from_client_buffer: FnEglCreatePbufferFromClientBuffer,
        destroy_surface: FnEglDestroySurface,
        make_current: FnEglMakeCurrent,
        get_error: FnEglGetError,
        get_proc_address: FnEglGetProcAddress,
        release_thread: Option<FnEglReleaseThread>,
    }

    impl AngleProcs {
        fn choose_es3_config_and_context(
            &self,
            display: EglDisplay,
        ) -> std::result::Result<(EglConfig, EglContext, i32), String> {
            let cfg_attribs = [
                EGL_SURFACE_TYPE,
                EGL_PBUFFER_BIT,
                EGL_BIND_TO_TEXTURE_RGBA,
                EGL_TRUE as EglInt,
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
            let ok = unsafe {
                (self.choose_config)(
                    display,
                    cfg_attribs.as_ptr(),
                    &mut config,
                    1,
                    &mut num_configs,
                ) == EGL_TRUE
                    && num_configs >= 1
                    && !config.is_null()
            };
            if !ok {
                let err = unsafe { (self.get_error)() };
                return Err(format!(
                    "eglChooseConfig (ES3) failed (EGL error 0x{err:04X})"
                ));
            }

            let mut gles_minor = 1;
            let ctx_attribs_31 = [
                EGL_CONTEXT_MAJOR_VERSION,
                3,
                EGL_CONTEXT_MINOR_VERSION,
                1,
                EGL_NONE,
            ];
            let mut context = unsafe {
                (self.create_context)(display, config, EGL_NO_CONTEXT, ctx_attribs_31.as_ptr())
            };
            if context == EGL_NO_CONTEXT {
                gles_minor = 0;
                let ctx_attribs_30 = [
                    EGL_CONTEXT_MAJOR_VERSION,
                    3,
                    EGL_CONTEXT_MINOR_VERSION,
                    0,
                    EGL_NONE,
                ];
                context = unsafe {
                    (self.create_context)(display, config, EGL_NO_CONTEXT, ctx_attribs_30.as_ptr())
                };
            }
            if context == EGL_NO_CONTEXT {
                let err = unsafe { (self.get_error)() };
                return Err(format!(
                    "eglCreateContext (ES3.1/3.0) failed (EGL error 0x{err:04X})"
                ));
            }
            Ok((config, context, gles_minor))
        }

        fn probe_d3d11_shared_handle_interop(
            &self,
            d3d_device: *mut c_void,
            display: EglDisplay,
            config: EglConfig,
            context: EglContext,
        ) -> std::result::Result<(), String> {
            let (tex, shared_handle) = unsafe { d3d11_create_shared_1x1_texture(d3d_device)? };
            let pbuffer_attribs = [
                EGL_WIDTH,
                1,
                EGL_HEIGHT,
                1,
                EGL_TEXTURE_FORMAT,
                EGL_TEXTURE_RGBA,
                EGL_TEXTURE_TARGET,
                EGL_TEXTURE_2D,
                EGL_NONE,
            ];
            let probe_surface = unsafe {
                (self.create_pbuffer_from_client_buffer)(
                    display,
                    EGL_D3D_TEXTURE_2D_SHARE_HANDLE_ANGLE,
                    shared_handle,
                    config,
                    pbuffer_attribs.as_ptr(),
                )
            };
            if probe_surface == EGL_NO_SURFACE {
                let err = unsafe { (self.get_error)() };
                unsafe { com_release(tex) };
                return Err(format!(
                    "1x1 probe eglCreatePbufferFromClientBuffer failed (EGL error 0x{err:04X})"
                ));
            }

            let made_current = unsafe {
                (self.make_current)(display, probe_surface, probe_surface, context) == EGL_TRUE
            };
            if !made_current {
                let err = unsafe { (self.get_error)() };
                unsafe {
                    (self.destroy_surface)(display, probe_surface);
                    com_release(tex);
                }
                return Err(format!(
                    "1x1 probe eglMakeCurrent failed (EGL error 0x{err:04X})"
                ));
            }

            unsafe {
                (self.make_current)(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
                (self.destroy_surface)(display, probe_surface);
                com_release(tex);
            }
            Ok(())
        }
    }

    pub struct HeadlessGl {
        d3d11_mod: Hmodule,
        egl_mod: Hmodule,
        gles_mod: Hmodule,
        procs: AngleProcs,
        d3d_device: *mut c_void,
        d3d_context: *mut c_void,
        egl_device: EglDeviceExt,
        display: EglDisplay,
        owns_display: bool,
        surface: EglSurface,
        context: EglContext,
    }

    impl HeadlessGl {
        fn try_init_vulkan(
            procs: &AngleProcs,
            d3d_device: *mut c_void,
            require_interop_probe: bool,
        ) -> std::result::Result<(EglDisplay, EglConfig, EglContext, i32, Option<String>), String>
        {
            let Some(get_platform) = procs.get_platform_display_ext else {
                return Err("eglGetPlatformDisplayEXT is unavailable".to_string());
            };
            let attribs = [
                EGL_PLATFORM_ANGLE_TYPE_ANGLE,
                EGL_PLATFORM_ANGLE_TYPE_VULKAN_ANGLE,
                EGL_NONE,
            ];
            let display = unsafe {
                get_platform(
                    EGL_PLATFORM_ANGLE_ANGLE,
                    EGL_DEFAULT_DISPLAY,
                    attribs.as_ptr(),
                )
            };
            if display == EGL_NO_DISPLAY {
                let err = unsafe { (procs.get_error)() };
                return Err(format!(
                    "eglGetPlatformDisplayEXT(Vulkan) failed (EGL error 0x{err:04X})"
                ));
            }

            let mut major = 0;
            let mut minor = 0;
            if unsafe { (procs.initialize)(display, &mut major, &mut minor) } != EGL_TRUE {
                let err = unsafe { (procs.get_error)() };
                return Err(format!(
                    "eglInitialize(Vulkan) failed (EGL error 0x{err:04X})"
                ));
            }

            let (config, context, gles_minor) = match procs.choose_es3_config_and_context(display) {
                Ok(v) => v,
                Err(e) => {
                    unsafe { (procs.terminate)(display) };
                    return Err(format!("Vulkan {e}"));
                }
            };

            let probe_result =
                procs.probe_d3d11_shared_handle_interop(d3d_device, display, config, context);
            match probe_result {
                Ok(()) => Ok((display, config, context, gles_minor, None)),
                Err(probe_err) => {
                    if require_interop_probe {
                        unsafe {
                            (procs.make_current)(
                                display,
                                EGL_NO_SURFACE,
                                EGL_NO_SURFACE,
                                EGL_NO_CONTEXT,
                            );
                            (procs.destroy_context)(display, context);
                            (procs.terminate)(display);
                        }
                        Err(probe_err)
                    } else {
                        Ok((display, config, context, gles_minor, Some(probe_err)))
                    }
                }
            }
        }

        fn init_d3d11(&mut self) -> Result<(EglConfig, i32)> {
            self.owns_display = false;
            if let (Some(create_dev), Some(get_platform)) = (
                self.procs.create_device_angle,
                self.procs.get_platform_display_ext,
            ) {
                self.egl_device =
                    unsafe { create_dev(EGL_D3D11_DEVICE_ANGLE, self.d3d_device, ptr::null()) };
                if self.egl_device != EGL_NO_DEVICE_EXT {
                    self.display = unsafe {
                        get_platform(EGL_PLATFORM_DEVICE_EXT, self.egl_device, ptr::null())
                    };
                    if self.display != EGL_NO_DISPLAY {
                        self.owns_display = true;
                    } else {
                        if let Some(release_dev) = self.procs.release_device_angle {
                            unsafe { release_dev(self.egl_device) };
                        }
                        self.egl_device = EGL_NO_DEVICE_EXT;
                    }
                }
            }
            if self.display == EGL_NO_DISPLAY
                && let Some(get_platform) = self.procs.get_platform_display_ext
            {
                let attribs = [
                    EGL_PLATFORM_ANGLE_TYPE_ANGLE,
                    EGL_PLATFORM_ANGLE_TYPE_D3D11_ANGLE,
                    EGL_NONE,
                ];
                self.display = unsafe {
                    get_platform(
                        EGL_PLATFORM_ANGLE_ANGLE,
                        EGL_DEFAULT_DISPLAY,
                        attribs.as_ptr(),
                    )
                };
            }
            if self.display == EGL_NO_DISPLAY {
                self.display = unsafe { (self.procs.get_display)(EGL_DEFAULT_DISPLAY) };
            }
            if self.display == EGL_NO_DISPLAY {
                let err = unsafe { (self.procs.get_error)() };
                bail!("ANGLE eglGetPlatformDisplayEXT(D3D11) failed (EGL error 0x{err:04X})");
            }

            let mut major = 0;
            let mut minor = 0;
            if unsafe { (self.procs.initialize)(self.display, &mut major, &mut minor) } != EGL_TRUE
            {
                let err = unsafe { (self.procs.get_error)() };
                self.display = EGL_NO_DISPLAY;
                self.owns_display = false;
                bail!("ANGLE eglInitialize(D3D11) failed (EGL error 0x{err:04X})");
            }

            let (config, context, gles_minor) = self
                .procs
                .choose_es3_config_and_context(self.display)
                .map_err(|e| anyhow::anyhow!("D3D11 {e}"))?;
            self.context = context;
            Ok((config, gles_minor))
        }

        pub fn create() -> Result<Self> {
            let egl_mod = load_dll_near_exe("libEGL.dll");
            if egl_mod.is_null() {
                bail!("Could not load libEGL.dll next to executable or on PATH");
            }
            let gles_mod = load_dll_near_exe("libGLESv2.dll");
            if gles_mod.is_null() {
                unsafe { FreeLibrary(egl_mod) };
                bail!("Could not load libGLESv2.dll next to executable or on PATH");
            }
            let d3d11_name = to_wide_nul(Path::new("d3d11.dll"));
            let d3d11_mod = unsafe { LoadLibraryW(d3d11_name.as_ptr()) };
            if d3d11_mod.is_null() {
                unsafe {
                    FreeLibrary(gles_mod);
                    FreeLibrary(egl_mod);
                }
                bail!("Could not load d3d11.dll");
            }

            let d3d11_create_device: FnD3d11CreateDevice =
                unsafe { transmute(load_proc(d3d11_mod, "D3D11CreateDevice")?) };

            let procs = unsafe {
                let get_proc_address: FnEglGetProcAddress =
                    transmute(load_proc(egl_mod, "eglGetProcAddress")?);
                let ext_proc = |name: &str| -> *const c_void {
                    CString::new(name)
                        .map(|c| get_proc_address(c.as_ptr()))
                        .unwrap_or(ptr::null())
                };
                let p_platform = ext_proc("eglGetPlatformDisplayEXT");
                let p_create_dev = ext_proc("eglCreateDeviceANGLE");
                let p_release_dev = ext_proc("eglReleaseDeviceANGLE");
                let p_release_thread =
                    GetProcAddress(egl_mod, CString::new("eglReleaseThread")?.as_ptr());

                AngleProcs {
                    get_display: transmute(load_proc(egl_mod, "eglGetDisplay")?),
                    get_platform_display_ext: (!p_platform.is_null())
                        .then(|| transmute(p_platform)),
                    create_device_angle: (!p_create_dev.is_null()).then(|| transmute(p_create_dev)),
                    release_device_angle: (!p_release_dev.is_null())
                        .then(|| transmute(p_release_dev)),
                    initialize: transmute(load_proc(egl_mod, "eglInitialize")?),
                    terminate: transmute(load_proc(egl_mod, "eglTerminate")?),
                    choose_config: transmute(load_proc(egl_mod, "eglChooseConfig")?),
                    create_context: transmute(load_proc(egl_mod, "eglCreateContext")?),
                    destroy_context: transmute(load_proc(egl_mod, "eglDestroyContext")?),
                    create_pbuffer_surface: transmute(load_proc(
                        egl_mod,
                        "eglCreatePbufferSurface",
                    )?),
                    create_pbuffer_from_client_buffer: transmute(load_proc(
                        egl_mod,
                        "eglCreatePbufferFromClientBuffer",
                    )?),
                    destroy_surface: transmute(load_proc(egl_mod, "eglDestroySurface")?),
                    make_current: transmute(load_proc(egl_mod, "eglMakeCurrent")?),
                    get_error: transmute(load_proc(egl_mod, "eglGetError")?),
                    get_proc_address,
                    release_thread: (!p_release_thread.is_null())
                        .then(|| transmute(p_release_thread)),
                }
            };

            let mut state = Self {
                d3d11_mod,
                egl_mod,
                gles_mod,
                procs,
                d3d_device: ptr::null_mut(),
                d3d_context: ptr::null_mut(),
                egl_device: EGL_NO_DEVICE_EXT,
                display: EGL_NO_DISPLAY,
                owns_display: false,
                surface: EGL_NO_SURFACE,
                context: EGL_NO_CONTEXT,
            };

            let levels = [
                D3D_FEATURE_LEVEL_11_1,
                D3D_FEATURE_LEVEL_11_0,
                D3D_FEATURE_LEVEL_10_1,
                D3D_FEATURE_LEVEL_10_0,
            ];
            let mut actual_level: u32 = D3D_FEATURE_LEVEL_11_0;
            let mut hr = unsafe {
                d3d11_create_device(
                    ptr::null_mut(),
                    D3D_DRIVER_TYPE_HARDWARE,
                    ptr::null_mut(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    levels.as_ptr(),
                    levels.len() as u32,
                    D3D11_SDK_VERSION,
                    &mut state.d3d_device,
                    &mut actual_level,
                    &mut state.d3d_context,
                )
            };
            if hr < 0 {
                hr = unsafe {
                    d3d11_create_device(
                        ptr::null_mut(),
                        D3D_DRIVER_TYPE_HARDWARE,
                        ptr::null_mut(),
                        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                        levels[1..].as_ptr(),
                        (levels.len() - 1) as u32,
                        D3D11_SDK_VERSION,
                        &mut state.d3d_device,
                        &mut actual_level,
                        &mut state.d3d_context,
                    )
                };
            }
            if hr < 0 || state.d3d_device.is_null() {
                bail!("D3D11CreateDevice failed (HRESULT 0x{:08X})", hr as u32);
            }

            let (pref, mode_name) = read_angle_backend_preference();
            let config = match pref {
                AngleBackendPreference::Auto => {
                    match Self::try_init_vulkan(&state.procs, state.d3d_device, true) {
                        Ok((display, cfg, ctx, gles_minor, _)) => {
                            state.display = display;
                            state.owns_display = true;
                            state.context = ctx;
                            eprintln!(
                                "[upscale-bench] ANGLE backend=Vulkan (RUNE_ANGLE_BACKEND={mode_name}), GLES 3.{gles_minor}, 1x1 D3D11 shared handle probe=PASS"
                            );
                            cfg
                        }
                        Err(reason) => {
                            eprintln!(
                                "[upscale-bench] ANGLE Vulkan unavailable ({reason}); falling back to D3D11"
                            );
                            let (cfg, gles_minor) = state.init_d3d11()?;
                            eprintln!(
                                "[upscale-bench] ANGLE backend=D3D11 (RUNE_ANGLE_BACKEND={mode_name}), GLES 3.{gles_minor}"
                            );
                            cfg
                        }
                    }
                }
                AngleBackendPreference::Vulkan => {
                    let (display, cfg, ctx, gles_minor, probe_err) =
                        Self::try_init_vulkan(&state.procs, state.d3d_device, false)
                            .map_err(|e| anyhow::anyhow!("Forced ANGLE Vulkan failed: {e}"))?;
                    state.display = display;
                    state.owns_display = true;
                    state.context = ctx;
                    match probe_err {
                        None => eprintln!(
                            "[upscale-bench] ANGLE backend=Vulkan (RUNE_ANGLE_BACKEND={mode_name}), GLES 3.{gles_minor}, 1x1 D3D11 shared handle probe=PASS"
                        ),
                        Some(err) => eprintln!(
                            "[upscale-bench] ANGLE backend=Vulkan (RUNE_ANGLE_BACKEND={mode_name}), GLES 3.{gles_minor}, 1x1 D3D11 shared handle probe=FAIL ({err}); continuing headless pbuffer bench"
                        ),
                    }
                    cfg
                }
                AngleBackendPreference::D3d11 => {
                    let (cfg, gles_minor) = state.init_d3d11()?;
                    eprintln!(
                        "[upscale-bench] ANGLE backend=D3D11 (RUNE_ANGLE_BACKEND={mode_name}), GLES 3.{gles_minor}"
                    );
                    cfg
                }
            };

            let pbuffer_attribs = [EGL_WIDTH, 1, EGL_HEIGHT, 1, EGL_NONE];
            state.surface = unsafe {
                (state.procs.create_pbuffer_surface)(
                    state.display,
                    config,
                    pbuffer_attribs.as_ptr(),
                )
            };
            if state.surface == EGL_NO_SURFACE {
                let err = unsafe { (state.procs.get_error)() };
                bail!("ANGLE eglCreatePbufferSurface (1x1) failed (EGL error 0x{err:04X})");
            }

            if unsafe {
                (state.procs.make_current)(
                    state.display,
                    state.surface,
                    state.surface,
                    state.context,
                )
            } != EGL_TRUE
            {
                let err = unsafe { (state.procs.get_error)() };
                bail!("ANGLE eglMakeCurrent failed (EGL error 0x{err:04X})");
            }

            Ok(state)
        }

        pub fn create_glow_context(&self) -> glow::Context {
            let get_proc = self.procs.get_proc_address;
            let gles_mod = self.gles_mod;
            unsafe {
                glow::Context::from_loader_function(|name| {
                    let Ok(c_name) = CString::new(name) else {
                        return ptr::null();
                    };
                    let proc = get_proc(c_name.as_ptr());
                    if !proc.is_null() {
                        return proc;
                    }
                    GetProcAddress(gles_mod, c_name.as_ptr())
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
                    if self.owns_display {
                        (self.procs.terminate)(self.display);
                    }
                }
                if self.egl_device != EGL_NO_DEVICE_EXT
                    && let Some(release_dev) = self.procs.release_device_angle
                {
                    release_dev(self.egl_device);
                }
                if let Some(release_thread) = self.procs.release_thread {
                    release_thread();
                }
                com_release(self.d3d_context);
                com_release(self.d3d_device);
                if !self.d3d11_mod.is_null() {
                    FreeLibrary(self.d3d11_mod);
                }
                if !self.gles_mod.is_null() {
                    FreeLibrary(self.gles_mod);
                }
                if !self.egl_mod.is_null() {
                    FreeLibrary(self.egl_mod);
                }
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
mod platform {
    use anyhow::{Result, bail};

    pub struct HeadlessGl;

    impl HeadlessGl {
        pub fn create() -> Result<Self> {
            bail!("upscale-bench headless EGL loader is only implemented for Linux and Windows")
        }

        pub fn create_glow_context(&self) -> glow::Context {
            unreachable!()
        }
    }
}
