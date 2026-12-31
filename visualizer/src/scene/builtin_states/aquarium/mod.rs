//! Aquarium built-in visualizer state.
//!
//! Runs procedural infinite pixel-art aquarium simulation and rasterization on
//! the CPU, emitting each finished frame as an opaque (`A = 255`) `CpuSurface`
//! scaled up by an exact integer `px_scale` on the GPU.

pub mod buildings;
pub mod compose;
pub mod core;
pub mod creatures;
pub mod life;
pub mod props;
pub mod render;
pub mod world;

use std::sync::OnceLock;
#[cfg(not(test))]
use std::time::{SystemTime, UNIX_EPOCH};

use super::{BUILD_LEAN, build_at};
use crate::chart::{ChartEvent, ChartEventKind};
use crate::scene::rv::{DeviceTier, UpdateContext};

use self::world::{Aquarium, AudioLevels, EV_ACCENT, EV_HAT, EV_KICK, EV_SNARE, TodWeights};

// `scene.toml` input indices
const IN_ENERGY: usize = 0;
const IN_LOW: usize = 1;
const IN_MID: usize = 2;
const IN_HIGH: usize = 3;
const IN_IMPACT: usize = 4;
const IN_LOCAL_TIME: usize = 5;
const IN_BUILD: usize = 6;

// `scene.toml` param indices
const PM_BIOME: usize = 0;
const PM_SPEED: usize = 1;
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

#[cfg(not(test))]
#[inline]
fn mix_u32(mut x: u32) -> u32 {
    x = x.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let w = ((x >> ((x >> 28).wrapping_add(4))) ^ x).wrapping_mul(277_803_737);
    (w >> 22) ^ w
}

/// Process-lifetime aquarium seed: deterministic (`1337`) under `#[cfg(test)]`,
/// fresh per app launch and stable across scene re-entries at runtime.
pub fn session_seed() -> u32 {
    static SEED: OnceLock<u32> = OnceLock::new();
    *SEED.get_or_init(|| {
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
            let s = mix_u32((nanos as u32) ^ mix_u32((nanos >> 32) as u32));
            if s == 0 { 1337 } else { s }
        }
    })
}

/// Time-of-day weights (`0..=1` each) derived purely from the local clock.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TimeOfDay {
    pub night: f32,
    pub dusk: f32,
    pub dawn: f32,
}

#[inline]
fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Map local clock hours onto `(night, dusk, dawn)` using the scene's
/// `hour` / `sunrise` / `sunset` / `twilight` parameters.
pub fn time_of_day_from_clock(
    local_time: f32,
    held_hour: f32,
    sunrise: f32,
    sunset: f32,
    twilight: f32,
) -> TimeOfDay {
    let hours = if held_hour >= 0.0 {
        held_hour.rem_euclid(24.0)
    } else if local_time >= 0.0 {
        local_time.rem_euclid(24.0)
    } else {
        0.5 * (sunrise + sunset)
    };
    let day = (sunset - sunrise).rem_euclid(24.0).clamp(1.0, 23.0);
    let night_len = 24.0 - day;
    let tw = twilight.clamp(0.05, night_len / 3.0);
    let since = (hours - sunrise).rem_euclid(24.0);

    let dusk_in = smoothstep(day - tw, day, since);
    let dusk_out = 1.0 - smoothstep(day, day + tw, since);
    let dusk = dusk_in * dusk_out;

    let dawn_start = 24.0 - tw;
    let dawn_in = smoothstep(dawn_start - tw * 0.5, dawn_start + tw * 0.25, since);
    let dawn_out = 1.0 - smoothstep(dawn_start + tw * 0.25, 24.0, since);
    let dawn = dawn_in * dawn_out;

    let night = smoothstep(day, day + tw, since) * (1.0 - smoothstep(dawn_start, 24.0, since));
    TimeOfDay { night, dusk, dawn }
}

fn tod_weights(tod: TimeOfDay) -> TodWeights {
    let night = f64::from(tod.night).clamp(0.0, 1.0);
    let dusk = f64::from(tod.dusk).clamp(0.0, 1.0);
    let dawn = f64::from(tod.dawn).clamp(0.0, 1.0);
    let non_day = night + dusk + dawn;
    if non_day >= 1.0 {
        let inv = 1.0 / non_day;
        TodWeights {
            day: 0.0,
            dusk: dusk * inv,
            night: night * inv,
            dawn: dawn * inv,
        }
    } else {
        TodWeights {
            day: 1.0 - non_day,
            dusk,
            night,
            dawn,
        }
    }
}

/// Choose tier-appropriate art resolution with an exact integer `px_scale`
/// plus a 1-art-pixel scroll guard border (`W = ceil(screen / scale) + 1`),
/// matching City Craft's GPU post-pass contract.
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

pub struct AquariumState {
    aquarium: Aquarium,
    seed: u32,
    wall: f32,
    last_biome_param: i32,
    last_song_seed: u32,
    last_eval_t: f32,
    last_had_chart: bool,
    chart_scratch: Vec<ChartEvent>,
    near_scratch: Vec<ChartEvent>,
    prev_low: f32,
    prev_mid: f32,
    prev_high: f32,
    prev_impact: f32,
    kick_cd: f32,
    snare_cd: f32,
    hat_cd: f32,
    accent_cd: f32,
}

impl Default for AquariumState {
    fn default() -> Self {
        let seed = session_seed();
        Self {
            aquarium: Aquarium::new(seed),
            seed,
            wall: 0.0,
            last_biome_param: -1,
            last_song_seed: 0,
            last_eval_t: -1.0,
            last_had_chart: false,
            chart_scratch: Vec::with_capacity(64),
            near_scratch: Vec::with_capacity(64),
            prev_low: 0.0,
            prev_mid: 0.0,
            prev_high: 0.0,
            prev_impact: 0.0,
            kick_cd: 0.0,
            snare_cd: 0.0,
            hat_cd: 0.0,
            accent_cd: 0.0,
        }
    }
}

/// How far (s) a low onset takes a beat's kick for its own.
const NEAR_LOW: f32 = 0.14;

/// The scene's events for the chart's `events` of one step. A beat is a kick unless a low onset
/// is near it (that onset is the kick: `near_lows` are the low onsets of the step and of the
/// frames either side of it, so that a beat and its low onset in two frames are one kick), unless
/// the chart is `drumless` (the grid that goes on under a song with no drums is no kick), and
/// unless its strength is gone (`ChartEvent::beat_is_silent`).
fn chart_pending(
    events: &[ChartEvent],
    near_lows: &[f32],
    drumless: bool,
    pending: &mut Vec<(u8, f64)>,
) {
    for ev in events {
        if ev.kind == ChartEventKind::Beat
            && (drumless
                || ev.beat_is_silent()
                || events
                    .iter()
                    .any(|o| o.kind == ChartEventKind::Low && (o.time - ev.time).abs() < NEAR_LOW)
                || near_lows.iter().any(|&t| (t - ev.time).abs() < NEAR_LOW))
        {
            continue;
        }
        let kind = match ev.kind {
            ChartEventKind::Beat | ChartEventKind::Low => EV_KICK,
            ChartEventKind::Mid => EV_SNARE,
            ChartEventKind::High => EV_HAT,
            ChartEventKind::Accent => EV_ACCENT,
        };
        // A beat keeps the strength the chart gives it (a weak one stays weak); an onset is at
        // least 0.1 as it always was.
        let floor = if ev.kind == ChartEventKind::Beat {
            0.0
        } else {
            0.1
        };
        pending.push((kind, f64::from(ev.strength.clamp(floor, 1.0))));
    }
}

impl AquariumState {
    /// What carries over from one frame to the next that `build` must never move: the camera and
    /// every school member's place, as bits.
    #[cfg(test)]
    pub(super) fn carried_over(&self) -> Vec<u64> {
        let aq = &self.aquarium;
        let mut bits = vec![
            aq.cam_x.to_bits(),
            aq.cam_v.to_bits(),
            aq.speed_mul.to_bits(),
        ];
        for school in &aq.schools {
            for m in &school.members {
                bits.push(m.x.to_bits());
                bits.push(m.y.to_bits());
            }
        }
        bits
    }

    fn reset_state(&mut self, song_seed: u32, has_chart: bool) {
        self.seed = session_seed();
        self.aquarium.reinit(self.seed);
        self.wall = 0.0;
        self.last_biome_param = -1;
        self.last_song_seed = song_seed;
        self.last_eval_t = -1.0;
        self.last_had_chart = has_chart;
        self.chart_scratch.clear();
        self.prev_low = 0.0;
        self.prev_mid = 0.0;
        self.prev_high = 0.0;
        self.prev_impact = 0.0;
        self.kick_cd = 0.0;
        self.snare_cd = 0.0;
        self.hat_cd = 0.0;
        self.accent_cd = 0.0;
    }

    fn pump_live_fallback(&mut self, dt: f32, low: f32, mid: f32, high: f32, impact: f32) {
        self.kick_cd = (self.kick_cd - dt).max(0.0);
        self.snare_cd = (self.snare_cd - dt).max(0.0);
        self.hat_cd = (self.hat_cd - dt).max(0.0);
        self.accent_cd = (self.accent_cd - dt).max(0.0);

        if impact > 0.55 && self.prev_impact <= 0.55 && self.accent_cd <= 0.0 {
            self.aquarium
                .pending
                .push((EV_ACCENT, f64::from(impact.clamp(0.5, 1.0))));
            self.accent_cd = 0.85;
        }
        let low_rise = low - self.prev_low;
        if low > 0.42 && low_rise > 0.08 && self.kick_cd <= 0.0 {
            self.aquarium
                .pending
                .push((EV_KICK, f64::from(low.clamp(0.3, 1.0))));
            self.kick_cd = 0.22;
        }
        let mid_rise = mid - self.prev_mid;
        if mid > 0.36 && mid_rise > 0.07 && self.snare_cd <= 0.0 {
            self.aquarium
                .pending
                .push((EV_SNARE, f64::from(mid.clamp(0.25, 1.0))));
            self.snare_cd = 0.18;
        }
        let high_rise = high - self.prev_high;
        if high > 0.32 && high_rise > 0.06 && self.hat_cd <= 0.0 {
            self.aquarium
                .pending
                .push((EV_HAT, f64::from(high.clamp(0.2, 1.0))));
            self.hat_cd = 0.10;
        }

        self.prev_low = low;
        self.prev_mid = mid;
        self.prev_high = high;
        self.prev_impact = impact;
    }

    pub fn update(&mut self, ctx: &mut UpdateContext) -> Vec<f32> {
        let dt = ctx.dt();
        let has_chart = ctx.chart.is_some();

        if ctx.frame.first {
            self.reset_state(ctx.frame.song_seed, has_chart);
        }
        self.wall += dt;

        // Biome selection (`-1` = auto-cycle, `0..=9` = fixed biome).
        let biome_param = (prm(ctx, PM_BIOME, -1.0).round() as i32).clamp(-1, 9);
        if ctx.frame.first || biome_param != self.last_biome_param {
            self.aquarium.set_fixed_biome(biome_param);
            self.last_biome_param = biome_param;
        }

        // Scroll speed multiplier (`0.0..=3.0`).
        self.aquarium.speed_mul = f64::from(prm(ctx, PM_SPEED, 1.0).clamp(0.0, 3.0));
        // As the next section is announced the schools draw closer to their centre: this frame's
        // picture only (`draw_fish` moves no member, and the camera pace is as it was).
        self.aquarium.build_gather = f64::from(BUILD_LEAN * build_at(ctx.inputs, IN_BUILD));

        // Time-of-day weights synced smoothly to local clock / held hour.
        let tod = time_of_day_from_clock(
            inp(ctx, IN_LOCAL_TIME),
            prm(ctx, PM_HOUR, -1.0),
            prm(ctx, PM_SUNRISE, 6.5),
            prm(ctx, PM_SUNSET, 18.5),
            prm(ctx, PM_TWILIGHT, 1.0),
        );
        let tod_w = tod_weights(tod);

        // Tier-appropriate art resolution with exact integer px_scale.
        self.aquarium.set_tier(ctx.frame.tier);
        let (art_w, art_h, px_scale) = art_dimensions(
            ctx.frame.resolution.0,
            ctx.frame.resolution.1,
            ctx.frame.tier,
        );
        self.aquarium.resize(art_w, art_h);
        self.aquarium.quality = f64::from(ctx.frame.quality.clamp(0.25, 1.0));

        // Presentation lead matching City Craft's async rinf + texture upload compensation.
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

        let song_switched = ctx.frame.song_seed != 0
            && self.last_song_seed != 0
            && ctx.frame.song_seed != self.last_song_seed;
        let jumped_back = self.last_eval_t >= 0.0 && eval_t < self.last_eval_t - 0.35;
        let chart_arrived = has_chart && !self.last_had_chart;

        let energy = inp(ctx, IN_ENERGY).clamp(0.0, 1.0);
        let low = inp(ctx, IN_LOW).clamp(0.0, 1.0);
        let mid = inp(ctx, IN_MID).clamp(0.0, 1.0);
        let high = inp(ctx, IN_HIGH).clamp(0.0, 1.0);
        let impact = inp(ctx, IN_IMPACT).clamp(0.0, 1.0);

        if let Some(ch) = ctx.chart
            && ctx.frame.song > 0.0
        {
            let from = if ctx.frame.first
                || song_switched
                || jumped_back
                || chart_arrived
                || self.last_eval_t < 0.0
            {
                (eval_t - dt).max(0.0)
            } else {
                self.last_eval_t.max(eval_t - 0.25)
            };
            if eval_t > from {
                self.chart_scratch.clear();
                ch.events_in(f64::from(from), f64::from(eval_t), &mut self.chart_scratch);
                // The low onsets of the frames either side decide a beat's kick as well.
                ch.events_in(
                    f64::from(from - NEAR_LOW),
                    f64::from(eval_t + NEAR_LOW),
                    &mut self.near_scratch,
                );
                let near: Vec<f32> = self
                    .near_scratch
                    .iter()
                    .filter(|e| e.kind == ChartEventKind::Low)
                    .map(|e| e.time)
                    .collect();
                chart_pending(
                    &self.chart_scratch,
                    &near,
                    ch.drumless(),
                    &mut self.aquarium.pending,
                );
            }
        } else {
            self.pump_live_fallback(dt, low, mid, high, impact);
        }

        if ctx.frame.song_seed != 0 {
            self.last_song_seed = ctx.frame.song_seed;
        }
        self.last_eval_t = eval_t;
        self.last_had_chart = has_chart;

        self.aquarium.levels = AudioLevels {
            energy: f64::from(energy),
            bass: f64::from(low),
            mid: f64::from(mid),
            high: f64::from(high),
        };
        let surf = self.aquarium.step_frame(f64::from(dt), tod_w);

        ctx.surface = Some(surf);
        let frac_x = (self.aquarium.cam_x - self.aquarium.cam_x.floor()) as f32;
        let frac_y = 0.0f32;

        vec![
            art_w as f32,
            art_h as f32,
            frac_x,
            frac_y,
            px_scale,
            ctx.frame.resolution.0,
            ctx.frame.resolution.1,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::inputs::MusicValues;
    use crate::scene::rv::{FrameInfo, LookInfo, ShotInfo, v2, v4};

    #[allow(clippy::too_many_arguments)]
    fn make_ctx<'a>(
        music: &'a MusicValues,
        inputs: &'a [f32],
        params: &'a [f32],
        post: &'a mut [f32],
        index: u32,
        first: bool,
        res: (f32, f32),
        tier: DeviceTier,
    ) -> UpdateContext<'a> {
        let dt = 1.0 / 60.0;
        UpdateContext {
            frame: FrameInfo {
                time: index as f32 * dt,
                dt,
                index,
                first,
                resolution: v2(res.0, res.1),
                aspect: res.0 / res.1,
                seed: 1,
                accent: v4(0.0, 0.0, 0.0, 0.0),
                covers: 0,
                quality: 1.0,
                tier,
                song: 0.0,
                song_seed: 42,
            },
            music,
            inputs,
            params,
            shot: ShotInfo::default(),
            look: LookInfo::default(),
            spectrum: &[],
            waveform: &[],
            post,
            chart: None,
            surface: None,
            cover_bytes: None,
            lyrics: None,
        }
    }

    #[test]
    fn golden_ground_y_vectors() {
        let mut aq = Aquarium::new(123_456);
        aq.resize(320, 180);
        let xs = [0.0, 32.0, 100.0, 250.0, 400.0];
        let got: Vec<i32> = xs.iter().map(|&x| aq.ground_y(x)).collect();
        assert_eq!(got, vec![141, 135, 141, 151, 151]);
    }

    #[test]
    fn emits_opaque_surface_and_seven_state_floats() {
        let mut st = AquariumState::default();
        let music = MusicValues::default();
        let inputs = [0.5, 0.3, 0.2, 0.1, 0.0, 12.0];
        let params = [-1.0, 1.0, -1.0, 6.5, 18.5, 1.0];
        let mut post = vec![0.0f32; 18];
        let mut ctx = make_ctx(
            &music,
            &inputs,
            &params,
            &mut post,
            0,
            true,
            (1920.0, 1080.0),
            DeviceTier::T3,
        );
        let floats = st.update(&mut ctx);
        let surf = ctx.surface.expect("Aquarium must emit CpuSurface");
        assert_eq!(floats.len(), 7);
        assert_eq!(floats[0], 481.0);
        assert_eq!(floats[1], 271.0);
        assert!(floats[2] >= 0.0 && floats[2] < 1.0);
        assert_eq!(floats[3], 0.0);
        assert_eq!(floats[4], 4.0);
        assert_eq!((floats[5], floats[6]), (1920.0, 1080.0));
        assert_eq!((surf.width, surf.height), (481, 271));
        assert_eq!(surf.rgba.len(), 481 * 271 * 4);
        assert!(surf.rgba.as_chunks::<4>().0.iter().all(|px| px[3] == 255));
    }

    #[test]
    fn all_ten_biomes_render_opaque_distinct_frames() {
        let music = MusicValues::default();
        let inputs = [0.55, 0.35, 0.25, 0.2, 0.0, 12.0];
        let mut post = vec![0.0f32; 18];
        let mut means: Vec<[f64; 3]> = Vec::with_capacity(10);

        for bi in 0..10 {
            let mut st = AquariumState::default();
            let params = [bi as f32, 1.0, 12.0, 6.5, 18.5, 1.0];
            let mut last_rgba = Vec::new();
            for frame in 0..5u32 {
                let mut ctx = make_ctx(
                    &music,
                    &inputs,
                    &params,
                    &mut post,
                    frame,
                    frame == 0,
                    (960.0, 540.0),
                    DeviceTier::T1,
                );
                let _ = st.update(&mut ctx);
                let surf = ctx.surface.expect("must emit surface");
                assert!(
                    surf.rgba.as_chunks::<4>().0.iter().all(|px| px[3] == 255),
                    "biome {bi} frame {frame} has non-opaque alpha"
                );
                if frame == 4 {
                    last_rgba = surf.rgba;
                }
            }
            let pixels = last_rgba.as_chunks::<4>().0;
            let n = pixels.len() as f64;
            let (mut sr, mut sg, mut sb, mut sl, mut sl2) = (0.0, 0.0, 0.0, 0.0, 0.0);
            for px in pixels {
                let r = f64::from(px[0]);
                let g = f64::from(px[1]);
                let b = f64::from(px[2]);
                let l = 0.299 * r + 0.587 * g + 0.114 * b;
                sr += r;
                sg += g;
                sb += b;
                sl += l;
                sl2 += l * l;
            }
            let mean_l = sl / n;
            let var_l = (sl2 / n) - mean_l * mean_l;
            assert!(
                var_l > 5.0,
                "biome {bi} rendered near-blank frame (luminance variance {var_l})"
            );
            means.push([sr / n, sg / n, sb / n]);
        }

        // Verify distinct RGB palettes across all 10 biomes.
        let mut distinct_pairs = 0usize;
        for i in 0..means.len() {
            for j in (i + 1)..means.len() {
                let dr = means[i][0] - means[j][0];
                let dg = means[i][1] - means[j][1];
                let db = means[i][2] - means[j][2];
                let dist = (dr * dr + dg * dg + db * db).sqrt();
                if dist > 2.0 {
                    distinct_pairs += 1;
                }
            }
        }
        assert!(
            distinct_pairs >= 40,
            "expected distinct RGB palettes across 10 biomes, got {distinct_pairs}/45 distinct pairs"
        );
    }

    #[test]
    fn idempotency_scene_reentry_bit_identical() {
        let music = MusicValues::default();
        let params = [-1.0, 1.0, 14.5, 6.5, 18.5, 1.0];
        let mut post_a = vec![0.0f32; 18];
        let mut post_b = vec![0.0f32; 18];

        let mut st_a = AquariumState::default();
        let mut st_b = AquariumState::default();

        let mut rgba_a = Vec::new();
        let mut rgba_b = Vec::new();

        for frame in 0..20u32 {
            let pulse = if frame % 5 == 0 { 0.8 } else { 0.2 };
            let inputs = [
                0.6,
                pulse,
                0.3,
                0.25,
                if frame == 10 { 0.9 } else { 0.0 },
                14.5,
            ];
            let mut ctx_a = make_ctx(
                &music,
                &inputs,
                &params,
                &mut post_a,
                frame,
                frame == 0,
                (960.0, 540.0),
                DeviceTier::T1,
            );
            let mut ctx_b = make_ctx(
                &music,
                &inputs,
                &params,
                &mut post_b,
                frame,
                frame == 0,
                (960.0, 540.0),
                DeviceTier::T1,
            );
            let fa = st_a.update(&mut ctx_a);
            let fb = st_b.update(&mut ctx_b);
            assert_eq!(fa, fb, "state floats diverged on frame {frame}");
            rgba_a = ctx_a.surface.expect("surface a").rgba;
            rgba_b = ctx_b.surface.expect("surface b").rgba;
        }
        assert_eq!(rgba_a, rgba_b, "re-entered scene must be bit-identical");
    }

    #[test]
    fn soak_2000_frames_biome_switches_and_audio_impulses() {
        let mut st = AquariumState::default();
        let music = MusicValues::default();
        let mut post = vec![0.0f32; 18];

        for frame in 0..2000u32 {
            let biome = if frame < 1000 {
                ((frame / 100) % 10) as f32
            } else {
                -1.0
            };
            let hour = (frame as f32 * 0.012) % 24.0;
            let params = [biome, 1.5, hour, 6.5, 18.5, 1.0];
            let kick = if frame % 12 == 0 { 0.85 } else { 0.15 };
            let snare = if frame % 18 == 6 { 0.75 } else { 0.1 };
            let hat = if frame % 6 == 3 { 0.65 } else { 0.1 };
            let impact = if frame % 90 == 45 { 0.9 } else { 0.0 };
            let inputs = [0.65, kick, snare, hat, impact, hour];

            let mut ctx = make_ctx(
                &music,
                &inputs,
                &params,
                &mut post,
                frame,
                frame == 0,
                (640.0, 360.0),
                DeviceTier::T0,
            );
            let floats = st.update(&mut ctx);
            assert_eq!(floats.len(), 7);
            if frame % 250 == 249 {
                let surf = ctx.surface.expect("surface");
                assert!(surf.rgba.as_chunks::<4>().0.iter().all(|px| px[3] == 255));
            }
        }

        // Verify bounded entity, particle, and cache sizes after 2,000 frames.
        assert!(
            st.aquarium.objs.len() < 400,
            "objs unbounded: {}",
            st.aquarium.objs.len()
        );
        assert!(
            st.aquarium.back.len() < 300,
            "back unbounded: {}",
            st.aquarium.back.len()
        );
        assert!(
            st.aquarium.mid.len() < 300,
            "mid unbounded: {}",
            st.aquarium.mid.len()
        );
        assert!(
            st.aquarium.fg.len() < 200,
            "fg unbounded: {}",
            st.aquarium.fg.len()
        );
        assert!(
            st.aquarium.parts.len() <= 500,
            "parts unbounded: {}",
            st.aquarium.parts.len()
        );
        assert!(
            st.aquarium.schools.len() < 60,
            "schools unbounded: {}",
            st.aquarium.schools.len()
        );
        assert!(
            st.aquarium.specials.len() < 30,
            "specials unbounded: {}",
            st.aquarium.specials.len()
        );
        assert!(
            st.aquarium.segs.len() <= 12,
            "segs unbounded: {}",
            st.aquarium.segs.len()
        );
    }

    #[test]
    fn clock_maps_day_dusk_night_dawn() {
        let noon = time_of_day_from_clock(12.0, -1.0, 6.5, 18.5, 1.0);
        assert!(noon.night < 0.01 && noon.dusk < 0.01 && noon.dawn < 0.01);
        let dusk = time_of_day_from_clock(18.5, -1.0, 6.5, 18.5, 1.0);
        assert!(dusk.dusk > 0.8);
        let midnight = time_of_day_from_clock(0.0, -1.0, 6.5, 18.5, 1.0);
        assert!(midnight.night > 0.99);
        let dawn = time_of_day_from_clock(5.75, -1.0, 6.5, 18.5, 1.0);
        assert!(dawn.dawn > 0.5);
    }

    #[test]
    fn simd_compose_matches_scalar() {
        use fearless_simd::Level;

        for bi in 0..10 {
            for &hour in &[12.0f32, 0.0f32] {
                let mut aq = Aquarium::new(1337);
                aq.set_fixed_biome(bi);
                aq.set_tier(DeviceTier::T3);
                aq.resize(481, 271);
                aq.levels = AudioLevels {
                    energy: 0.65,
                    bass: 0.5,
                    mid: 0.35,
                    high: 0.25,
                };
                let tod_w = tod_weights(time_of_day_from_clock(hour, hour, 6.5, 18.5, 1.0));
                for _ in 0..8 {
                    let _ = aq.step_frame(1.0 / 60.0, tod_w);
                }
                aq.step_sim(1.0 / 60.0, tod_w);
                let cam_raw = aq.cam_x;
                aq.cam_x = cam_raw.floor();
                aq.prep();
                aq.rf += 1;
                aq.fog.fill(255);
                aq.lit.fill(0);
                aq.clear_fgm();
                aq.clear_lightmap();
                aq.lights.clear();
                aq.draw_sky();
                aq.draw_toon_curls();
                aq.draw_ridge(0);
                aq.draw_layer_objs_pub_mid();
                aq.draw_ridge(1);
                aq.ground_glow_pub_mid();
                aq.draw_shoals();
                aq.draw_whales();
                aq.draw_layer_objs_pub_back();
                aq.draw_ridge(2);
                aq.ground_glow_pub_back();
                aq.draw_fish(0.0, 0.92);
                aq.draw_objs(0);
                aq.draw_ground();
                aq.draw_objs(1);
                aq.draw_specials();
                aq.draw_fish(0.92, 9.0);
                aq.draw_ceiling();
                aq.draw_particles();
                aq.draw_fg();
                aq.splat_lights();

                let scalar = aq.compose_surface_with_level(Level::baseline());
                let simd = aq.compose_surface_with_level(Level::new());
                aq.cam_x = cam_raw;

                if scalar.rgba != simd.rgba {
                    let mut diffs = 0usize;
                    let mut max_diff = 0u8;
                    let mut first = None;
                    for (idx, (&a, &b)) in scalar.rgba.iter().zip(&simd.rgba).enumerate() {
                        if a != b {
                            diffs += 1;
                            let d = a.abs_diff(b);
                            if d > max_diff {
                                max_diff = d;
                            }
                            if first.is_none() {
                                let px = idx / 4;
                                first = Some((px % 481, px / 481, idx % 4, a, b));
                            }
                        }
                    }
                    panic!(
                        "SIMD compose diverged from scalar baseline on biome {bi} hour {hour}: {diffs} bytes differ, max_diff={max_diff}, first={first:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn column_cache_matches_fresh_render() {
        let tod_w = tod_weights(time_of_day_from_clock(12.0, 12.0, 6.5, 18.5, 1.0));
        for bi in 0..10 {
            let mut aq_cached = Aquarium::new(1337);
            let mut aq_fresh = Aquarium::new(1337);
            aq_cached.set_fixed_biome(bi);
            aq_fresh.set_fixed_biome(bi);
            aq_cached.set_tier(DeviceTier::T1);
            aq_fresh.set_tier(DeviceTier::T1);
            aq_cached.resize(321, 181);
            aq_fresh.resize(321, 181);
            aq_cached.bypass_col_cache = false;
            aq_fresh.bypass_col_cache = true;
            let levels = AudioLevels {
                energy: 0.6,
                bass: 0.4,
                mid: 0.3,
                high: 0.2,
            };
            aq_cached.levels = levels;
            aq_fresh.levels = levels;

            for frame in 0..25 {
                let s_cached = aq_cached.step_frame(1.0 / 60.0, tod_w);
                let s_fresh = aq_fresh.step_frame(1.0 / 60.0, tod_w);
                if frame == 0 || frame == 10 || frame == 24 {
                    assert_eq!(
                        s_cached.rgba, s_fresh.rgba,
                        "column cache diverged from fresh render on biome {bi} frame {frame}"
                    );
                }
            }
        }
    }

    #[test]
    #[ignore]
    fn bench_aquarium_suite() {
        use std::time::Instant;

        let music = MusicValues::default();
        let mut post = vec![0.0f32; 18];

        let tiers = [
            ("T0", DeviceTier::T0, (660.0f32, 495.0f32)),
            ("T1", DeviceTier::T1, (960.0f32, 540.0f32)),
            ("T2", DeviceTier::T2, (1260.0f32, 708.0f32)),
            ("T3", DeviceTier::T3, (1920.0f32, 1080.0f32)),
        ];

        println!("\n=== AQUARIUM STEADY-STATE BENCHMARK (10 biomes x Day+Night) ===");
        for &(label, tier, res) in &tiers {
            let (aw, ah, _) = art_dimensions(res.0, res.1, tier);
            let mut times_ms: Vec<f64> = Vec::with_capacity(10 * 2 * 12);
            for bi in 0..10 {
                for &hour in &[12.0f32, 0.0f32] {
                    let mut st = AquariumState::default();
                    let params = [bi as f32, 1.0, hour, 6.5, 18.5, 1.0];
                    // Warmup 15 frames
                    for f in 0..15u32 {
                        let inputs = [0.6, if f % 8 == 0 { 0.8 } else { 0.2 }, 0.3, 0.2, 0.0, hour];
                        let mut ctx =
                            make_ctx(&music, &inputs, &params, &mut post, f, f == 0, res, tier);
                        let _ = st.update(&mut ctx);
                    }
                    // Measure 12 steady-state frames
                    for f in 15..27u32 {
                        let inputs = [0.6, if f % 8 == 0 { 0.8 } else { 0.2 }, 0.3, 0.2, 0.0, hour];
                        let mut ctx =
                            make_ctx(&music, &inputs, &params, &mut post, f, false, res, tier);
                        let t0 = Instant::now();
                        let _ = st.update(&mut ctx);
                        times_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
                    }
                }
            }
            times_ms.sort_by(|a, b| a.total_cmp(b));
            let mean = times_ms.iter().sum::<f64>() / times_ms.len() as f64;
            let p95 = times_ms[(times_ms.len() * 95 / 100).min(times_ms.len() - 1)];
            let max = *times_ms.last().unwrap();
            println!("{label} ({aw}x{ah}): mean={mean:.3}ms  p95={p95:.3}ms  max={max:.3}ms");
        }

        // Cold-frame / biome-switch latency at T3
        println!("\n=== AQUARIUM COLD-FRAME & BIOME-SWITCH LATENCY (T3 481x271) ===");
        let mut cold_ms = Vec::with_capacity(10);
        let mut switch_ms = Vec::with_capacity(10);
        let mut st_sw = AquariumState::default();
        for bi in 0..10 {
            let mut st_cold = AquariumState::default();
            let params = [bi as f32, 1.0, 0.0, 6.5, 18.5, 1.0];
            let inputs = [0.6, 0.4, 0.3, 0.2, 0.0, 0.0];
            let mut ctx = make_ctx(
                &music,
                &inputs,
                &params,
                &mut post,
                0,
                true,
                (1920.0, 1080.0),
                DeviceTier::T3,
            );
            let t0 = Instant::now();
            let _ = st_cold.update(&mut ctx);
            cold_ms.push(t0.elapsed().as_secs_f64() * 1000.0);

            let mut ctx_sw = make_ctx(
                &music,
                &inputs,
                &params,
                &mut post,
                bi as u32,
                bi == 0,
                (1920.0, 1080.0),
                DeviceTier::T3,
            );
            let t1 = Instant::now();
            let _ = st_sw.update(&mut ctx_sw);
            switch_ms.push(t1.elapsed().as_secs_f64() * 1000.0);
        }
        let cold_mean = cold_ms.iter().sum::<f64>() / cold_ms.len() as f64;
        let cold_max = cold_ms.iter().copied().fold(0.0f64, f64::max);
        let sw_mean = switch_ms.iter().sum::<f64>() / switch_ms.len() as f64;
        let sw_max = switch_ms.iter().copied().fold(0.0f64, f64::max);
        println!("Cold frame: mean={cold_mean:.3}ms  max={cold_max:.3}ms");
        println!("Biome switch: mean={sw_mean:.3}ms  max={sw_max:.3}ms");

        // Per-pass breakdown at T3 (481x271), 10 biomes x Day+Night x 10 frames
        println!("\n=== AQUARIUM PER-PASS BREAKDOWN (T3 481x271, mean ms/frame) ===");
        let mut acc_sim = 0.0;
        let mut acc_prep_sky = 0.0;
        let mut acc_terrain = 0.0;
        let mut acc_props_life = 0.0;
        let mut acc_shade_fg = 0.0;
        let mut acc_splat = 0.0;
        let mut acc_compose_flip = 0.0;
        let mut n_frames = 0usize;

        for bi in 0..10 {
            for &hour in &[12.0f32, 0.0f32] {
                let mut aq = Aquarium::new(1337);
                aq.set_fixed_biome(bi);
                aq.set_tier(DeviceTier::T3);
                aq.resize(481, 271);
                aq.levels = AudioLevels {
                    energy: 0.6,
                    bass: 0.4,
                    mid: 0.3,
                    high: 0.2,
                };
                let tod_w = tod_weights(time_of_day_from_clock(hour, hour, 6.5, 18.5, 1.0));
                for _ in 0..15 {
                    let _ = aq.step_frame(1.0 / 60.0, tod_w);
                }
                for _ in 0..10 {
                    let t0 = Instant::now();
                    aq.step_sim(1.0 / 60.0, tod_w);
                    acc_sim += t0.elapsed().as_secs_f64() * 1000.0;

                    let cam_raw = aq.cam_x;
                    aq.cam_x = cam_raw.floor();

                    let t1 = Instant::now();
                    aq.prep();
                    aq.rf += 1;
                    aq.fog.fill(255);
                    aq.lit.fill(0);
                    aq.clear_fgm();
                    aq.clear_lightmap();
                    aq.lights.clear();
                    aq.draw_sky();
                    aq.draw_toon_curls();
                    acc_prep_sky += t1.elapsed().as_secs_f64() * 1000.0;

                    let t2 = Instant::now();
                    aq.draw_ridge(0);
                    acc_terrain += t2.elapsed().as_secs_f64() * 1000.0;

                    let t3 = Instant::now();
                    aq.draw_layer_objs_pub_mid();
                    acc_props_life += t3.elapsed().as_secs_f64() * 1000.0;

                    let t4 = Instant::now();
                    aq.draw_ridge(1);
                    acc_terrain += t4.elapsed().as_secs_f64() * 1000.0;

                    let t5 = Instant::now();
                    aq.ground_glow_pub_mid();
                    aq.draw_shoals();
                    aq.draw_whales();
                    aq.draw_layer_objs_pub_back();
                    acc_props_life += t5.elapsed().as_secs_f64() * 1000.0;

                    let t6 = Instant::now();
                    aq.draw_ridge(2);
                    acc_terrain += t6.elapsed().as_secs_f64() * 1000.0;

                    let t7 = Instant::now();
                    aq.ground_glow_pub_back();
                    aq.draw_fish(0.0, 0.92);
                    aq.draw_objs(0);
                    acc_props_life += t7.elapsed().as_secs_f64() * 1000.0;

                    let t8 = Instant::now();
                    aq.draw_ground();
                    acc_terrain += t8.elapsed().as_secs_f64() * 1000.0;

                    let t9 = Instant::now();
                    aq.draw_objs(1);
                    aq.draw_specials();
                    aq.draw_fish(0.92, 9.0);
                    acc_props_life += t9.elapsed().as_secs_f64() * 1000.0;

                    let t10 = Instant::now();
                    aq.draw_ceiling();
                    acc_terrain += t10.elapsed().as_secs_f64() * 1000.0;

                    let t11 = Instant::now();
                    aq.draw_particles();
                    aq.draw_fg_only();
                    acc_props_life += t11.elapsed().as_secs_f64() * 1000.0;

                    let t12 = Instant::now();
                    aq.shade_fg();
                    acc_shade_fg += t12.elapsed().as_secs_f64() * 1000.0;

                    let t13 = Instant::now();
                    aq.splat_lights();
                    acc_splat += t13.elapsed().as_secs_f64() * 1000.0;

                    let t14 = Instant::now();
                    let _surf = aq.compose_surface();
                    acc_compose_flip += t14.elapsed().as_secs_f64() * 1000.0;

                    aq.cam_x = cam_raw;
                    n_frames += 1;
                }
            }
        }
        let nf = n_frames as f64;
        let tot = (acc_sim
            + acc_prep_sky
            + acc_terrain
            + acc_props_life
            + acc_shade_fg
            + acc_splat
            + acc_compose_flip)
            / nf;
        println!(
            "  step/sim:          {:6.3}ms ({:4.1}%)",
            acc_sim / nf,
            acc_sim / nf / tot * 100.0
        );
        println!(
            "  prep+sky:          {:6.3}ms ({:4.1}%)",
            acc_prep_sky / nf,
            acc_prep_sky / nf / tot * 100.0
        );
        println!(
            "  terrain/ridge/ceil:{:6.3}ms ({:4.1}%)",
            acc_terrain / nf,
            acc_terrain / nf / tot * 100.0
        );
        println!(
            "  props/plants/life: {:6.3}ms ({:4.1}%)",
            acc_props_life / nf,
            acc_props_life / nf / tot * 100.0
        );
        println!(
            "  shade_fg:          {:6.3}ms ({:4.1}%)",
            acc_shade_fg / nf,
            acc_shade_fg / nf / tot * 100.0
        );
        println!(
            "  splat_lights:      {:6.3}ms ({:4.1}%)",
            acc_splat / nf,
            acc_splat / nf / tot * 100.0
        );
        println!(
            "  compose+flip:      {:6.3}ms ({:4.1}%)",
            acc_compose_flip / nf,
            acc_compose_flip / nf / tot * 100.0
        );
        println!("  TOTAL:             {:6.3}ms", tot);
    }

    fn ev(time: f32, kind: ChartEventKind) -> ChartEvent {
        ChartEvent {
            time,
            strength: 0.8,
            kind,
        }
    }

    /// The kicks `chart_pending` makes of a real chart (a grid of beats of `strength`, the low
    /// onsets `low`), through `Chart::events_in`.
    fn pending_of_chart(strength: f64, low: &[f64]) -> Vec<(u8, f64)> {
        let mut raw = chart_analyzer::Chart::empty(10.0);
        raw.tempo.bpm = 120.0;
        raw.tempo.confidence = 1.0;
        raw.drum_weight = 1.0;
        raw.beats = (0..20)
            .map(|i| chart_analyzer::chart::Beat {
                t: f64::from(i) * 0.5,
                bar: i64::from(i / 4),
                pos: i64::from(i % 4),
                strength,
                confidence: 1.0,
            })
            .collect();
        raw.streams.low.events = low.iter().map(|&t| [t, 0.9]).collect();
        let chart = crate::Chart::from_analysis(raw);
        let (mut events, mut near_events) = (vec![], vec![]);
        chart.events_in(0.0, 9.0, &mut events);
        chart.events_in(-NEAR_LOW as f64, 9.0 + NEAR_LOW as f64, &mut near_events);
        let near: Vec<f32> = near_events
            .iter()
            .filter(|e| e.kind == ChartEventKind::Low)
            .map(|e| e.time)
            .collect();
        let mut pending = vec![];
        chart_pending(&events, &near, chart.drumless(), &mut pending);
        pending
    }

    #[test]
    fn a_weak_beat_of_a_real_chart_is_not_lifted_and_a_silent_one_makes_no_kick() {
        // 0.05: under the 0.1 that every beat used to be lifted to.
        let weak = pending_of_chart(0.05, &[]);
        assert!(weak.len() >= 18);
        assert!(
            weak.iter().all(|&(k, s)| k == EV_KICK && s < 0.1),
            "{weak:?}"
        );
        // 0.01: silent, no kick.
        assert!(pending_of_chart(0.01, &[]).is_empty());
        // A real low onset is a kick all the same.
        let low = pending_of_chart(0.01, &[1.0, 3.0]);
        assert_eq!(low.len(), 2, "{low:?}");
        assert!(low.iter().all(|&(k, s)| k == EV_KICK && s >= 0.1));
    }

    #[test]
    fn a_drumless_grid_makes_no_phantom_kick() {
        // Empty percussion, the grid goes on: four beats and nothing else.
        let beats: Vec<ChartEvent> = (0..4)
            .map(|i| ev(i as f32 * 0.5, ChartEventKind::Beat))
            .collect();
        let mut pending = vec![];
        chart_pending(&beats, &[], true, &mut pending);
        assert!(pending.is_empty(), "{pending:?}");
        // The same grid in a song with drums stays a kick per beat.
        chart_pending(&beats, &[], false, &mut pending);
        assert_eq!(pending.len(), 4);
        assert!(pending.iter().all(|&(k, _)| k == EV_KICK));
    }

    #[test]
    fn real_kicks_are_kicks_and_their_beats_are_not_doubled() {
        let events = [
            ev(1.0, ChartEventKind::Beat),
            ev(1.02, ChartEventKind::Low),
            ev(1.5, ChartEventKind::Beat),
            ev(1.5, ChartEventKind::Mid),
        ];
        // With drums: the low onset's kick, the lone beat's kick, the snare.
        let mut pending = vec![];
        chart_pending(&events, &[], false, &mut pending);
        let kinds: Vec<u8> = pending.iter().map(|p| p.0).collect();
        assert_eq!(kinds, vec![EV_KICK, EV_KICK, EV_SNARE]);
        // Without (drum weight under one half): only what was heard, the low onset.
        let mut pending = vec![];
        chart_pending(&events, &[], true, &mut pending);
        let kinds: Vec<u8> = pending.iter().map(|p| p.0).collect();
        assert_eq!(kinds, vec![EV_KICK, EV_SNARE]);
    }

    #[test]
    fn a_fast_song_over_170_bpm_keeps_every_kick() {
        // 180 BPM: a low onset every 1/3 s, all of them kicks; none is dropped or folded.
        let events: Vec<ChartEvent> = (0..9)
            .map(|i| ev(i as f32 * 60.0 / 180.0, ChartEventKind::Low))
            .collect();
        let mut pending = vec![];
        chart_pending(&events, &[], false, &mut pending);
        assert_eq!(pending.len(), 9);
        assert!(pending.iter().all(|&(k, _)| k == EV_KICK));
    }

    #[test]
    fn a_beat_and_its_low_onset_in_two_frames_are_one_kick() {
        // Frame 1 (60 Hz) holds the beat at 1.000 s, frame 2 the low onset at 1.020 s.
        let frame1 = [ev(1.0, ChartEventKind::Beat)];
        let frame2 = [ev(1.02, ChartEventKind::Low)];
        let mut pending = vec![];
        // Each frame sees the low onsets of its own and of the frames either side of it.
        chart_pending(&frame1, &[1.02], false, &mut pending);
        chart_pending(&frame2, &[], false, &mut pending);
        assert_eq!(pending.len(), 1, "{pending:?}");
        assert_eq!(pending[0].0, EV_KICK);
        // The other order: the low onset first, the beat in the next frame.
        let mut pending = vec![];
        chart_pending(&frame2, &[], false, &mut pending);
        chart_pending(&frame1, &[1.02], false, &mut pending);
        assert_eq!(pending.len(), 1, "{pending:?}");
        // A beat with no low onset near it in any frame is still a kick.
        let mut pending = vec![];
        chart_pending(&frame1, &[1.5], false, &mut pending);
        assert_eq!(pending.len(), 1);
    }

    #[test]
    fn a_beat_with_its_strength_gone_makes_no_kick_and_a_real_low_stays() {
        let silent = ChartEvent {
            time: 2.0,
            strength: 0.0,
            kind: ChartEventKind::Beat,
        };
        let low = ChartEvent {
            time: 2.5,
            strength: 0.0,
            kind: ChartEventKind::Low,
        };
        let mut pending = vec![];
        chart_pending(&[silent, low], &[], false, &mut pending);
        assert_eq!(pending.len(), 1, "{pending:?}");
        assert_eq!(pending[0].0, EV_KICK);
        assert!(pending[0].1 >= 0.1, "the low onset keeps its own strength");
    }
}

#[cfg(test)]
mod build_lean {
    use super::*;
    use crate::scene::builtin_states::testkit::{Parts, run};

    /// `build` moves how fast the reef drifts, not the colours of its time of day.
    #[test]
    fn build_leaves_the_palette_of_the_time_of_day_as_it_was() {
        let parts = Parts::of("Aquarium");
        let at = |b: f32| {
            let (state, _) = run(
                &parts,
                AquariumState::default(),
                |_| (b, 0),
                12,
                |s, c| s.update(c),
            );
            format!("{:?}", state.aquarium.tod)
        };
        assert_eq!(at(0.0), at(1.0));
    }
}
