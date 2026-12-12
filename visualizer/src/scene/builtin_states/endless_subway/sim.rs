//! Beat timeline, reactive lighting, poster swap manager, walking camera,
//! flood/rain weather systems, floating prop physics, particle system, and fog.

use std::collections::HashMap;
use std::f32::consts::{PI, TAU};

use crate::chart::{Chart, ChartEvent, ChartEventKind};

use super::math::{
    CS, EV_ACCENT, EV_HAT, EV_KICK, EV_SNARE, Mulberry32, PART_MAX, ParticlePacked, PropInstance,
    WIN, hashf, mul3, rot_y, tilt, translate,
};
use super::world::{AtlasRects, World};

/// Ordered musical event timeline backed by `Chart::events_in` with a live BPM fallback.
pub struct SubwayTimeline {
    events: Vec<(f32, u8, f32)>,
    last_chart_t: f32,
    last_fire_t: f32,
    live_next_beat: f32,
    live_step: u32,
    scratch: Vec<ChartEvent>,
}

impl Default for SubwayTimeline {
    fn default() -> Self {
        Self::new()
    }
}

impl SubwayTimeline {
    pub fn new() -> Self {
        Self {
            events: Vec::with_capacity(256),
            last_chart_t: -100.0,
            last_fire_t: -100.0,
            live_next_beat: 0.0,
            live_step: 0,
            scratch: Vec::with_capacity(256),
        }
    }

    pub fn reset(&mut self, now: f32) {
        self.events.clear();
        self.last_chart_t = now - 0.1;
        self.last_fire_t = now;
        self.live_next_beat = now + 0.25;
        self.live_step = 0;
    }

    fn push_ordered(&mut self, t: f32, kind: u8, strength: f32) {
        let idx = self.events.partition_point(|e| e.0 <= t);
        if idx > 0 {
            let prev = self.events[idx - 1];
            if prev.1 == kind && (t - prev.0).abs() < 0.025 {
                return;
            }
        }
        self.events.insert(idx, (t, kind, strength));
    }

    /// Pump upcoming events from the offline `Chart` (or synthesize a beat grid
    /// from live BPM/energy) and return events firing up to `now`.
    #[allow(clippy::too_many_arguments)]
    pub fn pump(
        &mut self,
        now: f32,
        chart: Option<&Chart>,
        bpm: f32,
        energy: f32,
        low: f32,
        mid: f32,
        high: f32,
        impact: bool,
    ) -> Vec<(f32, u8, f32)> {
        if now < self.last_fire_t - 2.0 || (self.last_fire_t < -50.0 && now >= 0.0) {
            self.reset(now);
        }

        if let Some(ch) = chart {
            let from = self.last_chart_t.max(now - 0.25);
            let to = now + 4.0;
            if to > from + 0.04 {
                ch.events_in(f64::from(from), f64::from(to), &mut self.scratch);
                let mut low_times = Vec::new();
                for ev in &self.scratch {
                    if ev.kind == ChartEventKind::Low && ev.time > self.last_chart_t {
                        low_times.push(ev.time);
                    }
                }
                let mut added = Vec::with_capacity(self.scratch.len());
                for ev in &self.scratch {
                    if ev.time <= self.last_chart_t {
                        continue;
                    }
                    if ev.kind == ChartEventKind::Beat
                        && low_times.iter().any(|&lt| (lt - ev.time).abs() < 0.14)
                    {
                        continue;
                    }
                    let kind = match ev.kind {
                        ChartEventKind::Beat | ChartEventKind::Low => EV_KICK,
                        ChartEventKind::Mid => EV_SNARE,
                        ChartEventKind::High => EV_HAT,
                        ChartEventKind::Accent => EV_ACCENT,
                    };
                    added.push((ev.time, kind, ev.strength));
                }
                for (t, kind, s) in added {
                    self.push_ordered(t, kind, s);
                }
                self.last_chart_t = to;
            }
        } else {
            let eff_bpm = if (45.0..=220.0).contains(&bpm) {
                bpm
            } else {
                114.0
            };
            let beat_s = 60.0 / eff_bpm;
            if self.live_next_beat < now {
                self.live_next_beat = now + beat_s * 0.5;
            }
            while self.live_next_beat < now + 4.0 {
                let t = self.live_next_beat;
                let step = self.live_step;
                let ks = (0.45 + 0.55 * low.max(energy)).clamp(0.35, 1.0);
                self.push_ordered(t, EV_KICK, ks);
                self.push_ordered(t + beat_s * 0.5, EV_HAT, (0.3 + 0.6 * high).clamp(0.2, 1.0));
                if step % 2 == 1 {
                    self.push_ordered(
                        t + 0.002,
                        EV_SNARE,
                        (0.4 + 0.55 * mid.max(energy * 0.7)).clamp(0.3, 1.0),
                    );
                }
                if step % 16 == 8 || impact {
                    self.push_ordered(t + 0.003, EV_ACCENT, 1.0);
                }
                self.live_next_beat += beat_s;
                self.live_step = self.live_step.wrapping_add(1);
            }
        }

        let fire_end = self.events.partition_point(|e| e.0 <= now);
        let mut fired = Vec::new();
        for &(t, kind, s) in &self.events[..fire_end] {
            if t > self.last_fire_t {
                fired.push((t, kind, s));
            }
        }
        self.last_fire_t = now;
        if fire_end > 0 {
            self.events.drain(0..fire_end);
        }
        fired
    }
}

#[derive(Clone, Copy, Debug)]
pub struct KickPulse {
    pub t: f32,
    pub s: f32,
}

/// Beat-reactive state tracking recent kicks, snares, hats, and accents.
pub struct BeatState {
    pub kicks: Vec<KickPulse>,
    pub sn_t: f32,
    pub sn_n: i32,
    pub hat_t: f32,
    pub hat_s: f32,
    pub acc_t: f32,
    pub kick_t: f32,
    pub kick_s: f32,
    pub kick_iv: f32,
}

impl Default for BeatState {
    fn default() -> Self {
        Self::new()
    }
}

impl BeatState {
    pub fn new() -> Self {
        Self {
            kicks: Vec::with_capacity(16),
            sn_t: -10.0,
            sn_n: 0,
            hat_t: -10.0,
            hat_s: 0.0,
            acc_t: -10.0,
            kick_t: -10.0,
            kick_s: 0.0,
            kick_iv: 0.52,
        }
    }

    pub fn fire(&mut self, t: f32, ev_type: u8, strength: f32) {
        let s = strength.clamp(0.1, 1.5);
        match ev_type {
            EV_KICK => {
                let iv = t - self.kick_t;
                if (0.24..=1.5).contains(&iv) {
                    self.kick_iv = self.kick_iv * 0.72 + iv * 0.28;
                }
                self.kick_t = t;
                self.kick_s = s;
                self.kicks.push(KickPulse { t, s });
                if self.kicks.len() > 14 {
                    self.kicks.remove(0);
                }
            }
            EV_SNARE => {
                self.sn_t = t;
                self.sn_n = self.sn_n.wrapping_add(1);
            }
            EV_HAT => {
                self.hat_t = t;
                self.hat_s = s;
            }
            EV_ACCENT => {
                self.acc_t = t;
            }
            _ => {}
        }
    }

    /// Power-surge / blackout wave driven by accents at `dist` meters from camera.
    pub fn accent_at(&self, t: f32, dist: f32) -> f32 {
        let u = t - self.acc_t;
        if !(0.0..=4.0).contains(&u) {
            return 1.0;
        }
        if u < 0.08 {
            return 2.6;
        }
        let blackout_end = 0.75 + dist / 14.0;
        if u < blackout_end {
            return 0.03;
        }
        let w = u - blackout_end;
        if w < 0.24 {
            if ((w * 42.0) as i32 & 1) == 0 {
                0.15
            } else {
                1.35
            }
        } else {
            1.0
        }
    }

    /// Current effective BPM derived from recent kick intervals, with fallback.
    pub fn bpm_now(&self, fallback_bpm: f32) -> f32 {
        if (0.25..=1.5).contains(&self.kick_iv) {
            (60.0 / self.kick_iv).clamp(55.0, 210.0)
        } else if (45.0..=220.0).contains(&fallback_bpm) {
            fallback_bpm
        } else {
            114.0
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct PosterEntry {
    old: f32,
    nw: f32,
    t0: f32,
}

/// Manages cover-art assignments and crossfade transitions for the 64 poster slots.
pub struct PosterManager {
    entries: HashMap<u64, PosterEntry>,
    pub slot_buf: [[f32; 4]; 64],
}

impl Default for PosterManager {
    fn default() -> Self {
        Self::new()
    }
}

impl PosterManager {
    pub fn new() -> Self {
        Self {
            entries: HashMap::with_capacity(128),
            slot_buf: [[0.0; 4]; 64],
        }
    }

    #[inline]
    fn key(cell_id: u32, k: usize) -> u64 {
        (cell_id as u64) * 16 + (k as u64)
    }

    pub fn sync(&mut self, world: &World, t: f32, pick_cover: &mut dyn FnMut() -> i32) {
        for (idx, opt) in world.posters.iter().enumerate() {
            let Some(ps) = opt else {
                self.slot_buf[idx] = [0.0; 4];
                continue;
            };
            let key = Self::key(ps.cell_id, ps.k);
            let entry = *self.entries.entry(key).or_insert_with(|| {
                let c = pick_cover() as f32;
                PosterEntry {
                    old: c,
                    nw: c,
                    t0: t - 10.0,
                }
            });
            let prog = ((t - entry.t0) / 0.45).clamp(0.0, 1.0);
            self.slot_buf[idx] = [entry.old, entry.nw, prog, ps.kind as f32];
        }
    }

    pub fn reveal_next(
        &mut self,
        world: &World,
        cam_s: f32,
        t: f32,
        pick_cover: &mut dyn FnMut() -> i32,
    ) {
        let mut best: Option<(usize, f32)> = None;
        for (idx, opt) in world.posters.iter().enumerate() {
            let Some(ps) = opt else {
                continue;
            };
            let ahead = ps.pd - cam_s;
            if !(2.0..=36.0).contains(&ahead) {
                continue;
            }
            let key = Self::key(ps.cell_id, ps.k);
            let recent = self.entries.get(&key).is_some_and(|e| t - e.t0 < 2.2);
            if recent {
                continue;
            }
            if best.is_none_or(|(_, d)| ahead < d) {
                best = Some((idx, ahead));
            }
        }
        if let Some((idx, _)) = best
            && let Some(ps) = world.posters[idx]
        {
            let key = Self::key(ps.cell_id, ps.k);
            let prev = self.entries.get(&key).map(|e| e.nw).unwrap_or(0.0);
            let next = pick_cover() as f32;
            self.entries.insert(
                key,
                PosterEntry {
                    old: prev,
                    nw: next,
                    t0: t,
                },
            );
            self.slot_buf[idx] = [prev, next, 0.0, ps.kind as f32];
        }
    }

    pub fn swap_all(&mut self, world: &World, t: f32, pick_cover: &mut dyn FnMut() -> i32) {
        for (idx, opt) in world.posters.iter().enumerate() {
            let Some(ps) = opt else {
                continue;
            };
            let key = Self::key(ps.cell_id, ps.k);
            let prev = self.entries.get(&key).map(|e| e.nw).unwrap_or(0.0);
            let next = pick_cover() as f32;
            self.entries.insert(
                key,
                PosterEntry {
                    old: prev,
                    nw: next,
                    t0: t,
                },
            );
            self.slot_buf[idx] = [prev, next, 0.0, ps.kind as f32];
        }
    }

    pub fn refresh_all(&mut self, world: &World, t: f32, pick_cover: &mut dyn FnMut() -> i32) {
        self.entries.clear();
        for (idx, opt) in world.posters.iter().enumerate() {
            let Some(ps) = opt else {
                self.slot_buf[idx] = [0.0; 4];
                continue;
            };
            let next = pick_cover() as f32;
            let key = Self::key(ps.cell_id, ps.k);
            self.entries.insert(
                key,
                PosterEntry {
                    old: next,
                    nw: next,
                    t0: t - 10.0,
                },
            );
            self.slot_buf[idx] = [next, next, 1.0, ps.kind as f32];
        }
    }

    pub fn rebase(&mut self, world: &World) {
        self.entries.retain(|&key, _| {
            let cid = (key / 16) as u32;
            let k = (key % 16) as usize;
            world
                .posters
                .iter()
                .flatten()
                .any(|ps| ps.cell_id == cid && ps.k == k)
        });
    }
}

/// Populate the dynamic 32x32 light modulation buffer (`dyn_buf`, len `WIN * WIN`).
pub fn update_lights(
    world: &World,
    beats: &BeatState,
    cam_s: f32,
    t: f32,
    dyn_buf: &mut [[f32; 4]],
) {
    if dyn_buf.len() < WIN * WIN {
        return;
    }
    dyn_buf[..WIN * WIN].fill([0.0; 4]);

    let sn_age = t - beats.sn_t;
    let tick = (t * 14.0) as i32;

    for c in world.cells.values() {
        let idx = ((c.j & 31) as usize) * WIN + ((c.i & 31) as usize);
        let dist = (c.pd - cam_s).abs();
        let pw = beats.accent_at(t, dist);

        let mut rip = 0.0f32;
        for k in &beats.kicks {
            let dt = t - k.t - dist / 26.0;
            if (0.0..1.6).contains(&dt) {
                rip += k.s * (-dt / 0.2).exp();
            }
        }

        let sn_mul = if (0.0..0.16).contains(&sn_age) && hashf(c.id as i32, beats.sn_n) < 0.22 {
            0.18
        } else {
            1.0
        };

        let faulty_mul = if c.faulty_light {
            let f = hashf(c.id as i32 ^ 0x51F, tick);
            if f < 0.18 {
                0.08
            } else if f < 0.30 {
                0.45
            } else {
                1.0
            }
        } else {
            1.0
        };

        let main_l = if !c.light || c.dead_light {
            0.0
        } else {
            ((pw + rip * 0.55) * sn_mul * faulty_mul).clamp(0.0, 3.2)
        };

        let sec_kind = c.sec[3] as i32;
        let sec_l = match sec_kind {
            0 => 0.0,
            5 => {
                // Bioluminescent mushroom pulse
                0.72 + 0.42 * (t * 2.1 + c.id as f32 * 0.73).sin()
            }
            3 => {
                // Fire hydrant alarm pulse
                0.55 + 0.65 * (0.5 + 0.5 * (t * 4.5 + c.id as f32 * 0.31).sin())
            }
            4 => {
                // Parked train cabin subtle flicker
                0.90 + 0.10 * (t * 17.0 + c.id as f32 * 1.17).sin()
            }
            _ => pw.min(1.2),
        };

        dyn_buf[idx] = [main_l, sec_l, rip.min(2.0), pw];
    }
}

/// First-person walking camera following the endless corridor spline.
pub struct CamState {
    pub s: f32,
    pub v: f32,
    pub ph: f32,
    pub yaw: f32,
    pub pitch: f32,
    initialized: bool,
}

impl Default for CamState {
    fn default() -> Self {
        Self::new()
    }
}

impl CamState {
    pub fn new() -> Self {
        Self {
            s: 0.0,
            v: 1.2,
            ph: 0.0,
            yaw: 0.0,
            pitch: -0.035,
            initialized: false,
        }
    }

    /// Advance the walking camera, trigger world extension/rebasing, and return `(eye, fwd)`.
    #[allow(clippy::too_many_arguments)]
    pub fn walk(
        &mut self,
        dt: f32,
        mt: f32,
        wall: f32,
        speed: f32,
        bpm: f32,
        beats: &BeatState,
        world: &mut World,
        atlas: &dyn AtlasRects,
        flood: &mut FloodState,
        parts: &mut ParticleSystem,
    ) -> ([f32; 3], [f32; 3]) {
        const STEP: f32 = 0.7;
        let dt = dt.clamp(0.0, 0.1);
        let eff_bpm = beats.bpm_now(bpm);
        let target = STEP * eff_bpm / 60.0 * speed;
        let acc_u = mt - beats.acc_t;
        let hold = if (0.0..0.9).contains(&acc_u) {
            0.25
        } else {
            1.0
        };
        let blend_v = 1.0 - (-dt * 4.5).exp();
        self.v += (target * hold - self.v) * blend_v;
        self.s += self.v * dt;
        self.ph += self.v * dt * (PI / STEP);

        // Rebase world coordinates if camera drifts > 40 cells from (128, 128)
        let mut pose = world.at(self.s);
        let ci = (pose.x / CS).floor() as i32;
        let cj = (pose.z / CS).floor() as i32;
        if (ci - 128).abs() > 40 || (cj - 128).abs() > 40 {
            let di = (((ci - 128) as f32 / 32.0).round() as i32) * 32;
            let dj = (((cj - 128) as f32 / 32.0).round() as i32) * 32;
            if di != 0 || dj != 0 {
                world.rebase(di, dj, atlas);
                let dx = -(di as f32) * CS;
                let dz = -(dj as f32) * CS;
                flood.shift(dx, dz);
                parts.shift(dx, dz);
                pose = world.at(self.s);
            }
        }

        let ahead = world.at(self.s + 1.8);
        let target_yaw = (ahead.z - pose.z).atan2(ahead.x - pose.x);
        if !self.initialized {
            self.yaw = target_yaw;
            self.initialized = true;
        } else {
            let mut dy = target_yaw - self.yaw;
            while dy > PI {
                dy -= 2.0 * PI;
            }
            while dy < -PI {
                dy += 2.0 * PI;
            }
            self.yaw += dy * (1.0 - (-dt * 5.0).exp());
        }

        let sway = 0.07 * (wall * 0.21).sin() + 0.035 * (wall * 0.53 + 1.3).sin();
        let yaw = self.yaw + sway;
        self.pitch = -0.035 + 0.015 * (wall * 0.17).sin();

        let kick_age = mt - beats.kick_t;
        let kick_dip = if (0.0..0.24).contains(&kick_age) {
            beats.kick_s * 0.024 * (-kick_age / 0.065).exp()
        } else {
            0.0
        };
        let bob = 0.022 * self.ph.sin().abs() * self.v.min(1.0);
        let eye_y = 1.55 + bob - kick_dip;
        let eye = [pose.x, eye_y, pose.z];

        let cp = self.pitch.cos();
        let fwd = [yaw.cos() * cp, self.pitch.sin(), yaw.sin() * cp];

        world.update(self.s, eye, atlas);
        (eye, fwd)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FloodPhase {
    Idle,
    In,
    Under,
    Drain,
}

/// Corridor flood wave simulation with surge bore, full submersion, and drainage.
pub struct FloodState {
    pub phase: FloodPhase,
    pub ox: f32,
    pub oz: f32,
    pub r: f32,
    pub h: f32,
    pub bore: f32,
    pub under_t: f32,
    pub cool: f32,
    pub sprayed: bool,
    rng: Mulberry32,
}

impl Default for FloodState {
    fn default() -> Self {
        Self::new()
    }
}

impl FloodState {
    pub const HMAX: f32 = 4.6;

    pub fn new() -> Self {
        Self {
            phase: FloodPhase::Idle,
            ox: 0.0,
            oz: 0.0,
            r: 0.0,
            h: 0.0,
            bore: 0.0,
            under_t: 0.0,
            cool: -100.0,
            sprayed: false,
            rng: Mulberry32::new(0xF100_D123),
        }
    }

    pub fn shift(&mut self, dx: f32, dz: f32) {
        self.ox += dx;
        self.oz += dz;
    }

    pub fn start_flood(&mut self, ox: f32, oz: f32, wall: f32) {
        self.phase = FloodPhase::In;
        self.ox = ox;
        self.oz = oz;
        self.r = 1.0;
        self.h = 0.08;
        self.bore = 1.0;
        self.under_t = 0.0;
        self.cool = wall;
        self.sprayed = false;
    }

    pub fn stop_flood(&mut self) {
        if self.phase != FloodPhase::Idle {
            self.phase = FloodPhase::Drain;
        }
    }

    /// Local water height at world `(x, z)` including the advancing bore crest.
    pub fn water_at(&self, x: f32, z: f32) -> f32 {
        if self.phase == FloodPhase::Idle || self.h <= 0.001 {
            return -10.0;
        }
        let d = ((x - self.ox).powi(2) + (z - self.oz).powi(2)).sqrt();
        if self.phase == FloodPhase::In {
            let behind = self.r - d;
            if behind < 0.0 {
                return -10.0;
            }
            let ramp = (behind / 6.0).clamp(0.0, 1.0);
            let crest = (-((behind - 1.2) * 0.7).powi(2)).exp() * 0.45 * self.bore;
            (self.h * ramp + crest).min(Self::HMAX)
        } else {
            self.h
        }
    }

    /// Advance flood simulation. `weather_force`: `0` = auto, `1` = force flood, `2` = rain/dry.
    #[allow(clippy::too_many_arguments)]
    pub fn step_flood(
        &mut self,
        dt: f32,
        wall: f32,
        eye: [f32; 3],
        fwd: [f32; 3],
        accent_fired: bool,
        weather_force: i32,
        parts: &mut ParticleSystem,
        max_parts: usize,
    ) {
        let dt = dt.clamp(0.0, 0.1);
        if self.phase == FloodPhase::Idle {
            let auto_trigger = accent_fired
                && wall > 40.0
                && (wall - self.cool) > 75.0
                && self.rng.next_f32() < 0.30;
            if weather_force == 1 || auto_trigger {
                let fl = (fwd[0] * fwd[0] + fwd[2] * fwd[2]).sqrt().max(1e-4);
                let ox = eye[0] + (fwd[0] / fl) * 30.0;
                let oz = eye[2] + (fwd[2] / fl) * 30.0;
                self.start_flood(ox, oz, wall);
            }
            return;
        }

        if weather_force == 2 && self.phase != FloodPhase::Drain {
            self.stop_flood();
        }

        match self.phase {
            FloodPhase::Idle => {}
            FloodPhase::In => {
                self.r += 6.0 * dt;
                self.h = (self.h + 0.3 * dt).min(Self::HMAX);
                self.bore = 1.0;

                let dist_eye = ((eye[0] - self.ox).powi(2) + (eye[2] - self.oz).powi(2)).sqrt();
                if !self.sprayed && dist_eye <= self.r + 1.5 {
                    self.sprayed = true;
                    parts.burst(
                        [eye[0] + fwd[0] * 1.4, eye[1] - 0.3, eye[2] + fwd[2] * 1.4],
                        90,
                        3.6,
                        [0.72, 0.88, 0.96],
                        0.0,
                        max_parts,
                    );
                }

                if self.h >= Self::HMAX - 0.01 || self.r > 64.0 {
                    self.phase = FloodPhase::Under;
                    self.under_t = 0.0;
                }
            }
            FloodPhase::Under => {
                self.r += 6.0 * dt;
                self.bore = (self.bore - dt / 4.0).max(0.0);
                self.under_t += dt;
                if weather_force != 1 && self.under_t >= 26.0 {
                    self.phase = FloodPhase::Drain;
                }
            }
            FloodPhase::Drain => {
                self.bore = (self.bore - dt * 0.5).max(0.0);
                self.h = (self.h - 0.55 * dt).max(0.0);
                if self.h <= 0.001 {
                    self.h = 0.0;
                    self.r = 0.0;
                    self.bore = 0.0;
                    self.phase = FloodPhase::Idle;
                    self.cool = wall;
                }
            }
        }
    }

    /// Packed water uniform: `[origin_x, origin_z, radius, water_height]`.
    #[inline]
    pub fn water_vec4(&self) -> [f32; 4] {
        [self.ox, self.oz, self.r, self.h]
    }
}

/// Ceiling-leak rain weather state with 10s fade-in/out and surface wetness.
pub struct RainState {
    pub active: bool,
    pub intensity: f32,
    pub wet: f32,
    pub t_start: f32,
    pub dur: f32,
    pub cool: f32,
    rng: Mulberry32,
}

impl Default for RainState {
    fn default() -> Self {
        Self::new()
    }
}

impl RainState {
    pub fn new() -> Self {
        Self {
            active: false,
            intensity: 0.0,
            wet: 0.0,
            t_start: -100.0,
            dur: 60.0,
            cool: -100.0,
            rng: Mulberry32::new(0xA1A1_4567),
        }
    }

    pub fn start_rain(&mut self, wall: f32) {
        self.active = true;
        self.t_start = wall;
        self.dur = self.rng.range(45.0, 80.0);
        self.cool = wall;
    }

    /// Advance rain simulation. `weather_force`: `0` = auto, `1` = flood, `2` = force rain.
    pub fn step_rain(&mut self, dt: f32, wall: f32, accent_fired: bool, weather_force: i32) {
        let dt = dt.clamp(0.0, 0.1);
        if weather_force == 2 {
            if !self.active {
                self.start_rain(wall);
            }
            self.intensity = (self.intensity + dt / 10.0).min(1.0);
        } else if self.active {
            let elapsed = wall - self.t_start;
            if elapsed >= self.dur {
                self.active = false;
                self.intensity = 0.0;
                self.cool = wall;
            } else {
                let fade_in = (elapsed / 10.0).clamp(0.0, 1.0);
                let fade_out = ((self.dur - elapsed) / 10.0).clamp(0.0, 1.0);
                self.intensity = fade_in.min(fade_out);
            }
        } else {
            self.intensity = (self.intensity - dt / 10.0).max(0.0);
            let auto_trigger = weather_force == 0
                && accent_fired
                && wall > 50.0
                && (wall - self.cool) > 80.0
                && self.rng.next_f32() < 0.15;
            if auto_trigger {
                self.start_rain(wall);
            }
        }

        if self.intensity > 0.05 {
            self.wet = (self.wet + 0.35 * self.intensity * dt).min(1.0);
        } else {
            self.wet = (self.wet - 0.04 * dt).max(0.0);
        }
    }

    #[inline]
    pub fn rain_vec2(&self) -> [f32; 2] {
        [self.intensity, self.wet]
    }
}

#[derive(Clone, Copy, Debug)]
struct FloatBody {
    x: f32,
    y: f32,
    z: f32,
    yaw: f32,
    rx: f32,
    rz: f32,
    phase: f32,
    last_seen: f32,
}

/// Simulates buoyant floating props during floods and outputs `PropInstance` matrices.
pub struct FloatManager {
    bodies: HashMap<u64, FloatBody>,
    instances: Vec<PropInstance>,
    rng: Mulberry32,
}

impl Default for FloatManager {
    fn default() -> Self {
        Self::new()
    }
}

impl FloatManager {
    pub fn new() -> Self {
        Self {
            bodies: HashMap::with_capacity(128),
            instances: Vec::with_capacity(128),
            rng: Mulberry32::new(0xB0A7_7777),
        }
    }

    pub fn step_props(
        &mut self,
        dt: f32,
        wall: f32,
        world: &World,
        flood: &FloodState,
        parts: &mut ParticleSystem,
        max_parts: usize,
    ) -> &[PropInstance] {
        let dt = dt.clamp(0.0, 0.1);
        self.instances.clear();

        for c in world.cells.values() {
            if c.slot.is_none() || c.props.is_empty() {
                continue;
            }
            for (pi, p) in c.props.iter().enumerate() {
                let key = ((c.id as u64) << 8) | (pi as u64);
                let body = self.bodies.entry(key).or_insert_with(|| FloatBody {
                    x: p.x,
                    y: p.base_y,
                    z: p.z,
                    yaw: p.yaw,
                    rx: 0.0,
                    rz: 0.0,
                    phase: hashf(c.id as i32, pi as i32) * TAU,
                    last_seen: wall,
                });
                body.last_seen = wall;

                let lvl = flood.water_at(body.x, body.z);
                if lvl > p.base_y + p.draft {
                    let target_y = (c.ceil - p.h - 0.04).min(lvl - p.draft).max(p.base_y);
                    let bob = 0.035 * (wall * 2.3 + body.phase).sin();
                    body.y += ((target_y + bob) - body.y) * (1.0 - (-dt * 4.0).exp());
                    body.yaw += (0.28 * (wall * 0.7 + body.phase).sin()) * dt;
                    let target_rx = 0.18 * (wall * 1.9 + body.phase).sin();
                    let target_rz = 0.16 * (wall * 1.5 + body.phase * 1.3).cos();
                    body.rx += (target_rx - body.rx) * (1.0 - (-dt * 3.5).exp());
                    body.rz += (target_rz - body.rz) * (1.0 - (-dt * 3.5).exp());
                    // Gentle drift within cell bounds
                    let drift_x = 0.14 * (wall * 0.6 + body.phase).cos() * dt;
                    let drift_z = 0.14 * (wall * 0.5 + body.phase * 1.7).sin() * dt;
                    body.x = (body.x + drift_x).clamp(p.x - 0.65, p.x + 0.65);
                    body.z = (body.z + drift_z).clamp(p.z - 0.65, p.z + 0.65);

                    // Occasional rising bubbles from submerged props
                    if self.rng.next_f32() < dt * 2.2 {
                        parts.spawn(
                            [body.x, body.y + p.h * 0.5, body.z],
                            [
                                self.rng.range(-0.12, 0.12),
                                self.rng.range(0.45, 0.95),
                                self.rng.range(-0.12, 0.12),
                            ],
                            self.rng.range(0.025, 0.055),
                            self.rng.range(1.0, 2.2),
                            [0.75, 0.92, 1.0],
                            1.0,
                            max_parts,
                        );
                    }
                } else {
                    // Settle back onto floor
                    body.y += (p.base_y - body.y) * (1.0 - (-dt * 6.0).exp());
                    body.rx *= (-dt * 5.0).exp();
                    body.rz *= (-dt * 5.0).exp();
                }

                let model = mul3(
                    translate(body.x, body.y, body.z),
                    rot_y(body.yaw),
                    tilt(body.rx, body.rz),
                );
                self.instances.push(PropInstance {
                    prop_type: p.prop_type,
                    model,
                });
            }
        }

        // Prune bodies belonging to dropped cells
        self.bodies.retain(|_, b| wall - b.last_seen < 1.0);
        &self.instances
    }
}

#[derive(Clone, Copy, Debug)]
struct Particle {
    pos: [f32; 3],
    vel: [f32; 3],
    size: f32,
    age: f32,
    life: f32,
    col: [f32; 3],
    kind: f32,
}

/// Pooled particle system supporting spray (0), bubbles (1), rain streaks (2), and dust/spores (3).
pub struct ParticleSystem {
    pool: Vec<Particle>,
    packed: Vec<ParticlePacked>,
    rng: Mulberry32,
}

impl Default for ParticleSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl ParticleSystem {
    pub fn new() -> Self {
        Self {
            pool: Vec::with_capacity(PART_MAX),
            packed: Vec::with_capacity(PART_MAX),
            rng: Mulberry32::new(0x50A2_9001),
        }
    }

    pub fn shift(&mut self, dx: f32, dz: f32) {
        for p in &mut self.pool {
            p.pos[0] += dx;
            p.pos[2] += dz;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        &mut self,
        pos: [f32; 3],
        vel: [f32; 3],
        size: f32,
        life: f32,
        col: [f32; 3],
        kind: f32,
        max_parts: usize,
    ) {
        let cap = max_parts.min(PART_MAX);
        if cap == 0 {
            return;
        }
        let p = Particle {
            pos,
            vel,
            size,
            age: 0.0,
            life: life.max(0.05),
            col,
            kind,
        };
        if self.pool.len() < cap {
            self.pool.push(p);
        } else {
            let idx = self.rng.next_usize(cap);
            self.pool[idx] = p;
        }
    }

    pub fn burst(
        &mut self,
        pos: [f32; 3],
        count: usize,
        speed: f32,
        col: [f32; 3],
        kind: f32,
        max_parts: usize,
    ) {
        for _ in 0..count {
            let a = self.rng.range(0.0, TAU);
            let sp = self.rng.range(0.25, 1.0) * speed;
            let vy = self.rng.range(-0.4, 1.2) * speed * 0.6;
            let px = pos[0] + self.rng.range(-0.6, 0.6);
            let py = pos[1] + self.rng.range(-0.4, 0.4);
            let pz = pos[2] + self.rng.range(-0.6, 0.6);
            let size = self.rng.range(0.03, 0.08);
            let life = self.rng.range(0.45, 1.35);
            self.spawn(
                [px, py, pz],
                [a.cos() * sp, vy, a.sin() * sp],
                size,
                life,
                col,
                kind,
                max_parts,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn step_parts(
        &mut self,
        dt: f32,
        wall: f32,
        eye: [f32; 3],
        world: &World,
        flood: &FloodState,
        rain: &RainState,
        max_parts: usize,
    ) -> &[ParticlePacked] {
        let dt = dt.clamp(0.0, 0.1);
        let cap = max_parts.min(PART_MAX);

        // Spawn falling rain streaks (kind = 2) from nearby cell ceilings
        if rain.intensity > 0.02 {
            let n_spawn = ((rain.intensity * 320.0 * dt) as usize).min(48);
            for _ in 0..n_spawn {
                let rx = eye[0] + self.rng.range(-12.0, 12.0);
                let rz = eye[2] + self.rng.range(-12.0, 12.0);
                let ci = (rx / CS).floor() as i32;
                let cj = (rz / CS).floor() as i32;
                let ceil_y = world.cell_at(ci, cj).map(|c| c.ceil - 0.08).unwrap_or(2.85);
                let vx = self.rng.range(-0.15, 0.15);
                let vy = -self.rng.range(7.5, 10.5);
                let vz = self.rng.range(-0.15, 0.15);
                let size = self.rng.range(0.018, 0.032);
                let life = self.rng.range(0.35, 0.65);
                self.spawn(
                    [rx, ceil_y, rz],
                    [vx, vy, vz],
                    size,
                    life,
                    [0.72, 0.84, 0.94],
                    2.0,
                    cap,
                );
            }
        }

        // Spawn ambient dust / spores (kind = 3) or underwater bubbles (kind = 1)
        let underwater = flood.water_at(eye[0], eye[2]) > eye[1] - 0.2;
        if underwater {
            let n_bub = ((45.0 * dt) as usize).clamp(1, 8);
            for _ in 0..n_bub {
                let bx = eye[0] + self.rng.range(-8.0, 8.0);
                let bz = eye[2] + self.rng.range(-8.0, 8.0);
                let by = self.rng.range(0.05, 1.8);
                let vx = self.rng.range(-0.15, 0.15);
                let vy = self.rng.range(0.4, 1.1);
                let vz = self.rng.range(-0.15, 0.15);
                let size = self.rng.range(0.02, 0.05);
                let life = self.rng.range(1.2, 2.8);
                self.spawn(
                    [bx, by, bz],
                    [vx, vy, vz],
                    size,
                    life,
                    [0.72, 0.92, 1.0],
                    1.0,
                    cap,
                );
            }
        } else if self.pool.len() < cap / 3 && self.rng.next_f32() < dt * 18.0 {
            let ci = (eye[0] / CS).floor() as i32;
            let cj = (eye[2] / CS).floor() as i32;
            let skin = world.cell_at(ci, cj).map(|c| c.skin).unwrap_or(0);
            let col = match skin {
                2 => [0.65, 1.0, 0.72],
                3 => world
                    .cell_at(ci, cj)
                    .map(|c| c.hue)
                    .unwrap_or([0.9, 0.2, 0.9]),
                5 => [1.0, 0.88, 0.65],
                _ => [0.85, 0.9, 0.95],
            };
            let px = eye[0] + self.rng.range(-9.0, 9.0);
            let py = self.rng.range(0.25, 2.55);
            let pz = eye[2] + self.rng.range(-9.0, 9.0);
            let vx = self.rng.range(-0.08, 0.08);
            let vy = self.rng.range(-0.03, 0.06);
            let vz = self.rng.range(-0.08, 0.08);
            let size = self.rng.range(0.014, 0.032);
            let life = self.rng.range(2.5, 5.0);
            self.spawn([px, py, pz], [vx, vy, vz], size, life, col, 3.0, cap);
        }

        // Integrate and pack live particles
        self.packed.clear();
        let mut i = 0;
        while i < self.pool.len() {
            let p = &mut self.pool[i];
            p.age += dt;
            if p.age >= p.life || p.pos[1] < -1.5 {
                self.pool.swap_remove(i);
                continue;
            }
            if p.kind < 0.5 {
                // Spray droplet
                p.vel[1] -= 6.8 * dt;
            } else if p.kind < 1.5 {
                // Underwater bubble
                p.pos[0] += (wall * 3.0 + i as f32).sin() * 0.18 * dt;
            }
            p.pos[0] += p.vel[0] * dt;
            p.pos[1] += p.vel[1] * dt;
            p.pos[2] += p.vel[2] * dt;

            let fade = (1.0 - p.age / p.life).clamp(0.0, 1.0);
            self.packed.push(ParticlePacked {
                pos_size: [p.pos[0], p.pos[1], p.pos[2], p.size * (0.4 + 0.6 * fade)],
                col_kind: [p.col[0], p.col[1], p.col[2], p.kind],
            });
            i += 1;
        }
        &self.packed
    }
}

/// Atmospheric distance fog blended smoothly across station skins.
pub struct FogState {
    pub color: [f32; 3],
    pub density: f32,
}

impl Default for FogState {
    fn default() -> Self {
        Self::new()
    }
}

impl FogState {
    pub const FOGS: [[f32; 3]; 6] = [
        [0.012, 0.016, 0.018],  // 0: Clean
        [0.024, 0.013, 0.006],  // 1: Rusted
        [0.010, 0.015, 0.010],  // 2: Abandoned
        [0.004, 0.004, 0.004],  // 3: Otherworld (base + hue * 0.03)
        [0.0015, 0.001, 0.004], // 4: Void
        [0.026, 0.020, 0.013],  // 5: Old Days
    ];

    pub fn new() -> Self {
        Self {
            color: Self::FOGS[0],
            density: 0.032,
        }
    }

    pub fn step_fog(&mut self, dt: f32, eye: [f32; 3], _cam_s: f32, world: &World) {
        let dt = dt.clamp(0.0, 0.1);
        let ci = (eye[0] / CS).floor() as i32;
        let cj = (eye[2] / CS).floor() as i32;
        let (target_col, target_dens) = if let Some(c) = world.cell_at(ci, cj) {
            let sk = (c.skin as usize).min(5);
            let skin_col = if sk == 3 {
                [
                    0.004 + c.hue[0] * 0.03,
                    0.004 + c.hue[1] * 0.03,
                    0.004 + c.hue[2] * 0.03,
                ]
            } else {
                Self::FOGS[sk]
            };
            let a = if sk == 0 {
                0.0
            } else {
                c.skin_amt.clamp(0.0, 1.0)
            };
            let col = [
                Self::FOGS[0][0] + (skin_col[0] - Self::FOGS[0][0]) * a,
                Self::FOGS[0][1] + (skin_col[1] - Self::FOGS[0][1]) * a,
                Self::FOGS[0][2] + (skin_col[2] - Self::FOGS[0][2]) * a,
            ];
            let dens = match sk {
                4 => 0.018 + 0.014 * (1.0 - a),
                2 => 0.032 + 0.010 * a,
                _ => 0.032,
            };
            (col, dens)
        } else {
            (Self::FOGS[0], 0.032)
        };

        let k = 1.0 - (-dt * 1.8).exp();
        for (dst, &src) in self.color.iter_mut().zip(target_col.iter()) {
            *dst += (src - *dst) * k;
        }
        self.density += (target_dens - self.density) * k;
    }
}
