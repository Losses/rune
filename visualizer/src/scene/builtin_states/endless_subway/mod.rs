//! Endless Subway built-in visualizer state.
//!
//! Runs a procedural infinite first-person subway passage with beat-reactive
//! lighting waves, accent blackouts, album cover poster swaps, shifting station
//! themes (Kept, Rusted, Abandoned, Otherworld, Void, Old Days), rain and flood
//! weather systems, and a multi-threaded CPU 3D software rasterizer emitting a
//! `CpuSurface` with one RGBA8 texel (`A = 255`) per art pixel.

pub mod atlas;
pub mod covers;
pub mod glyphs;
pub mod math;
pub mod post;
pub mod raster;
pub mod shade;
pub mod sim;
pub mod world;

use std::sync::OnceLock;
#[cfg(not(test))]
use std::time::{SystemTime, UNIX_EPOCH};

use crate::scene::rv::{DeviceTier, UpdateContext};

use self::atlas::Atlas;
use self::covers::CoverBank;
use self::math::{CS, EV_ACCENT, EV_KICK, WIN};
use self::raster::{FrameParams, Rasterizer};
use self::sim::{
    BeatState, CamState, FloatManager, FloodState, FogState, ParticleSystem, PosterManager,
    RainState, SubwayTimeline, update_lights,
};
use self::world::{HUES, World};

// `scene.toml` input indices
const IN_ENERGY: usize = 0;
const IN_LOW: usize = 1;
const IN_MID: usize = 2;
const IN_HIGH: usize = 3;
const IN_IMPACT: usize = 4;

// `scene.toml` param indices
const PM_SKIN: usize = 0;
const PM_WALK_SPEED: usize = 1;
const PM_WEATHER: usize = 2;

#[inline]
fn inp(ctx: &UpdateContext, idx: usize) -> f32 {
    ctx.inputs.get(idx).copied().unwrap_or(0.0)
}

#[inline]
fn prm(ctx: &UpdateContext, idx: usize, default: f32) -> f32 {
    ctx.params.get(idx).copied().unwrap_or(default)
}

/// Process-lifetime session seed: deterministic in tests, randomized per app launch.
fn session_seed() -> u32 {
    static SEED: OnceLock<u32> = OnceLock::new();
    *SEED.get_or_init(|| {
        #[cfg(test)]
        {
            2025_0519
        }
        #[cfg(not(test))]
        {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0);
            let s = (nanos as u32) ^ ((nanos >> 32) as u32).wrapping_mul(0x9E37_79B9);
            if s == 0 { 2025_0519 } else { s }
        }
    })
}

#[derive(Clone, Copy)]
struct TierBudget {
    quality: u8,
    bloom_levels: u8,
    water_grid: usize,
    max_parts: usize,
    threads: usize,
}

impl TierBudget {
    fn for_tier(tier: DeviceTier) -> Self {
        match tier {
            DeviceTier::T0 => Self {
                quality: 0,
                bloom_levels: 1,
                water_grid: 49,
                max_parts: 250,
                threads: 2,
            },
            DeviceTier::T1 => Self {
                quality: 0,
                bloom_levels: 1,
                water_grid: 65,
                max_parts: 450,
                threads: 2,
            },
            DeviceTier::T2 | DeviceTier::T3 => Self {
                quality: 1,
                bloom_levels: 2,
                water_grid: 97,
                max_parts: 900,
                threads: 4,
            },
        }
    }
}

struct SubwayRuntime {
    atlas: Atlas,
    covers: CoverBank,
    world: World,
    rasterizer: Rasterizer,
    dyn_lights: Vec<[f32; 4]>,
    timeline: SubwayTimeline,
    beats: BeatState,
    posters: PosterManager,
    cam: CamState,
    flood: FloodState,
    rain: RainState,
    floats: FloatManager,
    parts: ParticleSystem,
    fog: FogState,
    wall: f32,
    last_skin_param: i32,
    last_song_seed: u32,
    last_eval_t: f32,
    last_had_chart: bool,
    last_rebase_count: u32,
    kick_count: u32,
}

#[derive(Default)]
pub struct EndlessSubwayState {
    rt: Option<SubwayRuntime>,
}

impl EndlessSubwayState {
    /// Choose tier-appropriate art resolution matching `City Craft` (`pixel_city`)
    /// so `pixel_city_post.frag` scales integer pixel-art 1:1 with zero shimmer.
    pub fn art_dimensions(res_w: f32, res_h: f32, tier: DeviceTier) -> (usize, usize, f32) {
        let (min_scale, max_w, max_h) = match tier {
            DeviceTier::T0 => (3.0f32, 221usize, 166usize),
            DeviceTier::T1 => (3.0f32, 321usize, 181usize),
            DeviceTier::T2 => (3.0f32, 421usize, 237usize),
            DeviceTier::T3 => (3.0f32, 481usize, 271usize),
        };
        let need_x = (res_w / (max_w.saturating_sub(1).max(1) as f32)).ceil();
        let need_y = (res_h / (max_h.saturating_sub(1).max(1) as f32)).ceil();
        let px_scale = min_scale.max(need_x).max(need_y).clamp(2.0, 12.0);
        let aw = ((res_w / px_scale).ceil() as usize + 1).clamp(96, max_w);
        let ah = ((res_h / px_scale).ceil() as usize + 1).clamp(64, max_h);
        (aw, ah, px_scale)
    }

    pub fn update(&mut self, ctx: &mut UpdateContext) -> Vec<f32> {
        let dt = ctx.dt().clamp(0.0, 0.1);
        let (art_w, art_h, px_scale) = Self::art_dimensions(
            ctx.frame.resolution.0,
            ctx.frame.resolution.1,
            ctx.frame.tier,
        );
        let budget = TierBudget::for_tier(ctx.frame.tier);

        let skin_param = prm(ctx, PM_SKIN, 0.0).round() as i32;
        let skin_lock = if skin_param <= 0 {
            -1
        } else {
            (skin_param - 1).clamp(0, 5)
        };
        let walk_speed = prm(ctx, PM_WALK_SPEED, 1.0).clamp(0.5, 1.6);
        let weather_param = prm(ctx, PM_WEATHER, 0.0).round() as i32;

        let rt = self.rt.get_or_insert_with(|| {
            let seed = session_seed();
            let atlas = Atlas::build();
            let covers = CoverBank::new(seed);
            let world = World::new(seed, &atlas, skin_lock);
            let rasterizer = Rasterizer::new(art_w, art_h, budget.threads);
            SubwayRuntime {
                atlas,
                covers,
                world,
                rasterizer,
                dyn_lights: vec![[0.0; 4]; WIN * WIN],
                timeline: SubwayTimeline::new(),
                beats: BeatState::new(),
                posters: PosterManager::new(),
                cam: CamState::new(),
                flood: FloodState::new(),
                rain: RainState::new(),
                floats: FloatManager::new(),
                parts: ParticleSystem::new(),
                fog: FogState::new(),
                wall: 0.0,
                last_skin_param: skin_param,
                last_song_seed: ctx.frame.song_seed,
                last_eval_t: -1.0,
                last_had_chart: ctx.chart.is_some(),
                last_rebase_count: 0,
                kick_count: 0,
            }
        });

        rt.wall += dt;

        // Presentation lead compensates ~1.5 frames of async rinf + texture upload latency.
        let lead = match ctx.frame.tier {
            DeviceTier::T0 => 0.050,
            DeviceTier::T1 => 0.035,
            DeviceTier::T2 | DeviceTier::T3 => 0.022,
        };
        let eval_t = if ctx.frame.song > 0.0 {
            ctx.frame.song + lead
        } else {
            rt.wall
        };

        // Re-anchor timeline cleanly on first frame, song switch, backward seek, or chart arrival.
        let has_chart = ctx.chart.is_some();
        let song_switched = ctx.frame.song_seed != 0
            && rt.last_song_seed != 0
            && ctx.frame.song_seed != rt.last_song_seed;
        let jumped_back = rt.last_eval_t >= 0.0 && eval_t < rt.last_eval_t - 0.35;
        let chart_arrived = has_chart && !rt.last_had_chart;
        if ctx.frame.first || song_switched || jumped_back || chart_arrived {
            rt.timeline.reset(eval_t);
            if ctx.frame.first {
                rt.beats = BeatState::new();
            }
        }
        if ctx.frame.song_seed != 0 {
            rt.last_song_seed = ctx.frame.song_seed;
        }
        rt.last_eval_t = eval_t;
        rt.last_had_chart = has_chart;

        // Apply skin lock changes immediately and trigger a brief blackout dip when locking a theme.
        if skin_param != rt.last_skin_param {
            rt.last_skin_param = skin_param;
            rt.world.lock_skin(skin_lock, &rt.atlas);
            rt.posters
                .refresh_all(&rt.world, eval_t, &mut || rt.covers.pick());
            if skin_lock >= 0 {
                rt.beats.acc_t = eval_t;
            }
        }

        // Sync external album cover art if updated.
        if let Some(cb) = ctx.cover_bytes
            && rt.covers.sync_external(cb)
        {
            rt.posters
                .refresh_all(&rt.world, eval_t, &mut || rt.covers.pick());
        }

        // Pump musical events from chart or live BPM fallback.
        let fired = rt.timeline.pump(
            eval_t,
            ctx.chart,
            ctx.music.tempo,
            inp(ctx, IN_ENERGY),
            inp(ctx, IN_LOW),
            inp(ctx, IN_MID),
            inp(ctx, IN_HIGH),
            inp(ctx, IN_IMPACT) > 0.5,
        );

        let mut accent_fired = false;
        for (ev_t, ev_kind, ev_strength) in fired {
            rt.beats.fire(ev_t, ev_kind, ev_strength);
            match ev_kind {
                EV_KICK => {
                    rt.kick_count = rt.kick_count.wrapping_add(1);
                    if rt.kick_count.is_multiple_of(8) {
                        rt.posters
                            .reveal_next(&rt.world, rt.cam.s, eval_t, &mut || rt.covers.pick());
                    }
                }
                EV_ACCENT => {
                    accent_fired = true;
                    rt.posters
                        .swap_all(&rt.world, eval_t, &mut || rt.covers.pick());
                }
                _ => {}
            }
        }

        // Advance walking camera and world generation.
        let (eye, fwd) = rt.cam.walk(
            dt,
            eval_t,
            rt.wall,
            walk_speed,
            ctx.music.tempo,
            &rt.beats,
            &mut rt.world,
            &rt.atlas,
            &mut rt.flood,
            &mut rt.parts,
        );

        // Prune poster map if world rebased.
        if rt.world.rebase_count != rt.last_rebase_count {
            rt.last_rebase_count = rt.world.rebase_count;
            rt.posters.rebase(&rt.world);
        }

        // Map weather parameter: 0=Auto, 1=Clear, 2=Rain, 3=Flood.
        let (flood_force, rain_force) = match weather_param {
            1 => {
                // Clear: stop both rain and flood
                rt.rain.active = false;
                (2, 1)
            }
            2 => (2, 2), // Rain: drain flood, hold rain
            3 => (1, 1), // Flood: trigger & hold flood, no auto rain
            _ => (0, 0), // Auto
        };

        rt.flood.step_flood(
            dt,
            rt.wall,
            eye,
            fwd,
            accent_fired,
            flood_force,
            &mut rt.parts,
            budget.max_parts,
        );
        rt.rain.step_rain(dt, rt.wall, accent_fired, rain_force);

        let prop_instances = rt.floats.step_props(
            dt,
            rt.wall,
            &rt.world,
            &rt.flood,
            &mut rt.parts,
            budget.max_parts,
        );
        let particles = rt.parts.step_parts(
            dt,
            rt.wall,
            eye,
            &rt.world,
            &rt.flood,
            &rt.rain,
            budget.max_parts,
        );
        rt.fog.step_fog(dt, eye, rt.cam.s, &rt.world);

        // Update dynamic lights & poster crossfade buffer.
        update_lights(&rt.world, &rt.beats, rt.cam.s, eval_t, &mut rt.dyn_lights);
        rt.posters.sync(&rt.world, eval_t, &mut || rt.covers.pick());

        // Compute per-frame shader uniforms.
        let acc_u = eval_t - rt.beats.acc_t;
        let flash = if (0.0..0.14).contains(&acc_u) {
            (-acc_u / 0.045).exp()
        } else {
            0.0
        };
        let pw_near = rt.beats.accent_at(eval_t, 0.0);
        let emer = (1.0 - pw_near).clamp(0.0, 1.0);
        let kick_age = eval_t - rt.beats.kick_t;
        let kick_env = if (0.0..0.35).contains(&kick_age) {
            rt.beats.kick_s * (-kick_age / 0.14).exp()
        } else {
            0.0
        };
        let poster_glow = (0.35 + 0.65 * kick_env + 0.25 * inp(ctx, IN_ENERGY)).clamp(0.0, 1.6);
        let sign = (pw_near * (0.85 + 0.30 * inp(ctx, IN_HIGH))).clamp(0.0, 1.6);

        let ci = (eye[0] / CS).floor() as i32;
        let cj = (eye[2] / CS).floor() as i32;
        let hue = rt.world.cell_at(ci, cj).map(|c| c.hue).unwrap_or(HUES[0]);
        let under = if rt.flood.water_at(eye[0], eye[2]) > eye[1] {
            1.0
        } else {
            0.0
        };

        let frame_params = FrameParams {
            eye,
            target: [eye[0] + fwd[0], eye[1] + fwd[1], eye[2] + fwd[2]],
            time: eval_t,
            wtime: rt.wall,
            quality: budget.quality,
            sign,
            emer,
            poster_glow,
            flash,
            fog: rt.fog.color,
            hue,
            sky: rt.world.has_void_visible(),
            bloom_levels: budget.bloom_levels,
            water: rt.flood.water_vec4(),
            bore: rt.flood.bore,
            under,
            rain: rt.rain.rain_vec2(),
            water_grid: budget.water_grid,
            threads: budget.threads,
        };

        rt.rasterizer.resize(art_w, art_h);
        let surface = rt.rasterizer.render(
            &rt.world,
            &rt.atlas,
            &rt.covers,
            &rt.dyn_lights,
            &rt.posters.slot_buf,
            prop_instances,
            particles,
            &frame_params,
        );
        ctx.surface = Some(surface);

        // Exact 7-float `uHead` contract for `pixel_city_post.frag`:
        // [0] artW, [1] artH, [2] fracX, [3] fracY, [4] pxScale, [5] screenW, [6] screenH.
        vec![
            art_w as f32,
            art_h as f32,
            0.0,
            0.0,
            px_scale,
            ctx.frame.resolution.0,
            ctx.frame.resolution.1,
        ]
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::time::Instant;

    use image::{ImageFormat, Rgba, RgbaImage};

    use crate::scene::inputs::MusicValues;
    use crate::scene::rv::{
        CoverBytes, CpuSurface, FrameInfo, LookInfo, ShotInfo, UpdateContext, v2, v4,
    };

    use super::*;

    fn run_frame(
        st: &mut EndlessSubwayState,
        index: u32,
        dt: f32,
        skin: f32,
        weather: f32,
        tier: DeviceTier,
        resolution: (f32, f32),
        cover_bytes: Option<&CoverBytes>,
    ) -> (Vec<f32>, CpuSurface) {
        let music = MusicValues {
            tempo: 120.0,
            ..Default::default()
        };
        let inputs = [0.65, 0.75, 0.5, 0.45, if index == 3 { 1.0 } else { 0.0 }];
        let params = [skin, 1.0, weather];
        let mut post = vec![0.0f32; 18];
        let t = index as f32 * dt;
        let mut ctx = UpdateContext {
            frame: FrameInfo {
                time: t,
                dt,
                index,
                first: index == 0,
                resolution: v2(resolution.0, resolution.1),
                aspect: resolution.0 / resolution.1,
                seed: index + 1,
                accent: v4(0.0, 0.0, 0.0, 0.0),
                covers: if cover_bytes.is_some() { 1 } else { 0 },
                quality: 1.0,
                tier,
                song: t,
                song_seed: 99,
            },
            music: &music,
            inputs: &inputs,
            params: &params,
            shot: ShotInfo::default(),
            look: LookInfo::default(),
            spectrum: &[],
            waveform: &[],
            post: &mut post,
            chart: None,
            surface: None,
            cover_bytes,
        };
        let floats = st.update(&mut ctx);
        let surf = ctx.surface.expect("Endless Subway must emit CpuSurface");
        (floats, surf)
    }

    fn assert_valid_surface(surf: &CpuSurface, label: &str) {
        assert!(
            surf.width > 0 && surf.height > 0,
            "{label}: empty dimensions"
        );
        assert_eq!(
            surf.rgba.len(),
            (surf.width * surf.height * 4) as usize,
            "{label}: RGBA8 buffer length mismatch"
        );
        let mut min_r = 255u8;
        let mut max_r = 0u8;
        let mut min_g = 255u8;
        let mut max_g = 0u8;
        let mut min_b = 255u8;
        let mut max_b = 0u8;
        for px in surf.rgba.chunks_exact(4) {
            assert_eq!(px[3], 255, "{label}: alpha must be 255");
            min_r = min_r.min(px[0]);
            max_r = max_r.max(px[0]);
            min_g = min_g.min(px[1]);
            max_g = max_g.max(px[1]);
            min_b = min_b.min(px[2]);
            max_b = max_b.max(px[2]);
        }
        let spread = (max_r - min_r) as u32 + (max_g - min_g) as u32 + (max_b - min_b) as u32;
        assert!(
            spread > 20,
            "{label}: rendered frame appears blank/uniform (spread={spread})"
        );
    }

    #[test]
    fn renders_all_skins_and_weather_modes_cleanly() {
        let mut st = EndlessSubwayState::default();
        let res = (1280.0, 720.0);
        let mut idx = 0u32;

        // Test all 6 locked skins: Kept (1) .. Old Days (6)
        for skin in 1..=6 {
            let (head, surf) = run_frame(
                &mut st,
                idx,
                1.0 / 30.0,
                skin as f32,
                1.0, // Clear
                DeviceTier::T1,
                res,
                None,
            );
            assert_eq!(head.len(), 7);
            assert_valid_surface(&surf, &format!("skin={skin}"));
            idx += 1;
        }

        // Test Rain mode over several frames
        for _ in 0..4 {
            let (_head, surf) = run_frame(
                &mut st,
                idx,
                1.0 / 30.0,
                1.0,
                2.0, // Rain
                DeviceTier::T1,
                res,
                None,
            );
            assert_valid_surface(&surf, "weather=Rain");
            idx += 1;
        }

        // Test Flood mode over several frames
        for _ in 0..6 {
            let (_head, surf) = run_frame(
                &mut st,
                idx,
                0.08,
                1.0,
                3.0, // Flood
                DeviceTier::T1,
                res,
                None,
            );
            assert_valid_surface(&surf, "weather=Flood");
            idx += 1;
        }
    }

    #[test]
    fn cover_bank_sync_external_decodes_real_png() {
        let mut img = RgbaImage::new(8, 8);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = if (x + y) % 2 == 0 {
                Rgba([240, 30, 50, 255])
            } else {
                Rgba([20, 200, 220, 255])
            };
        }
        let mut png_bytes = Vec::new();
        img.write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
            .expect("encode test PNG");

        let mut bank = CoverBank::new(12345);
        let cb = CoverBytes {
            playing: Some(png_bytes.into()),
            random: Vec::new().into(),
            version: 1,
        };
        assert!(
            bank.sync_external(&cb),
            "sync_external should report change"
        );
        assert!(
            !bank.sync_external(&cb),
            "sync_external with same version should be a no-op"
        );
        let layer = bank.pick() as usize;
        let avg = bank.avg_color(layer);
        assert!(
            avg[0] > 0.1 && avg[1] > 0.1 && avg[2] > 0.1,
            "decoded cover avg color should reflect bright PNG: {avg:?}"
        );
    }

    #[test]
    #[ignore]
    fn bench_t3_frame() {
        let res = (1920.0, 1080.0);
        let cases: &[(&str, f32, f32, DeviceTier, (f32, f32))] = &[
            ("T3 Kept", 1.0, 1.0, DeviceTier::T3, res),
            ("T3 Rusted", 2.0, 1.0, DeviceTier::T3, res),
            ("T3 Abandoned", 3.0, 1.0, DeviceTier::T3, res),
            ("T3 Otherworld", 4.0, 1.0, DeviceTier::T3, res),
            ("T3 Void", 5.0, 1.0, DeviceTier::T3, res),
            ("T3 Old Days", 6.0, 1.0, DeviceTier::T3, res),
            ("T3 Rain", 1.0, 2.0, DeviceTier::T3, res),
            ("T3 Flood", 1.0, 3.0, DeviceTier::T3, res),
            ("T2 Kept", 1.0, 1.0, DeviceTier::T2, res),
            ("T1 Kept", 1.0, 1.0, DeviceTier::T1, res),
            ("T0 Kept", 1.0, 1.0, DeviceTier::T0, res),
        ];

        for &(label, skin, weather, tier, r) in cases {
            let mut st = EndlessSubwayState::default();
            // Warm up (longer for Flood so water rises into view)
            let warm = if weather == 3.0 { 30u32 } else { 6u32 };
            let warm_dt = if weather == 3.0 { 0.1 } else { 1.0 / 60.0 };
            for i in 0..warm {
                let _ = run_frame(&mut st, i, warm_dt, skin, weather, tier, r, None);
            }
            let n = 40u32;
            let mut sum_dl = 0.0;
            let mut sum_mir = 0.0;
            let mut sum_mb = 0.0;
            let mut sum_vis = 0.0;
            let mut sum_shd = 0.0;
            let mut sum_cut = 0.0;
            let mut sum_sky = 0.0;
            let mut sum_wp = 0.0;
            let mut sum_post = 0.0;
            let t0 = Instant::now();
            for i in warm..(warm + n) {
                let _ = run_frame(&mut st, i, 1.0 / 60.0, skin, weather, tier, r, None);
                if let Some(ref rt) = st.rt {
                    let tm = rt.rasterizer.last_timings;
                    sum_dl += tm.draw_list_ms;
                    sum_mir += tm.mirror_ms;
                    sum_mb += tm.main_build_bin_ms;
                    sum_vis += tm.main_vis_ms;
                    sum_shd += tm.main_shade_ms;
                    sum_cut += tm.main_cut_ms;
                    sum_sky += tm.sky_ms;
                    sum_wp += tm.water_part_ms;
                    sum_post += tm.post_ms;
                }
            }
            let total_ms = t0.elapsed().as_secs_f64() * 1000.0 / n as f64;
            let nf = n as f64;
            let render_ms = (sum_dl
                + sum_mir
                + sum_mb
                + sum_vis
                + sum_shd
                + sum_cut
                + sum_sky
                + sum_wp
                + sum_post)
                / nf;
            let sim_ms = (total_ms - render_ms).max(0.0);
            println!(
                "{label:<14} | total={total_ms:6.2}ms | sim={sim_ms:4.2} dl={dl:4.2} bld={mb:4.2} vis={vis:4.2} shd={shd:5.2} cut={cut:4.2} sky={sky:4.2} wp={wp:4.2} post={post:4.2}",
                dl = sum_dl / nf,
                mb = sum_mb / nf,
                vis = sum_vis / nf,
                shd = sum_shd / nf,
                cut = sum_cut / nf,
                sky = sum_sky / nf,
                wp = sum_wp / nf,
                post = sum_post / nf,
            );
        }

        // Apples-to-apples City Craft (pixel_city) reference benchmark on the same machine
        use crate::scene::builtin_states::pixel_city::PixelCityState;
        let pc_cases: &[(&str, f32, DeviceTier)] = &[
            ("PC T3 Day", 12.0, DeviceTier::T3),
            ("PC T3 Night", 21.5, DeviceTier::T3),
            ("PC T2 Night", 21.5, DeviceTier::T2),
            ("PC T1 Night", 21.5, DeviceTier::T1),
            ("PC T0 Night", 21.5, DeviceTier::T0),
        ];
        for &(label, hour, tier) in pc_cases {
            let mut pc = PixelCityState::default();
            let music = MusicValues {
                tempo: 120.0,
                ..Default::default()
            };
            let inputs = [0.65, 0.75, 0.5, 0.45, 0.0];
            let params = [hour, 0.0, 0.0, 0.0];
            let mut post = vec![0.0f32; 32];
            let mut run_pc = |i: u32| {
                let dt = 1.0 / 60.0;
                let t = i as f32 * dt;
                let mut ctx = UpdateContext {
                    frame: FrameInfo {
                        time: t,
                        dt,
                        index: i,
                        first: i == 0,
                        resolution: v2(res.0, res.1),
                        aspect: res.0 / res.1,
                        seed: i + 1,
                        accent: v4(0.0, 0.0, 0.0, 0.0),
                        covers: 0,
                        quality: 1.0,
                        tier,
                        song: t,
                        song_seed: 99,
                    },
                    music: &music,
                    inputs: &inputs,
                    params: &params,
                    shot: ShotInfo::default(),
                    look: LookInfo::default(),
                    spectrum: &[],
                    waveform: &[],
                    post: &mut post,
                    chart: None,
                    surface: None,
                    cover_bytes: None,
                };
                pc.update(&mut ctx);
            };
            for i in 0..6u32 {
                run_pc(i);
            }
            let n = 40u32;
            let t0 = Instant::now();
            for i in 6..(6 + n) {
                run_pc(i);
            }
            let ms = t0.elapsed().as_secs_f64() * 1000.0 / n as f64;
            println!("{label:<14} | total={ms:6.2}ms | (City Craft reference)");
        }
    }
}
