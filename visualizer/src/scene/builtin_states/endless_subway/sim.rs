//! Beat timeline, reactive lighting, poster swap manager, walking camera,
//! flood/rain weather systems, floating prop physics, particle system, and fog.
//!
//! Ported 1:1 from `subway-loop-v12.html`.

use std::collections::HashMap;
use std::f32::consts::{PI, TAU};

use crate::chart::{Chart, ChartEvent, ChartEventKind};

use super::math::{
    CS, EV_ACCENT, EV_HAT, EV_KICK, EV_SNARE, Mulberry32, PART_MAX, ParticlePacked, PropInstance,
    WIN, mul3, rot_y, tilt, translate,
};
use super::world::{AtlasRects, World};

/// Exact 1:1 port of `hashf(a, b)` in `subway-loop-v12.html`.
#[inline]
pub fn js_hashf(a: i32, b: i32) -> f32 {
    let mut h = ((a as u32) ^ 0x9e37_79b9).wrapping_mul(0x85eb_ca6b)
        ^ ((b as u32).wrapping_add(0x632b_e5ab)).wrapping_mul(0xc2b2_ae35);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 13;
    (h as f64 / 4_294_967_296.0) as f32
}

/// Ordered musical event timeline backed by `Chart::events_in` with a live/attract BPM fallback.
pub struct SubwayTimeline {
    events: Vec<(f32, u8, f32)>,
    last_chart_t: f32,
    last_fire_t: f32,
    last_chart_snare_t: f32,
    live_next_beat: f32,
    live_step: u32,
    last_impact_t: f32,
    prev_impact: bool,
    scratch: Vec<ChartEvent>,
}

impl Default for SubwayTimeline {
    fn default() -> Self {
        Self::new()
    }
}

/// How near a low onset must be to a beat for that onset to be the beat's kick, in seconds.
pub(in crate::scene::builtin_states) const NEAR_LOW: f32 = 0.14;

/// Whether a chart event is a beat that is no kick: the grid under a song with no drums, a beat
/// whose strength is gone (`ChartEvent::beat_is_silent`), or a beat with a low onset near it (that
/// onset is the kick). A real low onset is never one.
pub(in crate::scene::builtin_states) fn beat_is_no_kick(
    ev: &ChartEvent,
    drumless: bool,
    low_times: &[f32],
) -> bool {
    ev.kind == ChartEventKind::Beat
        && (drumless
            || ev.beat_is_silent()
            || low_times.iter().any(|&lt| (lt - ev.time).abs() < NEAR_LOW))
}

impl SubwayTimeline {
    pub fn new() -> Self {
        Self {
            events: Vec::with_capacity(256),
            last_chart_t: -100.0,
            last_fire_t: -100.0,
            last_chart_snare_t: -100.0,
            live_next_beat: 0.8,
            live_step: 0,
            last_impact_t: -100.0,
            prev_impact: false,
            scratch: Vec::with_capacity(256),
        }
    }

    pub fn reset(&mut self, now: f32) {
        self.events.clear();
        self.last_chart_t = now - 0.1;
        self.last_fire_t = now;
        self.last_chart_snare_t = now - 10.0;
        self.live_next_beat = now + 0.8;
        self.live_step = 0;
        self.last_impact_t = now - 10.0;
        self.prev_impact = false;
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
    /// matching `pumpAttract` in `subway-loop-v12.html`) and return events firing up to `now`.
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
                // The low onsets either side of the slice decide a beat's kick as well, so a beat and its
                // onset that fall in neighbouring slices are one kick, not two.
                ch.events_in(
                    f64::from(from) - f64::from(NEAR_LOW),
                    f64::from(to) + f64::from(NEAR_LOW),
                    &mut self.scratch,
                );
                let low_times: Vec<f32> = self
                    .scratch
                    .iter()
                    .filter(|ev| ev.kind == ChartEventKind::Low)
                    .map(|ev| ev.time)
                    .collect();
                ch.events_in(f64::from(from), f64::from(to), &mut self.scratch);
                let eff_bpm = if (45.0..=220.0).contains(&bpm) {
                    bpm
                } else {
                    110.0
                };
                // Gate mid-band onsets to a 2/4 backbeat cadence so dense vocal/guitar
                // streams never cause nonstop ceiling-light strobing.
                let snare_min_gap = (60.0 / eff_bpm).clamp(0.45, 0.75);
                let mut added = Vec::with_capacity(self.scratch.len());
                for ev in &self.scratch {
                    if ev.time <= self.last_chart_t {
                        continue;
                    }
                    // The grid under a song with no drums is no kick; a beat with a low onset near
                    // it is that onset's kick.
                    if beat_is_no_kick(ev, ch.drumless(), &low_times) {
                        continue;
                    }
                    if ev.kind == ChartEventKind::Mid {
                        if ev.strength < 0.25 || (ev.time - self.last_chart_snare_t) < snare_min_gap
                        {
                            continue;
                        }
                        self.last_chart_snare_t = ev.time;
                    }
                    let kind = match ev.kind {
                        ChartEventKind::Beat | ChartEventKind::Low => EV_KICK,
                        ChartEventKind::Mid => EV_SNARE,
                        ChartEventKind::High => EV_HAT,
                        ChartEventKind::Accent => EV_ACCENT,
                    };
                    // A beat keeps the strength the chart gives it; an onset is at least 0.1.
                    let strength = if ev.kind == ChartEventKind::Beat {
                        ev.strength
                    } else {
                        ev.strength.max(0.1)
                    };
                    added.push((ev.time, kind, strength));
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
                92.0
            };
            let beat_s = 60.0 / eff_bpm;
            if self.live_next_beat < now - beat_s {
                self.live_next_beat = now + 0.8;
            }
            let silent = energy <= 0.01 && low <= 0.01 && mid <= 0.01 && high <= 0.01;
            while self.live_next_beat < now + 3.0 {
                let t = self.live_next_beat;
                let step = self.live_step;
                let ks = if silent {
                    0.5
                } else {
                    (0.45 + 0.55 * low.max(energy)).clamp(0.35, 1.0)
                };
                let hs = if silent {
                    0.3
                } else {
                    (0.3 + 0.6 * high).clamp(0.2, 1.0)
                };
                let ss = if silent {
                    0.35
                } else {
                    (0.35 + 0.6 * mid.max(energy * 0.7)).clamp(0.3, 1.0)
                };
                self.push_ordered(t, EV_KICK, ks);
                self.push_ordered(t + beat_s * 0.5, EV_HAT, hs);
                if step % 2 == 1 {
                    self.push_ordered(t + 0.002, EV_SNARE, ss);
                }
                if step % 32 == 12 {
                    self.push_ordered(t + 0.003, EV_ACCENT, 1.0);
                }
                self.live_next_beat += beat_s;
                self.live_step = self.live_step.wrapping_add(1);
            }
            // Rising-edge live impact triggers at most one accent per 8s window (no accent flood).
            if impact && !self.prev_impact && (now - self.last_impact_t) >= 8.0 {
                self.last_impact_t = now;
                self.push_ordered(now, EV_ACCENT, 1.0);
            }
            self.prev_impact = impact;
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
    pub kick_iv: Vec<f32>,
}

impl Default for BeatState {
    fn default() -> Self {
        Self::new()
    }
}

impl BeatState {
    pub fn new() -> Self {
        Self {
            kicks: Vec::with_capacity(8),
            sn_t: -9.0,
            sn_n: 0,
            hat_t: -9.0,
            hat_s: 0.0,
            acc_t: -9.0,
            kick_t: -9.0,
            kick_s: 0.0,
            kick_iv: Vec::with_capacity(12),
        }
    }

    pub fn fire(&mut self, t: f32, ev_type: u8, strength: f32) {
        // The floor of an onset (0.1) is the caller's (`SubwayTimeline::pump`): a weak beat stays weak.
        let s = strength.clamp(0.0, 1.5);
        match ev_type {
            EV_KICK => {
                if self.kick_t > -9.0 {
                    let iv = t - self.kick_t;
                    if iv > 0.25 && iv < 2.0 {
                        self.kick_iv.push(iv);
                        if self.kick_iv.len() > 12 {
                            self.kick_iv.remove(0);
                        }
                    }
                }
                self.kicks.push(KickPulse { t, s });
                if self.kicks.len() > 8 {
                    self.kicks.remove(0);
                }
                self.kick_t = t;
                self.kick_s = s;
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
    /// Exact 1:1 port of `accentAt(t, dist)` in `subway-loop-v12.html`.
    pub fn accent_at(&self, t: f32, dist: f32) -> f32 {
        let u = t - self.acc_t;
        if !(0.0..=8.0).contains(&u) {
            return 1.0;
        }
        if u < 0.08 {
            return 2.6;
        }
        let arrive = 0.75 + dist / 14.0;
        if u < arrive {
            return 0.03;
        }
        let w = u - arrive;
        if w < 0.24 {
            if (((w * 28.0) as i32) % 3) == 1 {
                0.15
            } else {
                1.35
            }
        } else {
            1.0
        }
    }

    /// Current effective BPM. With an authoritative chart tempo (`chart_tempo`, and `fallback_bpm`
    /// in `[45, 220]`) it is that tempo: the kicks of a song are not read for it, since eighth-note
    /// lows or a kick every second beat would move it by an octave. Without a chart (the live
    /// fallback) it is derived from the 12-sample median of recent kick intervals folded into
    /// `[80, 170]` BPM, falling back to `fallback_bpm` or `110.0`.
    pub fn bpm_now(&self, fallback_bpm: f32, chart_tempo: bool) -> f32 {
        if chart_tempo && (45.0..=220.0).contains(&fallback_bpm) {
            return fallback_bpm;
        }
        if self.kick_iv.len() >= 4 {
            let mut a = self.kick_iv.clone();
            a.sort_by(f32::total_cmp);
            let m = a[a.len() >> 1];
            let mut b = 60.0 / m;
            while b < 80.0 {
                b *= 2.0;
            }
            while b > 170.0 {
                b /= 2.0;
            }
            return b;
        }
        if (45.0..=220.0).contains(&fallback_bpm) {
            fallback_bpm
        } else {
            110.0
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
/// Preserves the `-1.0` blank sentinel and 0.42s dissolve duration from `subway-loop-v12.html`.
pub struct PosterManager {
    entries: HashMap<u64, PosterEntry>,
    pub slot_buf: [[f32; 4]; 64],
    rng: Mulberry32,
}

impl Default for PosterManager {
    fn default() -> Self {
        Self::new(0x5057_E264)
    }
}

impl PosterManager {
    pub fn new(seed: u32) -> Self {
        Self {
            entries: HashMap::with_capacity(128),
            slot_buf: [[-1.0, -1.0, -99.0, 0.0]; 64],
            rng: Mulberry32::new(seed),
        }
    }

    #[inline]
    fn key(cell_id: u32, k: usize) -> u64 {
        (cell_id as u64) * 16 + (k as u64)
    }

    #[inline]
    fn shown(e: &PosterEntry, t: f32) -> f32 {
        if t - e.t0 >= 0.42 || t >= e.t0 {
            e.nw
        } else {
            e.old
        }
    }

    pub fn sync(&mut self, world: &World, _t: f32, pick_cover: &mut dyn FnMut() -> i32) {
        for (idx, opt) in world.posters.iter().enumerate() {
            let Some(ps) = opt else {
                self.slot_buf[idx] = [-1.0, -1.0, -99.0, 0.0];
                continue;
            };
            let key = Self::key(ps.cell_id, ps.k);
            let entry = *self.entries.entry(key).or_insert_with(|| {
                let blank = self.rng.next_f32() < 0.72;
                let layer = if blank { -1.0 } else { pick_cover() as f32 };
                PosterEntry {
                    old: layer,
                    nw: layer,
                    t0: -99.0,
                }
            });
            self.slot_buf[idx] = [entry.old, entry.nw, entry.t0, 0.0];
        }

        if self.entries.len() > 600 {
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

    /// On every kick, reveal the nearest blank (`nw < 0`) poster ahead of the camera in `[3, 34]`.
    pub fn reveal_next(
        &mut self,
        world: &World,
        cam_s: f32,
        t: f32,
        pick_cover: &mut dyn FnMut() -> i32,
    ) {
        let mut best: Option<(u64, f32)> = None;
        for ps in world.posters.iter().flatten() {
            let key = Self::key(ps.cell_id, ps.k);
            let Some(e) = self.entries.get(&key) else {
                continue;
            };
            if e.nw >= 0.0 || e.t0 > t - 0.5 {
                continue;
            }
            let d = ps.pd - cam_s;
            if !(3.0..=34.0).contains(&d) {
                continue;
            }
            if best.is_none_or(|(_, bd)| d < bd) {
                best = Some((key, d));
            }
        }
        if let Some((key, _)) = best
            && let Some(e) = self.entries.get_mut(&key)
        {
            e.old = e.nw;
            e.nw = pick_cover() as f32;
            e.t0 = t;
        }
    }

    /// On every accent, schedule a staggered wave of poster swaps within 40m of the camera.
    pub fn swap_all(
        &mut self,
        world: &World,
        cam_s: f32,
        t: f32,
        pick_cover: &mut dyn FnMut() -> i32,
    ) {
        for ps in world.posters.iter().flatten() {
            let key = Self::key(ps.cell_id, ps.k);
            let Some(e) = self.entries.get_mut(&key) else {
                continue;
            };
            let d = (ps.pd - cam_s).abs();
            if d > 40.0 {
                continue;
            }
            e.old = Self::shown(e, t);
            e.nw = if self.rng.next_f32() < 0.12 {
                -1.0
            } else {
                pick_cover() as f32
            };
            e.t0 = t + 0.75 + d / 14.0 + 0.12;
        }
    }

    pub fn refresh_all(&mut self, world: &World, t: f32, pick_cover: &mut dyn FnMut() -> i32) {
        let mut ordered: Vec<(u64, f32)> = world
            .posters
            .iter()
            .flatten()
            .map(|ps| (Self::key(ps.cell_id, ps.k), ps.pd))
            .collect();
        ordered.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)));

        let mut updated = Vec::with_capacity(ordered.len());
        for (key, _) in ordered {
            if let Some(e) = self.entries.get_mut(&key)
                && e.nw >= 0.0
            {
                e.old = e.nw;
                e.nw = pick_cover() as f32;
                e.t0 = t + self.rng.next_f32() * 0.6;
                updated.push(key);
            }
        }
        let mut rest: Vec<u64> = self
            .entries
            .keys()
            .copied()
            .filter(|k| !updated.contains(k))
            .collect();
        rest.sort_unstable();
        for key in rest {
            if let Some(e) = self.entries.get_mut(&key)
                && e.nw >= 0.0
            {
                e.old = e.nw;
                e.nw = pick_cover() as f32;
                e.t0 = t + self.rng.next_f32() * 0.6;
            }
        }
        self.sync(world, t, pick_cover);
    }

    pub fn reset_clock(&mut self) {
        for e in self.entries.values_mut() {
            e.old = e.nw;
            e.t0 = -99.0;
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
        self.reset_clock();
    }
}

/// Populate the dynamic 32x32 light modulation buffer (`dyn_buf`, len `WIN * WIN`).
///
/// Exact 1:1 port of `updateLights(t)` in `subway-loop-v12.html`:
/// `[c.lcol[0] * I, c.lcol[1] * I, c.lcol[2] * I, sec_intensity]`.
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

    let sn = t - beats.sn_t;

    for c in world.cells.values() {
        let idx = ((c.j & 31) as usize) * WIN + ((c.i & 31) as usize);
        let dist = (c.pd - cam_s).abs();
        let pw = beats.accent_at(t, dist);

        let sec_i = if c.sec[3] > 0.0 {
            let k = c.sec[3].round() as i32;
            match k {
                5 => 0.5 + 0.18 * (t * 1.1 + c.id as f32).sin(),
                3 => 0.8 + 0.2 * (t * 6.0).sin(),
                4 => {
                    let sgn = if js_hashf(c.id as i32, (t * 9.0) as i32) < 0.1 {
                        -1.0
                    } else {
                        1.0
                    };
                    0.85 + 0.08 * sgn * js_hashf(c.id as i32 + 3, (t * 23.0) as i32)
                }
                _ => pw.min(1.2),
            }
        } else {
            0.0
        };
        dyn_buf[idx][3] = sec_i;

        if !c.light || c.dead_light {
            continue;
        }

        let mut intensity = 0.62 * c.lb;
        let mut rip = 0.0f32;
        for k in &beats.kicks {
            let dt = t - k.t - dist / 26.0;
            if (0.0..1.2).contains(&dt) {
                rip += k.s * (-dt / 0.2).exp();
            }
        }
        intensity += 0.75 * rip.min(1.3) * c.lb;

        if (0.0..0.16).contains(&sn) && js_hashf(c.id as i32, beats.sn_n) < 0.22 {
            intensity *= if (((t * 60.0) as i32) & 1) != 0 {
                0.3
            } else {
                0.08
            };
        }

        if c.faulty_light {
            let v = js_hashf(c.id as i32, (t * 14.0) as i32);
            if v < 0.2 {
                intensity *= 0.12;
            } else if js_hashf(c.id as i32 + 7, (t * 0.5) as i32) < 0.25 {
                intensity *= 0.35 + 0.3 * js_hashf(c.id as i32, (t * 30.0) as i32);
            }
        }

        intensity *= pw;
        dyn_buf[idx][0] = c.lcol[0] * intensity;
        dyn_buf[idx][1] = c.lcol[1] * intensity;
        dyn_buf[idx][2] = c.lcol[2] * intensity;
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
    /// The rise of the eye at this step of the gait, in metres.
    pub fn bob(&self) -> f32 {
        0.022 * self.ph.sin().abs() * self.v.min(1.0)
    }

    pub fn new() -> Self {
        Self {
            s: 0.0,
            v: 0.0,
            ph: 0.0,
            yaw: 0.0,
            pitch: -0.035,
            initialized: false,
        }
    }

    /// Advance the walking camera, trigger world extension/rebasing in exact JS order,
    /// and return `(eye, fwd)`.
    #[allow(clippy::too_many_arguments)]
    pub fn walk(
        &mut self,
        dt: f32,
        mt: f32,
        wall: f32,
        speed: f32,
        bpm: f32,
        chart_tempo: bool,
        beats: &BeatState,
        world: &mut World,
        atlas: &dyn AtlasRects,
        flood: &mut FloodState,
        parts: &mut ParticleSystem,
    ) -> ([f32; 3], [f32; 3]) {
        const STEP: f32 = 0.7;
        let dt = dt.clamp(0.0, 0.1);
        let eff_bpm = beats.bpm_now(bpm, chart_tempo);
        let target = STEP * eff_bpm / 60.0 * speed;
        let acc_u = mt - beats.acc_t;
        let hold = if (0.0..0.9).contains(&acc_u) {
            0.25
        } else {
            1.0
        };
        self.v += (target * hold - self.v) * (1.0 - (-dt * 1.8).exp());
        self.s += self.v * dt;

        // 1. Update world BEFORE checking rebase (matches `app.js:walk`).
        let p0 = world.at(self.s);
        world.update(self.s, [p0.x, 1.55, p0.z], atlas);

        // 2. Rebase world coordinates if camera drifts > 40 cells from (128, 128).
        let p1 = world.at(self.s);
        let ci = (p1.x / CS).floor() as i32;
        let cj = (p1.z / CS).floor() as i32;
        if (ci - 128).abs() > 40 || (cj - 128).abs() > 40 {
            let di = (((ci - 128) as f32 / 32.0).round() as i32) * 32;
            let dj = (((cj - 128) as f32 / 32.0).round() as i32) * 32;
            if di != 0 || dj != 0 {
                world.rebase(di, dj, atlas);
                let p2 = world.at(self.s);
                world.update(self.s, [p2.x, 1.55, p2.z], atlas);
                let dx = -(di as f32) * CS;
                let dz = -(dj as f32) * CS;
                flood.shift(dx, dz);
                parts.shift(dx, dz);
            }
        }

        // 3. Sample final camera pose after world update & rebase.
        let pose = world.at(self.s);
        let ahead = world.at(self.s + 1.8);
        let target_yaw = (ahead.z - pose.z).atan2(ahead.x - pose.x);
        if !self.initialized {
            self.yaw = target_yaw;
            self.initialized = true;
        }
        let mut dy = target_yaw - self.yaw;
        while dy > PI {
            dy -= TAU;
        }
        while dy < -PI {
            dy += TAU;
        }
        self.yaw += dy * (1.0 - (-dt * 5.0).exp());

        self.ph = self.s / STEP * PI;
        let ka = mt - beats.kick_t;
        let look = self.yaw + 0.07 * (wall * 0.21).sin() + 0.035 * (wall * 0.53 + 1.3).sin();
        self.pitch = -0.035 + 0.015 * (wall * 0.17).sin();

        let side = 0.012 * self.ph.sin();
        let kick_dip = if (0.0..0.3).contains(&ka) {
            0.01 * beats.kick_s * (-ka / 0.07).exp()
        } else {
            0.0
        };
        let ey = 1.55 + self.bob() - kick_dip;
        let ex = pose.x - self.yaw.sin() * side;
        let ez = pose.z + self.yaw.cos() * side;
        let eye = [ex, ey, ez];

        let cp = self.pitch.cos();
        let fwd = [look.cos() * cp, self.pitch.sin(), look.sin() * cp];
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
    pub under: f32,
    pub wt: f32,
    pub under_t: f32,
    pub cool: f32,
    cam_x: f32,
    rng: Mulberry32,
}

impl Default for FloodState {
    fn default() -> Self {
        Self::new(0xF100_D123)
    }
}

impl FloodState {
    pub const HMAX: f32 = 4.6;

    pub fn new(seed: u32) -> Self {
        Self {
            phase: FloodPhase::Idle,
            ox: 0.0,
            oz: 0.0,
            r: 0.0,
            h: 0.0,
            bore: 0.0,
            under: 0.0,
            wt: 0.0,
            under_t: 0.0,
            cool: -1e9,
            cam_x: -1.0,
            rng: Mulberry32::new(seed),
        }
    }

    pub fn shift(&mut self, dx: f32, dz: f32) {
        self.ox += dx;
        self.oz += dz;
    }

    pub fn start_flood(&mut self, ox: f32, oz: f32) {
        self.phase = FloodPhase::In;
        self.ox = ox;
        self.oz = oz;
        self.r = 0.0;
        self.h = 0.0;
        self.bore = 1.0;
        self.under_t = 0.0;
        self.cam_x = -1.0;
    }

    pub fn stop_flood(&mut self) {
        if self.phase != FloodPhase::Idle {
            self.phase = FloodPhase::Drain;
        }
    }

    fn finish_flood(&mut self, wall: f32, parts: &mut ParticleSystem, floats: &mut FloatManager) {
        self.cool = wall;
        self.phase = FloodPhase::Idle;
        self.r = 0.0;
        self.h = 0.0;
        self.bore = 0.0;
        self.under = 0.0;
        self.cam_x = -1.0;
        parts.clear();
        floats.clear();
    }

    /// Local water height at world `(x, z)` matching shader `water_h()` 1:1.
    pub fn water_at(&self, x: f32, z: f32) -> f32 {
        if self.phase == FloodPhase::Idle || self.h <= 0.0 {
            return -10.0;
        }
        let xx = self.r - ((x - self.ox).powi(2) + (z - self.oz).powi(2)).sqrt();
        if xx <= 0.0 {
            return -10.0;
        }
        self.h * (1.0 - (-xx / 10.0).exp())
            + self.bore * 0.45 * (1.0 - (-xx * 4.0).exp()) * (-xx / 3.0).exp()
    }

    /// Smoothly update underwater submersion factor `under` in `[0, 1]`.
    pub fn update_under(&mut self, dt: f32, eye: [f32; 3]) {
        let dt = dt.clamp(0.0, 0.1);
        let lvl = if self.phase != FloodPhase::Idle {
            self.water_at(eye[0], eye[2])
        } else {
            -10.0
        };
        let u = ((lvl - eye[1]) * 10.0).clamp(0.0, 1.0);
        self.under += (u - self.under) * (1.0 - (-dt * 14.0).exp());
    }

    /// Advance flood simulation. `weather_force`: `0` = auto, `1` = force flood, `2` = rain/dry.
    #[allow(clippy::too_many_arguments)]
    pub fn step_flood(
        &mut self,
        dt: f32,
        wall: f32,
        eye: [f32; 3],
        cam_s: f32,
        world: &World,
        accent_fired: bool,
        weather_force: i32,
        parts: &mut ParticleSystem,
        floats: &mut FloatManager,
        max_parts: usize,
    ) {
        let dt = dt.clamp(0.0, 0.1);
        if self.phase == FloodPhase::Idle {
            let auto_trigger = weather_force == 0
                && accent_fired
                && wall > 40.0
                && (wall - self.cool) > 75.0
                && self.rng.next_f32() < 0.30;
            if weather_force == 1 || auto_trigger {
                let p = world.at(cam_s + 30.0);
                self.start_flood(p.x, p.z);
            }
            return;
        }

        if weather_force == 2 && self.phase != FloodPhase::Drain {
            self.stop_flood();
        }

        self.wt += dt;
        let d_cam = ((eye[0] - self.ox).powi(2) + (eye[2] - self.oz).powi(2)).sqrt();

        match self.phase {
            FloodPhase::Idle => {}
            FloodPhase::In => {
                self.r += 6.0 * dt;
                self.h = (self.h + 0.3 * dt).min(Self::HMAX);
                self.bore = 1.0;
                if self.h >= Self::HMAX && self.r > d_cam + 40.0 {
                    self.phase = FloodPhase::Under;
                    self.under_t = 0.0;
                }
            }
            FloodPhase::Under => {
                self.r = (self.r + 6.0 * dt).min(4000.0);
                self.bore = (self.bore - dt / 4.0).max(0.0);
                self.under_t += dt;
                if weather_force != 1 && self.under_t > 26.0 {
                    self.phase = FloodPhase::Drain;
                }
            }
            FloodPhase::Drain => {
                self.r = (self.r + 6.0 * dt).min(4000.0);
                self.bore = 0.0;
                self.h -= 0.55 * dt;
                if self.h <= 0.0 {
                    self.finish_flood(wall, parts, floats);
                    return;
                }
            }
        }

        let x = self.r - d_cam;
        if self.cam_x <= 0.0 && x > 0.0 {
            parts.burst(eye, max_parts);
        }
        self.cam_x = x;
    }

    /// Packed water uniform: `[origin_x, origin_z, radius, water_height]`.
    #[inline]
    pub fn water_vec4(&self) -> [f32; 4] {
        [
            self.ox,
            self.oz,
            self.r,
            if self.phase != FloodPhase::Idle {
                self.h
            } else {
                0.0
            },
        ]
    }
}

/// Ceiling-leak rain weather state with exponential smoothing and surface wetness.
pub struct RainState {
    pub active: bool,
    pub hard: f32,
    pub wet: f32,
    pub t_start: f32,
    pub dur: f32,
    pub cool: f32,
    rng: Mulberry32,
}

impl Default for RainState {
    fn default() -> Self {
        Self::new(0xA1A1_4567)
    }
}

impl RainState {
    pub fn new(seed: u32) -> Self {
        Self {
            active: false,
            hard: 0.0,
            wet: 0.0,
            t_start: 0.0,
            dur: 0.0,
            cool: -999.0,
            rng: Mulberry32::new(seed),
        }
    }

    pub fn start_rain(&mut self, wall: f32) {
        if self.active {
            return;
        }
        self.active = true;
        self.t_start = wall;
        self.dur = 45.0 + self.rng.next_f32() * 35.0;
    }

    /// Advance rain simulation. `weather_force`: `0` = auto, `1` = clear/flood, `2` = force rain.
    pub fn step_rain(
        &mut self,
        dt: f32,
        wall: f32,
        accent_fired: bool,
        flood_active: bool,
        weather_force: i32,
    ) {
        let dt = dt.clamp(0.0, 0.1);
        let mut tgt = 0.0f32;

        if weather_force == 2 {
            if !self.active {
                self.start_rain(wall);
            }
            tgt = 1.0;
        } else if weather_force == 1 {
            self.active = false;
            tgt = 0.0;
        } else {
            if !self.active
                && accent_fired
                && !flood_active
                && wall > 50.0
                && (wall - self.cool) > 80.0
                && self.rng.next_f32() < 0.15
            {
                self.start_rain(wall);
            }
            if self.active {
                let u = wall - self.t_start;
                tgt = (u / 10.0).min(1.0) * ((self.dur - u) / 10.0).clamp(0.0, 1.0);
                if u > self.dur {
                    self.active = false;
                    self.cool = wall;
                }
            }
        }

        self.hard += (tgt - self.hard) * (1.0 - (-dt * 0.8).exp());
        let k = if self.hard > self.wet { 0.35 } else { 0.04 };
        self.wet += (self.hard - self.wet) * (1.0 - (-dt * k).exp());
    }

    /// Uniform `uRain`: `[wet, hard]` matching `subway-loop-v12.html`.
    #[inline]
    pub fn rain_vec2(&self) -> [f32; 2] {
        [self.wet, self.hard]
    }
}

#[derive(Clone, Copy, Debug)]
struct FloatBody {
    y: f32,
    dx: f32,
    dz: f32,
    ax: f32,
    az: f32,
    yaw: f32,
    ph: f32,
    seen: f32,
}

/// Simulates buoyant floating props during floods and outputs `PropInstance` matrices.
/// Stores relative `(dx, dz)` offsets so world rebasing shifts props cleanly without drift.
pub struct FloatManager {
    bodies: HashMap<u64, FloatBody>,
    instances: Vec<PropInstance>,
    rng: Mulberry32,
}

impl Default for FloatManager {
    fn default() -> Self {
        Self::new(0xB0A7_7777)
    }
}

impl FloatManager {
    pub fn new(seed: u32) -> Self {
        Self {
            bodies: HashMap::with_capacity(128),
            instances: Vec::with_capacity(128),
            rng: Mulberry32::new(seed),
        }
    }

    pub fn clear(&mut self) {
        self.bodies.clear();
        self.instances.clear();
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
                let key = (c.id as u64) * 16 + (pi as u64);
                let s = self.bodies.entry(key).or_insert_with(|| FloatBody {
                    y: 0.0,
                    dx: 0.0,
                    dz: 0.0,
                    ax: 0.0,
                    az: 0.0,
                    yaw: 0.0,
                    ph: js_hashf(c.id as i32, pi as i32) * TAU,
                    seen: 0.0,
                });
                s.seen = wall;

                let h = if p.h > 0.0 { p.h } else { 0.8 };
                let lvl = if flood.phase != FloodPhase::Idle {
                    flood.water_at(p.x + s.dx, p.z + s.dz)
                } else {
                    -10.0
                };
                let top = (c.ceil - h - 0.04 - p.base_y).max(0.0);
                let target = if lvl > -5.0 {
                    (lvl - p.base_y - p.draft).min(top).max(0.0)
                } else {
                    0.0
                };

                let k = if target > s.y { 0.55 } else { 0.9 };
                s.y += (target - s.y) * (1.0 - (-dt * k).exp());
                let fl = (s.y / 0.25).min(1.0);
                if fl > 0.0 {
                    s.yaw += dt * 0.12 * s.ph.sin() * fl;
                    s.dx += dt * 0.05 * (wall * 0.3 + s.ph).sin() * fl;
                    s.dz += dt * 0.05 * (wall * 0.27 + s.ph * 1.7).cos() * fl;
                    s.dx = s.dx.clamp(-0.5, 0.5);
                    s.dz = s.dz.clamp(-0.5, 0.5);
                }
                s.ax = fl
                    * (0.22 * (wall * 0.7 + s.ph).sin() + 0.08 * (wall * 1.9 + s.ph * 2.0).sin());
                s.az = fl * (0.18 * (wall * 0.6 + s.ph * 1.3).cos());
                let bob = fl * 0.04 * (wall * 1.4 + s.ph).sin();

                let wx = p.x + s.dx;
                let wy = p.base_y + s.y + bob;
                let wz = p.z + s.dz;
                let model = mul3(
                    translate(wx, wy, wz),
                    rot_y(p.yaw + s.yaw),
                    tilt(s.ax, s.az),
                );
                self.instances.push(PropInstance {
                    prop_type: p.prop_type,
                    model,
                });

                // Occasional rising bubble from submerged floating props (kind = 0).
                if fl > 0.5 && (p.base_y + s.y + h) < lvl - 0.1 && self.rng.next_f32() < dt * 0.6 {
                    parts.spawn(
                        0,
                        [wx, p.base_y + s.y + h, wz],
                        [0.0, 0.8, 0.0],
                        0.04,
                        max_parts,
                    );
                }
            }
        }

        if self.bodies.len() > 600 {
            self.bodies.retain(|_, b| wall - b.seen <= 5.0);
        }
        &self.instances
    }
}

#[derive(Clone, Copy, Debug)]
struct Particle {
    kind: u8, // 0 = bubble, 1 = spray, 2 = rain
    pos: [f32; 3],
    vel: [f32; 3],
    size: f32,
    life: f32,
    ph: f32,
}

/// Pooled particle system supporting bubbles (0), surge spray (1), and rain streaks (2).
pub struct ParticleSystem {
    pool: Vec<Particle>,
    packed: Vec<ParticlePacked>,
    rng: Mulberry32,
}

impl Default for ParticleSystem {
    fn default() -> Self {
        Self::new(0x50A2_9001)
    }
}

impl ParticleSystem {
    pub fn new(seed: u32) -> Self {
        Self {
            pool: Vec::with_capacity(PART_MAX),
            packed: Vec::with_capacity(PART_MAX),
            rng: Mulberry32::new(seed),
        }
    }

    pub fn clear(&mut self) {
        self.pool.clear();
        self.packed.clear();
    }

    pub fn shift(&mut self, dx: f32, dz: f32) {
        for p in &mut self.pool {
            p.pos[0] += dx;
            p.pos[2] += dz;
        }
    }

    pub fn spawn(&mut self, kind: u8, pos: [f32; 3], vel: [f32; 3], size: f32, max_parts: usize) {
        let cap = max_parts.min(PART_MAX);
        if self.pool.len() >= cap {
            return;
        }
        self.pool.push(Particle {
            kind,
            pos,
            vel,
            size,
            life: if kind != 0 { 1.6 } else { 9.0 },
            ph: self.rng.next_f32() * TAU,
        });
    }

    /// Burst of 90 spray droplets (kind = 1) when the flood surge front hits the camera.
    pub fn burst(&mut self, eye: [f32; 3], max_parts: usize) {
        for _ in 0..90 {
            let a = self.rng.next_f32() * TAU;
            let r = 0.4 + self.rng.next_f32() * 2.5;
            let py = 0.2 + self.rng.next_f32() * 0.8;
            let vx = (self.rng.next_f32() - 0.5) * 2.0;
            let vy = 1.5 + self.rng.next_f32() * 3.5;
            let vz = (self.rng.next_f32() - 0.5) * 2.0;
            let sz = 0.03 + self.rng.next_f32() * 0.04;
            self.spawn(
                1,
                [eye[0] + a.cos() * r, py, eye[2] + a.sin() * r],
                [vx, vy, vz],
                sz,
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

        if flood.phase != FloodPhase::Idle {
            // Spray thrown up along the advancing surge front near the camera.
            if flood.phase == FloodPhase::In && flood.r > 1.0 {
                let thc = (eye[2] - flood.oz).atan2(eye[0] - flood.ox);
                let span = PI.min(16.0 / flood.r);
                let n_s = ((dt * 260.0 + self.rng.next_f32()) as usize).min(40);
                for _ in 0..n_s {
                    let th = thc + (self.rng.next_f32() - 0.5) * span;
                    let rr = flood.r - self.rng.next_f32() * 0.8;
                    let x = flood.ox + th.cos() * rr;
                    let z = flood.oz + th.sin() * rr;
                    if (x - eye[0]).powi(2) + (z - eye[2]).powi(2) > 18.0 * 18.0 {
                        continue;
                    }
                    let ci = (x / CS).floor() as i32;
                    let cj = (z / CS).floor() as i32;
                    if world.cell_at(ci, cj).is_none() {
                        continue;
                    }
                    let base = flood.water_at(x, z).max(0.0);
                    let sp = 1.0 + self.rng.next_f32() * 2.0;
                    let vy = 1.2 + self.rng.next_f32() * 3.2;
                    let sz = 0.025 + self.rng.next_f32() * 0.045;
                    self.spawn(
                        1,
                        [x, base + 0.05, z],
                        [th.cos() * sp, vy, th.sin() * sp],
                        sz,
                        cap,
                    );
                }
            }

            // Bubbles around the camera once submerged, plus periodic breath bubbles.
            if flood.under > 0.5 {
                let n_b = (dt * 34.0 + self.rng.next_f32()) as usize;
                for _ in 0..n_b {
                    let a = self.rng.next_f32() * TAU;
                    let r = 0.6 + self.rng.next_f32() * 4.0;
                    let py = self.rng.next_f32() * 1.2;
                    let vy = 0.5 + self.rng.next_f32() * 0.7;
                    let sz = 0.02 + self.rng.next_f32() * 0.06;
                    self.spawn(
                        0,
                        [eye[0] + a.cos() * r, py, eye[2] + a.sin() * r],
                        [0.0, vy, 0.0],
                        sz,
                        cap,
                    );
                }
                if self.rng.next_f32() < dt * 0.35 {
                    for _ in 0..8 {
                        let bx = eye[0] + (self.rng.next_f32() - 0.5) * 0.2;
                        let bz = eye[2] + (self.rng.next_f32() - 0.5) * 0.2;
                        let vy = 0.9 + self.rng.next_f32() * 0.5;
                        let sz = 0.03 + self.rng.next_f32() * 0.03;
                        self.spawn(0, [bx, eye[1] - 0.15, bz], [0.0, vy, 0.0], sz, cap);
                    }
                }
            }
        }

        // Rain drops falling only inside existing cells with `ceil > 0`.
        if rain.hard > 0.02 {
            let n_r = (dt * 90.0 * rain.hard + self.rng.next_f32()) as usize;
            for _ in 0..n_r {
                let a = self.rng.next_f32() * TAU;
                let r = 0.5 + self.rng.next_f32() * 7.0;
                let x = eye[0] + a.cos() * r;
                let z = eye[2] + a.sin() * r;
                let ci = (x / CS).floor() as i32;
                let cj = (z / CS).floor() as i32;
                let Some(c) = world.cell_at(ci, cj) else {
                    continue;
                };
                if c.ceil <= 0.0 {
                    continue;
                }
                let vy = -1.5 - self.rng.next_f32();
                let sz = 0.03 + self.rng.next_f32() * 0.02;
                self.spawn(2, [x, c.ceil - 0.05, z], [0.0, vy, 0.0], sz, cap);
            }
        }

        // Integrate and apply exact floor/water/surface death rules.
        self.packed.clear();
        let mut w = 0usize;
        for i in 0..self.pool.len() {
            let mut q = self.pool[i];
            q.life -= dt;
            let lvl = if flood.phase != FloodPhase::Idle {
                flood.water_at(q.pos[0], q.pos[2])
            } else {
                -10.0
            };
            if q.kind != 0 {
                q.vel[1] -= 9.8 * dt;
                q.pos[0] += q.vel[0] * dt;
                q.pos[1] += q.vel[1] * dt;
                q.pos[2] += q.vel[2] * dt;
                if q.vel[1] < 0.0 && (q.pos[1] < lvl.max(0.0) || q.pos[1] < 0.0) {
                    q.life = 0.0;
                }
            } else {
                q.pos[1] += q.vel[1] * dt;
                q.pos[0] += 0.15 * (wall * 3.0 + q.ph).sin() * dt;
                q.pos[2] += 0.15 * (wall * 2.6 + q.ph).cos() * dt;
                if q.pos[1] > lvl - 0.03 {
                    q.life = 0.0;
                }
            }
            if q.life > 0.0 {
                self.pool[w] = q;
                w += 1;
                if self.packed.len() < cap {
                    let col_kind = match q.kind {
                        2 => [0.5, 0.58, 0.66, 2.0],
                        1 => [0.55, 0.7, 0.72, 1.0],
                        _ => [0.6, 0.85, 0.9, 0.0],
                    };
                    self.packed.push(ParticlePacked {
                        pos_size: [q.pos[0], q.pos[1], q.pos[2], q.size],
                        col_kind,
                    });
                }
            }
        }
        self.pool.truncate(w);
        &self.packed
    }
}

/// Atmospheric distance fog and Otherworld hue blended smoothly across station skins.
pub struct FogState {
    pub color: [f32; 3],
    pub hue: [f32; 3],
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
            hue: [1.0, 0.13, 0.1],
            density: 0.04,
        }
    }

    pub fn step_fog(&mut self, dt: f32, eye: [f32; 3], cam_s: f32, world: &World) {
        let dt = dt.clamp(0.0, 0.1);
        let ci = (eye[0] / CS).floor() as i32;
        let cj = (eye[2] / CS).floor() as i32;
        let cur_cell = world.cell_at(ci, cj);

        let mut tgt = Self::FOGS[0];
        let mut target_dens = 0.04f32;
        if let Some(c) = cur_cell
            && c.skin > 0
            && c.skin_amt > 0.0
        {
            let sk = (c.skin as usize).min(5);
            let f = if sk == 3 {
                [
                    0.004 + c.hue[0] * 0.03,
                    0.004 + c.hue[1] * 0.03,
                    0.004 + c.hue[2] * 0.03,
                ]
            } else {
                Self::FOGS[sk]
            };
            let a = c.skin_amt.clamp(0.0, 1.0);
            for i in 0..3 {
                tgt[i] = Self::FOGS[0][i] + (f[i] - Self::FOGS[0][i]) * a;
            }
            target_dens = match sk {
                4 => 0.04 - 0.018 * a,
                _ => 0.04,
            };
        }

        let k = 1.0 - (-dt * 1.2).exp();
        for (c, &t) in self.color.iter_mut().zip(&tgt) {
            *c += (t - *c) * k;
        }
        self.density += (target_dens - self.density) * k;

        // Otherworld color: current cell if Otherworld, otherwise nearest ahead Otherworld cell.
        let mut hc_hue: Option<[f32; 3]> = cur_cell.filter(|c| c.skin == 3).map(|c| c.hue);
        if hc_hue.is_none() {
            let mut best = f32::INFINITY;
            for q in world.cells.values() {
                if q.skin == 3 && q.skin_amt > 0.0 && q.pd >= cam_s && q.pd < best {
                    best = q.pd;
                    hc_hue = Some(q.hue);
                }
            }
        }
        if let Some(h) = hc_hue {
            for (c, &hc) in self.hue.iter_mut().zip(&h) {
                *c += (hc - *c) * k;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dense_mid_chart_events_are_rate_limited_to_backbeat_cadence() {
        let mut raw = chart_analyzer::Chart::empty(6.0);
        // Dense mid-band onsets every 0.10 s (10 Hz) plus weak noise events.
        raw.streams.mid.events = (1..=50)
            .map(|i| {
                let t = i as f64 * 0.10;
                let strength = if i == 1 { 0.15 } else { 0.70 };
                [t, strength]
            })
            .collect();
        let chart = Chart::from_analysis(raw);

        let mut timeline = SubwayTimeline::new();
        let mut snare_times = Vec::new();
        // Step through 5.0 s at 120 BPM (expected min gap = 0.50 s >= 0.45 s).
        for step in 0..=100 {
            let now = step as f32 * 0.05;
            let fired = timeline.pump(now, Some(&chart), 120.0, 0.7, 0.5, 0.7, 0.5, false);
            for (t, kind, _s) in fired {
                if kind == EV_SNARE {
                    snare_times.push(t);
                }
            }
        }

        assert!(
            snare_times.len() >= 6 && snare_times.len() <= 11,
            "expected backbeat-cadence snare count over 5 s, got {} ({snare_times:?})",
            snare_times.len()
        );
        // First weak mid event at t=0.10 s (strength 0.15) should be ignored.
        assert!(
            snare_times[0] >= 0.19,
            "weak mid onset should not trigger snare, first snare at {}",
            snare_times[0]
        );
        for w in snare_times.windows(2) {
            let gap = w[1] - w[0];
            assert!(
                gap >= 0.45 - 1e-4,
                "snare interval {gap:.3}s violates >= 0.45s cooldown ({w:?})"
            );
        }
    }

    fn kicks(times: &[f64]) -> Vec<f64> {
        times.to_vec()
    }

    /// The `KICK`s that `pump` fires over `secs` seconds of `chart`, as `(time, strength)`.
    fn kicks_fired(chart: &Chart, bpm: f32, secs: f32) -> Vec<(f32, f32)> {
        let mut timeline = SubwayTimeline::new();
        let mut out = vec![];
        let mut now = 0.0;
        while now <= secs {
            for (t, kind, s) in timeline.pump(now, Some(chart), bpm, 0.5, 0.2, 0.2, 0.2, false) {
                if kind == EV_KICK {
                    out.push((t, s));
                }
            }
            now += 0.05;
        }
        out
    }

    fn grid_chart(bpm: f64, secs: f64, drum_weight: f64, low: &[f64]) -> Chart {
        grid_chart_of(bpm, secs, drum_weight, low, 0.8)
    }

    fn grid_chart_of(bpm: f64, secs: f64, drum_weight: f64, low: &[f64], beat: f64) -> Chart {
        let mut raw = chart_analyzer::Chart::empty(secs);
        let period = 60.0 / bpm;
        raw.tempo.bpm = bpm;
        raw.tempo.confidence = 1.0;
        raw.drum_weight = drum_weight;
        raw.beats = (0..(secs / period) as usize)
            .map(|i| chart_analyzer::chart::Beat {
                t: i as f64 * period,
                bar: (i / 4) as i64,
                pos: (i % 4) as i64,
                strength: beat,
                confidence: 1.0,
            })
            .collect();
        raw.streams.low.events = low.iter().map(|&t| [t, 0.9]).collect();
        Chart::from_analysis(raw)
    }

    #[test]
    fn an_empty_percussion_chart_with_a_grid_fires_no_phantom_kick() {
        // A piano or a pad: the analysis kept a grid (drum weight 0) and no low onset.
        let chart = grid_chart(120.0, 10.0, 0.0, &[]);
        assert!(chart.drumless());
        assert!(kicks_fired(&chart, 120.0, 8.0).is_empty());
        // The same grid of a chart that says it has drums (an old chart reads as weight 1) is
        // what it always was: a kick on every beat.
        let drums = grid_chart(120.0, 10.0, 1.0, &[]);
        assert!(!drums.drumless());
        assert!(kicks_fired(&drums, 120.0, 8.0).len() >= 14);
    }

    #[test]
    fn aquarium_and_subway_play_no_grid_kick_on_a_drumless_v4_chart() {
        // The gate is the same through the named `DRUMLESS_BELOW` and the version 4 wire.
        let chart = grid_chart(120.0, 10.0, 0.0, &[]);
        let back = Chart::decode(&chart.encode().unwrap()).unwrap();
        assert!(back.drumless());
        assert!(kicks_fired(&back, 120.0, 8.0).is_empty());
        let drums = Chart::decode(&grid_chart(120.0, 10.0, 1.0, &[]).encode().unwrap()).unwrap();
        assert!(kicks_fired(&drums, 120.0, 8.0).len() >= 14);
    }

    #[test]
    fn real_low_onsets_are_kicks_in_a_drumless_chart_too() {
        // Drum weight under one half but real low events (a piano that gets a kit): its kicks play.
        let low: Vec<f64> = (0..10).map(|i| 1.0 + i as f64 * 0.5).collect();
        let chart = grid_chart(120.0, 10.0, 0.0, &low);
        let fired = kicks_fired(&chart, 120.0, 8.0);
        let times: Vec<f64> = fired.iter().map(|k| f64::from(k.0)).collect();
        assert_eq!(times.len(), low.len(), "{times:?}");
        for (got, want) in kicks(&times).iter().zip(&low) {
            assert!((got - want).abs() < 0.01, "{got} {want}");
        }
        // With a kit all the way (weight 1) the beats that no low onset covers are kicks as well.
        let drums = grid_chart(120.0, 10.0, 1.0, &low);
        assert!(kicks_fired(&drums, 120.0, 8.0).len() >= low.len());
    }

    #[test]
    fn a_weak_beat_of_a_real_chart_is_not_lifted_and_a_silent_one_fires_nothing() {
        // 0.05: weak, under the 0.1 `events_in` used to lift every beat to.
        let weak = grid_chart_of(120.0, 10.0, 1.0, &[], 0.05);
        let fired = kicks_fired(&weak, 120.0, 8.0);
        assert!(fired.len() >= 14);
        assert!(fired.iter().all(|k| k.1 < 0.1), "{fired:?}");
        // 0.01: the beat is silent, no synthetic kick.
        let silent = grid_chart_of(120.0, 10.0, 1.0, &[], 0.01);
        assert!(kicks_fired(&silent, 120.0, 8.0).is_empty());
        // A real low onset is a kick all the same (at the floor of an onset, 0.1, at least).
        let low = grid_chart_of(120.0, 10.0, 1.0, &[1.0, 2.0], 0.01);
        let fired = kicks_fired(&low, 120.0, 8.0);
        assert_eq!(fired.len(), 2, "{fired:?}");
        assert!(fired.iter().all(|k| k.1 >= 0.1));
    }

    fn state_with_kicks(times: impl Iterator<Item = f32>) -> BeatState {
        let mut beats = BeatState::default();
        for t in times {
            beats.fire(t, EV_KICK, 1.0);
        }
        beats
    }

    #[test]
    fn a_chart_tempo_is_not_moved_by_eighth_note_lows() {
        // A 100 BPM song whose bass plays eighths (0.3 s apart = 200 BPM): the chart says 100.
        let beats = state_with_kicks((0..16).map(|i| i as f32 * 0.3));
        assert!((beats.bpm_now(100.0, true) - 100.0).abs() < 1e-3);
    }

    #[test]
    fn a_chart_tempo_is_not_halved_by_a_kick_every_second_beat() {
        // 180 BPM, a kick every other beat (0.667 s apart = 90 BPM).
        let beats = state_with_kicks((0..16).map(|i| i as f32 * 2.0 * 60.0 / 180.0));
        assert!((beats.bpm_now(180.0, true) - 180.0).abs() < 1e-3);
        // Every beat is a kick: the same.
        let full = state_with_kicks((0..16).map(|i| i as f32 * 60.0 / 180.0));
        assert!((full.bpm_now(180.0, true) - 180.0).abs() < 1e-3);
    }

    #[test]
    fn a_chart_tempo_out_of_range_is_not_taken() {
        let beats = state_with_kicks((0..16).map(|i| i as f32 * 0.5));
        // No usable chart tempo: the kicks decide (120 BPM here), as without a chart.
        assert!((beats.bpm_now(0.0, true) - 120.0).abs() < 0.5);
        assert!((beats.bpm_now(300.0, true) - 120.0).abs() < 0.5);
    }

    #[test]
    fn the_live_fallback_folds_kick_intervals_into_80_to_170() {
        // As it always was: 100 and 140 stay, 60 is doubled, 180 is halved.
        for (kick_bpm, want) in [
            (100.0f32, 100.0f32),
            (140.0, 140.0),
            (60.0, 120.0),
            (180.0, 90.0),
        ] {
            let b = state_with_kicks((0..8).map(|i| i as f32 * 60.0 / kick_bpm));
            assert!((b.bpm_now(110.0, false) - want).abs() < 0.5, "{kick_bpm}");
        }
        // Too few kicks: the fallback tempo, or 110 when it is no tempo.
        let few = state_with_kicks((0..2).map(|i| i as f32 * 0.5));
        assert_eq!(few.bpm_now(133.0, false), 133.0);
        assert_eq!(few.bpm_now(0.0, false), 110.0);
    }

    #[test]
    fn a_beat_with_its_strength_gone_is_no_kick_and_a_low_onset_stays() {
        let ev = |kind, strength| ChartEvent {
            time: 1.0,
            strength,
            kind,
        };
        assert!(beat_is_no_kick(&ev(ChartEventKind::Beat, 0.0), false, &[]));
        assert!(beat_is_no_kick(
            &ev(ChartEventKind::Beat, 0.019),
            false,
            &[]
        ));
        assert!(!beat_is_no_kick(&ev(ChartEventKind::Beat, 0.1), false, &[]));
        // A real low onset is a kick at any strength, in a drumless chart too.
        assert!(!beat_is_no_kick(&ev(ChartEventKind::Low, 0.0), true, &[]));
        // A beat with a low onset near it is that onset's kick.
        assert!(beat_is_no_kick(
            &ev(ChartEventKind::Beat, 0.8),
            false,
            &[1.1]
        ));
    }
    /// A chart with drums whose only beats are `beats`, and low onsets `lows`.
    fn pairs_chart(beats: &[f64], lows: &[f64]) -> Chart {
        let mut raw = chart_analyzer::Chart::empty(30.0);
        raw.tempo.bpm = 120.0;
        raw.tempo.confidence = 1.0;
        raw.drum_weight = 1.0;
        raw.beats = beats
            .iter()
            .enumerate()
            .map(|(i, &t)| chart_analyzer::chart::Beat {
                t,
                bar: (i / 4) as i64,
                pos: (i % 4) as i64,
                strength: 0.8,
                confidence: 1.0,
            })
            .collect();
        raw.streams.low.events = lows.iter().map(|&t| [t, 0.9]).collect();
        Chart::from_analysis(raw)
    }

    #[test]
    fn a_beat_and_its_low_onset_in_neighbouring_steady_slices_are_one_kick() {
        let chart = pairs_chart(&[5.025, 8.025], &[4.955, 8.095]);
        let mut timeline = SubwayTimeline::new();
        let mut kicks = vec![];
        let mut now = 0.0f32;
        while now <= 10.0 {
            for (t, kind, _) in timeline.pump(now, Some(&chart), 120.0, 0.5, 0.2, 0.2, 0.2, false) {
                if kind == EV_KICK {
                    kicks.push(t);
                }
            }
            now += 0.05;
        }
        let near = |a: f32, b: f32| kicks.iter().filter(|&&t| t > a && t < b).count();
        assert_eq!(near(4.9, 5.1), 1, "{kicks:?}");
        assert_eq!(near(7.9, 8.2), 1, "{kicks:?}");
    }
}
