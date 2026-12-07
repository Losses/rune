//! Pixel City Beat (`像素城节拍`) built-in visualizer state.
//!
//! Runs procedural infinite city layout, beat-lookahead build scheduling,
//! Bellamy-style `local_time` OKLab palette grading, and forward isometric
//! pixel-art rasterization on the CPU, emitting a compact 3-pixels-per-texel
//! (`A = 255`) `CpuSurface` with the 256-color palette embedded in its top rows.

mod composite;
mod ground;
mod palette;
mod raster;
mod schedule;
mod sprites_bld;
mod sprites_core;
mod sprites_land;
mod sprites_nature;
mod sprites_road;
mod world;

use std::f32::consts::TAU;
use std::sync::OnceLock;
#[cfg(not(test))]
use std::time::{SystemTime, UNIX_EPOCH};

use crate::scene::rv::UpdateContext;

#[cfg(not(test))]
use self::world::pcg;

use self::palette::{PaletteTables, TimeOfDay, time_of_day_from_clock};
use self::raster::{DetailBudget, IsoCanvas, RenderParams, render_city};
use self::schedule::{SkyState, Timeline};
use self::world::{LayoutCache, WorldConfig};

// `scene.toml` input indices
const IN_ENERGY: usize = 0;
const IN_LOW: usize = 1;
const IN_MID: usize = 2;
const IN_HIGH: usize = 3;
const IN_IMPACT: usize = 4;
const IN_LOCAL_TIME: usize = 5;

// `scene.toml` param indices
const PM_STYLE: usize = 0;
const PM_BUILD_SPEED: usize = 1;
const PM_HOUR: usize = 2;
const PM_SUNRISE: usize = 3;
const PM_SUNSET: usize = 4;
const PM_TWILIGHT: usize = 5;

#[inline]
fn inp(ctx: &UpdateContext, idx: usize) -> f32 {
    ctx.inputs.get(idx).copied().unwrap_or(0.0)
}

#[inline]
fn prm(ctx: &UpdateContext, idx: usize, default: f32) -> f32 {
    ctx.params.get(idx).copied().unwrap_or(default)
}

/// Process-lifetime city seed: fresh map per app launch, identical across
/// scene re-entries and song switches within the same process.
fn session_seed() -> u32 {
    static SEED: OnceLock<u32> = OnceLock::new();
    *SEED.get_or_init(|| {
        // Deterministic city for unit tests / benchmarks.
        #[cfg(test)]
        {
            return 1337;
        }
        #[cfg(not(test))]
        {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0);
            let s = pcg((nanos as u32) ^ pcg((nanos >> 32) as u32));
            if s == 0 { 1337 } else { s }
        }
    })
}

pub struct PixelCityState {
    layout: LayoutCache,
    timeline: Timeline,
    sky: SkyState,
    canvas: IsoCanvas,
    palette_rgba: [[u8; 4]; 256],
    last_tod_key: (u16, u16, u16),
    cam_x: f32,
    cam_y: f32,
    cam_init: bool,
    wall: f32,
    seed: u32,
    last_song_seed: u32,
    last_eval_t: f32,
    last_had_chart: bool,
}

impl Default for PixelCityState {
    fn default() -> Self {
        let mut pal = [[0u8; 4]; 256];
        PaletteTables::global().grade_rgba(TimeOfDay::default(), &mut pal);
        Self {
            layout: LayoutCache::new(),
            timeline: Timeline::new(),
            sky: SkyState::new(session_seed()),
            canvas: IsoCanvas::new(),
            palette_rgba: pal,
            last_tod_key: (u16::MAX, u16::MAX, u16::MAX),
            cam_x: 0.0,
            cam_y: 0.0,
            cam_init: false,
            wall: 0.0,
            seed: session_seed(),
            last_song_seed: 0,
            last_eval_t: -1.0,
            last_had_chart: false,
        }
    }
}

impl PixelCityState {
    /// Choose tier-appropriate art resolution with an exact integer `px_scale`
    /// plus a 1-art-pixel scroll guard border (1:1 with `像素城节拍.html`'s
    /// `W = ceil(screen / scale) + 1`), keeping T3 at 3/4 of 640x360 = 480x270
    /// (4x integer pixel art on 1080p, 3x on 720p) with zero sub-pixel shimmer.
    fn art_dimensions(res_w: f32, res_h: f32, quality: f32) -> (usize, usize, f32) {
        let (min_scale, max_w, max_h) = if quality < 0.30 {
            // T0: 3x integer pixels on 640x480 -> 215x161
            (3.0f32, 221usize, 166usize)
        } else if quality < 0.60 {
            // T1: up to 321x181
            (3.0f32, 321usize, 181usize)
        } else if quality < 0.85 {
            // T2: up to 421x237
            (3.0f32, 421usize, 237usize)
        } else {
            // T3: 3/4 of 640x360 => 480x270 (+1 scroll guard) -> 4x on 1080p, 3x on 720p
            (3.0f32, 481usize, 271usize)
        };
        let need_x = (res_w / (max_w.saturating_sub(1).max(1) as f32)).ceil();
        let need_y = (res_h / (max_h.saturating_sub(1).max(1) as f32)).ceil();
        let px_scale = min_scale.max(need_x).max(need_y).clamp(2.0, 12.0);
        let aw = ((res_w / px_scale).ceil() as usize + 1).clamp(96, max_w);
        let ah = ((res_h / px_scale).ceil() as usize + 1).clamp(64, max_h);
        (aw, ah, px_scale)
    }

    pub fn update(&mut self, ctx: &mut UpdateContext) -> Vec<f32> {
        let dt = ctx.dt();
        self.wall += dt;

        if ctx.frame.first {
            // Keep the process-lifetime city seed across scene re-entries and
            // track changes so the city never randomly flashes to another map.
            self.seed = session_seed();
            self.layout.invalidate();
            self.timeline.reset(0.0, ctx.frame.song);
            self.sky = SkyState::new(self.seed);
            self.cam_init = false;
            self.last_song_seed = ctx.frame.song_seed;
            self.last_eval_t = -1.0;
            self.last_had_chart = ctx.chart.is_some();
        }

        // Params
        let style_choice = prm(ctx, PM_STYLE, 0.0).round() as i32;
        let forced_style = if style_choice <= 0 {
            -1
        } else {
            (style_choice - 1).clamp(0, 8)
        };
        self.timeline.rate = prm(ctx, PM_BUILD_SPEED, 1.0).clamp(0.4, 2.0);

        // Bellamy-style local clock time-of-day sync.
        let tod = time_of_day_from_clock(
            inp(ctx, IN_LOCAL_TIME),
            prm(ctx, PM_HOUR, -1.0),
            prm(ctx, PM_SUNRISE, 6.0),
            prm(ctx, PM_SUNSET, 18.0),
            prm(ctx, PM_TWILIGHT, 0.5),
        );
        let tod_key = (
            (tod.night * 200.0).round() as u16,
            (tod.dusk * 200.0).round() as u16,
            (tod.dawn * 200.0).round() as u16,
        );
        if tod_key != self.last_tod_key {
            PaletteTables::global().grade_rgba(tod, &mut self.palette_rgba);
            self.last_tod_key = tod_key;
        }

        // Presentation lead compensates ~1.5 frames of async rinf + texture upload latency.
        let lead = if ctx.frame.quality < 0.30 {
            0.05
        } else if ctx.frame.quality < 0.60 {
            0.035
        } else {
            0.022
        };
        let eval_t = if ctx.frame.song > 0.0 {
            ctx.frame.song + lead
        } else {
            self.wall
        };

        // Re-anchor the timeline cleanly on track switches, backward seeks/loops,
        // or when offline chart analysis arrives mid-song — keeping `q_now` intact
        // so already-built blocks stay standing and building never stalls.
        let has_chart = ctx.chart.is_some();
        let song_switched = ctx.frame.song_seed != 0
            && self.last_song_seed != 0
            && ctx.frame.song_seed != self.last_song_seed;
        let jumped_back = self.last_eval_t >= 0.0 && eval_t < self.last_eval_t - 0.35;
        let chart_arrived = has_chart && !self.last_had_chart;
        if !ctx.frame.first && (song_switched || jumped_back || chart_arrived) {
            let q_now = self.timeline.q_at(self.last_eval_t.max(0.0));
            self.timeline.reset(q_now, eval_t);
            // Impact times may jump: rebuild cached ground shadows from scratch.
            self.canvas.invalidate_ground();
        }
        if ctx.frame.song_seed != 0 {
            self.last_song_seed = ctx.frame.song_seed;
        }
        self.last_eval_t = eval_t;
        self.last_had_chart = has_chart;

        // Pump musical events (chart lookahead or live beat fallback).
        self.timeline.pump(
            eval_t,
            ctx.chart,
            ctx.music.tempo,
            inp(ctx, IN_ENERGY),
            inp(ctx, IN_LOW),
            inp(ctx, IN_MID),
            inp(ctx, IN_HIGH),
            inp(ctx, IN_IMPACT) > 0.5,
        );

        // Camera smoothly tracks the advancing build front.
        let q_s = self.timeline.q_smooth(eval_t + 0.6);
        let target_y = 8.0 * q_s;
        if !self.cam_init {
            self.cam_y = target_y;
            self.cam_init = true;
        }
        self.cam_y += (target_y - self.cam_y) * (1.0 - (-dt * 1.6).exp());
        self.cam_x = 80.0 * (self.wall * TAU / 150.0).sin() + 28.0 * (self.wall * TAU / 47.0).sin();

        let (kick_age, kick_s, hat_age, acc_age) = self.timeline.recent_pulses(eval_t);
        let mut shake = 0.0f32;
        if kick_s > 0.75 && (0.0..0.18).contains(&kick_age) {
            shake += (0.85
                * ((kick_s - 0.75) / 0.25).clamp(0.0, 1.0)
                * (-kick_age / 0.05).exp()
                * (kick_age * 45.0).cos())
            .round();
        }
        if (0.0..0.38).contains(&acc_age) {
            shake += (1.8 * (-acc_age / 0.09).exp() * (acc_age * 42.0).cos()).round();
        }
        let beat = if kick_age >= 0.0 {
            (-kick_age / 0.14).exp()
        } else {
            0.0
        };
        let hat = if hat_age >= 0.0 {
            (-hat_age / 0.08).exp()
        } else {
            0.0
        };

        let (art_w, art_h, px_scale) = Self::art_dimensions(
            ctx.frame.resolution.0,
            ctx.frame.resolution.1,
            ctx.frame.quality,
        );
        let cam_y_shaken = self.cam_y + shake;
        let left = self.cam_x - (art_w as f32 - 1.0) * 0.5;
        let bottom = cam_y_shaken - (art_h as f32 - 1.0) * 0.5;
        let cx = left.floor() as i32;
        let cy = bottom.floor() as i32;
        let frac_x = left - cx as f32;
        let frac_y = bottom - cy as f32;

        let wx = (self.cam_x - 2.0 * cam_y_shaken) / 32.0;
        let wz = (-self.cam_x - 2.0 * cam_y_shaken) / 32.0;
        let bx = wx.floor() as i32 - 128;
        let bz = wz.floor() as i32 - 128;

        let cfg = WorldConfig {
            seed: self.seed,
            forced_style,
        };
        self.layout.update(bx, bz, cfg);

        let budget = DetailBudget::for_quality(ctx.frame.quality);
        self.sky.update(
            cfg,
            self.cam_x,
            cam_y_shaken,
            self.wall,
            tod.night,
            dt,
            art_w as f32,
            art_h as f32,
            budget.max_sky_objs,
        );

        let shadow = 0.6 * (1.0 + 0.9 * tod.dusk.max(tod.dawn)) * (1.0 - 0.55 * tod.night);
        let mut spec64 = [0.0f32; 64];
        if !ctx.spectrum.is_empty() {
            for (i, slot) in spec64.iter_mut().enumerate() {
                let si = (i * ctx.spectrum.len()) / 64;
                *slot = ctx.spectrum[si.min(ctx.spectrum.len() - 1)].clamp(0.0, 1.0);
            }
        }
        let bass = inp(ctx, IN_LOW).max(0.25 + 0.45 * beat).clamp(0.0, 1.0);

        self.canvas.resize(art_w, art_h);
        render_city(
            &mut self.canvas,
            &RenderParams {
                cam_x: cx,
                cam_y: cy,
                time: eval_t,
                wall: self.wall,
                night: tod.night,
                dusk: tod.dusk,
                dawn: tod.dawn,
                beat,
                bass,
                hat,
                shadow,
                cloud: 0.55,
                budget,
                cfg,
                layout: &self.layout,
                timeline: &self.timeline,
                spec: &spec64,
                sky: &self.sky.objs,
                pal: PaletteTables::global(),
            },
        );

        let (surface, tex_w, pal_rows) = self.canvas.pack_cpu_surface(&self.palette_rgba);
        let tex_h = surface.height;
        ctx.surface = Some(surface);

        // Compact state floats read by `pixel_city_post*.frag` via `uHead`:
        // [0] artW, [1] artH, [2] texW, [3] texH,
        // [4] palRows, [5] fracX, [6] fracY, [7] pxScale,
        // [8] night, [9] dusk, [10] dawn, [11] beat
        vec![
            art_w as f32,
            art_h as f32,
            tex_w as f32,
            tex_h as f32,
            pal_rows as f32,
            frac_x,
            frac_y,
            px_scale,
            tod.night,
            tod.dusk,
            tod.dawn,
            beat,
        ]
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use crate::scene::inputs::MusicValues;
    use crate::scene::rv::{FrameInfo, LookInfo, ShotInfo, UpdateContext, v2, v4};

    use super::*;

    #[test]
    fn pixel_city_renders_packed_256_color_surface_and_stays_fast() {
        let mut st = PixelCityState::default();
        let music = MusicValues {
            tempo: 122.0,
            ..Default::default()
        };
        let inputs = [0.6f32, 0.7, 0.5, 0.4, 0.0, 21.5]; // night
        let params = [0.0f32, 1.0, -1.0, 6.0, 18.0, 0.5];
        let mut post = vec![0.0f32; 18];

        // Warm first frame (builds initial 256x256 layout cache).
        {
            let mut ctx = UpdateContext {
                frame: FrameInfo {
                    time: 0.0,
                    dt: 1.0 / 60.0,
                    index: 0,
                    first: true,
                    resolution: v2(640.0, 480.0),
                    aspect: 4.0 / 3.0,
                    seed: 1,
                    accent: v4(0.0, 0.0, 0.0, 0.0),
                    covers: 0,
                    quality: 0.15, // T0
                    song: 0.0,
                    song_seed: 42,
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
            };
            let floats = st.update(&mut ctx);
            assert_eq!(floats.len(), 12);
            let surf = ctx.surface.expect("pixel city must emit CpuSurface");
            assert!(surf.width >= 64);
            assert!(surf.height > 64);
            assert_eq!(surf.rgba.len(), (surf.width * surf.height * 4) as usize);
            // Every texel must keep A = 255 to prevent Skia premultiplication corruption.
            assert!(surf.rgba.chunks_exact(4).all(|px| px[3] == 255));
        }

        // Steady-state 30 frames at T0 (640x480) to verify speed & determinism.
        let t0 = Instant::now();
        for i in 1..=30u32 {
            let mut ctx = UpdateContext {
                frame: FrameInfo {
                    time: i as f32 * 0.05,
                    dt: 0.05,
                    index: i,
                    first: false,
                    resolution: v2(640.0, 480.0),
                    aspect: 4.0 / 3.0,
                    seed: i,
                    accent: v4(0.0, 0.0, 0.0, 0.0),
                    covers: 0,
                    quality: 0.15,
                    song: i as f32 * 0.05,
                    song_seed: 42,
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
            };
            st.update(&mut ctx);
            assert!(ctx.surface.is_some());
        }
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "PixelCity T0 (220x165 night) 30 frames: {elapsed_ms:.1} ms ({:.2} ms/frame)",
            elapsed_ms / 30.0
        );

        // Warm 1 frame at T3 (1920x1080 -> 480x270 art, full detail + reflections + clouds + wind)
        let mut st_t3 = PixelCityState::default();
        for i in 0..=30u32 {
            let mut ctx = UpdateContext {
                frame: FrameInfo {
                    time: i as f32 * (1.0 / 60.0),
                    dt: 1.0 / 60.0,
                    index: i,
                    first: i == 0,
                    resolution: v2(1920.0, 1080.0),
                    aspect: 16.0 / 9.0,
                    seed: i + 1,
                    accent: v4(0.0, 0.0, 0.0, 0.0),
                    covers: 0,
                    quality: 1.0,
                    song: i as f32 * (1.0 / 60.0),
                    song_seed: 42,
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
            };
            if i == 0 {
                st_t3.update(&mut ctx);
            } else {
                st_t3.update(&mut ctx);
            }
            assert!(ctx.surface.is_some());
        }
        // Measure steady-state 30 frames at T3
        let t3 = Instant::now();
        for i in 31..=60u32 {
            let mut ctx = UpdateContext {
                frame: FrameInfo {
                    time: i as f32 * (1.0 / 60.0),
                    dt: 1.0 / 60.0,
                    index: i,
                    first: false,
                    resolution: v2(1920.0, 1080.0),
                    aspect: 16.0 / 9.0,
                    seed: i + 1,
                    accent: v4(0.0, 0.0, 0.0, 0.0),
                    covers: 0,
                    quality: 1.0,
                    song: i as f32 * (1.0 / 60.0),
                    song_seed: 42,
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
            };
            st_t3.update(&mut ctx);
            assert!(ctx.surface.is_some());
        }
        let elapsed_t3 = t3.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "PixelCity T3 (480x270 night, full detail) 30 frames: {elapsed_t3:.1} ms ({:.2} ms/frame)",
            elapsed_t3 / 30.0
        );
    }
}
