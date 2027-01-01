//! City Craft built-in visualizer state.
//!
//! Runs procedural infinite city layout, beat-lookahead build scheduling,
//! Bellamy-style `local_time` OKLab palette grading, forward isometric
//! pixel-art rasterization, lighting and finishing on the CPU, and emits the
//! finished frame as a `CpuSurface` with one RGBA8 texel (`A = 255`) per art
//! pixel. The GPU only scales it up with the sub-pixel scroll offset.

/// `[e(0), e(1), e(2)]` for the three colour channels, written out instead of
/// `array::map`: a closure handed to `map` runs outside the vector kernel's
/// target features and turns every vector operation into a call.
macro_rules! rgb {
    ($k:ident => $e:expr) => {
        [
            {
                let $k = 0;
                $e
            },
            {
                let $k = 1;
                $e
            },
            {
                let $k = 2;
                $e
            },
        ]
    };
}

mod composite;
mod filters;
mod glow;
mod ground;
mod light;
mod lyrics;
mod palette;
use super::parallel;
mod picture;
mod raster;
mod schedule;
mod sprites_bld;
mod sprites_core;
mod sprites_land;
mod sprites_nature;
mod sprites_road;
mod world;

use std::f32::consts::TAU;
use std::sync::{Arc, OnceLock};
#[cfg(not(test))]
use std::time::{SystemTime, UNIX_EPOCH};

use super::{BUILD_LEAN, build_at};
use crate::scene::rv::{DeviceTier, UpdateContext};

#[cfg(not(test))]
use self::world::pcg;

use self::lyrics::{Below, CityLyrics, View, attach};
use self::palette::{PALETTE_LEN, PaletteTables, TimeOfDay, time_of_day_from_clock};
use self::picture::{FOCUS, FOCUS_LYRICS, Finish, Placement};
use self::raster::{DetailBudget, IsoCanvas, RenderParams, render_city};
use self::schedule::{SkyState, Timeline};
use self::world::{CAT_NONE, LayoutCache, WorldConfig};

// `scene.toml` input indices
const IN_ENERGY: usize = 0;
const IN_LOW: usize = 1;
const IN_MID: usize = 2;
const IN_HIGH: usize = 3;
const IN_IMPACT: usize = 4;
const IN_LOCAL_TIME: usize = 5;
const IN_BUILD: usize = 6;

// `scene.toml` param indices
const PM_STYLE: usize = 0;
const PM_BUILD_SPEED: usize = 1;
const PM_HOUR: usize = 2;
const PM_SUNRISE: usize = 3;
const PM_SUNSET: usize = 4;
const PM_TWILIGHT: usize = 5;

/// How much of its way to the build front the camera makes a second.
const CAMERA_PACE: f32 = 1.6;
/// How fast the city is built while its lyrics are to be read, of the speed that is set.
const LYRICS_PACE: f32 = 0.7;

/// Where the camera swings to at `wall` seconds, in art pixels.
fn sway(wall: f32) -> f32 {
    80.0 * (wall * TAU / 150.0).sin() + 28.0 * (wall * TAU / 47.0).sin()
}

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
            1337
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
    palette: [[f32; 3]; PALETTE_LEN],
    row_up: Vec<f32>,
    last_tod_key: (u16, u16, u16),
    cam_x: f32,
    cam_y: f32,
    cam_init: bool,
    wall: f32,
    seed: u32,
    last_song_seed: u32,
    last_eval_t: f32,
    last_had_chart: bool,
    lyrics: Option<CityLyrics>,
    /// How far the picture has gone from [`FOCUS`] to [`FOCUS_LYRICS`].
    reading: f32,
}

/// What a frame is drawn with, once the city and its camera have moved on.
struct Step {
    dt: f32,
    art: (usize, usize),
    px_scale: f32,
    tod: TimeOfDay,
    cfg: WorldConfig,
    budget: DetailBudget,
    eval_t: f32,
    lyric_t: f32,
    /// World pixel at the bottom left of the art, and how far into it the picture begins.
    origin: (i32, i32),
    frac: (f32, f32),
    cam_y_shaken: f32,
    beat: f32,
    hat: f32,
}

impl Default for PixelCityState {
    fn default() -> Self {
        let mut palette = [[0.0f32; 3]; PALETTE_LEN];
        PaletteTables::global().grade_rgb(TimeOfDay::default(), &mut palette);
        Self {
            layout: LayoutCache::new(),
            timeline: Timeline::new(),
            sky: SkyState::new(session_seed()),
            canvas: IsoCanvas::new(),
            palette,
            row_up: Vec::new(),
            last_tod_key: (u16::MAX, u16::MAX, u16::MAX),
            cam_x: 0.0,
            cam_y: 0.0,
            cam_init: false,
            wall: 0.0,
            seed: session_seed(),
            last_song_seed: 0,
            last_eval_t: -1.0,
            last_had_chart: false,
            lyrics: None,
            reading: 0.0,
        }
    }
}

impl PixelCityState {
    /// The camera that carries over from one frame to the next, which `build` must never move.
    #[cfg(test)]
    pub(super) fn carried_over(&self) -> Vec<u32> {
        vec![self.cam_x.to_bits(), self.cam_y.to_bits()]
    }

    /// Choose tier-appropriate art resolution with an exact integer `px_scale`
    /// plus a 1-art-pixel scroll guard border (`W = ceil(screen / scale) + 1`),
    /// keeping T3 at 3/4 of 640x360 = 480x270
    /// (4x integer pixel art on 1080p, 3x on 720p) with zero sub-pixel shimmer.
    ///
    /// `res_w/res_h` are the **physical canvas pixels** the post pass draws at
    /// (the viewport Flutter sends for this CPU-surface scene), so `px_scale`
    /// is a whole number of physical pixels per art pixel and the GPU scales
    /// the art up 1:1 onto the screen with no second non-integer resize. The
    /// per-tier `max_w/max_h` caps bound the CPU raster cost regardless of how
    /// large the physical canvas grows.
    fn art_dimensions(res_w: f32, res_h: f32, tier: DeviceTier) -> (usize, usize, f32) {
        let (min_scale, max_w, max_h) = match tier {
            // T0: 3x integer pixels on 640x480 -> 215x161
            DeviceTier::T0 => (3.0f32, 221usize, 166usize),
            // T1: up to 321x181
            DeviceTier::T1 => (3.0f32, 321usize, 181usize),
            // T2: up to 421x237
            DeviceTier::T2 => (3.0f32, 421usize, 237usize),
            // T3: 3/4 of 640x360 => 480x270 (+1 scroll guard) -> 4x on 1080p, 3x on 720p
            DeviceTier::T3 => (3.0f32, 481usize, 271usize),
        };
        let need_x = (res_w / (max_w.saturating_sub(1).max(1) as f32)).ceil();
        let need_y = (res_h / (max_h.saturating_sub(1).max(1) as f32)).ceil();
        let px_scale = min_scale.max(need_x).max(need_y).clamp(2.0, 12.0);
        let aw = ((res_w / px_scale).ceil() as usize + 1).clamp(96, max_w);
        let ah = ((res_h / px_scale).ceil() as usize + 1).clamp(64, max_h);
        (aw, ah, px_scale)
    }

    /// Move on to the time of `ctx`: what is built, where the camera is and where lyrics go.
    fn advance(&mut self, ctx: &UpdateContext) -> Step {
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
        let (art_w, art_h, px_scale) = Self::art_dimensions(
            ctx.frame.resolution.0,
            ctx.frame.resolution.1,
            ctx.frame.tier,
        );
        let seen = (
            (ctx.frame.resolution.0 / px_scale).min(art_w as f32),
            (ctx.frame.resolution.1 / px_scale).min(art_h as f32),
        );
        let seen_size = (seen.0.ceil() as usize, seen.1.ceil() as usize);
        match ctx.lyrics {
            Some(song)
                if self
                    .lyrics
                    .as_ref()
                    .is_some_and(|l| l.is_of(song, seen_size)) => {}
            song => self.lyrics = song.map(|s| CityLyrics::new(Arc::clone(s), seen_size)),
        }
        let to_read = self.lyrics.as_ref().is_some_and(CityLyrics::has_lines);
        if to_read {
            self.timeline.rate *= LYRICS_PACE;
        }
        let reading = if to_read { 1.0 } else { 0.0 };
        self.reading += (reading - self.reading).clamp(-dt, dt);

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
            PaletteTables::global().grade_rgb(tod, &mut self.palette);
            self.last_tod_key = tod_key;
        }

        // Presentation lead compensates ~1.5 frames of async rinf + texture upload latency.
        let lead = match ctx.frame.tier {
            DeviceTier::T0 => 0.05,
            DeviceTier::T1 => 0.035,
            DeviceTier::T2 | DeviceTier::T3 => 0.022,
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
        let jumped_ahead = self.last_eval_t >= 0.0 && eval_t > self.last_eval_t + dt + 1.0;
        let chart_arrived = has_chart && !self.last_had_chart;
        let replanned = !ctx.frame.first && (song_switched || jumped_back || chart_arrived);
        if replanned {
            let q_now = self.timeline.q_at(self.last_eval_t.max(0.0));
            self.timeline.reset(q_now, eval_t);
        }
        if replanned || jumped_ahead {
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
            ctx.music.beat_tempo,
            inp(ctx, IN_ENERGY),
            inp(ctx, IN_LOW),
            inp(ctx, IN_MID),
            inp(ctx, IN_HIGH),
            inp(ctx, IN_IMPACT) > 0.5,
        );

        // Camera smoothly tracks the advancing build front.
        let ahead = 0.6;
        let q_s = self.timeline.q_smooth(eval_t + ahead);
        let target_y = 8.0 * q_s;
        if !self.cam_init {
            self.cam_y = target_y;
            self.cam_init = true;
        }
        if jumped_ahead && to_read {
            // Further behind, it would pass the line that is sung before it can be read.
            self.cam_y = self.cam_y.max(target_y - seen.1 * 0.25);
        }
        self.cam_y += (target_y - self.cam_y) * (1.0 - (-dt * CAMERA_PACE).exp());
        self.cam_x = sway(self.wall);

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

        // As the next section is announced the picture looks further ahead along the build front:
        // this frame's drawing only, `cam_y` and what gets built do not change.
        let b = build_at(ctx.inputs, IN_BUILD);
        let build_lead = if b > 0.0 {
            8.0 * (self
                .timeline
                .q_smooth(eval_t + 0.6 * (1.0 + BUILD_LEAN * b))
                - q_s)
        } else {
            0.0
        };
        let cam_y_shaken = self.cam_y + build_lead + shake;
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

        // Unlike the city, lyrics stand still without a song's clock.
        let lyric_t = ctx.frame.song + lead;
        if let Some(lyrics) = &mut self.lyrics {
            if replanned || jumped_ahead {
                let goes_on = !song_switched && !jumped_back && !jumped_ahead;
                lyrics.replan(lyric_t, goes_on, &self.timeline, &self.layout);
            }
            if ctx.frame.song > 0.0 {
                let ahead = self.wall - lyric_t;
                let view = View {
                    cam_x: |t| sway(t + ahead),
                    cam_y: self.cam_y,
                    art: (art_w, art_h),
                    seen,
                };
                lyrics.place(lyric_t, &self.timeline, &self.layout, &view);
            }
        }

        Step {
            dt,
            art: (art_w, art_h),
            px_scale,
            tod,
            cfg,
            budget: DetailBudget::for_tier(ctx.frame.tier),
            eval_t,
            lyric_t,
            origin: (cx, cy),
            frac: (frac_x, frac_y),
            cam_y_shaken,
            beat,
            hat,
        }
    }

    pub fn update(&mut self, ctx: &mut UpdateContext) -> Vec<f32> {
        let Step {
            dt,
            art: (art_w, art_h),
            px_scale,
            tod,
            cfg,
            budget,
            eval_t,
            lyric_t,
            origin: (cx, cy),
            frac: (frac_x, frac_y),
            cam_y_shaken,
            beat,
            hat,
        } = self.advance(ctx);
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

        if let Some(lyrics) = &mut self.lyrics {
            let cam = (self.cam_x, self.cam_y);
            let art = (art_w as f32, art_h as f32);
            if ctx.frame.song > 0.0 {
                lyrics.tow(lyric_t, self.wall, cam, art, tod.night, &mut self.sky.objs);
            } else {
                lyrics.stamps.clear();
                lyrics.shadow.clear();
            }
        }

        let shadow = 0.6 * (1.0 + 0.9 * tod.dusk.max(tod.dawn)) * (1.0 - 0.55 * tod.night);
        let mut spec64 = [0.0f32; 64];
        if !ctx.spectrum.is_empty() {
            for (i, slot) in spec64.iter_mut().enumerate() {
                let si = (i * ctx.spectrum.len()) / 64;
                *slot = ctx.spectrum[si.min(ctx.spectrum.len() - 1)].clamp(0.0, 1.0);
            }
        }
        let bass = inp(ctx, IN_LOW).max(0.25 + 0.45 * beat).clamp(0.0, 1.0);

        // Where the art lands on screen: the post pass shifts it by
        // `floor(frac * px_scale)` whole screen pixels.
        let place = Placement {
            screen: (ctx.frame.resolution.0, ctx.frame.resolution.1),
            px_scale,
            offset: ((frac_x * px_scale).floor(), (frac_y * px_scale).floor()),
        };
        self.row_up.clear();
        self.row_up.extend((0..art_h).map(|y| place.row_up(y)));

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
                lyrics: self.lyrics.as_ref(),
                palette: &self.palette,
                row_up: &self.row_up,
            },
        );
        let between = |a: f32, b: f32| a + (b - a) * self.reading;
        let surface = self.canvas.finish(
            &place,
            &Finish {
                night: tod.night,
                tilt_shift: budget.tilt_shift,
                focus: (
                    between(FOCUS.0, FOCUS_LYRICS.0),
                    between(FOCUS.1, FOCUS_LYRICS.1),
                ),
            },
        );

        // State floats read by `pixel_surface_post.frag` via `uHead`:
        // [0] artW, [1] artH, [2] fracX, [3] fracY, [4] pxScale,
        // [5] screenW, [6] screenH.
        //
        // `screenW/H` are the physical canvas pixels this art was rasterized
        // for (the viewport resolution). The post pass runs at the *current*
        // physical canvas size, which during a window resize leads this frame
        // by one or two frames; carrying the art's own target size lets the
        // shader center the stale art on the new canvas with a whole-pixel
        // offset while keeping this frame's integer `pxScale`, instead of
        // stretching it to a non-integer scale.
        // With lyrics, `attach` adds more.
        let mut state = vec![
            art_w as f32,
            art_h as f32,
            frac_x,
            frac_y,
            px_scale,
            ctx.frame.resolution.0,
            ctx.frame.resolution.1,
        ];
        ctx.surface = Some(match &self.lyrics {
            Some(lyrics) => {
                // Traffic does not count: the shade would come and go with it.
                let built = |x: i32, y: i32| {
                    let inside = (0..art_w as i32).contains(&x) && (0..art_h as i32).contains(&y);
                    inside && {
                        let at = y as usize * art_w + x as usize;
                        // Over the sprites are banners.
                        (2..u16::MAX).contains(&self.canvas.depth[at]) && {
                            let [i, j] = self.canvas.anchor[at];
                            self.layout.get(i, j).cat != CAT_NONE
                        }
                    }
                };
                let below = Below {
                    origin: (cx, cy),
                    built: &built,
                    night: tod.night,
                };
                attach(surface, &lyrics.tiles(lyric_t, &below), &mut state)
            }
            None => surface,
        });
        state
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::time::Instant;

    use crate::lyrics::{LyricLine, LyricStyle, LyricWord, SongLyrics};
    use crate::scene::inputs::MusicValues;
    use crate::scene::rv::{CpuSurface, FrameInfo, LookInfo, ShotInfo, UpdateContext, v2, v4};

    use super::*;

    /// Inputs and params of one test run: `hour` is the local clock hour.
    struct Run {
        music: MusicValues,
        inputs: [f32; 6],
        params: [f32; 6],
        resolution: (f32, f32),
        tier: DeviceTier,
        lyrics: Option<Arc<SongLyrics>>,
        /// How far the song is ahead of the frames' time.
        sought: f32,
    }

    impl Run {
        fn new(hour: f32, resolution: (f32, f32), tier: DeviceTier) -> Self {
            Self {
                music: MusicValues {
                    tempo: 122.0,
                    beat_tempo: 122.0,
                    ..Default::default()
                },
                inputs: [0.6, 0.7, 0.5, 0.4, 0.0, hour],
                params: [0.0, 1.0, -1.0, 6.0, 18.0, 0.5],
                resolution,
                tier,
                lyrics: None,
                sought: 0.0,
            }
        }

        /// Frame `index` at time `index * dt`.
        fn frame(&self, st: &mut PixelCityState, index: u32, dt: f32) -> (Vec<f32>, CpuSurface) {
            self.at(index, dt, |ctx| {
                let floats = st.update(ctx);
                let surf = (ctx.surface.take()).expect("City Craft must emit CpuSurface");
                (floats, surf)
            })
        }

        /// The same without drawing it.
        fn step(&self, st: &mut PixelCityState, index: u32, dt: f32) -> Step {
            self.at(index, dt, |ctx| st.advance(ctx))
        }

        fn at<T>(&self, index: u32, dt: f32, of: impl FnOnce(&mut UpdateContext) -> T) -> T {
            let mut post = vec![0.0f32; 18];
            let t = index as f32 * dt;
            let mut ctx = UpdateContext {
                frame: FrameInfo {
                    time: t,
                    dt,
                    index,
                    first: index == 0,
                    resolution: v2(self.resolution.0, self.resolution.1),
                    aspect: self.resolution.0 / self.resolution.1,
                    seed: index + 1,
                    accent: v4(0.0, 0.0, 0.0, 0.0),
                    covers: 0,
                    quality: 1.0,
                    tier: self.tier,
                    song: t + self.sought,
                    song_seed: 42,
                },
                music: &self.music,
                inputs: &self.inputs,
                params: &self.params,
                shot: ShotInfo::default(),
                look: LookInfo::default(),
                spectrum: &[],
                waveform: &[],
                post: &mut post,
                chart: None,
                surface: None,
                cover_bytes: None,
                lyrics: self.lyrics.as_ref(),
            };
            of(&mut ctx)
        }
    }

    #[test]
    fn art_dimensions_and_budgets_follow_the_device_tier() {
        let tiers = [
            DeviceTier::T0,
            DeviceTier::T1,
            DeviceTier::T2,
            DeviceTier::T3,
        ];
        let dims: Vec<_> = tiers
            .iter()
            .map(|&tier| PixelCityState::art_dimensions(1920.0, 1080.0, tier))
            .collect();
        // T3 keeps 480x270 art pixels (+1 scroll guard) at 4x on 1080p.
        assert_eq!(dims[3], (481, 271, 4.0));
        for pair in dims.windows(2) {
            assert!(pair[0].0 <= pair[1].0 && pair[0].1 <= pair[1].1);
        }
        assert!(!DetailBudget::for_tier(DeviceTier::T0).cloud_shadows);
        assert!(DetailBudget::for_tier(DeviceTier::T1).cloud_shadows);
        assert!(!DetailBudget::for_tier(DeviceTier::T1).reflections);
        assert!(DetailBudget::for_tier(DeviceTier::T2).reflections);
        assert!(DetailBudget::for_tier(DeviceTier::T3).tilt_shift);
    }

    /// On HiDPI and non-1080p physical canvases the art must still scale by a
    /// whole number of physical pixels, and (within the tier's art caps) cover
    /// the canvas so no edge pixel is stretched to a non-integer width.
    #[test]
    fn art_scale_is_a_whole_number_of_physical_pixels_on_hidpi() {
        let canvases = [(2560.0, 1440.0), (1920.0, 1080.0), (1280.0, 720.0)];
        for tier in [
            DeviceTier::T0,
            DeviceTier::T1,
            DeviceTier::T2,
            DeviceTier::T3,
        ] {
            for (w, h) in canvases {
                let (aw, ah, scale) = PixelCityState::art_dimensions(w, h, tier);
                assert_eq!(scale.fract(), 0.0, "{tier:?} {w}x{h}: fractional scale");
                assert!(scale >= 2.0, "{tier:?} {w}x{h}: scale {scale} too small");
                assert!(
                    (aw as f32) * scale >= w && (ah as f32) * scale >= h,
                    "{tier:?} {w}x{h}: art {aw}x{ah} at {scale}x does not cover the canvas"
                );
            }
        }
    }

    /// Dragging the window across `px_scale` thresholds (and high-frequency
    /// resizes) must resize the canvas and drop the ground cache cleanly: every
    /// frame stays a valid opaque surface with a whole-pixel scale, no panic.
    #[test]
    fn rapid_resize_across_scale_thresholds_stays_valid() {
        let mut st = PixelCityState::default();
        let sizes = [
            (640.0, 480.0),
            (1920.0, 1080.0),
            (2560.0, 1440.0),
            (1280.0, 720.0),
            (3840.0, 2160.0),
            (960.0, 540.0),
            (1920.0, 1080.0),
            (720.0, 480.0),
            (2560.0, 1440.0),
        ];
        for (i, (w, h)) in sizes.iter().enumerate() {
            let run = Run::new(12.0, (*w, *h), DeviceTier::T3);
            let (floats, surf) = run.frame(&mut st, i as u32, 1.0 / 60.0);
            assert_eq!(floats.len(), 7);
            assert_eq!((floats[5], floats[6]), (*w, *h));
            assert_eq!(floats[4].fract(), 0.0, "{w}x{h}: fractional px_scale");
            assert_eq!(
                surf.rgba.len(),
                (surf.width * surf.height * 4) as usize,
                "{w}x{h}: surface size mismatch"
            );
            assert!(
                surf.rgba.as_chunks::<4>().0.iter().all(|px| px[3] == 255),
                "{w}x{h}: transparent texel"
            );
        }
    }

    #[test]
    fn pixel_city_renders_an_opaque_art_surface_and_stays_fast() {
        // T0 (640x480) at night.
        let run = Run::new(21.5, (640.0, 480.0), DeviceTier::T0);
        let mut st = PixelCityState::default();
        let (floats, surf) = run.frame(&mut st, 0, 1.0 / 60.0);
        assert_eq!(floats.len(), 7);
        assert_eq!(
            (surf.width, surf.height),
            (floats[0] as u32, floats[1] as u32)
        );
        // The art's target canvas is the physical resolution it was drawn for.
        assert_eq!((floats[5], floats[6]), (640.0, 480.0));
        assert_eq!(surf.rgba.len(), (surf.width * surf.height * 4) as usize);
        // Every texel must keep A = 255 to prevent Skia premultiplication corruption.
        assert!(surf.rgba.as_chunks::<4>().0.iter().all(|px| px[3] == 255));

        let t0 = Instant::now();
        for i in 1..=30u32 {
            run.frame(&mut st, i, 0.05);
        }
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "PixelCity T0 ({}x{} night) 30 frames: {elapsed_ms:.1} ms ({:.2} ms/frame)",
            surf.width,
            surf.height,
            elapsed_ms / 30.0
        );

        // T3 (1920x1080, full detail + reflections + clouds + wind + tilt-shift).
        let run = Run::new(21.5, (1920.0, 1080.0), DeviceTier::T3);
        let mut st = PixelCityState::default();
        for i in 0..=30u32 {
            run.frame(&mut st, i, 1.0 / 60.0);
        }
        let t3 = Instant::now();
        for i in 31..=60u32 {
            run.frame(&mut st, i, 1.0 / 60.0);
        }
        let elapsed_t3 = t3.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "PixelCity T3 (night, full detail) 30 frames: {elapsed_t3:.1} ms ({:.2} ms/frame)",
            elapsed_t3 / 30.0
        );

        // T3 day: the same full detail without the night lighting.
        let run = Run::new(12.0, (1920.0, 1080.0), DeviceTier::T3);
        let mut st = PixelCityState::default();
        for i in 0..=30u32 {
            run.frame(&mut st, i, 1.0 / 60.0);
        }
        let td = Instant::now();
        for i in 31..=60u32 {
            run.frame(&mut st, i, 1.0 / 60.0);
        }
        let elapsed_day = td.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "PixelCity T3 (day, full detail) 30 frames: {elapsed_day:.1} ms ({:.2} ms/frame)",
            elapsed_day / 30.0
        );
    }

    /// Draw the city from `st`'s layout and timeline at light level `night`
    /// (`0` = day, `1` = full night), with the art buffer's bottom-left pixel
    /// at world pixel `cam`.
    fn draw_city(
        st: &PixelCityState,
        canvas: &mut IsoCanvas,
        cam: (i32, i32),
        wall: f32,
        beat: f32,
        night: f32,
        budget: DetailBudget,
    ) {
        let row_up = vec![0.5f32; canvas.h];
        render_city(
            canvas,
            &RenderParams {
                cam_x: cam.0,
                cam_y: cam.1,
                time: st.last_eval_t,
                wall,
                night,
                dusk: 0.0,
                dawn: 0.0,
                beat,
                bass: 0.5,
                hat: 0.2,
                shadow: 0.3,
                cloud: 0.55,
                budget,
                cfg: WorldConfig {
                    seed: st.seed,
                    forced_style: -1,
                },
                layout: &st.layout,
                timeline: &st.timeline,
                spec: &[0.3f32; 64],
                sky: &st.sky.objs,
                lyrics: None,
                palette: &st.palette,
                row_up: &row_up,
            },
        );
    }

    /// A tree standing in front of a multi-cell wonder keeps its pixels: the
    /// wonder paints with a per-pixel depth (the front-most footprint cell on
    /// each screen column), so the depth test lets the nearer tree win instead
    /// of the wonder's anchor depth overwriting it.
    #[test]
    fn a_tree_in_front_of_a_multicell_wonder_stays_visible() {
        use super::schedule::eval_anim;
        use super::world::{A_NONE, A_TREES, A_WONDER, WB_LIGHTHOUSE, WB_WHEEL, wonder_body};

        // grow a settled city so the build schedule has every sprite present
        let run = Run::new(21.5, (640.0, 480.0), DeviceTier::T0);
        let mut st = PixelCityState::default();
        for i in 0..=600u32 {
            run.frame(&mut st, i, 0.2);
        }
        let now = st.last_eval_t;
        let settled = |c: &super::world::CellData| {
            eval_anim(c.cat, c.top, st.timeline.schedule_cell(c).0, now).settled
        };
        let ci0 = ((st.cam_x - 2.0 * st.cam_y) / 32.0).floor() as i32;
        let cj0 = ((-st.cam_x - 2.0 * st.cam_y) / 32.0).floor() as i32;

        let mut tree = None;
        let mut wonders = Vec::new();
        for wz in cj0 - 100..cj0 + 100 {
            for wx in ci0 - 100..ci0 + 100 {
                let c = *st.layout.get(wx, wz);
                if !settled(&c) {
                    continue;
                }
                if tree.is_none() && c.arch == A_TREES && c.fp == (1, 1) && c.is_anchor() {
                    tree = Some(c);
                }
                if c.arch == A_WONDER
                    && c.is_anchor()
                    && c.fp.0 >= 3
                    && c.fp.1 >= 2
                    && !matches!(wonder_body(c.seed, c.biome), WB_WHEEL | WB_LIGHTHOUSE)
                {
                    wonders.push((wx, wz, c.fp.0, c.fp.1));
                }
            }
        }
        let tree = tree.expect("the city grows a settled single-cell tree");
        assert!(
            !wonders.is_empty(),
            "the city grows a settled multi-cell wonder"
        );

        let (w, h) = (160usize, 160usize);
        let budget = DetailBudget::for_tier(DeviceTier::T0);
        let render = |st: &PixelCityState, cam: (i32, i32)| {
            let mut canvas = IsoCanvas::new();
            canvas.resize(w, h);
            draw_city(st, &mut canvas, cam, 3.0, 0.0, 1.0, budget);
            let (d, c, a) = canvas.layers();
            (d.to_vec(), c.to_vec(), a.to_vec())
        };

        let mut verified = 0;
        for &(wx, wz, nx, nz) in wonders.iter().take(16) {
            let (bx1, bz1) = (wx, wz);
            let (bx0, bz0) = (bx1 - nx as i32 + 1, bz1 - nz as i32 + 1);
            let t = (bx0, bz1 + 1);
            // the tree's cell must be a plain single cell, not another footprint
            if st.layout.get(t.0, t.1).fp != (1, 1) {
                continue;
            }
            let fx = 16 * (bx1 - bz1);
            let fy = -8 * (bx1 + bz1 + 2);
            let cam = (fx - w as i32 / 2, fy - h as i32 / 2 - 30);

            let mut tc = tree;
            tc.wx = t.0;
            tc.wz = t.1;
            tc.anchor_off = (0, 0);
            let mut empty = tc;
            empty.arch = A_NONE;

            // A: wonder + tree, B: wonder alone, C: tree alone
            st.layout.set_cell(t.0, t.1, tc);
            let a = render(&st, cam);
            st.layout.set_cell(t.0, t.1, empty);
            let b = render(&st, cam);
            st.layout.set_cell(t.0, t.1, tc);
            let mut saved = Vec::new();
            for j in bz0..=bz1 {
                for i in bx0..=bx1 {
                    let cell = *st.layout.get(i, j);
                    saved.push((i, j, cell));
                    let mut e = cell;
                    e.arch = A_NONE;
                    st.layout.set_cell(i, j, e);
                }
            }
            let c = render(&st, cam);
            for (i, j, cell) in saved {
                st.layout.set_cell(i, j, cell);
            }

            // pixels where the wonder is opaque and the tree is strictly in front
            let front = (0..w * h)
                .filter(|&idx| b.0[idx] > 1 && c.0[idx] > b.0[idx] && c.2[idx] == [t.0, t.1])
                .count();
            if front == 0 {
                continue;
            }
            for idx in 0..w * h {
                assert_eq!(a.0[idx], b.0[idx].max(c.0[idx]), "depth at pixel {idx}");
                if c.0[idx] > b.0[idx] {
                    assert_eq!(a.1[idx], c.1[idx], "tree colour at pixel {idx}");
                    assert_eq!(a.2[idx], c.2[idx], "tree anchor at pixel {idx}");
                }
            }
            verified += 1;
            break;
        }
        assert!(
            verified > 0,
            "no wonder kept a tree visibly in front of its opaque pixels"
        );
    }

    /// At night every building surface stays above pure black (the palette's
    /// night floor plus the glow in the air), and unlit surfaces sitting next to
    /// lit emissive ones take the glow's light tint instead of becoming black
    /// holes. This locks the night lighting that the winning-anchor depth test
    /// keeps correct (`light.rs` reads the anchor to place lamp halos).
    #[test]
    fn night_surfaces_take_the_glow_and_have_no_black_holes() {
        use super::composite::emissive_ramp;
        use super::palette::{R_GLASS, R_GLASS2, R_GLASSD};

        let run = Run::new(21.5, (1920.0, 1080.0), DeviceTier::T3);
        let mut st = PixelCityState::default();
        let mut surf = None;
        for i in 0..=600u32 {
            let (_, s) = run.frame(&mut st, i, 0.2);
            if i == 600 {
                surf = Some(s);
            }
        }
        let surf = surf.unwrap();
        let (w, h) = (st.canvas.w, st.canvas.h);
        let (depth, col, _anchor) = st.canvas.layers();
        let lit = st.canvas.glow_lit();
        assert!(st.canvas.glow_on(), "full night must build the glow");

        // A pixel emits light when its ramp is emissive and its shade is bright
        // enough to contribute to the light map (`emissive_light`'s `k > 0`).
        let emits = |idx: usize| {
            let c = col[idx];
            c >= 0 && emissive_ramp(c as usize / 5) && c % 5 >= 2
        };
        let near_light = |idx: usize| {
            let (x, y) = (idx % w, idx / w);
            for dy in -1..=1i32 {
                for dx in -1..=1i32 {
                    let nx = x as i32 + dx;
                    let ny = y as i32 + dy;
                    if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                        continue;
                    }
                    let n = ny as usize * w + nx as usize;
                    if n != idx && emits(n) {
                        return true;
                    }
                }
            }
            false
        };

        let mut black_holes = 0usize;
        let mut neighbours = 0usize;
        let mut tinted = 0usize;
        let mut glass_neighbours = 0usize;
        let mut glass_tinted = 0usize;
        for idx in 0..w * h {
            if depth[idx] <= 1 || col[idx] < 0 {
                continue;
            }
            let px = &surf.rgba[idx * 4..idx * 4 + 4];
            if px[0].max(px[1]).max(px[2]) < 12 {
                black_holes += 1;
            }
            if emits(idx) || !near_light(idx) {
                continue;
            }
            neighbours += 1;
            let is_tinted = lit[idx] > 0.02;
            tinted += usize::from(is_tinted);
            let r = col[idx] as usize / 5;
            if matches!(r, R_GLASS | R_GLASS2 | R_GLASSD) {
                glass_neighbours += 1;
                glass_tinted += usize::from(is_tinted);
            }
        }

        assert_eq!(
            black_holes, 0,
            "night building pixels must never be black holes"
        );
        assert!(
            neighbours > 100,
            "the settled night city has unlit surfaces beside lit ones ({neighbours})"
        );
        // The glow spreads onto the surfaces around a light; the prototype only
        // pulls it back on densely lit faces, so most neighbours stay tinted.
        assert!(
            tinted * 2 >= neighbours,
            "unlit surfaces beside lights take the glow: {tinted}/{neighbours}"
        );
        assert!(
            glass_neighbours > 0 && glass_tinted * 2 >= glass_neighbours,
            "unlit windows beside lit ones take the glow: {glass_tinted}/{glass_neighbours}"
        );
    }

    /// Grid-wall skyscrapers (curtain / vertical / grid / ribbon glass) read at
    /// night like the migrated buildings: their unlit panes and mullions stay
    /// readable night-blue, take the glow's tint and climb the stepped spill
    /// beside lit windows instead of sinking into black holes, while the lit
    /// windows keep their contrast over the unlit glass.
    #[test]
    fn grid_wall_towers_take_the_stepped_night_spill() {
        use super::composite::emissive_ramp;
        use super::palette::{R_GLASS, R_GLASS2, R_GLASSD};
        use super::world::{
            A_MIDRISE, A_SKY, A_TOWER, W_CURTAIN, W_GRID, W_RIBBON, W_VERT, decode_bld,
        };
        use std::collections::HashMap;

        let run = Run::new(21.5, (1920.0, 1080.0), DeviceTier::T3);
        let mut st = PixelCityState::default();
        let mut surf = None;
        for i in 0..=600u32 {
            let (_, s) = run.frame(&mut st, i, 0.2);
            if i == 600 {
                surf = Some(s);
            }
        }
        let surf = surf.unwrap();
        let (w, h) = (st.canvas.w, st.canvas.h);
        let (depth, col, anchor) = st.canvas.layers();
        let lit = st.canvas.glow_lit();
        assert!(st.canvas.glow_on(), "full night must build the glow");

        let emits = |idx: usize| {
            let c = col[idx];
            c >= 0 && emissive_ramp(c as usize / 5) && c % 5 >= 2
        };
        let near_light = |idx: usize| {
            let (x, y) = (idx % w, idx / w);
            for dy in -1..=1i32 {
                for dx in -1..=1i32 {
                    let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                    if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                        continue;
                    }
                    let n = ny as usize * w + nx as usize;
                    if n != idx && emits(n) {
                        return true;
                    }
                }
            }
            false
        };

        let mut grid_wall: HashMap<[i32; 2], bool> = HashMap::new();
        let mut is_grid_wall = |a: [i32; 2]| -> bool {
            *grid_wall.entry(a).or_insert_with(|| {
                let c = st.layout.get(a[0], a[1]);
                if !matches!(c.arch, A_SKY | A_TOWER | A_MIDRISE) {
                    return false;
                }
                let b = decode_bld(c.arch, c.seed, c.urbanity, c.biome);
                matches!(b.win, W_CURTAIN | W_VERT | W_GRID | W_RIBBON)
            })
        };

        let (mut panes, mut near, mut tinted, mut stepped, mut readable) = (0, 0, 0, 0, 0);
        let (mut darkest, mut lit_windows) = (255u8, 0usize);
        let (mut unlit_sum, mut lit_sum) = (0u64, 0u64);
        for idx in 0..w * h {
            if depth[idx] <= 1 || col[idx] < 0 || !is_grid_wall(anchor[idx]) {
                continue;
            }
            let ramp = col[idx] as usize / 5;
            let px = &surf.rgba[idx * 4..idx * 4 + 4];
            let fin = px[0].max(px[1]).max(px[2]);
            if emits(idx) {
                lit_windows += 1;
                lit_sum += fin as u64;
                continue;
            }
            if !matches!(ramp, R_GLASS | R_GLASS2 | R_GLASSD) {
                continue;
            }
            panes += 1;
            darkest = darkest.min(fin);
            unlit_sum += fin as u64;
            readable += usize::from(fin >= 18);
            if !near_light(idx) {
                continue;
            }
            near += 1;
            tinted += usize::from(lit[idx] > 0.02);
            stepped += usize::from(lit[idx] > 0.36);
        }

        let mean_unlit = unlit_sum / panes.max(1) as u64;
        let mean_lit = lit_sum / lit_windows.max(1) as u64;
        eprintln!(
            "grid-wall glass: panes {panes}, near {near}, tinted {tinted}, stepped {stepped}, \
             readable {readable}, darkest {darkest}, mean unlit {mean_unlit}, \
             lit windows {lit_windows} (mean {mean_lit})"
        );
        assert!(
            panes > 200,
            "the settled night city has grid-wall tower glass ({panes})"
        );
        assert!(
            darkest >= 12,
            "grid-wall tower glass must never be a black hole (darkest {darkest})"
        );
        assert!(
            readable * 4 >= panes * 3,
            "grid-wall glass reads as night-blue: {readable}/{panes}"
        );
        assert!(
            near > 50,
            "grid-wall glass sits beside lit windows ({near})"
        );
        assert!(
            tinted * 2 >= near,
            "grid-wall glass beside lights takes the tint: {tinted}/{near}"
        );
        assert!(
            stepped * 3 >= near,
            "dense grid-wall faces climb the stepped spill: {stepped}/{near}"
        );
        assert!(
            lit_windows > 0 && mean_lit > mean_unlit + 40,
            "lit windows keep their contrast over unlit glass (mean {mean_lit} vs {mean_unlit})"
        );
    }

    /// The scrolling ground cache must never show a frame other than what a
    /// fresh ground pass draws: fields and flower beds bloom while on screen.
    #[test]
    fn cached_ground_matches_a_fresh_ground_pass_every_frame() {
        for hour in [12.0, 21.5] {
            let run = Run::new(hour, (640.0, 480.0), DeviceTier::T0);
            let mut cached = PixelCityState::default();
            let mut fresh = PixelCityState::default();
            let mut worst = (0usize, 0u32);
            for i in 0..=240u32 {
                fresh.canvas.invalidate_ground();
                run.frame(&mut cached, i, 1.0 / 30.0);
                run.frame(&mut fresh, i, 1.0 / 30.0);
                let a = cached.canvas.ground();
                let b = fresh.canvas.ground();
                assert_eq!(a.len(), b.len());
                let bad = a.iter().zip(b).filter(|(x, y)| x != y).count();
                if bad > worst.0 {
                    worst = (bad, i);
                }
            }
            assert_eq!(
                worst.0, 0,
                "hour {hour}: {} stale ground pixels at frame {}",
                worst.0, worst.1
            );
        }
    }

    /// Snow glints, puddles catch the light and runway flashers race while
    /// the cached ground scrolls, exactly as a fresh ground pass draws them.
    #[test]
    fn cached_ground_blinks_like_a_fresh_ground_pass() {
        let run = Run::new(21.5, (640.0, 480.0), DeviceTier::T0);
        let mut st = PixelCityState::default();
        run.frame(&mut st, 0, 1.0 / 30.0);
        let (w, h) = (st.canvas.w, st.canvas.h);
        // snow with puddles nearby, and the approach lights of a runway
        for (base, kinds) in [
            ((-4500, -18000), [true, true, false]),
            ((-10500, 12000), [false, false, true]),
        ] {
            let mid = (
                base.0 as f32 + w as f32 / 2.0,
                base.1 as f32 + h as f32 / 2.0,
            );
            let cfg = WorldConfig {
                seed: st.seed,
                forced_style: -1,
            };
            st.layout.update(
                ((mid.0 - 2.0 * mid.1) / 32.0).floor() as i32 - 128,
                ((-mid.0 - 2.0 * mid.1) / 32.0).floor() as i32 - 128,
                cfg,
            );
            let mut cached = IsoCanvas::new();
            let mut fresh = IsoCanvas::new();
            cached.resize(w, h);
            fresh.resize(w, h);
            let (mut stale, mut blinks) = (0usize, 0usize);
            let mut last: Vec<i32> = Vec::new();
            for i in 0..60 {
                // a little pan back and forth, so cached pixels are reused shifted
                let cam = (base.0 + [0, 1, 2, 1][i % 4], base.1 + [0, 0, 1, 1][i % 4]);
                let wall = 3.0 + i as f32 / 30.0;
                let beat = if i % 15 < 3 { 1.0 } else { 0.0 };
                fresh.invalidate_ground();
                draw_city(
                    &st,
                    &mut cached,
                    cam,
                    wall,
                    beat,
                    1.0,
                    DetailBudget::for_tier(DeviceTier::T0),
                );
                draw_city(
                    &st,
                    &mut fresh,
                    cam,
                    wall,
                    beat,
                    1.0,
                    DetailBudget::for_tier(DeviceTier::T0),
                );
                let (a, b) = (cached.ground(), fresh.ground());
                stale = stale.max(a.iter().zip(b).filter(|(x, y)| x != y).count());
                if i % 4 == 0 {
                    // same camera as four frames ago: count what blinked
                    if !last.is_empty() {
                        blinks += a.iter().zip(&last).filter(|(x, y)| x != y).count();
                    }
                    last = a.to_vec();
                }
                if i == 0 {
                    let n = cached.twinkle_counts();
                    for (k, want) in kinds.iter().enumerate() {
                        assert_eq!(n[k] > 0, *want, "{base:?}: twinkles {n:?}");
                    }
                }
            }
            assert_eq!(stale, 0, "{base:?}: {stale} stale ground pixels");
            assert!(blinks > 0, "{base:?}: nothing blinked");
        }
    }

    /// Lights, halos, shadows and the glow tail belong to the world: drawing
    /// the same moment from a camera moved by whole pixels gives the same
    /// picture moved by those pixels, away from the borders.
    #[test]
    fn night_frame_moves_with_the_camera_and_never_changes() {
        let run = Run::new(21.5, (1920.0, 1080.0), DeviceTier::T3);
        let mut st = PixelCityState::default();
        for i in 0..=40u32 {
            run.frame(&mut st, i, 1.0 / 30.0);
        }
        let (w, h) = (st.canvas.w, st.canvas.h);
        let place = Placement {
            screen: (1920.0, 1080.0),
            px_scale: 4.0,
            offset: (0.0, 0.0),
        };
        let draw = |cam: (i32, i32)| {
            let mut canvas = IsoCanvas::new();
            canvas.resize(w, h);
            draw_city(
                &st,
                &mut canvas,
                cam,
                st.wall,
                0.4,
                1.0,
                DetailBudget::for_tier(DeviceTier::T3),
            );
            canvas.finish(
                &place,
                &Finish {
                    night: 1.0,
                    tilt_shift: false,
                    focus: FOCUS,
                },
            )
        };
        let base = (
            st.cam_x.floor() as i32 - w as i32 / 2,
            st.cam_y.floor() as i32 - h as i32 / 2,
        );
        let a = draw(base);
        // The glow reaches 21 art px and a reflection reads up to 55 rows
        // above its water: keep clear of the borders.
        const M: usize = 24;
        const TOP: usize = 60;
        for shift in [(1, 0), (0, 1), (5, 3), (-7, 2)] {
            let b = draw((base.0 + shift.0, base.1 + shift.1));
            let (mut bad, mut first) = (0usize, None);
            // Pixels clear of the borders in both frames.
            let (sx, sy) = (
                shift.0.unsigned_abs() as usize,
                shift.1.unsigned_abs() as usize,
            );
            for y in M + sy..h - TOP - sy {
                for x in M + sx..w - M - sx {
                    let (ax, ay) = (x as i32 + shift.0, y as i32 + shift.1);
                    let ia = (ay as usize * w + ax as usize) * 4;
                    let ib = (y * w + x) * 4;
                    if a.rgba[ia..ia + 3] != b.rgba[ib..ib + 3] {
                        bad += 1;
                        first.get_or_insert((x, y));
                    }
                }
            }
            assert_eq!(
                bad, 0,
                "shift {shift:?}: {bad} pixels changed, first at {first:?}"
            );
        }
    }

    /// The row-band pipeline and the SIMD kernels are pixel-exact: one worker
    /// against four, and the scalar baseline against the detected SIMD level,
    /// finish the same T3 night and day frames byte for byte.
    #[test]
    fn parallel_and_simd_levels_finish_identical_frames() {
        use fearless_simd::Level;
        for (hour, night) in [(21.5f32, 1.0f32), (12.0, 0.0)] {
            let run = Run::new(hour, (1920.0, 1080.0), DeviceTier::T3);
            let mut st = PixelCityState::default();
            for i in 0..=20u32 {
                run.frame(&mut st, i, 1.0 / 60.0);
            }
            let (w, h) = (st.canvas.w, st.canvas.h);
            let place = Placement {
                screen: (1920.0, 1080.0),
                px_scale: 4.0,
                offset: (0.0, 0.0),
            };
            let cam = (
                st.cam_x.floor() as i32 - w as i32 / 2,
                st.cam_y.floor() as i32 - h as i32 / 2,
            );
            let draw = |threads: usize, level: Level| {
                let mut canvas = IsoCanvas::new();
                canvas.resize(w, h);
                canvas.set_level(level);
                let mut budget = DetailBudget::for_tier(DeviceTier::T3);
                budget.threads = threads;
                draw_city(&st, &mut canvas, cam, st.wall, 0.4, night, budget);
                canvas.finish(
                    &place,
                    &Finish {
                        night,
                        tilt_shift: true,
                        focus: FOCUS,
                    },
                )
            };
            let want = draw(1, Level::baseline());
            for (threads, level, label) in [
                (4, Level::baseline(), "4 workers, baseline"),
                (1, Level::new(), "1 worker, detected SIMD"),
                (4, Level::new(), "4 workers, detected SIMD"),
            ] {
                let got = draw(threads, level);
                assert_eq!(got.rgba, want.rgba, "hour {hour}: {label}");
            }
        }
    }

    fn song(style: LyricStyle, every: f32) -> Option<Arc<SongLyrics>> {
        let texts = [
            "眠れない午前二時",
            "全てが急速に変わる",
            "オイル切れのライター",
            "焼けつくような胃の中",
        ];
        let lines = (0..12).map(|n| {
            let (start, end) = (1.0 + n as f32 * every, 1.0 + (n + 1) as f32 * every);
            let text = format!("{}{n}", texts[n % 4]);
            LyricLine {
                start,
                end,
                words: vec![LyricWord { start, end, text }],
            }
        });
        Some(Arc::new(SongLyrics {
            style,
            lines: lines.collect(),
        }))
    }

    #[test]
    fn lyrics_come_with_the_art_and_leave_it_as_it_was_without_them() {
        for style in [LyricStyle::Projected, LyricStyle::Standing] {
            let mut run = Run::new(21.5, (1920.0, 1080.0), DeviceTier::T3);
            run.lyrics = song(style, 3.0);
            let mut st = PixelCityState::default();
            let mut lit = 0;
            for n in 0..120 {
                let (f, surf) = run.frame(&mut st, n, 0.05);
                assert_eq!(
                    surf.rgba.len(),
                    surf.width as usize * surf.height as usize * 4
                );
                if f.len() == 7 {
                    assert_eq!((surf.width as f32, surf.height as f32), (f[0], f[1]));
                    continue;
                }
                lit += 1;
                assert_eq!(f.len(), 12 + 12 * f[7] as usize);
                assert_eq!((surf.width as f32, surf.height as f32), (f[8], f[9]));
                assert!(f.iter().all(|v| v.is_finite()));
            }
            assert!(lit > 60, "{style:?}: {lit}");
            run.lyrics = None;
            let (f, surf) = run.frame(&mut st, 120, 0.05);
            assert_eq!((f.len(), surf.height as f32), (7, f[1]));
        }
    }

    /// A desktop, and phones upright and on their side.
    const SCREENS: [((f32, f32), DeviceTier); 4] = [
        ((1920.0, 1080.0), DeviceTier::T3),
        ((1080.0, 2400.0), DeviceTier::T2),
        ((720.0, 1600.0), DeviceTier::T1),
        ((1600.0, 720.0), DeviceTier::T1),
    ];

    #[test]
    fn after_a_seek_the_line_that_is_sung_is_in_the_picture() {
        const DT: f32 = 1.0 / 30.0;
        for style in [LyricStyle::Projected, LyricStyle::Standing] {
            for (size, tier) in SCREENS {
                let mut run = Run::new(21.5, size, tier);
                // The city grows as fast as it can.
                (run.inputs[0], run.params[1]) = (1.0, 2.0);
                run.lyrics = song(style, 3.0);
                let mut st = PixelCityState::default();
                for n in 0..1000 {
                    run.step(&mut st, n, DT);
                }
                // Back into a line that had its place long ago, then ahead past what is planned.
                for (n, to) in [(1000, 2.0), (1200, 26.0)] {
                    run.sought = to - n as f32 * DT;
                    for n in n..n + 50 {
                        let step = run.step(&mut st, n, DT);
                        let letters = letters_beyond(&run, &st, &step);
                        let now = step.lyric_t;
                        assert!(!letters.is_empty(), "{style:?} {size:?}: nothing at {now}");
                        for (start, _, beyond) in letters {
                            assert!(
                                beyond <= spare(tier),
                                "{style:?} {size:?}: {start} is {beyond} out at {now}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn lyrics_without_times_leave_the_city_as_it_is() {
        let mut run = Run::new(13.0, (1920.0, 1080.0), DeviceTier::T2);
        let mut plain = PixelCityState::default();
        let without: Vec<_> = (0..40).map(|n| run.frame(&mut plain, n, 0.1)).collect();
        let mut untimed = SongLyrics::clone(&song(LyricStyle::Projected, 3.0).unwrap());
        for line in &mut untimed.lines {
            (line.start, line.end) = (0.0, 0.0);
            (line.words[0].start, line.words[0].end) = (0.0, 0.0);
        }
        run.lyrics = Some(Arc::new(untimed));
        let mut st = PixelCityState::default();
        for (n, (floats, surface)) in (0..).zip(&without) {
            let (f, s) = run.frame(&mut st, n, 0.1);
            assert_eq!(&f, floats);
            assert!(s.rgba == surface.rgba, "frame {n} differs");
        }
    }

    /// The letters of the lines that are sung at `step`: when their line begins, where they are, and
    /// how many art pixels they are out of the picture.
    fn letters_beyond(run: &Run, st: &PixelCityState, step: &Step) -> Vec<(f32, [f32; 4], f32)> {
        let (width, height) = run.resolution;
        let left = step.origin.0 as f32 + step.frac.0;
        let bottom = step.origin.1 as f32 + step.frac.1;
        let letters = (st.lyrics.as_ref().unwrap()).letters(step.lyric_t);
        (letters.into_iter())
            .map(|(start, at)| {
                let beyond = (left - at[0])
                    .max(at[1] - left - width / step.px_scale)
                    .max(bottom - at[2])
                    .max(at[3] - bottom - height / step.px_scale);
                (start, at, beyond)
            })
            .collect()
    }

    /// A phone shows few places at once: where nothing fits, this many art pixels of a letter may be
    /// cut.
    fn spare(tier: DeviceTier) -> f32 {
        if tier == DeviceTier::T3 { 0.0 } else { 7.0 }
    }

    /// Every line of a song has a place of its own, stays there and is whole in the picture while it
    /// is sung, whatever the city is like.
    fn lines_are_in_the_picture(style: LyricStyle) {
        // The longest step a frame takes.
        const DT: f32 = 0.05;
        let mut out = Vec::new();
        for (size, tier) in SCREENS {
            for seed in [7, 21, 99, 1234] {
                let mut run = Run::new(13.0, size, tier);
                run.lyrics = song(style, 2.6);
                let mut st = PixelCityState::default();
                let mut places = HashMap::new();
                for n in 0..640 {
                    // The camera does not keep its pace.
                    run.inputs[0] = if n / 160 % 2 == 0 { 0.3 } else { 1.0 };
                    let step = run.step(&mut st, n, DT);
                    if n == 0 {
                        st.seed = seed;
                        st.layout.invalidate();
                    }
                    let now = step.lyric_t;
                    let letters = letters_beyond(&run, &st, &step);
                    assert!(
                        !letters.is_empty() || now < 2.0,
                        "{style:?} {size:?} {seed}: no line at {now}"
                    );
                    for (nth, (start, at, beyond)) in letters.into_iter().enumerate() {
                        let place = *places.entry((start.to_bits(), nth)).or_insert(at);
                        assert_eq!(place, at, "{seed}: the line of {start} moved at {now}");
                        if beyond > spare(tier) {
                            out.push((style, size, seed, start, now, beyond));
                        }
                    }
                }
            }
        }
        assert!(
            out.is_empty(),
            "{} out, {:?}",
            out.len(),
            out.iter().step_by(15).collect::<Vec<_>>()
        );
    }

    #[test]
    fn projected_lines_are_in_the_picture_among_tall_buildings() {
        lines_are_in_the_picture(LyricStyle::Projected);
    }

    #[test]
    fn standing_lines_are_in_the_picture_among_tall_buildings() {
        lines_are_in_the_picture(LyricStyle::Standing);
    }

    #[test]
    fn a_short_line_that_takes_its_time_is_in_the_picture_of_a_phone() {
        const DT: f32 = 0.05;
        let line = |start: f32, end: f32, text: &str| LyricLine {
            start,
            end,
            words: vec![LyricWord {
                start,
                end,
                text: text.into(),
            }],
        };
        let mut out = Vec::new();
        for (text, size, tier) in [
            ("夜空星", (720.0, 1600.0), DeviceTier::T1),
            ("夜空星光照亮", (720.0, 1600.0), DeviceTier::T1),
            ("夜空星光照亮", (1080.0, 2400.0), DeviceTier::T2),
        ] {
            // Alone, and before a break in a song that is sung much faster.
            for others in [0, 4] {
                // Played on, and begun in the middle of the line.
                for from in [0.0, 6.0] {
                    let mut lines = vec![line(2.0, 9.0, text)];
                    lines.extend((0..others).map(|n| {
                        let start = 9.0 + 3.0 * n as f32;
                        line(start, start + 3.0, "眠れない午前二時全て")
                    }));
                    let mut run = Run::new(13.0, size, tier);
                    let style = LyricStyle::Projected;
                    run.lyrics = Some(Arc::new(SongLyrics { style, lines }));
                    run.sought = from;
                    let mut st = PixelCityState::default();
                    let mut worst = 0.0f32;
                    let mut sung = HashSet::new();
                    for n in 1..((8.9 - from) / DT) as u32 {
                        let step = run.step(&mut st, n, DT);
                        for (start, at, beyond) in letters_beyond(&run, &st, &step) {
                            sung.insert((start.to_bits(), at[0].to_bits(), at[2].to_bits()));
                            worst = worst.max(beyond);
                        }
                        // The line is there at once, and for as long as it is sung.
                        if (2.0..4.0).contains(&step.lyric_t) || n == 1 && from > 0.0 {
                            let any = !letters_beyond(&run, &st, &step).is_empty();
                            assert!(any, "{text} {size:?} {others}: nothing at {}", step.lyric_t);
                        }
                    }
                    if from == 0.0 {
                        assert_eq!(sung.len(), text.chars().count(), "{text} {size:?} {others}");
                    }
                    if worst > spare(tier) {
                        out.push((text, size, others, from, worst));
                    }
                }
            }
        }
        assert!(out.is_empty(), "{out:?}");
    }

    #[test]
    fn a_word_that_is_held_stays_until_its_end() {
        const DT: f32 = 0.05;
        let line = |words: &[(f32, f32, &str)]| LyricLine {
            start: words[0].0,
            end: words[words.len() - 1].1,
            words: (words.iter())
                .map(|&(start, end, text)| LyricWord {
                    start,
                    end,
                    text: text.into(),
                })
                .collect(),
        };
        let mut out = Vec::new();
        for first in [2.1, 2.2, 2.33, 2.35, 2.4, 2.8] {
            let words = [(2.0, first, "夜"), (first, 2.8, "空"), (2.8, 9.0, "星")];
            let after = (0..5).map(|n| {
                let start = 9.0 + 3.0 * n as f32;
                line(&[(start, start + 3.0, "眠れない午前二時全て")])
            });
            let lines: Vec<_> = std::iter::once(line(&words)).chain(after).collect();
            // Played on, begun while the word is held, and played on until a jump there.
            for (from, jump) in [(0.0, 0.0), (4.0, 0.0), (0.0, 3.0)] {
                let mut run = Run::new(13.0, (720.0, 1600.0), DeviceTier::T1);
                let (style, lines) = (LyricStyle::Projected, lines.clone());
                run.lyrics = Some(Arc::new(SongLyrics { style, lines }));
                run.sought = from;
                let mut st = PixelCityState::default();
                let mut worst = 0.0f32;
                for n in 1.. {
                    if n == 60 {
                        run.sought += jump;
                    }
                    let step = run.step(&mut st, n, DT);
                    let now = step.lyric_t;
                    if now >= 8.95 {
                        break;
                    }
                    let letters = letters_beyond(&run, &st, &step);
                    assert!(
                        !letters.is_empty() || now < 2.0,
                        "{first} {from} {jump}: nothing at {now}"
                    );
                    worst = letters.iter().map(|l| l.2).fold(worst, f32::max);
                }
                if worst > spare(DeviceTier::T1) {
                    out.push((first, from, jump, worst));
                }
            }
        }
        assert!(out.is_empty(), "{out:?}");
    }

    #[test]
    fn no_building_that_stands_is_taken_down_for_a_line() {
        let mut run = Run::new(13.0, (1280.0, 720.0), DeviceTier::T3);
        run.lyrics = song(LyricStyle::Standing, 1.7);
        let mut st = PixelCityState::default();
        let mut standing = HashSet::new();
        let mut among = 0;
        for n in 0..500 {
            run.step(&mut st, n, 0.1);
            let now = n as f32 * 0.1;
            let lyrics = st.lyrics.as_ref().unwrap();
            let Some(&(x, z)) = lyrics.places().last().and_then(|p| p.1.first()) else {
                continue;
            };
            for (x, z) in (x - 14..x + 14).flat_map(|x| (z - 14..z + 14).map(move |z| (x, z))) {
                let cell = st.layout.get(x, z);
                if cell.cat == world::CAT_NONE {
                    continue;
                }
                let lands = lyrics.held(cell, st.timeline.schedule_cell(cell).0);
                if lands < now + 0.6 {
                    standing.insert((x, z));
                } else {
                    assert!(
                        !standing.contains(&(x, z)),
                        "{now}: {x} {z} lands at {lands}"
                    );
                }
            }
            among += lyrics
                .places()
                .flat_map(|p| p.1)
                .filter(|&c| standing.contains(c))
                .count();
        }
        assert!(among > 0, "no line was among buildings");
    }

    #[test]
    fn lyrics_stand_beside_the_streets_and_buildings_wait_for_them() {
        for style in [LyricStyle::Projected, LyricStyle::Standing] {
            let mut run = Run::new(13.0, (1920.0, 1080.0), DeviceTier::T3);
            run.lyrics = song(style, 3.0);
            let mut st = PixelCityState::default();
            let (mut places, mut on_road, mut waited) = (HashSet::new(), 0, 0);
            for n in 0..400 {
                run.step(&mut st, n, 0.1);
                let lyrics = st.lyrics.as_ref().unwrap();
                for (start, cells) in lyrics.places() {
                    if places.insert((start.to_bits(), cells.to_vec())) {
                        let cell = |c: &(i32, i32)| st.layout.get(c.0, c.1).kind == world::K_ROAD;
                        on_road += usize::from(cells.iter().any(cell));
                        // What would be built on the site while its line is lit comes later.
                        for c in cells {
                            let cell = st.layout.get(c.0, c.1);
                            let lands = st.timeline.schedule_cell(cell).0;
                            let lands_now = n as f32 * 0.1 + 1.0;
                            let coming = lands_now..start + 3.0;
                            if cell.cat != world::CAT_NONE && coming.contains(&lands) {
                                assert!(lyrics.held(cell, lands) >= start + 3.0);
                                waited += 1;
                            }
                        }
                    }
                }
            }
            assert!(waited > 0, "{style:?}: nothing had to wait");
            assert!(places.len() >= 10, "{style:?}: {}", places.len());
            assert_eq!(on_road, 0, "{style:?}");
        }
    }
}

#[cfg(test)]
mod build_lean {
    use super::*;
    use crate::scene::builtin_states::testkit::{Parts, run};

    /// `build` moves where the camera looks, not the graded palette the city is drawn in.
    #[test]
    fn build_leaves_the_graded_palette_as_it_was() {
        let parts = Parts::of("City Craft");
        let at = |b: f32| {
            let (state, _) = run(
                &parts,
                PixelCityState::default(),
                |_| (b, 0),
                12,
                |s, c| s.update(c),
            );
            state
                .palette
                .iter()
                .flatten()
                .map(|v| v.to_bits())
                .collect::<Vec<_>>()
        };
        assert_eq!(at(0.0), at(1.0));
    }
}
