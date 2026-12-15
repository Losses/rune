//! Meadow built-in visualizer state.
//!
//! Runs a procedural infinite meadow walk across 9 shifting themes and realms
//! with beat-reactive wind gusts, 18 weather states, time-of-day lighting,
//! meteors, grass/flower rings, and particle emitters packed into `snapshot.state`.

#![allow(dead_code)]

pub mod trees;
pub mod world;

use std::sync::OnceLock;
#[cfg(not(test))]
use std::time::{SystemTime, UNIX_EPOCH};

use crate::chart::{Chart, ChartEvent, ChartEventKind};
use crate::scene::rv::{DeviceTier, UpdateContext};

use self::world::{
    NUM_THEMES, Terrain, Weather, ZONE_HALF, Zones, mulberry, path_x, realm_tod, tod_sample, wmod,
};

// `scene.toml` input indices
const IN_ENERGY: usize = 0;
const IN_LOW: usize = 1;
const IN_MID: usize = 2;
const IN_HIGH: usize = 3;
const IN_IMPACT: usize = 4;
const IN_LOCAL_TIME: usize = 5;

// `scene.toml` param indices
const PM_WORLD: usize = 0;
const PM_TOD: usize = 1;
const PM_WEATHER: usize = 2;
const PM_WALK_SPEED: usize = 3;
const PM_PX_SCALE: usize = 4;

const EV_KICK: u8 = 0;
const EV_SNARE: u8 = 1;
const EV_HAT: u8 = 2;
const EV_ACCENT: u8 = 3;

pub const FOVY_DEG: f32 = 62.0;
pub const NEAR_PLANE: f32 = 0.08;
pub const FAR_PLANE: f32 = 700.0;
pub const MAX_PARTS: usize = 12;
pub const NUM_METEORS: usize = 12;

#[inline]
fn inp(ctx: &UpdateContext, idx: usize) -> f32 {
    ctx.inputs.get(idx).copied().unwrap_or(0.0)
}

#[inline]
fn prm(ctx: &UpdateContext, idx: usize, default: f32) -> f32 {
    ctx.params.get(idx).copied().unwrap_or(default)
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        lerp(a[0], b[0], t),
        lerp(a[1], b[1], t),
        lerp(a[2], b[2], t),
    ]
}

/// Process-lifetime session seed: deterministic in tests, randomized per app launch.
fn session_seed() -> u32 {
    static SEED: OnceLock<u32> = OnceLock::new();
    *SEED.get_or_init(|| {
        #[cfg(test)]
        {
            2025_0614
        }
        #[cfg(not(test))]
        {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0);
            let s = (nanos as u32) ^ ((nanos >> 32) as u32).wrapping_mul(0x9E37_79B9);
            if s == 0 { 2025_0614 } else { s }
        }
    })
}

/// Extract 5 frustum planes (left, right, bottom, top, near) from a column-major
/// view-projection matrix `vp`.
pub fn frustum_planes(vp: &[f32; 16]) -> [[f32; 4]; 5] {
    let raw = [
        // Left: row3 + row0
        [
            vp[3] + vp[0],
            vp[7] + vp[4],
            vp[11] + vp[8],
            vp[15] + vp[12],
        ],
        // Right: row3 - row0
        [
            vp[3] - vp[0],
            vp[7] - vp[4],
            vp[11] - vp[8],
            vp[15] - vp[12],
        ],
        // Bottom: row3 + row1
        [
            vp[3] + vp[1],
            vp[7] + vp[5],
            vp[11] + vp[9],
            vp[15] + vp[13],
        ],
        // Top: row3 - row1
        [
            vp[3] - vp[1],
            vp[7] - vp[5],
            vp[11] - vp[9],
            vp[15] - vp[13],
        ],
        // Near: row3 + row2
        [
            vp[3] + vp[2],
            vp[7] + vp[6],
            vp[11] + vp[10],
            vp[15] + vp[14],
        ],
    ];
    let mut out = [[0.0f32; 4]; 5];
    for (i, p) in raw.iter().enumerate() {
        let len = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
        if len > 1e-12 {
            let inv = 1.0 / len;
            out[i] = [p[0] * inv, p[1] * inv, p[2] * inv, p[3] * inv];
        }
    }
    out
}

/// Returns `true` if sphere `(x, y, z, r)` intersects or lies inside the 5 frustum planes.
#[inline]
pub fn in_planes(planes: &[[f32; 4]; 5], x: f32, y: f32, z: f32, r: f32) -> bool {
    for p in planes {
        if p[0] * x + p[1] * y + p[2] * z + p[3] < -r {
            return false;
        }
    }
    true
}

#[derive(Clone, Copy, Debug)]
pub struct CamState {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub vx: f32,
    pub vy: f32,
    pub vz: f32,
    pub bob_phase: f32,
}

impl CamState {
    pub fn new(terrain: &Terrain) -> Self {
        let z = 0.0;
        let x = path_x(z);
        let y = terrain.height(x, z) + 1.65;
        let dx = path_x(z + 8.0) - x;
        let yaw = dx.atan2(8.0);
        Self {
            x,
            y,
            z,
            yaw,
            pitch: -0.03,
            vx: 0.0,
            vy: 0.0,
            vz: 0.0,
            bob_phase: 0.0,
        }
    }

    pub fn forward(&self) -> [f32; 3] {
        let cp = self.pitch.cos();
        [self.yaw.sin() * cp, self.pitch.sin(), self.yaw.cos() * cp]
    }

    pub fn walk(&mut self, dt: f32, mt: f32, walk_speed: f32, terrain: &Terrain) {
        let speed = 3.2 * walk_speed;
        let old_x = self.x;
        let old_y = self.y;
        let old_z = self.z;

        self.z += speed * dt;
        self.bob_phase += dt * walk_speed * 5.2;

        let target_x = path_x(self.z) + (mt * 0.25).sin() * 0.35;
        let ground_y = terrain.height(target_x, self.z);
        let target_y = ground_y + 1.65 + self.bob_phase.sin().abs() * 0.055;

        let k = (dt * 6.0).clamp(0.0, 1.0);
        self.x = lerp(self.x, target_x, k);
        self.y = lerp(self.y, target_y, k);

        let look_z = self.z + 10.0;
        let look_x = path_x(look_z);
        let look_y = terrain.height(look_x, look_z) + 1.45;
        let dx = look_x - self.x;
        let dz = look_z - self.z;
        let dy = look_y - self.y;
        let horiz = (dx * dx + dz * dz).sqrt().max(1e-4);

        let target_yaw = dx.atan2(dz) + (mt * 0.18).sin() * 0.06;
        let target_pitch = (dy / horiz).atan().clamp(-0.35, 0.35) - 0.02;
        self.yaw = lerp(self.yaw, target_yaw, (dt * 3.5).clamp(0.0, 1.0));
        self.pitch = lerp(self.pitch, target_pitch, (dt * 3.5).clamp(0.0, 1.0));

        if dt > 1e-5 {
            self.vx = (self.x - old_x) / dt;
            self.vy = (self.y - old_y) / dt;
            self.vz = (self.z - old_z) / dt;
        }
    }

    pub fn matrices(&self, aspect: f32) -> ([f32; 16], [f32; 16], [f32; 16]) {
        let f = self.forward();
        let up = [0.0f32, 1.0, 0.0];
        let view = look_at(
            [self.x, self.y, self.z],
            [self.x + f[0], self.y + f[1], self.z + f[2]],
            up,
        );
        let proj = perspective(
            FOVY_DEG.to_radians(),
            aspect.max(0.1),
            NEAR_PLANE,
            FAR_PLANE,
        );
        let vp = mul_mat4(&proj, &view);
        (view, proj, vp)
    }
}

fn norm3(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l > 1e-8 {
        [v[0] / l, v[1] / l, v[2] / l]
    } else {
        [0.0, 0.0, 1.0]
    }
}

fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn look_at(eye: [f32; 3], target: [f32; 3], up: [f32; 3]) -> [f32; 16] {
    let f = norm3([target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]]);
    let s = norm3(cross3(f, up));
    let u = cross3(s, f);
    [
        s[0],
        u[0],
        -f[0],
        0.0,
        s[1],
        u[1],
        -f[1],
        0.0,
        s[2],
        u[2],
        -f[2],
        0.0,
        -dot3(s, eye),
        -dot3(u, eye),
        dot3(f, eye),
        1.0,
    ]
}

fn perspective(fovy_rad: f32, aspect: f32, near: f32, far: f32) -> [f32; 16] {
    let f = 1.0 / (fovy_rad * 0.5).tan();
    let nf = 1.0 / (near - far);
    [
        f / aspect,
        0.0,
        0.0,
        0.0,
        0.0,
        f,
        0.0,
        0.0,
        0.0,
        0.0,
        (far + near) * nf,
        -1.0,
        0.0,
        0.0,
        (2.0 * far * near) * nf,
        0.0,
    ]
}

fn mul_mat4(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    let mut out = [0.0f32; 16];
    for col in 0..4 {
        for row in 0..4 {
            out[col * 4 + row] = a[row] * b[col * 4]
                + a[4 + row] * b[col * 4 + 1]
                + a[8 + row] * b[col * 4 + 2]
                + a[12 + row] * b[col * 4 + 3];
        }
    }
    out
}

#[derive(Clone, Debug)]
struct BeatState {
    kick_env: f32,
    hat_env: f32,
    acc_env: f32,
    flash: f32,
    flash_col: [f32; 3],
    kick_t: f32,
    snare_t: f32,
    acc_t: f32,
    kick_s: f32,
    gust_str: f32,
    gust_dir: [f32; 2],
    wave: [f32; 4],
}

impl BeatState {
    fn new() -> Self {
        Self {
            kick_env: 0.0,
            hat_env: 0.0,
            acc_env: 0.0,
            flash: 0.0,
            flash_col: [1.0, 0.95, 0.85],
            kick_t: -10.0,
            snare_t: -10.0,
            acc_t: -10.0,
            kick_s: 0.0,
            gust_str: 0.0,
            gust_dir: [0.8, 0.6],
            wave: [0.0; 4],
        }
    }

    fn fire(&mut self, t: f32, kind: u8, strength: f32) {
        match kind {
            EV_KICK => {
                self.kick_t = t;
                self.kick_s = strength;
                self.kick_env = self.kick_env.max(strength);
                self.gust_str = (self.gust_str + strength * 0.45).min(1.5);
                self.wave[0] = (self.wave[0] + strength * 0.6).min(2.0);
            }
            EV_SNARE => {
                self.snare_t = t;
                self.wave[1] = (self.wave[1] + strength * 0.5).min(2.0);
            }
            EV_HAT => {
                self.hat_env = self.hat_env.max(strength);
                self.wave[2] = (self.wave[2] + strength * 0.4).min(2.0);
            }
            EV_ACCENT => {
                self.acc_t = t;
                self.acc_env = 1.0;
                self.flash = 0.85;
                self.gust_str = 1.4;
                let ang = t * 1.37;
                self.gust_dir = [ang.cos(), ang.sin()];
                self.wave[3] = 1.0;
            }
            _ => {}
        }
    }

    fn decay(&mut self, dt: f32) {
        self.kick_env *= (-dt * 7.5).exp();
        self.hat_env *= (-dt * 11.0).exp();
        self.acc_env *= (-dt * 3.2).exp();
        self.flash *= (-dt * 9.0).exp();
        self.gust_str *= (-dt * 1.8).exp();
        for w in &mut self.wave {
            *w *= (-dt * 4.0).exp();
        }
    }
}

struct MeadowTimeline {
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

impl MeadowTimeline {
    fn new() -> Self {
        Self {
            events: Vec::with_capacity(128),
            last_chart_t: -100.0,
            last_fire_t: -100.0,
            last_chart_snare_t: -10.0,
            live_next_beat: 0.8,
            live_step: 0,
            last_impact_t: -100.0,
            prev_impact: false,
            scratch: Vec::with_capacity(128),
        }
    }

    fn reset(&mut self, now: f32) {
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

    #[allow(clippy::too_many_arguments)]
    fn pump(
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
                ch.motion_events_in(f64::from(from).next_up(), f64::from(to), &mut self.scratch);
                let eff_bpm = if (45.0..=220.0).contains(&bpm) {
                    bpm
                } else {
                    110.0
                };
                let snare_min_gap = (60.0 / eff_bpm).clamp(0.45, 0.75);
                for ev in &self.scratch {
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
                    self.events.push((ev.time, kind, ev.strength));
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
            if impact && !self.prev_impact && (now - self.last_impact_t) > 1.2 {
                self.push_ordered(now + 0.001, EV_ACCENT, 1.0);
                self.last_impact_t = now;
            }
            self.prev_impact = impact;
        }

        let mut fired = Vec::new();
        let mut keep_from = 0;
        for (i, &(t, kind, strength)) in self.events.iter().enumerate() {
            if t <= now {
                fired.push((t, kind, strength));
                keep_from = i + 1;
            } else {
                break;
            }
        }
        if keep_from > 0 {
            self.events.drain(0..keep_from);
        }
        self.last_fire_t = now;
        fired
    }
}

#[derive(Clone, Copy, Debug)]
struct PartDef {
    pk: [f32; 4],
    pk2: [f32; 4],
    pv: [f32; 4],
    poff: [f32; 3],
    c0: [f32; 3],
    c1: [f32; 3],
    base_count: f32,
}

const PART_DEF: [PartDef; MAX_PARTS] = [
    // 0: Raindrop streak (part.vert/frag kind == 0)
    PartDef {
        pk: [0.0, 24.0, 14.0, 0.30],
        pk2: [2.0, 0.0, -1.0, 0.0],
        pv: [1.5, -14.0, 0.5, 0.0],
        poff: [0.0, 0.0, 0.0],
        c0: [0.68, 0.82, 0.96],
        c1: [0.88, 0.94, 1.00],
        base_count: 220.0,
    },
    // 1: Snowflake (part.vert/frag kind == 1)
    PartDef {
        pk: [1.0, 28.0, 14.0, 0.055],
        pk2: [2.0, 0.0, -1.0, 0.0],
        pv: [0.6, -1.6, 0.3, 0.55],
        poff: [0.0, 0.0, 0.0],
        c0: [0.90, 0.95, 1.00],
        c1: [1.00, 1.00, 1.00],
        base_count: 180.0,
    },
    // 2: Blossom Petal (part.vert/frag kind == 2)
    PartDef {
        pk: [2.0, 28.0, 12.0, 0.065],
        pk2: [2.0, 0.0, -1.0, 0.0],
        pv: [1.1, -0.75, 0.5, 0.70],
        poff: [0.0, 0.0, 0.0],
        c0: [0.98, 0.78, 0.88],
        c1: [1.00, 0.92, 0.96],
        base_count: 90.0,
    },
    // 3: Autumn Leaf (part.vert/frag kind == 3)
    PartDef {
        pk: [3.0, 30.0, 12.0, 0.085],
        pk2: [2.0, 0.0, -1.0, 0.0],
        pv: [1.4, -0.95, 0.6, 0.85],
        poff: [0.0, 0.0, 0.0],
        c0: [0.92, 0.42, 0.14],
        c1: [0.96, 0.72, 0.18],
        base_count: 96.0,
    },
    // 4: Ash Flake (part.vert/frag kind == 4)
    PartDef {
        pk: [4.0, 26.0, 12.0, 0.050],
        pk2: [2.0, 0.0, -1.0, 0.0],
        pv: [0.8, -0.65, 0.4, 0.60],
        poff: [0.0, 0.0, 0.0],
        c0: [0.34, 0.30, 0.32],
        c1: [0.72, 0.36, 0.22],
        base_count: 96.0,
    },
    // 5: Ember (Hell)
    PartDef {
        pk: [5.0, 24.0, 12.0, 0.045],
        pk2: [1.0, 1.0, -1.0, 0.0],
        pv: [0.5, 1.40, 0.3, 0.70],
        poff: [0.0, 0.0, 0.0],
        c0: [1.00, 0.38, 0.08],
        c1: [1.00, 0.78, 0.22],
        base_count: 84.0,
    },
    // 6: Arcane Mote (Otherworld)
    PartDef {
        pk: [6.0, 28.0, 12.0, 0.055],
        pk2: [1.5, 1.0, -1.0, 0.0],
        pv: [0.3, 0.35, 0.25, 0.65],
        poff: [0.0, 0.0, 0.0],
        c0: [0.48, 0.94, 0.96],
        c1: [0.92, 0.76, 1.00],
        base_count: 72.0,
    },
    // 7: Firefly (part.vert/frag kind == 7 blinking)
    PartDef {
        pk: [7.0, 26.0, 8.0, 0.045],
        pk2: [0.5, 1.0, -1.0, 0.0],
        pv: [0.2, 0.15, 0.2, 0.80],
        poff: [0.0, 0.0, 0.0],
        c0: [0.74, 0.98, 0.38],
        c1: [0.98, 0.88, 0.42],
        base_count: 64.0,
    },
    // 8: Butterfly (part.vert/frag kind == 8 animated wings)
    PartDef {
        pk: [8.0, 26.0, 6.0, 0.14],
        pk2: [0.5, 0.0, -1.0, 0.0],
        pv: [0.6, 0.0, 0.4, 0.35],
        poff: [0.0, 0.0, 0.0],
        c0: [0.98, 0.78, 0.24],
        c1: [0.46, 0.76, 0.98],
        base_count: 28.0,
    },
    // 9: Sand Streak (Desert, part.vert/frag kind == 9)
    PartDef {
        pk: [9.0, 24.0, 10.0, 0.28],
        pk2: [1.0, 0.0, -1.0, 0.0],
        pv: [8.5, -0.7, 3.0, 0.20],
        poff: [0.0, 0.0, 0.0],
        c0: [0.88, 0.72, 0.44],
        c1: [0.96, 0.84, 0.58],
        base_count: 110.0,
    },
    // 10: Heaven Sparkle (part.vert/frag kind == 10 cross star)
    PartDef {
        pk: [10.0, 30.0, 14.0, 0.060],
        pk2: [2.0, 1.0, -1.0, 0.0],
        pv: [0.2, 0.25, 0.2, 0.50],
        poff: [0.0, 0.0, 0.0],
        c0: [1.00, 0.96, 0.80],
        c1: [0.84, 0.94, 1.00],
        base_count: 64.0,
    },
    // 11: Shadow / Transition Mote (part.vert/frag kind == 11)
    PartDef {
        pk: [11.0, 26.0, 10.0, 0.055],
        pk2: [1.0, 1.0, -1.0, 0.0],
        pv: [0.2, 0.20, 0.2, 0.55],
        poff: [0.0, 0.0, 0.0],
        c0: [0.32, 0.38, 0.68],
        c1: [0.64, 0.46, 0.88],
        base_count: 54.0,
    },
];

#[derive(Clone, Debug)]
struct PartState {
    weights: [f32; MAX_PARTS],
}

impl PartState {
    fn new() -> Self {
        Self {
            weights: [0.0; MAX_PARTS],
        }
    }

    fn step(&mut self, dt: f32, w: &[f32; NUM_THEMES], wx: &Weather, night: f32, energy: f32) {
        let target = [
            // 0: Raindrop
            wx.rain.clamp(0.0, 1.2),
            // 1: Snowflake
            (w[3] * 0.5 + wx.snow).clamp(0.0, 1.4),
            // 2: Blossom Petal (Spring)
            w[0] * (0.6 + 0.4 * energy) * (1.0 - wx.rain * 0.7),
            // 3: Autumn Leaf
            w[2] * (0.7 + 0.5 * wx.wind),
            // 4: Ash Flake (Hell / Ashfall)
            (w[4] * 0.4 + wx.ash).clamp(0.0, 1.4),
            // 5: Ember (Hell)
            w[4] * (0.7 + 0.6 * energy),
            // 6: Arcane Mote (Otherworld)
            w[5] * (0.7 + 0.5 * energy),
            // 7: Firefly (Spring / Summer / Dark at night)
            (w[0] * 0.7 + w[1] + w[8] * 0.4) * night * (1.0 - wx.rain * 0.8),
            // 8: Butterfly (Spring / Summer daytime clear)
            (w[0] + w[1]) * (1.0 - night * 0.9) * (1.0 - wx.rain) * (1.0 - wx.snow),
            // 9: Sand Streak (Desert / Sandstorm)
            (w[6] * 0.25 + wx.sand).clamp(0.0, 1.4),
            // 10: Heaven Sparkle
            w[7] * (0.7 + 0.5 * energy),
            // 11: Transition Mote
            0.0,
        ];
        let k = (dt * 2.5).clamp(0.0, 1.0);
        for (w, &tgt) in self.weights.iter_mut().zip(target.iter()) {
            *w = lerp(*w, tgt, k);
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Meteor {
    x: f32,
    y: f32,
    z: f32,
    life: f32,
    sx: f32,
    sy: f32,
    sz: f32,
    ex: f32,
    ey: f32,
    ez: f32,
}

impl Default for Meteor {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            life: 0.0,
            sx: 0.0,
            sy: 0.0,
            sz: 0.0,
            ex: 0.0,
            ey: 0.0,
            ez: 0.0,
        }
    }
}

#[derive(Clone, Debug)]
struct FxState {
    wind_t: f32,
    meteors: [Meteor; NUM_METEORS],
    rng: world::Mulberry,
    refresh_seq: f32,
}

impl FxState {
    fn new(seed: u32) -> Self {
        Self {
            wind_t: 0.0,
            meteors: [Meteor::default(); NUM_METEORS],
            rng: mulberry(seed ^ 0xF00D_CAFE),
            refresh_seq: 0.0,
        }
    }

    fn step(
        &mut self,
        dt: f32,
        cam: &CamState,
        wx: &Weather,
        beats: &BeatState,
        star_vis: f32,
        accent_fired: bool,
    ) {
        self.wind_t = (self.wind_t + dt * (0.9 + wx.wind * 2.2 + beats.gust_str * 1.6)) % 10_000.0;

        for m in &mut self.meteors {
            if m.life > 0.0 {
                m.life = (m.life - dt * 1.45).max(0.0);
                let p = 1.0 - m.life;
                m.x = lerp(m.sx, m.ex, p);
                m.y = lerp(m.sy, m.ey, p);
                m.z = lerp(m.sz, m.ez, p);
            } else if star_vis > 0.35
                && (accent_fired || self.rng.next_f32() < dt * 0.45 * star_vis)
            {
                m.life = 1.0;
                m.sx = cam.x + self.rng.range(-140.0, 140.0);
                m.sy = cam.y + self.rng.range(60.0, 140.0);
                m.sz = cam.z + self.rng.range(120.0, 320.0);
                m.ex = m.sx + self.rng.range(-45.0, 45.0);
                m.ey = m.sy - self.rng.range(28.0, 55.0);
                m.ez = m.sz + self.rng.range(-30.0, 30.0);
                m.x = m.sx;
                m.y = m.sy;
                m.z = m.sz;
            }
        }
    }
}

struct MeadowRuntime {
    seed: u32,
    terrain: Terrain,
    zones: Zones,
    wx: Weather,
    cam: CamState,
    beats: BeatState,
    timeline: MeadowTimeline,
    fx: FxState,
    part_st: PartState,
    wall: f32,
    last_world_param: i32,
    last_song_seed: u32,
    last_eval_t: f32,
    last_using_song: bool,
    last_had_chart: bool,
}

#[derive(Default)]
pub struct MeadowState {
    rt: Option<MeadowRuntime>,
}

impl MeadowState {
    /// Step the Meadow state directly for offline QA, benchmarks, and tests.
    #[allow(clippy::too_many_arguments)]
    pub fn step_headless(
        &mut self,
        frame_index: u32,
        dt: f32,
        tier: DeviceTier,
        world_param: i32,
        tod_frac: f32,
        wx_param: i32,
        walk_speed: f32,
        px_scale: f32,
        seed_override: Option<u32>,
    ) -> Vec<f32> {
        use crate::scene::inputs::MusicValues;
        use crate::scene::rv::{FrameInfo, LookInfo, ShotInfo, v2, v4};

        if self.rt.is_none()
            && let Some(seed) = seed_override
        {
            let world_lock = if world_param <= 0 {
                -1
            } else {
                (world_param - 1).clamp(0, (NUM_THEMES - 1) as i32)
            };
            let terrain = Terrain::new(seed);
            let cam = CamState::new(&terrain);
            let mut zones = Zones::new(seed, cam.z);
            zones.set_lock(world_lock, cam.z);
            self.rt = Some(MeadowRuntime {
                seed,
                terrain,
                zones,
                wx: Weather::new(seed),
                cam,
                beats: BeatState::new(),
                timeline: MeadowTimeline::new(),
                fx: FxState::new(seed),
                part_st: PartState::new(),
                wall: 0.0,
                last_world_param: world_param,
                last_song_seed: 42,
                last_eval_t: -1.0,
                last_using_song: false,
                last_had_chart: false,
            });
        }

        let local_time_hours = (tod_frac.rem_euclid(1.0)) * 24.0;
        let inputs = [0.55f32, 0.25, 0.20, 0.15, 0.0, local_time_hours];
        let params = [
            world_param as f32,
            0.0, // Auto TOD -> uses IN_LOCAL_TIME
            wx_param as f32,
            walk_speed,
            px_scale,
        ];
        let music = MusicValues::default();
        let mut post = [0.0f32; 16];
        let mut ctx = UpdateContext {
            frame: FrameInfo {
                time: frame_index as f32 * dt,
                dt,
                index: frame_index,
                first: frame_index == 0,
                resolution: v2(1280.0, 720.0),
                aspect: 1280.0 / 720.0,
                seed: seed_override.unwrap_or(2025_0614),
                accent: v4(0.0, 0.0, 0.0, 0.0),
                covers: 0,
                quality: 1.0,
                tier,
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
            cover_bytes: None,
        };
        self.update(&mut ctx)
    }

    pub fn update(&mut self, ctx: &mut UpdateContext) -> Vec<f32> {
        let dt = ctx.dt().clamp(0.0, 0.1);
        let world_param = prm(ctx, PM_WORLD, 0.0).round() as i32;
        let world_lock = if world_param <= 0 {
            -1
        } else {
            (world_param - 1).clamp(0, (NUM_THEMES - 1) as i32)
        };
        let tod_param = prm(ctx, PM_TOD, 0.0).round() as i32;
        let wx_param = prm(ctx, PM_WEATHER, 0.0).round() as i32;
        let walk_speed = prm(ctx, PM_WALK_SPEED, 1.0).clamp(0.6, 1.6);
        let px_scale = prm(ctx, PM_PX_SCALE, 3.0).round().clamp(2.0, 5.0);

        let rt = self.rt.get_or_insert_with(|| {
            let seed = session_seed();
            let terrain = Terrain::new(seed);
            let cam = CamState::new(&terrain);
            let mut zones = Zones::new(seed, cam.z);
            zones.set_lock(world_lock, cam.z);
            MeadowRuntime {
                seed,
                terrain,
                zones,
                wx: Weather::new(seed),
                cam,
                beats: BeatState::new(),
                timeline: MeadowTimeline::new(),
                fx: FxState::new(seed),
                part_st: PartState::new(),
                wall: 0.0,
                last_world_param: world_param,
                last_song_seed: ctx.frame.song_seed,
                last_eval_t: -1.0,
                last_using_song: ctx.frame.song > 0.0,
                last_had_chart: ctx.chart.is_some(),
            }
        });

        rt.wall += dt;

        // Presentation lead compensates async upload latency by device tier.
        let lead = match ctx.frame.tier {
            DeviceTier::T0 => 0.050,
            DeviceTier::T1 => 0.035,
            DeviceTier::T2 | DeviceTier::T3 => 0.022,
        };
        let using_song = ctx.frame.song > 0.0;
        let eval_t = if using_song {
            ctx.frame.song + lead
        } else {
            rt.wall
        };

        let has_chart = ctx.chart.is_some();
        let song_switched = ctx.frame.song_seed != 0
            && rt.last_song_seed != 0
            && ctx.frame.song_seed != rt.last_song_seed;
        let clock_switched = rt.last_eval_t >= 0.0 && using_song != rt.last_using_song;
        let jumped_back = !clock_switched && rt.last_eval_t >= 0.0 && eval_t < rt.last_eval_t - 0.5;
        let chart_arrived = has_chart && !rt.last_had_chart;
        let initial_song_handoff = clock_switched && ctx.frame.index <= 1 && using_song;
        if ctx.frame.first
            || song_switched
            || jumped_back
            || chart_arrived
            || (clock_switched && !initial_song_handoff)
        {
            rt.timeline.reset(eval_t);
            if ctx.frame.first || song_switched {
                rt.beats = BeatState::new();
            }
        }
        if ctx.frame.song_seed != 0 {
            rt.last_song_seed = ctx.frame.song_seed;
        }
        rt.last_eval_t = eval_t;
        rt.last_using_song = using_song;
        rt.last_had_chart = has_chart;

        if world_param != rt.last_world_param {
            rt.last_world_param = world_param;
            rt.zones.set_lock(world_lock, rt.cam.z);
            rt.fx.refresh_seq += 1.0;
        }

        let energy = inp(ctx, IN_ENERGY);
        let low = inp(ctx, IN_LOW);
        let mid = inp(ctx, IN_MID);
        let high = inp(ctx, IN_HIGH);
        let impact = inp(ctx, IN_IMPACT) > 0.5;

        let fired = rt.timeline.pump(
            eval_t,
            ctx.chart,
            ctx.music.tempo,
            energy,
            low,
            mid,
            high,
            impact,
        );
        let mut accent_fired = false;
        for (ev_t, ev_kind, ev_strength) in fired {
            rt.beats.fire(ev_t, ev_kind, ev_strength);
            if ev_kind == EV_ACCENT {
                accent_fired = true;
            }
        }
        rt.beats.decay(dt);

        rt.cam.walk(dt, eval_t, walk_speed, &rt.terrain);
        rt.zones.step(dt * 1000.0, rt.cam.z);
        let weights = rt.zones.weights_at(rt.cam.z);

        // Determine time-of-day phase `p` in [0.0, 4.0)
        let tod_p = if tod_param > 0 {
            ((tod_param - 1).clamp(0, 3)) as f32
        } else {
            let lt = inp(ctx, IN_LOCAL_TIME);
            if lt >= 0.0 {
                // Map 24h clock: 6am->0 (Morning), 12pm->1 (Day), 18pm->2 (Evening), 0am->3 (Night)
                ((lt - 6.0) / 6.0).rem_euclid(4.0)
            } else {
                // Slow continuous cycle starting in morning/day
                (1.0 + rt.wall * 0.012).rem_euclid(4.0)
            }
        };
        let tod = realm_tod(tod_sample(tod_p), &weights);

        rt.wx
            .step(dt, rt.wall, wx_param, &weights, tod_p, accent_fired);
        rt.fx
            .step(dt, &rt.cam, &rt.wx, &rt.beats, tod.star_vis, accent_fired);
        rt.part_st.step(dt, &weights, &rt.wx, tod.night, energy);

        let cam_f = rt.cam.forward();
        let view_d = match ctx.frame.tier {
            DeviceTier::T0 => 220.0,
            DeviceTier::T1 => 290.0,
            DeviceTier::T2 | DeviceTier::T3 => 360.0,
        };
        let quality = match ctx.frame.tier {
            DeviceTier::T0 => 0.0,
            DeviceTier::T1 => 1.0,
            DeviceTier::T2 | DeviceTier::T3 => 2.0,
        };

        let (se_s, se_c) = tod.sun_elev.sin_cos();
        let (sa_s, sa_c) = tod.sun_azim.sin_cos();
        let sun_dir = norm3([se_c * sa_s, se_s, se_c * sa_c]);
        let sun_pos = [sun_dir[0] * 400.0, sun_dir[1] * 400.0, sun_dir[2] * 400.0];
        let moon_pos = [-sun_pos[0], -sun_pos[1], -sun_pos[2]];
        let sun_vis = (tod.sun_elev * 4.0 + 0.4).clamp(0.0, 1.0) * (1.0 - rt.wx.cloud() * 0.65);
        let shadow_strength = (0.35 + 0.65 * sun_vis) * (1.0 - tod.night * 0.6);

        let mut theme_fog = [0.0f32; 3];
        let mut theme_fog_d = 0.0f32;
        for (i, &w) in weights.iter().enumerate() {
            if w > 1e-6 {
                let th = &world::THEMES[i];
                theme_fog[0] += th.fog[0] * w;
                theme_fog[1] += th.fog[1] * w;
                theme_fog[2] += th.fog[2] * w;
                theme_fog_d += th.fog_dens * w;
            }
        }
        let fog_col = lerp3(tod.fog_col, theme_fog, 0.45);
        let fog_dens = theme_fog_d + rt.wx.fog * 0.012;
        let mist = (rt.wx.fog * 0.7 + rt.wx.rain * 0.2).clamp(0.0, 1.0);

        let zview = rt.zones.shader_view(rt.cam.z);
        let th_buf = rt.zones.zone_pack(rt.cam.z);

        let horiz = (cam_f[0] * cam_f[0] + cam_f[2] * cam_f[2]).sqrt().max(1e-4);
        let fwx = cam_f[0] / horiz;
        let fwz = cam_f[2] / horiz;

        let since_k = (eval_t - rt.beats.kick_t).max(0.0);
        let since_g = (eval_t - rt.beats.snare_t).max(0.0);
        let since_a = (eval_t - rt.beats.acc_t).max(0.0);

        let bolt = rt.wx.bolt();
        let has_rays = if sun_vis > 0.25 && rt.wx.cloud() < 0.75 {
            1.0
        } else {
            0.0
        };
        let cloud_col = lerp3([0.96, 0.97, 1.00], tod.hor_col, 0.45);

        let mut out = Vec::with_capacity(1250);
        // [0..2]: seed
        out.push((rt.seed & 0xFFFF) as f32);
        out.push(((rt.seed >> 16) & 0xFFFF) as f32);
        // [2]: px_scale
        out.push(px_scale);
        // [3..6]: cam.{x, y, z}
        out.extend_from_slice(&[rt.cam.x, rt.cam.y, rt.cam.z]);
        // [6..8]: cam.{yaw, pitch}
        out.extend_from_slice(&[rt.cam.yaw, rt.cam.pitch]);
        // [8..11]: cam_f
        out.extend_from_slice(&cam_f);
        // [11..14]: cam_vel
        out.extend_from_slice(&[rt.cam.vx, rt.cam.vy, rt.cam.vz]);
        // [14..16]: cam_mod
        out.extend_from_slice(&[rt.cam.x, wmod(rt.cam.z)]);
        // [16..18]: fw
        out.extend_from_slice(&[fwx, fwz]);
        // [18]: view_d
        out.push(view_d);
        // [19]: shadow_strength
        out.push(shadow_strength);
        // [20]: u_time
        out.push(rt.wall % 7200.0);
        // [21]: u_wind_t
        out.push(rt.fx.wind_t);
        // [22..25]: u_sun_dir
        out.extend_from_slice(&sun_dir);
        // [25..28]: u_sun_col (linear)
        let sun_col_lin = world::srgb_to_lin3(tod.sun_col);
        out.extend_from_slice(&sun_col_lin);
        // [28..31]: u_amb_sky (linear)
        out.extend_from_slice(&world::srgb_to_lin3(tod.amb_sky));
        // [31..34]: u_amb_gnd (linear)
        out.extend_from_slice(&world::srgb_to_lin3(tod.amb_gnd));
        // [34..37]: u_fog_col (linear)
        out.extend_from_slice(&world::srgb_to_lin3(fog_col));
        // [37..41]: u_fog
        out.extend_from_slice(&[fog_dens, mist, view_d, sun_vis]);
        // [41..45]: u_wx (x=wet, y=snow, z=rain, w=cloud)
        out.extend_from_slice(&[rt.wx.wet, rt.wx.snow, rt.wx.rain, rt.wx.cloud()]);
        // [45..49]: u_wx2
        out.extend_from_slice(&[rt.wx.fog, rt.wx.fog_off[0], rt.wx.fog_off[1], 0.0]);
        // [49..53]: u_beat
        out.extend_from_slice(&[
            rt.beats.kick_env,
            rt.beats.hat_env,
            rt.beats.acc_env,
            rt.beats.flash,
        ]);
        // [53..57]: u_beat_t
        out.extend_from_slice(&[since_k, since_g, since_a, rt.beats.kick_s]);
        // [57..61]: u_gust
        out.extend_from_slice(&[
            rt.beats.gust_dir[0],
            rt.beats.gust_dir[1],
            rt.beats.gust_str,
            rt.wx.wind,
        ]);
        // [61..65]: u_wave
        out.extend_from_slice(&rt.beats.wave);
        // [65]: u_night
        out.push(tod.night);
        // [66..70]: u_zone
        out.extend_from_slice(&[zview.b1, zview.b2, ZONE_HALF, 0.0]);
        // [70..74]: u_trans
        out.extend_from_slice(&[
            zview.front_r,
            zview.trans_active,
            zview.trans_x,
            zview.trans_z,
        ]);
        // [74..78]: u_trans_c
        out.extend_from_slice(&zview.trans_c);
        // [78]: u_trans_g
        out.push(zview.trans_g);
        // [79..82]: u_zen (linear)
        out.extend_from_slice(&world::srgb_to_lin3(tod.zen_col));
        // [82..85]: u_hor (linear)
        out.extend_from_slice(&world::srgb_to_lin3(tod.hor_col));
        // [85..88]: u_sun_pos
        out.extend_from_slice(&sun_pos);
        // [88..91]: u_moon_pos
        out.extend_from_slice(&moon_pos);
        // [91..95]: u_sky2
        out.extend_from_slice(&[tod.star_vis, sun_vis, tod_p, 0.0]);
        // [95..99]: u_realm (x=Otherworld planet, y=Hell horizon glow, z=Aurora, w=Dark)
        let aurora =
            (weights[3] * tod.night + weights[5] * 0.70 + weights[7] * 0.25).clamp(0.0, 1.0);
        out.extend_from_slice(&[weights[5], weights[4], aurora, weights[8]]);
        // [99..103]: u_bolt
        out.extend_from_slice(&bolt);
        // [103..107]: u_sky_wx
        out.extend_from_slice(&[rt.wx.cloud(), rt.wx.rain, rt.wx.snow, rt.wx.fog]);
        // [107..111]: u_sky_wx2 (x=rain shafts/virga, y=storm cloud layer, z=wind, w=0)
        let virga = (rt.wx.rain * 0.8 + rt.wx.snow * 0.35).clamp(0.0, 1.0);
        let storm_deck = ((rt.wx.cloud() - 0.45).max(0.0) * 1.5).clamp(0.0, 1.0);
        out.extend_from_slice(&[virga, storm_deck, rt.wx.wind, 0.0]);
        // [111..115]: u_bow
        out.extend_from_slice(&[rt.wx.rainbow, 0.45, 0.12, sun_vis]);
        // [115..118]: u_cloud_col (linear)
        out.extend_from_slice(&world::srgb_to_lin3(cloud_col));
        // [118..122]: flash_col + flash
        out.extend_from_slice(&[
            rt.beats.flash_col[0],
            rt.beats.flash_col[1],
            rt.beats.flash_col[2],
            rt.beats.flash,
        ]);
        // [122..130]: rays
        out.extend_from_slice(&[
            has_rays,
            0.5 + sun_dir[0] * 0.35,
            0.5 + sun_dir[1] * 0.35,
            sun_vis * 0.25,
            8.0,
            sun_col_lin[0],
            sun_col_lin[1],
            sun_col_lin[2],
        ]);
        // [130..250]: meteors (12*4 uMet + 12*3 uMetS + 12*3 uMetE)
        for m in &rt.fx.meteors {
            out.extend_from_slice(&[m.x, m.y, m.z, m.life]);
        }
        for m in &rt.fx.meteors {
            out.extend_from_slice(&[m.sx, m.sy, m.sz]);
        }
        for m in &rt.fx.meteors {
            out.extend_from_slice(&[m.ex, m.ey, m.ez]);
        }
        // [250..274]: grass_rings (3 * 8)
        let cx = rt.cam.x.floor();
        let cz = rt.cam.z.floor();
        let grass_den = weights
            .iter()
            .enumerate()
            .map(|(i, &w)| world::THEMES[i].grass_den * w)
            .sum::<f32>();
        let rings = [
            [cx, cz, 0.0, 18.0, 0.0, 0.25, grass_den, grass_den * 0.85],
            [
                cx,
                cz,
                16.0,
                44.0,
                0.25,
                0.60,
                grass_den * 0.75,
                grass_den * 0.55,
            ],
            [
                cx,
                cz,
                40.0,
                88.0,
                0.60,
                1.00,
                grass_den * 0.45,
                grass_den * 0.25,
            ],
        ];
        for ring in &rings {
            out.extend_from_slice(ring);
        }
        // [274]: g_r
        out.push(88.0);
        // [275..284]: flowers
        let flower_den = weights
            .iter()
            .enumerate()
            .map(|(i, &w)| world::THEMES[i].flower_den * w)
            .sum::<f32>();
        out.extend_from_slice(&[
            cx,
            cz,
            (rt.cam.x * 2.0).floor() * 0.5,
            (rt.cam.z * 2.0).floor() * 0.5,
            42.0,
            6.0,
            flower_den,
            flower_den * 1.15,
            1.25,
        ]);
        // [284..290]: meta
        out.extend_from_slice(&[
            (world_lock + 1) as f32,
            zview.trans_active,
            rt.fx.refresh_seq,
            quality,
            rt.zones.lock as f32,
            0.0,
        ]);
        // [290..962]: th_buf (168 * 4 = 672)
        for v in &th_buf {
            out.extend_from_slice(v);
        }
        // [962]: part_count (<= 12)
        let active_parts: Vec<(usize, f32)> = rt
            .part_st
            .weights
            .iter()
            .enumerate()
            .filter_map(|(i, &w)| {
                let c = (PART_DEF[i].base_count * w).round();
                if c >= 1.0 { Some((i, c)) } else { None }
            })
            .take(MAX_PARTS)
            .collect();
        out.push(active_parts.len() as f32);
        // [963..963 + part_count * 23]
        for (pi, count) in active_parts {
            let d = &PART_DEF[pi];
            let box_xz = d.pk[1].max(1.0);
            let box_y = d.pk[2].max(1.0);
            let poff = [
                (d.poff[0] + d.pv[0] * rt.wall).rem_euclid(box_xz),
                (d.poff[1] + d.pv[1] * rt.wall).rem_euclid(box_y),
                (d.poff[2] + d.pv[2] * rt.wall).rem_euclid(box_xz),
            ];
            out.extend_from_slice(&d.pk);
            out.extend_from_slice(&d.pk2);
            out.extend_from_slice(&d.pv);
            out.extend_from_slice(&poff);
            out.extend_from_slice(&world::srgb_to_lin3(d.c0));
            out.extend_from_slice(&world::srgb_to_lin3(d.c1));
            out.push(pi as f32);
            out.push(count);
        }

        debug_assert!(out.len() <= 1250);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::world::PACK_VEC4S;
    use super::*;
    use crate::scene::inputs::MusicValues;
    use crate::scene::rv::{FrameInfo, LookInfo, ShotInfo, v2, v4};

    fn make_ctx<'a>(
        idx: u32,
        dt: f32,
        params: &'a [f32],
        inputs: &'a [f32],
        music: &'a MusicValues,
        post: &'a mut [f32],
    ) -> UpdateContext<'a> {
        UpdateContext {
            frame: FrameInfo {
                time: idx as f32 * dt,
                dt,
                index: idx,
                first: idx == 0,
                resolution: v2(1280.0, 720.0),
                aspect: 1280.0 / 720.0,
                seed: idx + 1,
                accent: v4(0.0, 0.0, 0.0, 0.0),
                covers: 0,
                quality: 1.0,
                tier: DeviceTier::T3,
                song: idx as f32 * dt,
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
        }
    }

    #[test]
    fn terrain_and_water_deterministic() {
        let t1 = Terrain::new(12345);
        let t2 = Terrain::new(12345);
        assert_eq!(t1.noise, t2.noise);
        for i in 0..32 {
            let x = (i as f32 - 16.0) * 7.3;
            let z = i as f32 * 131.7;
            assert_eq!(t1.height(x, z), t2.height(x, z));
            assert_eq!(t1.water_rn(x, z), t2.water_rn(x, z));
            assert_eq!(t1.stream_level(z), t2.stream_level(z));
            assert_eq!(t1.grove(x, z), t2.grove(x, z));
        }
    }

    #[test]
    fn zones_weights_sum_to_one_and_pack_valid() {
        let mut zones = Zones::new(98765, 0.0);
        for step in 0..20 {
            let z = step as f32 * 23.5;
            zones.step(16.0, z);
            let w = zones.weights_at(z);
            let sum: f32 = w.iter().sum();
            assert!((sum - 1.0).abs() < 1e-4, "weights sum {sum} at z={z}");
            assert!(w.iter().all(|v| v.is_finite() && *v >= 0.0));
            let pack = zones.zone_pack(z);
            assert_eq!(pack.len(), PACK_VEC4S);
            for v in &pack {
                assert!(v.iter().all(|f| f.is_finite()));
            }
        }
        zones.set_lock(4, 100.0);
        let w_locked = zones.weights_at(100.0);
        let sum_locked: f32 = w_locked.iter().sum();
        assert!((sum_locked - 1.0).abs() < 1e-4);
    }

    #[test]
    fn frustum_planes_never_cull_visible_points() {
        let terrain = Terrain::new(777);
        let mut cam = CamState::new(&terrain);
        for yi in 0..8 {
            for pi in 0..5 {
                cam.yaw = (yi as f32 - 3.5) * 0.7;
                cam.pitch = (pi as f32 - 2.0) * 0.25;
                let (_, _, vp) = cam.matrices(16.0 / 9.0);
                let planes = frustum_planes(&vp);

                // Generate points in NDC [-0.95, 0.95]^3 and invert into world space via view-proj
                let f = cam.forward();
                let right = norm3(cross3(f, [0.0, 1.0, 0.0]));
                let up = cross3(right, f);
                let half_h = (FOVY_DEG.to_radians() * 0.5).tan();
                let half_w = half_h * (16.0 / 9.0);

                for &dist in &[1.0f32, 12.0, 80.0, 300.0] {
                    for &nx in &[-0.9f32, 0.0, 0.9] {
                        for &ny in &[-0.9f32, 0.0, 0.9] {
                            let wx = cam.x
                                + f[0] * dist
                                + right[0] * (nx * half_w * dist)
                                + up[0] * (ny * half_h * dist);
                            let wy = cam.y
                                + f[1] * dist
                                + right[1] * (nx * half_w * dist)
                                + up[1] * (ny * half_h * dist);
                            let wz = cam.z
                                + f[2] * dist
                                + right[2] * (nx * half_w * dist)
                                + up[2] * (ny * half_h * dist);
                            assert!(
                                in_planes(&planes, wx, wy, wz, 0.0),
                                "visible point culled at yaw={} pitch={} dist={} nx={} ny={}",
                                cam.yaw,
                                cam.pitch,
                                dist,
                                nx,
                                ny
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn state_reentry_idempotent() {
        let params = [0.0, 0.0, 0.0, 1.0, 3.0];
        let inputs = [0.5, 0.4, 0.3, 0.2, 0.0, 12.0];
        let music = MusicValues {
            tempo: 120.0,
            ..Default::default()
        };

        let mut s1 = MeadowState::default();
        let mut s2 = MeadowState::default();
        let mut post1 = vec![0.0f32; 32];
        let mut post2 = vec![0.0f32; 32];

        let mut out1 = Vec::new();
        let mut out2 = Vec::new();
        for i in 0..10u32 {
            let mut ctx1 = make_ctx(i, 1.0 / 60.0, &params, &inputs, &music, &mut post1);
            let mut ctx2 = make_ctx(i, 1.0 / 60.0, &params, &inputs, &music, &mut post2);
            out1 = s1.update(&mut ctx1);
            out2 = s2.update(&mut ctx2);
        }
        assert!(out1.len() <= 1250);
        assert!(out1.len() >= 963);
        assert_eq!(out1, out2);
    }
}
