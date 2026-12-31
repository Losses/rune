//! Beat-driven build-front timeline (with offline `Chart` lookahead + live
//! beat-phase fallback) and airborne sky objects (airport cycles, cruising
//! airliners, bird flocks, hot-air balloons, UFO).

use std::f32::consts::TAU;

use crate::chart::{Chart, ChartEvent, ChartEventKind};

use super::palette::*;
use super::world::{
    A_ADOBE, A_CABIN, A_HOUSE, A_HUTS, A_SHOP, A_STILT, CAT_BUILD, CAT_FLORA, CAT_NONE, CAT_WONDER,
    CellData, WorldConfig,
};
use crate::scene::builtin_states::endless_subway::sim::NEAR_LOW;

pub const EV_KICK: u8 = 0;
pub const EV_SNARE: u8 = 1;
pub const EV_HAT: u8 = 2;
pub const EV_ACCENT: u8 = 3;

#[derive(Clone, Copy, Debug)]
struct Ev {
    t: f32,
    q: f32,
    strength: f32,
    kind: u8,
}

/// Ordered musical event timeline driving the build front `Q(t)`.
pub struct Timeline {
    events: Vec<Ev>,
    q0: f32,
    pub rate: f32,
    last_chart_t: f32,
    live_next_beat: f32,
    live_step: u32,
    scratch: Vec<ChartEvent>,
}

impl Timeline {
    pub fn new() -> Self {
        Self {
            events: Vec::with_capacity(512),
            q0: 0.0,
            rate: 1.0,
            last_chart_t: -100.0,
            live_next_beat: 0.0,
            live_step: 0,
            scratch: Vec::with_capacity(256),
        }
    }

    pub fn reset(&mut self, q0: f32, now: f32) {
        self.events.clear();
        self.q0 = q0;
        self.last_chart_t = now - 0.5;
        self.live_next_beat = now + 0.35;
        self.live_step = 0;
    }

    fn inc_for(rate: f32, kind: u8, s: f32) -> f32 {
        let r = rate.clamp(0.3, 2.5);
        match kind {
            EV_KICK => r * 0.24 * (0.55 + 0.9 * s),
            EV_SNARE => r * 0.11 * (0.6 + 0.6 * s),
            EV_HAT => r * 0.026,
            _ => r * 0.18,
        }
    }

    fn push_ordered(&mut self, t: f32, kind: u8, strength: f32) {
        let idx = self.events.partition_point(|e| e.t <= t);
        // Avoid duplicate events of the same kind within 25 ms.
        if idx > 0 {
            let prev = self.events[idx - 1];
            if prev.kind == kind && (t - prev.t).abs() < 0.025 {
                return;
            }
        }
        self.events.insert(
            idx,
            Ev {
                t,
                q: 0.0,
                strength,
                kind,
            },
        );
        let mut prev_q = if idx > 0 {
            self.events[idx - 1].q
        } else {
            self.q0
        };
        let rate = self.rate;
        for e in &mut self.events[idx..] {
            prev_q += Self::inc_for(rate, e.kind, e.strength);
            e.q = prev_q;
        }
    }

    /// Pump upcoming events from the offline `Chart` (lookahead `+3.0s`), or
    /// synthesize beat-grid lookahead from live tempo/energy when no chart exists.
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
    ) {
        // Detect seek or jump backwards.
        if let Some(first) = self.events.first()
            && now < first.t - 4.0
        {
            let q = self.q_at(now);
            self.reset(q, now);
        }

        if let Some(ch) = chart {
            let from = self.last_chart_t.max(now - 0.5);
            // 12 s lookahead so `CAT_WONDER` (window = 96)
            // always finds its target accent well before entering the viewport.
            let to = now + 12.0;
            if to > from + 0.05 {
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
                let mut added = Vec::with_capacity(self.scratch.len());
                for ev in &self.scratch {
                    if ev.time <= self.last_chart_t {
                        continue;
                    }
                    // Avoid double-counting `Beat` + `Low` as two kicks (which ran Q at ~2x speed).
                    if ev.kind == ChartEventKind::Beat
                        && low_times.iter().any(|&lt| (lt - ev.time).abs() < NEAR_LOW)
                    {
                        continue;
                    }
                    let kind = match ev.kind {
                        ChartEventKind::Beat | ChartEventKind::Low => EV_KICK,
                        ChartEventKind::Mid => EV_SNARE,
                        ChartEventKind::High => EV_HAT,
                        ChartEventKind::Accent => EV_ACCENT,
                    };
                    // `events_in` no longer lifts a beat to 0.1; this scene keeps its old floor.
                    added.push((ev.time, kind, ev.strength.max(0.1)));
                }
                for (t, kind, s) in added {
                    self.push_ordered(t, kind, s);
                }
                self.last_chart_t = to;
            }
        } else {
            // Live / attract fallback: project beats 10s ahead using current BPM.
            let eff_bpm = if bpm > 45.0 && bpm < 220.0 {
                bpm
            } else {
                108.0
            };
            let beat_s = 60.0 / eff_bpm;
            if self.live_next_beat < now {
                self.live_next_beat = now + beat_s * 0.5;
            }
            while self.live_next_beat < now + 10.0 {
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

        // Prune events older than 12s while preserving cumulative progress `q0`.
        let drop_n = self.events.partition_point(|e| e.t < now - 12.0);
        if drop_n > 64 {
            self.q0 = self.events[drop_n - 1].q;
            self.events.drain(0..drop_n);
        }
    }

    pub fn q_at(&self, t: f32) -> f32 {
        let lo = self.events.partition_point(|e| e.t <= t);
        if lo == 0 {
            self.q0
        } else {
            self.events[lo - 1].q
        }
    }

    pub fn q_smooth(&self, t: f32) -> f32 {
        let lo = self.events.partition_point(|e| e.t <= t);
        let qa = if lo == 0 {
            self.q0
        } else {
            self.events[lo - 1].q
        };
        if lo >= self.events.len() {
            return qa;
        }
        let ta = if lo == 0 {
            t - 1.0
        } else {
            self.events[lo - 1].t
        };
        let tb = self.events[lo].t;
        let u = ((t - ta) / (tb - ta).max(1e-3)).clamp(0.0, 1.0);
        qa + (self.events[lo].q - qa) * u
    }

    /// [`Self::q_smooth`], going on as fast as before past the last event that is known.
    pub fn q_ahead(&self, t: f32) -> f32 {
        const PACE: f32 = 8.0;
        let Some(last) = self.events.last().filter(|e| e.t < t) else {
            return self.q_smooth(t);
        };
        let since = self.q_smooth(last.t - PACE);
        last.q + (t - last.t) * (last.q - since) / PACE
    }

    /// Find the latest kick/accent ages at `now` for camera shake & beat pulse.
    pub fn recent_pulses(&self, now: f32) -> (f32, f32, f32, f32) {
        let lo = self.events.partition_point(|e| e.t <= now);
        let mut kick_age = 9.0f32;
        let mut kick_s = 0.0f32;
        let mut hat_age = 9.0f32;
        let mut acc_age = 9.0f32;
        let mut mask = 7u8;
        let start = lo.saturating_sub(64);
        for e in self.events[start..lo].iter().rev() {
            if mask == 0 {
                break;
            }
            if e.kind == EV_KICK && (mask & 1) != 0 {
                kick_age = now - e.t;
                kick_s = e.strength;
                mask &= !1;
            } else if e.kind == EV_HAT && (mask & 2) != 0 {
                hat_age = now - e.t;
                mask &= !2;
            } else if e.kind == EV_ACCENT && (mask & 4) != 0 {
                acc_age = now - e.t;
                mask &= !4;
            }
        }
        (kick_age, kick_s, hat_age, acc_age)
    }

    /// Impact time `(time, strength)` for an object with progress key `k` and
    /// preferred event bitmask (`-1e9` = already built long ago, `1e9` = not yet).
    pub fn schedule_cell(&self, cell: &CellData) -> (f32, f32) {
        let (k, mask, window) = match cell.cat {
            CAT_BUILD => {
                let small = matches!(
                    cell.arch,
                    A_HOUSE | A_SHOP | A_CABIN | A_ADOBE | A_STILT | A_HUTS
                );
                let m = if small {
                    (1u8 << EV_KICK) | (1u8 << EV_SNARE)
                } else {
                    (1u8 << EV_KICK) | (1u8 << EV_ACCENT)
                };
                (cell.progress_key, m, 10usize)
            }
            CAT_FLORA => (
                cell.progress_key - 0.4,
                (1u8 << EV_HAT) | (1u8 << EV_SNARE),
                12usize,
            ),
            CAT_WONDER => (cell.progress_key - 1.0, 1u8 << EV_ACCENT, 96usize),
            _ => (cell.progress_key - 0.8, 0u8, 1usize),
        };
        if k <= self.q0 {
            return (-1e9, 0.5);
        }
        if self.events.is_empty() {
            return (1e9, 0.0);
        }
        let lo = self.events.partition_point(|e| e.q < k);
        if lo >= self.events.len() {
            return (1e9, 0.0);
        }
        if mask == 0 {
            let e = self.events[lo];
            return (e.t, e.strength);
        }
        for n in 0..window {
            let idx = lo + n;
            if idx >= self.events.len() {
                return (1e9, 0.0);
            }
            let e = self.events[idx];
            if ((mask >> e.kind) & 1) != 0 {
                return (e.t, e.strength);
            }
        }
        let el = self.events[lo + window - 1];
        (el.t, el.strength)
    }
}

/// Fall & bounce animation state for one building/flora/wonder at `now`.
#[derive(Clone, Copy, Debug)]
#[allow(dead_code)]
pub struct AnimState {
    pub visible: bool,
    pub settled: bool,
    pub y_off: i32,
    pub squash: i32,
    pub grow: f32,
    pub age: f32,
}

pub fn eval_anim(cat: u8, top: u8, impact_t: f32, now: f32) -> AnimState {
    if cat == CAT_NONE {
        return AnimState {
            visible: true,
            settled: true,
            y_off: 0,
            squash: 0,
            grow: 1.0,
            age: 100.0,
        };
    }
    if impact_t > 1e8 {
        return AnimState {
            visible: false,
            settled: false,
            y_off: 0,
            squash: 0,
            grow: 0.0,
            age: -10.0,
        };
    }
    let age = now - impact_t;
    if cat == CAT_FLORA {
        if age < 0.0 {
            return AnimState {
                visible: false,
                settled: false,
                y_off: 0,
                squash: 0,
                grow: 0.0,
                age,
            };
        }
        let grow = if age > 1.8 {
            1.0
        } else {
            (1.0 - (-age * 9.0).exp() * (age * 15.0).cos()).clamp(0.0, 1.25)
        };
        return AnimState {
            visible: true,
            settled: age > 1.8,
            y_off: 0,
            squash: 0,
            grow,
            age,
        };
    }
    let fd = if cat == CAT_WONDER { 0.75 } else { 0.42 };
    if age < -fd {
        return AnimState {
            visible: false,
            settled: false,
            y_off: 0,
            squash: 0,
            grow: 0.0,
            age,
        };
    }
    if age < 0.0 {
        let tau = 1.0 + age / fd;
        let y_off = ((130.0 + top as f32) * (1.0 - tau * tau)) as i32;
        return AnimState {
            visible: true,
            settled: false,
            y_off,
            squash: -2,
            grow: 1.0,
            age,
        };
    }
    if age < 0.9 {
        let e = (-age * 8.0).exp();
        let squash = (top as f32 * 0.12 * e * (age * 27.0).cos()).round() as i32;
        let y_off = (3.0 * (-age * 5.0).exp() * (age * 15.0 - 1.4).sin())
            .max(0.0)
            .round() as i32;
        return AnimState {
            visible: true,
            settled: false,
            y_off,
            squash,
            grow: 1.0,
            age,
        };
    }
    AnimState {
        visible: true,
        settled: true,
        y_off: 0,
        squash: 0,
        grow: 1.0,
        age,
    }
}

// ------------------------------------------------------------------ Sky objects

const AIR_P: f32 = 90.0;
const AIR_PARK0: f32 = 38.0;
const AIR_PARK1: f32 = 58.0;
const LIVERIES: [usize; 5] = [R_FRED, R_FBLU, R_PINE, R_AUTUMN, R_TURQ];

/// Airport arrival keyframes:
/// `(t, x, z, heading_deg, alt_px, ease)` (`0` linear, `1` decel, `2` accel).
const ARR_KF: [(f32, f32, f32, f32, f32, u8); 11] = [
    (0.0, -28.0, 9.5, 0.0, 120.0, 0),
    (13.0, 2.0, 9.5, 0.0, 0.0, 1),
    (19.0, 10.0, 9.5, 0.0, 0.0, 0),
    (21.0, 11.06, 9.06, -45.0, 0.0, 0),
    (23.0, 11.5, 8.0, -90.0, 0.0, 0),
    (23.7, 11.35, 7.65, -135.0, 0.0, 0),
    (24.4, 11.0, 7.5, -180.0, 0.0, 0),
    (31.4, 6.9, 7.5, -180.0, 0.0, 0),
    (32.6, 6.26, 7.24, -135.0, 0.0, 0),
    (33.8, 6.0, 6.6, -90.0, 0.0, 1),
    (38.0, 6.0, 5.5, -90.0, 0.0, 0),
];

/// Airport departure keyframes.
const DEP_KF: [(f32, f32, f32, f32, f32, u8); 14] = [
    (58.0, 6.0, 5.5, -90.0, 0.0, 0),
    (61.0, 6.0, 6.9, -90.0, 0.0, 0),
    (63.0, 6.15, 7.45, -180.0, 0.0, 0),
    (64.5, 6.15, 7.45, -180.0, 0.0, 0),
    (70.0, 3.0, 7.5, -180.0, 0.0, 0),
    (70.8, 2.65, 7.65, -225.0, 0.0, 0),
    (71.6, 2.5, 8.0, -270.0, 0.0, 0),
    (72.8, 2.5, 9.0, -270.0, 0.0, 0),
    (73.6, 2.65, 9.35, -315.0, 0.0, 0),
    (74.4, 3.0, 9.5, -360.0, 0.0, 0),
    (76.0, 3.0, 9.5, -360.0, 0.0, 2),
    (81.0, 11.0, 9.5, -360.0, 0.0, 0),
    (89.0, 37.0, 9.5, -360.0, 170.0, 0),
    (90.0, 40.3, 9.5, -360.0, 190.0, 0),
];

fn kf_eval(kf: &[(f32, f32, f32, f32, f32, u8)], t: f32) -> (f32, f32, f32, f32) {
    let mut i = 0;
    while i + 2 < kf.len() && t >= kf[i + 1].0 {
        i += 1;
    }
    let a = kf[i];
    let b = kf[i + 1];
    let uh = ((t - a.0) / (b.0 - a.0)).clamp(0.0, 1.0);
    let u = match a.5 {
        1 => 1.6 * uh - 0.6 * uh * uh,
        2 => uh * uh,
        _ => uh,
    };
    let x = a.1 + (b.1 - a.1) * u;
    let z = a.2 + (b.2 - a.2) * u;
    let h = a.3 + (b.3 - a.3) * uh;
    let alt = a.4 + (b.4 - a.4) * u;
    (x, z, alt, h)
}

#[derive(Clone, Copy, Debug)]
pub enum SkyKind {
    Liner,
    Birds,
    Balloon,
    Ufo,
    /// A small plane with a propeller.
    Propeller,
    Airship,
}

#[derive(Clone, Copy, Debug)]
pub struct SkyObj {
    pub kind: SkyKind,
    pub gx: f32,
    pub gy: f32,
    pub alt: f32,
    pub hx: f32,
    pub hz: f32,
    pub liv_ramp: usize,
    pub trail: bool,
    pub nav: bool,
    pub beam: f32,
    pub ph: f32,
    pub count: u8,
    pub vform: bool,
}

#[derive(Clone, Copy, Debug)]
struct Cruise {
    x: f32,
    y: f32,
    hx: f32,
    hz: f32,
    v: f32,
    liv: usize,
    alt: f32,
}

#[derive(Clone, Copy, Debug)]
struct Flock {
    x: f32,
    y: f32,
    hx: f32,
    hz: f32,
    v: f32,
    n: u8,
    vform: bool,
    ph: f32,
    alt: f32,
}

#[derive(Clone, Copy, Debug)]
struct Balloon {
    x: f32,
    y: f32,
    hx: f32,
    hz: f32,
    alt: f32,
    col: usize,
    born: f32,
}

#[derive(Clone, Copy, Debug)]
struct Ufo {
    born: f32,
    hx0: f32,
    hy0: f32,
    ax: f32,
    ay: f32,
}

pub struct SkyState {
    rng: u32,
    t: f32,
    cruise: Vec<Cruise>,
    flocks: Vec<Flock>,
    balloon: Option<Balloon>,
    ufo: Option<Ufo>,
    next_cruise: f32,
    next_flock: f32,
    next_balloon: f32,
    next_ufo: f32,
    pub objs: Vec<SkyObj>,
}

fn scr(wx: f32, wz: f32) -> (f32, f32) {
    (16.0 * (wx - wz), -8.0 * (wx + wz))
}

impl SkyState {
    pub fn new(seed: u32) -> Self {
        Self {
            rng: seed ^ 0x9e37_79b9,
            t: 0.0,
            cruise: Vec::new(),
            flocks: Vec::new(),
            balloon: None,
            ufo: None,
            next_cruise: 4.0,
            next_flock: 3.0,
            next_balloon: 45.0,
            next_ufo: 140.0,
            objs: Vec::with_capacity(16),
        }
    }

    fn rnd(&mut self) -> f32 {
        let mut s = self.rng;
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        self.rng = s;
        s as f32 / 4_294_967_296.0
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        cfg: WorldConfig,
        cam_x: f32,
        cam_y: f32,
        wall: f32,
        night: f32,
        dt: f32,
        art_w: f32,
        art_h: f32,
        max_objs: usize,
    ) {
        self.t += dt;
        let t = self.t;
        self.objs.clear();
        if max_objs == 0 {
            return;
        }

        // Airport arrivals / departures directly from WorldConfig (zero GPU readback).
        let wx = (cam_x - 2.0 * cam_y) / 32.0;
        let wz = (-cam_x - 2.0 * cam_y) / 32.0;
        let sx0 = (wx / 16.0).floor() as i32 - 3;
        let sz0 = (wz / 16.0).floor() as i32 - 3;
        for sbz in sz0..=(sz0 + 6) {
            for sbx in sx0..=(sx0 + 6) {
                if cfg.super_kind(sbx, sbz) != 2 {
                    continue;
                }
                let off = cfg.air_offset(sbx, sbz);
                let cyc = (wall + off * AIR_P) / AIR_P;
                let ph = (cyc - cyc.floor()) * AIR_P;
                if (AIR_PARK0..AIR_PARK1).contains(&ph) {
                    continue;
                }
                let (lx, lz, alt, hdeg) = if ph < AIR_PARK0 {
                    kf_eval(&ARR_KF, ph)
                } else {
                    kf_eval(&DEP_KF, ph)
                };
                let dir = cfg.air_dir(sbx, sbz);
                let rot = cfg.air_rot(sbx, sbz) == 1;
                let x = if dir == 1 { 14.0 - lx } else { lx };
                let h: f32 = if dir == 1 { 180.0 - hdeg } else { hdeg };
                let bx = sbx as f32 * 16.0 + 2.0;
                let bz = sbz as f32 * 16.0 + 2.0;
                let (awx, awz) = if rot {
                    (bx + lz, bz + x)
                } else {
                    (bx + x, bz + lz)
                };
                let hr = h.to_radians();
                let (hx, hz) = if rot {
                    (hr.sin(), hr.cos())
                } else {
                    (hr.cos(), hr.sin())
                };
                let (gx, gy) = scr(awx, awz);
                if (gx - cam_x).abs() < art_w * 0.6 + 120.0
                    && (gy + alt - cam_y).abs() < art_h * 0.6 + 100.0
                {
                    let liv_i =
                        ((cyc.floor() as i32 * 7 + sbx * 3 + sbz * 5).rem_euclid(5)) as usize;
                    self.objs.push(SkyObj {
                        kind: SkyKind::Liner,
                        gx,
                        gy,
                        alt,
                        hx,
                        hz,
                        liv_ramp: LIVERIES[liv_i],
                        trail: false,
                        nav: night > 0.3,
                        beam: 0.0,
                        ph,
                        count: 1,
                        vform: false,
                    });
                }
            }
        }

        let r0 = art_w.hypot(art_h) * 0.5 + 60.0;
        // Cruising airliners
        if t > self.next_cruise {
            self.next_cruise = t + 20.0 + self.rnd() * 24.0;
            let a = self.rnd() * TAU;
            let (hx, hz) = (a.cos(), a.sin());
            let (vx, vy) = scr(hx, hz);
            let n = vx.hypot(vy).max(1e-3);
            let side = (self.rnd() - 0.5) * art_h * 0.8;
            let v = 2.4 + self.rnd();
            let liv = (self.rnd() * 5.0) as usize % 5;
            let alt = 200.0 + self.rnd() * 70.0;
            self.cruise.push(Cruise {
                x: cam_x - vx / n * r0 - vy / n * side,
                y: cam_y - vy / n * r0 + vx / n * side + 30.0,
                hx,
                hz,
                v,
                liv,
                alt,
            });
        }
        self.cruise.retain_mut(|p| {
            let (vx, vy) = scr(p.hx, p.hz);
            p.x += vx * p.v * dt;
            p.y += vy * p.v * dt;
            (p.x - cam_x).hypot(p.y - cam_y) < r0 + 240.0
        });
        for p in &self.cruise {
            self.objs.push(SkyObj {
                kind: SkyKind::Liner,
                gx: p.x,
                gy: p.y - p.alt,
                alt: p.alt,
                hx: p.hx,
                hz: p.hz,
                liv_ramp: LIVERIES[p.liv],
                trail: night < 0.6,
                nav: night > 0.3,
                beam: 0.0,
                ph: t,
                count: 1,
                vform: false,
            });
        }

        // Bird flocks (daytime)
        if t > self.next_flock {
            self.next_flock = t + 14.0 + self.rnd() * 20.0;
            if night < 0.7 {
                let a = self.rnd() * TAU;
                let (hx, hz) = (a.cos(), a.sin());
                let (vx, vy) = scr(hx, hz);
                let n = vx.hypot(vy).max(1e-3);
                let side = (self.rnd() - 0.5) * art_h * 0.7;
                let vform = self.rnd() < 0.45;
                let cnt = if vform { 7 } else { 5 } + (self.rnd() * 4.0) as u8;
                let v = 1.1 + self.rnd() * 0.5;
                let ph = self.rnd() * 10.0;
                let alt = 30.0 + self.rnd() * 50.0;
                self.flocks.push(Flock {
                    x: cam_x - vx / n * r0 - vy / n * side,
                    y: cam_y - vy / n * r0 + vx / n * side,
                    hx,
                    hz,
                    v,
                    n: cnt,
                    vform,
                    ph,
                    alt,
                });
            }
        }
        self.flocks.retain_mut(|f| {
            let (vx, vy) = scr(f.hx, f.hz);
            f.x += vx * f.v * dt;
            f.y += vy * f.v * dt;
            (f.x - cam_x).hypot(f.y - cam_y) < r0 + 180.0
        });
        for f in &self.flocks {
            self.objs.push(SkyObj {
                kind: SkyKind::Birds,
                gx: f.x,
                gy: f.y - f.alt,
                alt: f.alt,
                hx: f.hx,
                hz: f.hz,
                liv_ramp: R_OUT,
                trail: false,
                nav: false,
                beam: 0.0,
                ph: f.ph + t,
                count: f.n,
                vform: f.vform,
            });
        }

        // Hot-air balloon
        if self.balloon.is_none() && t > self.next_balloon && night < 0.3 {
            let a = self.rnd() * TAU;
            let (hx, hz) = (a.cos(), a.sin());
            let (vx, vy) = scr(hx, hz);
            let n = vx.hypot(vy).max(1e-3);
            let col = (self.rnd() * 4.0) as usize % 4;
            self.balloon = Some(Balloon {
                x: cam_x - vx / n * r0,
                y: cam_y - vy / n * r0 + (self.rnd() - 0.5) * art_h * 0.4,
                hx,
                hz,
                alt: 110.0 + self.rnd() * 40.0,
                col,
                born: t,
            });
        }
        if let Some(mut b) = self.balloon {
            let (vx, vy) = scr(b.hx, b.hz);
            b.x += vx * 0.22 * dt;
            b.y += vy * 0.22 * dt;
            if (b.x - cam_x).hypot(b.y - cam_y) > r0 + 140.0 && t - b.born > 20.0 {
                self.balloon = None;
                self.next_balloon = t + 140.0 + self.rnd() * 180.0;
            } else {
                const BCOLS: [usize; 4] = [R_FRED, R_FYEL, R_FBLU, R_FVIO];
                let alt = b.alt + (t * 0.4).sin() * 3.0;
                self.objs.push(SkyObj {
                    kind: SkyKind::Balloon,
                    gx: b.x,
                    gy: b.y - alt,
                    alt,
                    hx: 0.0,
                    hz: 0.0,
                    liv_ramp: BCOLS[b.col],
                    trail: false,
                    nav: false,
                    beam: 0.0,
                    ph: t,
                    count: 1,
                    vform: false,
                });
                self.balloon = Some(b);
            }
        }

        // UFO easter egg
        if self.ufo.is_none() && t > self.next_ufo {
            let a = self.rnd() * TAU;
            self.ufo = Some(Ufo {
                born: t,
                hx0: cam_x + (self.rnd() - 0.5) * art_w * 0.5,
                hy0: cam_y + (self.rnd() - 0.5) * art_h * 0.3,
                ax: a.cos(),
                ay: a.sin(),
            });
        }
        if let Some(u) = self.ufo {
            let a = t - u.born;
            if a > 15.5 {
                self.ufo = None;
                self.next_ufo = t + if night > 0.5 { 140.0 } else { 240.0 } + self.rnd() * 200.0;
            } else {
                let alt = 46.0;
                let (mut x, mut y, mut beam) = (u.hx0, u.hy0, 0.0);
                if a < 2.5 {
                    let e = 1.0 - a / 2.5;
                    let k = e * e * e;
                    x += u.ax * 520.0 * k;
                    y += u.ay * 260.0 * k + 160.0 * k;
                } else if a < 13.5 {
                    x += (a * 1.3).sin() * 3.0;
                    y += (a * 2.1).sin() * 1.5;
                    if a > 4.5 && a < 11.5 {
                        beam = (a - 4.5) / 7.0;
                    }
                } else {
                    let e = a - 13.5;
                    x += -u.ay * 90.0 * e * e;
                    y += 140.0 * e * e;
                }
                self.objs.push(SkyObj {
                    kind: SkyKind::Ufo,
                    gx: x,
                    gy: y - alt,
                    alt,
                    hx: 0.0,
                    hz: 0.0,
                    liv_ramp: R_NEONG,
                    trail: false,
                    nav: true,
                    beam,
                    ph: a,
                    count: 1,
                    vform: false,
                });
            }
        }

        self.objs.sort_by(|a, b| a.alt.total_cmp(&b.alt));
        self.objs.truncate(max_objs);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        // The first pump reads a wide window up to 12 s; the pairs lie past it, in 50 ms slices.
        let chart = pairs_chart(&[15.025, 18.025], &[14.955, 18.095]);
        let mut timeline = Timeline::new();
        let mut now = 0.0f32;
        while now <= 7.0 {
            timeline.pump(now, Some(&chart), 120.0, 0.5, 0.2, 0.2, 0.2, false);
            now += 0.05;
        }
        let kicks = |a: f32, b: f32| {
            timeline
                .events
                .iter()
                .filter(|e| e.kind == EV_KICK && e.t > a && e.t < b)
                .count()
        };
        assert_eq!(kicks(14.9, 15.1), 1);
        assert_eq!(kicks(17.9, 18.2), 1);
    }
}
