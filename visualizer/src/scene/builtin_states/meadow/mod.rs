//! Verbatim 1:1 Rust port of `app.js` (L5272-5996) for the Meadow visualizer scene.
//!
//! Runs the procedural endless meadow walk across 9 shifting themes and realms
//! with beat-reactive wind gusts, 18 weather states, time-of-day lighting,
//! meteors, aurora, flower wave, rainbow, lightning bolts, zone transition front,
//! god rays, grass/flower rings, and all 12 particle emitters packed into `snapshot.state`.

#![allow(dead_code)]

pub mod trees;
pub mod world;

use std::f32::consts::{FRAC_PI_2, PI};
use std::sync::{LazyLock, OnceLock};
#[cfg(not(test))]
use std::time::{SystemTime, UNIX_EPOCH};

use crate::chart::{Chart, ChartEvent, ChartEventKind};
use crate::scene::builtin_states::endless_subway::sim::{NEAR_LOW, beat_is_no_kick};
use crate::scene::builtin_states::{BUILD_LEAN, build_at};
use crate::scene::rv::{DeviceTier, UpdateContext};

use self::world::{
    BoltKind, Mulberry, NSLOT, NUM_THEMES, TAU, THEME_PACK, THEMES, Terrain, TodState, Weather,
    WeatherKind, WeatherMode, ZONE_FADE_MS, ZONE_HALF, Zones, hex, mulberry, path_x, realm_tod,
    smooth, tod_sample, wmod, zone_pack,
};

// `scene.toml` input indices
const IN_ENERGY: usize = 0;
const IN_LOW: usize = 1;
const IN_MID: usize = 2;
const IN_HIGH: usize = 3;
const IN_IMPACT: usize = 4;
const IN_LOCAL_TIME: usize = 5;
const IN_BUILD: usize = 6;

// `scene.toml` param indices
const PM_WORLD: usize = 0;
const PM_TOD: usize = 1;
const PM_WEATHER: usize = 2;
const PM_WALK_SPEED: usize = 3;
const PM_PX_SCALE: usize = 4;

/// The eye height above the ground, in metres (the upstream Meadow's own).
const EYE: f32 = 1.45;

const EV_KICK: u8 = 0;
const EV_SNARE: u8 = 1;
const EV_HAT: u8 = 2;
const EV_ACCENT: u8 = 3;

pub const FOVY_DEG: f32 = 62.0;
pub const FOVY_RAD: f32 = FOVY_DEG * PI / 180.0;
pub const NEAR_PLANE: f32 = 0.08;
pub const FAR_PLANE: f32 = 700.0;
pub const MAX_PARTS: usize = 12;
pub const NUM_METEORS: usize = 12;

const TRANS_DELAY: f32 = 1.0;
const TRANS_FAR: f32 = 2.5;
const TRANS_NEAR_R: f32 = 70.0;
const TRANS_END_R: f32 = -65.0;

#[inline]
fn inp(ctx: &UpdateContext, idx: usize) -> f32 {
    ctx.inputs.get(idx).copied().unwrap_or(0.0)
}

#[inline]
fn prm(ctx: &UpdateContext, idx: usize, default: f32) -> f32 {
    ctx.params.get(idx).copied().unwrap_or(default)
}

#[inline]
fn l3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

#[inline]
fn s3(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

#[inline]
fn m3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] * b[0], a[1] * b[1], a[2] * b[2]]
}

#[inline]
fn grey(c: [f32; 3], k: f32) -> [f32; 3] {
    let l = (c[0] + c[1] + c[2]) / 3.0;
    l3(c, [l, l, l], k)
}

#[inline]
fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
fn norm3(a: [f32; 3]) -> [f32; 3] {
    let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    let l = if l == 0.0 { 1.0 } else { l };
    [a[0] / l, a[1] / l, a[2] / l]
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
        [
            vp[3] + vp[0],
            vp[7] + vp[4],
            vp[11] + vp[8],
            vp[15] + vp[12],
        ],
        [
            vp[3] - vp[0],
            vp[7] - vp[4],
            vp[11] - vp[8],
            vp[15] - vp[12],
        ],
        [
            vp[3] + vp[1],
            vp[7] + vp[5],
            vp[11] + vp[9],
            vp[15] + vp[13],
        ],
        [
            vp[3] - vp[1],
            vp[7] - vp[5],
            vp[11] - vp[9],
            vp[15] - vp[13],
        ],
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
struct ThemeLin {
    sky: [f32; 3],
    sky_mix: f32,
    fog: [f32; 3],
    fog_add: f32,
    amb: [f32; 3],
    amb_mix: f32,
    emis: [f32; 3],
    blossom: [f32; 3],
    broad_d: [f32; 3],
    broad_l: [f32; 3],
    f_a: [f32; 3],
    f_b: [f32; 3],
}

static THEME_LIN: LazyLock<[ThemeLin; NUM_THEMES]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let t = &THEMES[i];
        ThemeLin {
            sky: hex(t.sky.0),
            sky_mix: t.sky.1,
            fog: hex(t.fog.0),
            fog_add: t.fog.1,
            amb: hex(t.amb.0),
            amb_mix: t.amb.1,
            emis: hex(t.emis.0),
            blossom: hex(t.blossom.1),
            broad_d: hex(t.broad.0),
            broad_l: hex(t.broad.1),
            f_a: hex(t.flower_a),
            f_b: hex(t.flower_b),
        }
    })
});

#[derive(Clone, Copy)]
enum ThemeColorKey {
    Blossom,
    BroadD,
    BroadL,
    Emis,
    FA,
    FB,
}

fn theme_mix(theme_w: &[f32; NUM_THEMES], key: ThemeColorKey) -> [f32; 3] {
    let mut out = [0.0f32; 3];
    for (i, &w) in theme_w.iter().enumerate() {
        let t = &THEME_LIN[i];
        let c = match key {
            ThemeColorKey::Blossom => t.blossom,
            ThemeColorKey::BroadD => t.broad_d,
            ThemeColorKey::BroadL => t.broad_l,
            ThemeColorKey::Emis => t.emis,
            ThemeColorKey::FA => t.f_a,
            ThemeColorKey::FB => t.f_b,
        };
        out[0] += c[0] * w;
        out[1] += c[1] * w;
        out[2] += c[2] * w;
    }
    out
}

fn theme_scalar_sky_mix(theme_w: &[f32; NUM_THEMES]) -> f32 {
    let mut s = 0.0f32;
    for (i, &w) in theme_w.iter().enumerate() {
        s += THEME_LIN[i].sky_mix * w;
    }
    s
}

fn theme_scalar_fog_add(theme_w: &[f32; NUM_THEMES]) -> f32 {
    let mut s = 0.0f32;
    for (i, &w) in theme_w.iter().enumerate() {
        s += THEME_LIN[i].fog_add * w;
    }
    s
}

#[derive(Clone, Copy, Debug)]
pub struct CamMatrices {
    pub vp: [f32; 16],
    pub r: [f32; 3],
    pub u: [f32; 3],
    pub tan: [f32; 2],
}

pub fn matrices(f: [f32; 3], aspect: f32) -> CamMatrices {
    let u0 = [0.0f32, 1.0, 0.0];
    let rr = norm3(cross3(f, u0));
    let u = cross3(rr, f);
    let aspect = aspect.max(0.1);
    let half_tan = (FOVY_RAD * 0.5).tan();
    let fl = 1.0 / half_tan;
    let n = NEAR_PLANE;
    let fr = FAR_PLANE;
    let vm = [
        rr[0], u[0], -f[0], 0.0, rr[1], u[1], -f[1], 0.0, rr[2], u[2], -f[2], 0.0, 0.0, 0.0, 0.0,
        1.0,
    ];
    let pm = [
        fl / aspect,
        0.0,
        0.0,
        0.0,
        0.0,
        fl,
        0.0,
        0.0,
        0.0,
        0.0,
        (fr + n) / (n - fr),
        -1.0,
        0.0,
        0.0,
        2.0 * fr * n / (n - fr),
        0.0,
    ];
    let mut m = [0.0f32; 16];
    for c in 0..4 {
        for r in 0..4 {
            let mut s = 0.0f32;
            for k in 0..4 {
                s += pm[k * 4 + r] * vm[c * 4 + k];
            }
            m[c * 4 + r] = s;
        }
    }
    CamMatrices {
        vp: m,
        r: rr,
        u,
        tan: [half_tan * aspect, half_tan],
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CamState {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub init: bool,
    pub bob: f32,
    pub gy: f32,
    pub look_yaw: f32,
    pub look_pitch: f32,
    pub look_t: f32,
    pub drag: bool,
    pub vel: [f32; 3],
}

impl CamState {
    pub fn new() -> Self {
        Self {
            x: 0.0,
            y: 2.0,
            z: 0.0,
            yaw: 0.0,
            pitch: -0.04,
            init: false,
            bob: 0.0,
            gy: 0.0,
            look_yaw: 0.0,
            look_pitch: 0.0,
            look_t: -99.0,
            drag: false,
            vel: [0.0; 3],
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn walk(
        &mut self,
        dt: f32,
        mt: f32,
        wall: f32,
        walk_speed: f32,
        bpm: f32,
        attract: bool,
        kick_env: f32,
        terrain: &Terrain,
    ) -> ([f32; 3], f32, f32) {
        let mut v = 1.3 * walk_speed * (bpm / 100.0).clamp(0.75, 1.5);
        if attract {
            v = 1.1 * walk_speed;
        }
        v *= 1.0 + 0.25 * kick_env;
        self.z += v * dt;
        let wz = wmod(self.z);
        let px = path_x(wz);
        let ax = path_x(wmod(self.z + 10.0));
        if !self.init {
            self.x = px;
            self.gy = terrain.height(px, self.z);
            self.init = true;
            self.yaw = (ax - px).atan2(10.0);
        }
        let vx = if dt > 0.0 { (px - self.x) / dt } else { 0.0 };
        self.vel = [if vx.abs() < 20.0 { vx } else { 0.0 }, 0.0, v];
        self.x = px;
        let gy = terrain.height(self.x, self.z);
        self.gy += (gy - self.gy) * (1.0 - (-dt * 5.0).exp());
        self.bob += v * dt / 0.75 * PI;
        let yaw_t = (ax - px).atan2(10.0);
        let mut dy = yaw_t - self.yaw;
        dy = dy.sin().atan2(dy.cos());
        self.yaw += dy * (1.0 - (-dt * 2.5).exp());
        if !self.drag && wall - self.look_t > 2.5 {
            let k = 1.0 - (-dt * 1.2).exp();
            self.look_yaw -= self.look_yaw * k;
            self.look_pitch -= self.look_pitch * k;
        }
        self.y = self.gy + EYE + self.bob.sin() * 0.025 * v.min(1.0);
        let yaw = self.yaw + self.look_yaw;
        let pitch = (self.pitch + self.look_pitch + self.bob.cos().abs() * 0.004).clamp(-1.2, 1.2);
        let _ = mt;
        let f = [
            pitch.cos() * yaw.sin(),
            pitch.sin(),
            pitch.cos() * yaw.cos(),
        ];
        (f, yaw, pitch)
    }
}

impl Default for CamState {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug)]
struct BeatState {
    sn_t: f32,
    sn_s: f32,
    hat_t: f32,
    hat_s: f32,
    acc_t: f32,
    kick_t: f32,
    kick_s: f32,
    kick_iv: Vec<f32>,
    gust: [f32; 2],
    g_t: f32,
    g_s: f32,
}

impl BeatState {
    fn new() -> Self {
        Self {
            sn_t: -99.0,
            sn_s: 0.0,
            hat_t: -99.0,
            hat_s: 0.0,
            acc_t: -99.0,
            kick_t: -99.0,
            kick_s: 0.0,
            kick_iv: Vec::with_capacity(12),
            gust: [1.0, 0.0],
            g_t: -99.0,
            g_s: 0.0,
        }
    }

    fn bpm_now(&self, fallback_bpm: f32) -> f32 {
        if self.kick_iv.len() >= 3 {
            let avg = self.kick_iv.iter().sum::<f32>() / self.kick_iv.len() as f32;
            if avg > 0.25 {
                return (60.0 / avg).clamp(50.0, 200.0);
            }
        }
        if (45.0..=220.0).contains(&fallback_bpm) {
            fallback_bpm
        } else {
            100.0
        }
    }

    fn fire(
        &mut self,
        kind: u8,
        t: f32,
        s: f32,
        wall: f32,
        cam_yaw: f32,
        rng: &mut Mulberry,
    ) -> bool {
        match kind {
            EV_KICK => {
                if self.kick_t > -9.0 && t - self.kick_t > 0.25 && t - self.kick_t < 2.0 {
                    self.kick_iv.push(t - self.kick_t);
                    if self.kick_iv.len() > 12 {
                        self.kick_iv.remove(0);
                    }
                }
                self.kick_t = t;
                self.kick_s = s;
                false
            }
            EV_SNARE => {
                self.sn_t = t;
                self.sn_s = s;
                if wall - self.g_t < 3.6 {
                    return false;
                }
                self.g_t = wall;
                self.g_s = s;
                let side = if rng.next_f32() < 0.5 { 1.0 } else { -1.0 };
                let a = cam_yaw + side * (FRAC_PI_2 + (rng.next_f32() - 0.5) * 1.0);
                self.gust = [a.sin(), a.cos()];
                false
            }
            EV_HAT => {
                self.hat_t = t;
                self.hat_s = s;
                false
            }
            EV_ACCENT => {
                self.acc_t = t;
                true
            }
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct WindState {
    s: f32,
    t: f32,
}

impl WindState {
    fn new() -> Self {
        Self { s: 1.0, t: 0.0 }
    }
}

const MET_COLS: [[f32; 3]; 5] = [
    [0.75, 0.88, 1.0],
    [0.75, 0.88, 1.0],
    [1.0, 1.0, 0.95],
    [0.55, 1.0, 0.6],
    [1.0, 0.65, 0.35],
];

#[derive(Clone, Copy, Debug)]
struct Meteor {
    t0: f32,
    dur: f32,
    s: [f32; 3],
    e: [f32; 3],
    col: [f32; 3],
}

#[derive(Clone, Copy, Debug)]
struct Shower {
    until: f32,
    next: f32,
    az: f32,
    el: f32,
}

#[derive(Clone, Debug)]
struct FxState {
    last: f32,
    met: Vec<Meteor>,
    met_t: f32,
    shower: Option<Shower>,
    aurora: f32,
    aurora_until: f32,
    wave_t: f32,
    cloud_off: [f32; 2],
    scud_off: [f32; 2],
    fog_off: [f32; 2],
    refresh_seq: f32,
}

impl FxState {
    fn new() -> Self {
        Self {
            last: -999.0,
            met: Vec::with_capacity(NUM_METEORS),
            met_t: -99.0,
            shower: None,
            aurora: 0.0,
            aurora_until: -1.0,
            wave_t: -99.0,
            cloud_off: [0.0, 0.0],
            scud_off: [0.0, 0.0],
            fog_off: [0.0, 0.0],
            refresh_seq: 0.0,
        }
    }

    fn start_meteors(&mut self, wall: f32, cam_yaw: f32, rng: &mut Mulberry) {
        self.met.clear();
        self.shower = Some(Shower {
            until: wall + 28.0 + rng.next_f32() * 8.0,
            next: wall,
            az: cam_yaw + (rng.next_f32() - 0.5) * 1.2,
            el: 0.65 + rng.next_f32() * 0.3,
        });
        self.met_t = wall;
    }

    fn spawn_meteor(&mut self, wall: f32, rng: &mut Mulberry) {
        let Some(sh) = self.shower else {
            return;
        };
        let dir = |a: f32, e: f32| -> [f32; 3] { [e.cos() * a.sin(), e.sin(), e.cos() * a.cos()] };
        for _ in 0..6 {
            let b = rng.next_f32() * TAU;
            let d0 = 0.12 + rng.next_f32() * 0.6;
            let len = 0.18 + rng.next_f32() * 0.32;
            let ce = sh.el.cos().max(0.3);
            let a1 = sh.az + b.sin() * d0 / ce;
            let e1 = sh.el + b.cos() * d0;
            let a2 = sh.az + b.sin() * (d0 + len) / ce;
            let e2 = sh.el + b.cos() * (d0 + len);
            if e1 > 1.45 || e2 < 0.1 || e1 < 0.12 {
                continue;
            }
            let big = rng.next_f32() < 0.08;
            let dur = if big {
                1.8 + rng.next_f32() * 0.6
            } else {
                0.6 + rng.next_f32() * 0.8
            };
            let ci =
                ((rng.next_f32() * MET_COLS.len() as f32).floor() as usize).min(MET_COLS.len() - 1);
            self.met.push(Meteor {
                t0: wall,
                dur,
                s: dir(a1, e1),
                e: dir(a2, e2),
                col: MET_COLS[ci],
            });
            return;
        }
    }

    fn start_aurora(&mut self, wall: f32) {
        self.aurora_until = wall + 45.0;
    }

    fn start_wave(&mut self, wall: f32) {
        self.wave_t = wall;
    }

    fn trigger_event(
        &mut self,
        kind: EventKind,
        wall: f32,
        cam_yaw: f32,
        wx: &mut Weather,
        rng: &mut Mulberry,
    ) {
        self.last = wall;
        match kind {
            EventKind::Meteor => self.start_meteors(wall, cam_yaw, rng),
            EventKind::Aurora => self.start_aurora(wall),
            EventKind::Wave => self.start_wave(wall),
            EventKind::Bolt => wx.bolt(wall, false),
        }
    }

    fn random_event(
        &mut self,
        wall: f32,
        tod_now: TodState,
        theme_w: &[f32; NUM_THEMES],
        cam_yaw: f32,
        wx: &mut Weather,
        rng: &mut Mulberry,
    ) {
        let tod = realm_tod(tod_now, theme_w);
        let mut pool: Vec<EventKind> = Vec::with_capacity(8);
        if tod.night > 0.4 {
            pool.push(EventKind::Meteor);
            pool.push(EventKind::Meteor);
            pool.push(EventKind::Aurora);
        } else {
            pool.push(EventKind::Meteor);
        }
        if theme_w[4] < 0.5 && wx.cur.snow < 0.5 {
            pool.push(EventKind::Wave);
            pool.push(EventKind::Wave);
        }
        if theme_w[4] > 0.5 || wx.cur.storm > 0.3 {
            pool.push(EventKind::Bolt);
            pool.push(EventKind::Bolt);
        }
        if theme_w[5] > 0.5 {
            pool.push(EventKind::Aurora);
            pool.push(EventKind::Wave);
        }
        if !pool.is_empty() {
            let idx = ((rng.next_f32() * pool.len() as f32).floor() as usize).min(pool.len() - 1);
            self.trigger_event(pool[idx], wall, cam_yaw, wx, rng);
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum EventKind {
    Meteor,
    Aurora,
    Wave,
    Bolt,
}

#[derive(Clone, Copy, Debug)]
struct TransState {
    t0_ms: f64,
    x: f32,
    z: f32,
    r0: f32,
    k: usize,
    col: [f32; 3],
}

#[derive(Clone, Copy, Debug)]
struct GrassDen {
    k: f32,
    s: f32,
}

impl GrassDen {
    fn new() -> Self {
        Self { k: 1.0, s: 1.0 }
    }
}

#[derive(Clone, Copy, Debug)]
struct PartDef {
    k: usize,
    bx: f32,
    by: f32,
    sz: f32,
    yo: f32,
    em: f32,
    gs: i32,
    gc: usize,
    v: [f32; 3],
    sw: f32,
    n1: u32,
    n0: u32,
}

const PART_DEF: [PartDef; MAX_PARTS] = [
    PartDef {
        k: 0,
        bx: 34.0,
        by: 22.0,
        sz: 0.0,
        yo: 4.0,
        em: 0.0,
        gs: -1,
        gc: 0,
        v: [0.0, -16.0, 0.0],
        sw: 0.0,
        n1: 4000,
        n0: 2200,
    },
    PartDef {
        k: 1,
        bx: 34.0,
        by: 20.0,
        sz: 0.045,
        yo: 2.0,
        em: 0.0,
        gs: -1,
        gc: 0,
        v: [0.4, -1.2, 0.2],
        sw: 0.5,
        n1: 3200,
        n0: 1800,
    },
    PartDef {
        k: 2,
        bx: 44.0,
        by: 14.0,
        sz: 0.07,
        yo: 2.0,
        em: 0.0,
        gs: 17,
        gc: 0,
        v: [0.5, -0.5, 0.3],
        sw: 0.9,
        n1: 600,
        n0: 350,
    },
    PartDef {
        k: 3,
        bx: 44.0,
        by: 14.0,
        sz: 0.09,
        yo: 2.0,
        em: 0.0,
        gs: 17,
        gc: 1,
        v: [0.7, -0.9, 0.2],
        sw: 1.0,
        n1: 600,
        n0: 350,
    },
    PartDef {
        k: 4,
        bx: 40.0,
        by: 16.0,
        sz: 0.04,
        yo: 2.0,
        em: 0.0,
        gs: 17,
        gc: 2,
        v: [0.3, -0.35, 0.1],
        sw: 0.6,
        n1: 1000,
        n0: 600,
    },
    PartDef {
        k: 5,
        bx: 40.0,
        by: 14.0,
        sz: 0.035,
        yo: 2.0,
        em: 1.0,
        gs: 16,
        gc: 3,
        v: [0.1, 1.1, 0.2],
        sw: 0.7,
        n1: 400,
        n0: 250,
    },
    PartDef {
        k: 6,
        bx: 40.0,
        by: 14.0,
        sz: 0.04,
        yo: 1.5,
        em: 1.0,
        gs: 17,
        gc: 3,
        v: [0.0, 0.25, 0.0],
        sw: 0.8,
        n1: 500,
        n0: 300,
    },
    PartDef {
        k: 7,
        bx: 40.0,
        by: 5.0,
        sz: 0.05,
        yo: -0.4,
        em: 1.0,
        gs: 18,
        gc: 0,
        v: [0.0, 0.05, 0.0],
        sw: 1.2,
        n1: 300,
        n0: 200,
    },
    PartDef {
        k: 8,
        bx: 36.0,
        by: 2.0,
        sz: 0.12,
        yo: -0.6,
        em: 0.0,
        gs: 24,
        gc: 1,
        v: [0.3, 0.0, 0.2],
        sw: 1.6,
        n1: 90,
        n0: 60,
    },
    PartDef {
        k: 9,
        bx: 40.0,
        by: 6.0,
        sz: 0.03,
        yo: -0.8,
        em: 0.0,
        gs: 24,
        gc: 2,
        v: [5.5, 0.2, 2.0],
        sw: 0.3,
        n1: 900,
        n0: 500,
    },
    PartDef {
        k: 10,
        bx: 40.0,
        by: 6.0,
        sz: 0.03,
        yo: -0.2,
        em: 0.0,
        gs: -1,
        gc: 0,
        v: [0.6, 0.12, 0.3],
        sw: 1.1,
        n1: 260,
        n0: 150,
    },
    PartDef {
        k: 11,
        bx: 120.0,
        by: 9.0,
        sz: 0.045,
        yo: 1.8,
        em: 1.0,
        gs: -1,
        gc: 0,
        v: [0.2, 2.4, 0.1],
        sw: 0.5,
        n1: 3600,
        n0: 2000,
    },
];

static FIREFLY: LazyLock<[[f32; 3]; 2]> = LazyLock::new(|| [hex("#d8ff6a"), hex("#9cff8a")]);

#[derive(Clone, Copy, Debug)]
struct PartElemState {
    v: [f32; 3],
    o: [f32; 3],
}

#[derive(Clone, Debug)]
struct ParticleEmit {
    count: u32,
    pk: [f32; 4],
    pk2: [f32; 4],
    pv: [f32; 4],
    poff: [f32; 3],
    c0: [f32; 3],
    c1: [f32; 3],
    pi: f32,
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

struct MeadowRuntime {
    seed: u32,
    rng: Mulberry,
    terrain: Terrain,
    zones: Zones,
    wx: Weather,
    cam: CamState,
    beats: BeatState,
    wind_st: WindState,
    timeline: MeadowTimeline,
    fx: FxState,
    part_st: [PartElemState; MAX_PARTS],
    th_buf: Box<[f32; NSLOT * 3 * 4 * 2]>,
    theme_w: [f32; NUM_THEMES],
    tod_p: f32,
    tod_now: TodState,
    trans: Option<TransState>,
    pending_world: Option<i32>,
    view_d: f32,
    grass_den: GrassDen,
    wall: f32,
    last_world_param: i32,
    last_wx_param: i32,
    last_song_seed: u32,
    last_eval_t: f32,
    last_using_song: bool,
    last_had_chart: bool,
}

impl MeadowRuntime {
    fn new(
        seed: u32,
        world_lock: i32,
        wx_param: i32,
        song_seed: u32,
        using_song: bool,
        has_chart: bool,
        tier: DeviceTier,
    ) -> Self {
        let mut rng = mulberry(seed ^ 0xA991_5EED);
        let terrain = Terrain::new(seed);
        let cam = CamState::new();
        let mut zones = Zones::new(seed, cam.z);
        if world_lock >= 0 {
            zones.set_lock(world_lock, cam.z, true, 0.0);
        }
        let mut wx = Weather::new(seed);
        if wx_param > 0 {
            let kind = WeatherKind::ALL[((wx_param - 1) as usize).min(WeatherKind::ALL.len() - 1)];
            wx.mode = WeatherMode::Fixed(kind);
            wx.set(kind, 0.0, None);
        }
        let tod_p = 0.4 + rng.next_f32() * 0.3;
        let mut tod_now = tod_sample(tod_p);
        tod_now.morning = !(0.85..=3.65).contains(&tod_p);
        let part_st = std::array::from_fn(|i| PartElemState {
            v: PART_DEF[i].v,
            o: [0.0; 3],
        });
        Self {
            seed,
            rng,
            terrain,
            zones,
            wx,
            cam,
            beats: BeatState::new(),
            wind_st: WindState::new(),
            timeline: MeadowTimeline::new(),
            fx: FxState::new(),
            part_st,
            th_buf: Box::new([0.0f32; NSLOT * 3 * 4 * 2]),
            theme_w: [0.0f32; NUM_THEMES],
            tod_p,
            tod_now,
            trans: None,
            pending_world: None,
            view_d: match tier {
                DeviceTier::T0 => 74.0,
                DeviceTier::T1 => 128.0,
                DeviceTier::T2 | DeviceTier::T3 => 228.0,
            },
            grass_den: GrassDen::new(),
            wall: 0.0,
            last_world_param: if world_lock < 0 { 0 } else { world_lock + 1 },
            last_wx_param: wx_param,
            last_song_seed: song_seed,
            last_eval_t: -1.0,
            last_using_song: using_song,
            last_had_chart: has_chart,
        }
    }

    fn now_ms(&self) -> f64 {
        f64::from(self.wall) * 1000.0
    }

    fn step_time(&mut self, dt: f32, tod_lock: i32) {
        if tod_lock < 0 {
            self.tod_p += dt / 100.0;
        } else {
            let mut d = tod_lock as f32 - self.tod_p;
            d = ((d % 4.0) + 6.0) % 4.0 - 2.0;
            let st = d.signum() * d.abs().min(dt * 0.55);
            self.tod_p += st;
        }
        self.tod_p = ((self.tod_p % 4.0) + 4.0) % 4.0;
        self.tod_now = tod_sample(self.tod_p);
        self.tod_now.morning = !(0.85..=3.65).contains(&self.tod_p);
    }

    fn trans_front(&self) -> Option<f32> {
        let tr = self.trans?;
        let t = ((self.now_ms() - tr.t0_ms) / 1000.0) as f32;
        let dur = (ZONE_FADE_MS / 1000.0) as f32;
        if t >= dur {
            return None;
        }
        let a = t - TRANS_DELAY;
        if a <= TRANS_FAR {
            Some(tr.r0 + (TRANS_NEAR_R - tr.r0) * a.max(0.0) / TRANS_FAR)
        } else {
            let v = ((a - TRANS_FAR) / (dur - TRANS_DELAY - TRANS_FAR)).min(1.0);
            Some(TRANS_NEAR_R + (TRANS_END_R - TRANS_NEAR_R) * (1.0 - (1.0 - v).powf(1.5)))
        }
    }

    fn start_trans(&mut self, k: usize) {
        let e = hex(THEMES[k].emis.0);
        self.trans = Some(TransState {
            t0_ms: self.now_ms(),
            x: self.cam.x,
            z: self.cam.z,
            r0: self.view_d + 60.0,
            k,
            col: [0.45 + 0.55 * e[0], 0.4 + 0.6 * e[1], 0.32 + 0.68 * e[2]],
        });
        self.fx.refresh_seq += 1.0;
    }

    fn apply_world(&mut self, world_lock: i32) {
        let now_ms = self.now_ms();
        if world_lock >= 0 {
            if self.trans.is_some() {
                self.pending_world = Some(world_lock);
                return;
            }
            self.zones.set_lock(world_lock, self.cam.z, false, now_ms);
            self.start_trans(world_lock as usize);
        } else {
            self.pending_world = None;
            self.zones.set_lock(-1, self.cam.z, false, now_ms);
        }
    }

    fn end_trans(&mut self) {
        for zn in &mut self.zones.list {
            zn.fade = None;
        }
        self.trans = None;
        if let Some(k) = self.pending_world.take() {
            self.apply_world(k);
        }
    }

    fn pack_zones_ubo(&mut self) -> (f32, f32, usize, usize) {
        let zv = self.zones.shader_view(self.cam.z);
        let (ia, ib, ic, b1, b2, th_b, th_c) = (zv.ia, zv.ib, zv.ic, zv.b1, zv.b2, zv.b, zv.c);
        for (slot_idx, zone_idx) in [(0usize, ia), (1, ib), (2, ic)] {
            let at = slot_idx * NSLOT * 4;
            let zn = &mut self.zones.list[zone_idx];
            let b_pack = zone_pack(zn, zn.th);
            let a_pack = if let Some(fade) = zn.fade {
                zone_pack(zn, fade.from)
            } else {
                b_pack
            };
            self.th_buf[at..at + NSLOT * 4].copy_from_slice(&a_pack);
            self.th_buf[NSLOT * 12 + at..NSLOT * 12 + at + NSLOT * 4].copy_from_slice(&b_pack);
        }
        (b1, b2, th_b, th_c)
    }

    fn build_particles(
        &mut self,
        wind: [f32; 2],
        dt: f32,
        tier: DeviceTier,
        sv_b: usize,
        sv_c: usize,
    ) -> Vec<ParticleEmit> {
        let mut out = Vec::with_capacity(MAX_PARTS);
        let night = realm_tod(self.tod_now, &self.theme_w).night;
        let wx = self.wx.cur;
        let calm = (1.0 - (wx.rain + wx.dust + wx.blow * 0.6).min(1.0)) * (1.0 - wx.snow);
        let kv = (dt * 1.5).min(1.0);

        for (idx, d) in PART_DEF.iter().enumerate() {
            let mut pi = 1.0f32;
            let c0: [f32; 3];
            let c1: [f32; 3];
            let mut sz = d.sz;
            let mut gs = d.gs;
            let mut sw = d.sw;
            let mut v = d.v;

            if d.k == 0 {
                pi = self.wx.rain_now;
                v[1] *= 0.5 + 0.5 * wx.drop;
                let wk = 2.5 + 2.5 * wx.storm;
                v[0] += wind[0] * wk;
                v[2] += wind[1] * wk;
                c0 = hex("#9aa8c0");
                c1 = hex("#c8d4e8");
                sz = 0.14 + 0.36 * wx.drop;
            } else if d.k == 1 {
                pi = self.wx.snow_now;
                let wk = 0.8 + 5.0 * wx.blow;
                v[0] += wind[0] * wk;
                v[2] += wind[1] * wk;
                v[1] *= 1.0 + 0.7 * wx.blow;
                sw *= 1.0 + wx.blow;
                c0 = [0.9, 0.92, 1.0];
                c1 = [1.0, 1.0, 1.0];
                sz = d.sz * (0.55 + 0.7 * wx.flake);
            } else if d.k == 2 {
                c0 = theme_mix(&self.theme_w, ThemeColorKey::Blossom);
                c1 = [1.0, 0.92, 0.95];
            } else if d.k == 3 {
                c0 = theme_mix(&self.theme_w, ThemeColorKey::BroadD);
                c1 = theme_mix(&self.theme_w, ThemeColorKey::BroadL);
            } else if d.k == 4 {
                c0 = hex("#2a2624");
                c1 = hex("#6a625e");
                if wx.ash > 0.02 {
                    gs = -1;
                    pi = (self.theme_w[4] * 0.6 + wx.ash).min(1.0);
                }
            } else if d.k == 5 {
                c0 = theme_mix(&self.theme_w, ThemeColorKey::Emis);
                c1 = hex("#ffc04a");
            } else if d.k == 6 {
                c0 = theme_mix(&self.theme_w, ThemeColorKey::Emis);
                c1 = theme_mix(&self.theme_w, ThemeColorKey::FB);
            } else if d.k == 7 {
                c0 = FIREFLY[0];
                c1 = FIREFLY[1];
                pi = smooth(0.2, 0.7, night) * calm;
            } else if d.k == 8 {
                c0 = theme_mix(&self.theme_w, ThemeColorKey::FA);
                c1 = theme_mix(&self.theme_w, ThemeColorKey::FB);
                pi = (1.0 - night) * calm * (1.0 - wx.fog * 0.7) * (1.0 - wx.storm);
            } else if d.k == 11 {
                c0 = self.trans.map_or([1.0, 0.9, 0.7], |tr| tr.col);
                c1 = [1.0, 0.96, 0.86];
                pi = if self.trans.is_some() { 1.0 } else { 0.0 };
                gs = -1;
            } else if d.k == 10 {
                c0 = [0.92, 0.92, 0.9];
                c1 = [1.0, 1.0, 1.0];
                v[0] += wind[0] * 2.2;
                v[2] += wind[1] * 2.2;
                pi = (self.theme_w[0] + self.theme_w[1])
                    * (0.3 + wind[0].hypot(wind[1]) * 2.5).min(1.0)
                    * calm;
            } else {
                // d.k == 9 (sand / dust)
                c0 = hex("#c8a070");
                c1 = hex("#e8c896");
                pi = 0.6 + 0.4 * wx.fog;
                let wk = 2.0 + 4.0 * wx.dust;
                v[0] = v[0] * (1.0 + 1.5 * wx.dust) + wind[0] * wk;
                v[2] = v[2] * (1.0 + 1.5 * wx.dust) + wind[1] * wk;
                if wx.dust > 0.02 {
                    gs = -1;
                    pi = (self.theme_w[6] * pi).max(wx.dust);
                }
                sz = 0.14 + 0.22 * wx.dust;
            }

            if (2..=4).contains(&d.k) {
                v[0] += wind[0] * 0.6;
                v[2] += wind[1] * 0.6;
            }

            let st = &mut self.part_st[idx];
            for (a, &va) in v.iter().enumerate() {
                st.v[a] += (va - st.v[a]) * kv;
                let bx = if a == 1 { d.by } else { d.bx };
                st.o[a] = ((st.o[a] + st.v[a] * dt) % bx + bx) % bx;
            }

            if pi < 0.003 {
                continue;
            }
            if gs >= 0 {
                let mut any = 0.0f32;
                let gs_u = gs as usize;
                for i in 0..NUM_THEMES {
                    if self.theme_w[i] > 0.0 || i == sv_b || i == sv_c {
                        let scale = if self.theme_w[i] > 0.0 { 1.0 } else { 0.5 };
                        any = any.max(THEME_PACK[i][gs_u * 4 + d.gc] * scale);
                    }
                }
                if any < 0.01 {
                    continue;
                }
            }

            let count = match tier {
                DeviceTier::T0 => (d.n0 / 3).max(1),
                DeviceTier::T1 => (d.n1 / 2).max(1),
                DeviceTier::T2 | DeviceTier::T3 => d.n1,
            };
            out.push(ParticleEmit {
                count,
                pk: [d.k as f32, d.bx, d.by, sz],
                pk2: [d.yo, d.em, gs as f32, d.gc as f32],
                pv: [st.v[0], st.v[1], st.v[2], sw],
                poff: st.o,
                c0,
                c1,
                pi,
            });
        }
        out
    }
}

#[derive(Default)]
pub struct MeadowState {
    rt: Option<MeadowRuntime>,
}

impl MeadowState {
    /// Read-only access to the active `Terrain` without duplicating state.
    pub fn terrain(&self) -> Option<&Terrain> {
        self.rt.as_ref().map(|rt| &rt.terrain)
    }

    /// Read-only access to the active `Zones` without duplicating state.
    pub fn zones(&self) -> Option<&Zones> {
        self.rt.as_ref().map(|rt| &rt.zones)
    }

    /// Active world seed if initialized.
    pub fn seed(&self) -> Option<u32> {
        self.rt.as_ref().map(|rt| rt.seed)
    }

    /// Current wall clock in milliseconds for `Forest::build`.
    pub fn now_ms(&self) -> f64 {
        self.rt.as_ref().map_or(0.0, MeadowRuntime::now_ms)
    }

    /// Terrain noise table (`256x256` bytes) for GPU noise texture upload.
    pub fn noise_table(&self) -> Option<&[u8; 65536]> {
        self.rt.as_ref().map(|rt| rt.terrain.table.as_ref())
    }

    /// Relative terrain height `terrain.height(cam_x + x, cam_z + z) - cam_y`.
    pub fn terrain_rel_height(
        &self,
        cam_x: f32,
        cam_y: f32,
        cam_z: f32,
        x: f32,
        z: f32,
    ) -> Option<f32> {
        self.rt
            .as_ref()
            .map(|rt| rt.terrain.height(cam_x + x, cam_z + z) - cam_y)
    }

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
            let mut rt = MeadowRuntime::new(seed, world_lock, wx_param, 42, false, false, tier);
            rt.tod_p = (tod_frac.rem_euclid(1.0)) * 4.0;
            rt.tod_now = tod_sample(rt.tod_p);
            self.rt = Some(rt);
        }

        let local_time_hours = (tod_frac.rem_euclid(1.0)) * 24.0;
        let inputs = [0.55f32, 0.25, 0.20, 0.15, 0.0, local_time_hours];
        let params = [
            world_param as f32,
            0.0,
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
            lyrics: None,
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
        let tod_lock = if tod_param <= 0 {
            -1
        } else {
            (tod_param - 1).clamp(0, 3)
        };
        let wx_param = prm(ctx, PM_WEATHER, 0.0).round() as i32;
        let walk_speed = prm(ctx, PM_WALK_SPEED, 1.0).clamp(0.6, 1.6);
        let px_scale = prm(ctx, PM_PX_SCALE, 3.0).round().clamp(2.0, 5.0);
        let quality_hi = !matches!(ctx.frame.tier, DeviceTier::T0);

        let using_song = ctx.frame.song > 0.0;
        let has_chart = ctx.chart.is_some();

        let rt = self.rt.get_or_insert_with(|| {
            MeadowRuntime::new(
                session_seed(),
                world_lock,
                wx_param,
                ctx.frame.song_seed,
                using_song,
                has_chart,
                ctx.frame.tier,
            )
        });

        rt.wall += dt;
        let wall = rt.wall;
        let now_ms = rt.now_ms();

        // Presentation lead compensates async upload latency by device tier.
        let lead = match ctx.frame.tier {
            DeviceTier::T0 => 0.050,
            DeviceTier::T1 => 0.035,
            DeviceTier::T2 | DeviceTier::T3 => 0.022,
        };
        let eval_t = if using_song {
            ctx.frame.song + lead
        } else {
            wall
        };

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
            rt.apply_world(world_lock);
        }

        if wx_param != rt.last_wx_param {
            rt.last_wx_param = wx_param;
            if wx_param <= 0 {
                rt.wx.mode = WeatherMode::Auto;
            } else {
                let kind =
                    WeatherKind::ALL[((wx_param - 1) as usize).min(WeatherKind::ALL.len() - 1)];
                rt.wx.mode = WeatherMode::Fixed(kind);
                rt.wx.set(kind, wall, None);
            }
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
            if rt
                .beats
                .fire(ev_kind, ev_t, ev_strength, wall, rt.cam.yaw, &mut rt.rng)
            {
                accent_fired = true;
            }
        }

        let kick_env = if rt.beats.kick_t > -9.0 {
            (-((eval_t - rt.beats.kick_t).max(0.0)) / 0.18).exp() * rt.beats.kick_s
        } else {
            0.0
        };
        let hat_env = if rt.beats.hat_t > -9.0 {
            (-((eval_t - rt.beats.hat_t).max(0.0)) / 0.12).exp() * rt.beats.hat_s
        } else {
            0.0
        };
        let acc_env = if rt.beats.acc_t > -9.0 {
            (-((eval_t - rt.beats.acc_t).max(0.0)) / 0.5).exp()
        } else {
            0.0
        };

        let attract = !using_song && energy <= 0.02 && low <= 0.02;
        let bpm = rt.beats.bpm_now(ctx.music.tempo);
        let (cam_f, cam_yaw, cam_pitch) = rt.cam.walk(
            dt,
            eval_t,
            wall,
            walk_speed,
            bpm,
            attract,
            kick_env,
            &rt.terrain,
        );

        rt.zones.step(rt.cam.z, now_ms);
        rt.theme_w = rt.zones.weights_at(rt.cam.z, false, now_ms);

        // Transition front lifecycle
        let trans_front_r = if rt.trans.is_some() {
            let front = rt.trans_front();
            if front.is_none() {
                rt.end_trans();
                rt.theme_w = rt.zones.weights_at(rt.cam.z, false, now_ms);
            }
            front
        } else {
            None
        };

        rt.step_time(dt, tod_lock);
        let tod = realm_tod(rt.tod_now, &rt.theme_w);
        let night = tod.night;

        rt.wx.step(dt, wall, &rt.theme_w, Some(&tod));
        let wx = rt.wx.cur;
        let cloud = rt.wx.cloud();

        if accent_fired && wall - rt.fx.last > 40.0 && wall > 25.0 && rt.rng.next_f32() < 0.4 {
            rt.fx.random_event(
                wall,
                rt.tod_now,
                &rt.theme_w,
                rt.cam.yaw,
                &mut rt.wx,
                &mut rt.rng,
            );
        }

        // Step meteors & shower
        if let Some(mut sh) = rt.fx.shower {
            if wall < sh.until {
                if wall >= sh.next {
                    rt.fx.spawn_meteor(wall, &mut rt.rng);
                    sh.next = wall + 0.25 + rt.rng.next_f32() * 0.95;
                }
                rt.fx.shower = Some(sh);
            } else {
                rt.fx.shower = None;
            }
        }
        rt.fx.met.retain(|m| wall - m.t0 < m.dur);
        if rt.fx.met.len() > NUM_METEORS {
            let excess = rt.fx.met.len() - NUM_METEORS;
            rt.fx.met.drain(0..excess);
        }

        // Step aurora
        let aurora_target = if wall < rt.fx.aurora_until {
            1.0
        } else {
            (rt.theme_w[5] * 0.55 + rt.theme_w[3] * night * 0.35).clamp(0.0, 1.0)
        };
        rt.fx.aurora += (aurora_target - rt.fx.aurora) * (dt * 0.35).min(1.0);

        // Wind state & weather drift offsets
        let gust_age = wall - rt.beats.g_t;
        let gust_env = if rt.beats.g_t > -9.0 && (0.0..4.0).contains(&gust_age) {
            (-gust_age * 0.5).exp() * rt.beats.g_s
        } else {
            0.0
        };
        let wind_tgt =
            (0.35 + wx.storm * 0.9 + wx.blow * 0.8 + wx.dust * 0.7 + rt.wx.gust * 0.4).min(2.0);
        rt.wind_st.s += (wind_tgt - rt.wind_st.s) * (1.0 - (-dt * 1.5).exp());
        rt.wind_st.t = (rt.wind_st.t + dt * (0.6 + 0.8 * rt.wind_st.s)) % 10_000.0;
        let wind = [
            0.844 * 0.35 * rt.wind_st.s + rt.beats.gust[0] * gust_env * 0.5,
            0.537 * 0.35 * rt.wind_st.s + rt.beats.gust[1] * gust_env * 0.5,
        ];
        rt.fx.cloud_off[0] = (rt.fx.cloud_off[0] + wind[0] * dt * 0.018).rem_euclid(256.0);
        rt.fx.cloud_off[1] = (rt.fx.cloud_off[1] + wind[1] * dt * 0.018).rem_euclid(256.0);
        rt.fx.scud_off[0] = (rt.fx.scud_off[0] + wind[0] * dt * 0.055).rem_euclid(256.0);
        rt.fx.scud_off[1] = (rt.fx.scud_off[1] + wind[1] * dt * 0.055).rem_euclid(256.0);
        rt.fx.fog_off[0] = (rt.fx.fog_off[0] + wind[0] * dt * 1.8).rem_euclid(4096.0);
        rt.fx.fog_off[1] = (rt.fx.fog_off[1] + wind[1] * dt * 1.8).rem_euclid(4096.0);

        // Sun / Moon / Light direction (verbatim app.js)
        let el = tod.el;
        let az = tod.az;
        let sun_pos = [el.cos() * az.sin(), el.sin(), el.cos() * az.cos()];
        let maz = az + 2.6;
        let mel = 0.55f32;
        let moon_pos = [mel.cos() * maz.sin(), mel.sin(), mel.cos() * maz.cos()];
        let lel = el.max(0.1);
        let sun_l = [lel.cos() * az.sin(), lel.sin(), lel.cos() * az.cos()];
        let light_dir = norm3(l3(sun_l, moon_pos, smooth(0.3, 0.9, night)));

        // Exact sky/fog/ambient/sun/cloud tinting (verbatim app.js)
        let sky_mix = theme_scalar_sky_mix(&rt.theme_w);
        let mut sky_t = [0.0f32; 3];
        for i in 0..NUM_THEMES {
            let t = &THEME_LIN[i];
            let k = t.sky_mix * rt.theme_w[i];
            sky_t[0] += t.sky[0] * k;
            sky_t[1] += t.sky[1] * k;
            sky_t[2] += t.sky[2] * k;
        }
        let sm = sky_mix.min(0.9);
        let tint_dark = 0.35 + 0.65 * (1.0 - night);
        let sky_col = if sm > 0.001 {
            s3(sky_t, tint_dark / sky_mix.max(1e-3))
        } else {
            [0.0; 3]
        };
        let mut zen = l3(tod.zen, sky_col, sm);
        let mut hor = l3(tod.hor, l3(sky_col, tod.hor, 0.3), sm);
        zen = s3(grey(zen, cloud * 0.8), 1.0 - 0.35 * cloud);
        hor = s3(grey(hor, cloud * 0.7), 1.0 - 0.2 * cloud);

        let mut fog_t = [0.0f32; 3];
        let mut fog_tw = 0.0f32;
        for i in 0..NUM_THEMES {
            let t = &THEME_LIN[i];
            if t.fog_add > 0.0 {
                let w = rt.theme_w[i];
                fog_t[0] += t.fog[0] * w;
                fog_t[1] += t.fog[1] * w;
                fog_t[2] += t.fog[2] * w;
                fog_tw += w;
            }
        }
        let mut fog_col = tod.fog;
        if fog_tw > 0.0 {
            fog_col = l3(
                fog_col,
                s3(fog_t, tint_dark / fog_tw),
                (fog_tw * 0.8).min(0.8),
            );
        }
        fog_col = s3(
            grey(fog_col, cloud * 0.6),
            1.0 - 0.3 * cloud * (1.0 - wx.fog * 0.5),
        );
        if wx.fog > 0.0 {
            fog_col = l3(fog_col, s3(grey(tod.hor, 0.6), 0.9), wx.fog * 0.5);
        }
        if wx.mist > 0.0 {
            fog_col = l3(
                fog_col,
                s3(grey(l3(tod.hor, [1.0, 1.0, 1.0], 0.35), 0.5), 0.95),
                wx.mist * 0.35,
            );
        }
        if wx.blow > 0.0 {
            fog_col = l3(fog_col, s3([0.8, 0.83, 0.88], tint_dark), wx.blow * 0.55);
        }
        if wx.dust > 0.0 {
            fog_col = l3(fog_col, s3(hex("#b48c5c"), tint_dark), wx.dust * 0.7);
        }
        if wx.ash > 0.0 {
            fog_col = l3(fog_col, s3(hex("#5c4e48"), tint_dark), wx.ash * 0.45);
        }

        let zvar = rt.zones.var_at(rt.cam.z);
        let mut amb_tint = [1.0f32; 3];
        for i in 0..NUM_THEMES {
            let t = &THEME_LIN[i];
            amb_tint = l3(amb_tint, t.amb, t.amb_mix * rt.theme_w[i]);
        }
        amb_tint = m3(amb_tint, zvar.tint);

        let sun_col = m3(s3(tod.sun, tod.si * (1.0 - 0.72 * cloud)), amb_tint);
        let amb_sky = m3(s3(tod.amb, tod.ai * (1.0 + 0.35 * cloud)), amb_tint);
        let amb_gnd = m3(s3(tod.gnd, tod.ai * 0.95), amb_tint);
        let fog_dens = 0.0032
            + theme_scalar_fog_add(&rt.theme_w)
            + zvar.fog
            + wx.fog * 0.022
            + rt.wx.rain_now * (0.003 + 0.005 * wx.drop)
            + rt.wx.snow_now * 0.008
            + wx.blow * 0.014
            + wx.storm * 0.004
            + wx.dust * 0.022
            + wx.ash * 0.007
            + wx.cloud * 0.0012;

        let target_view_d = match ctx.frame.tier {
            DeviceTier::T0 => 74.0,
            DeviceTier::T1 => 128.0,
            DeviceTier::T2 | DeviceTier::T3 => 228.0,
        };
        rt.view_d += (target_view_d - rt.view_d) * (dt * 0.6).min(1.0);
        let max_d = rt.view_d;
        let mist = tod.mist + wx.fog * 0.3 + wx.mist * 0.9;

        // Cloud color
        let mut cloud_col = m3(tod.cloud, amb_tint);
        cloud_col = s3(
            grey(cloud_col, cloud * 0.55),
            1.0 - 0.32 * cloud - 0.18 * wx.storm,
        );

        // Lightning bolt & flash
        let bolt_age_raw = wall - rt.wx.bolt_t;
        let bolt_active = rt.wx.bolt_t > -5.0 && (0.0..0.35).contains(&bolt_age_raw);
        let bolt_flash = if bolt_active {
            let decay = 1.0 - bolt_age_raw / 0.35;
            let flicker = if ((bolt_age_raw * 9.0).fract() + 0.3) >= 0.5 {
                1.0
            } else {
                0.3
            };
            decay
                * flicker
                * if rt.wx.bolt_kind == BoltKind::Sheet {
                    0.65
                } else {
                    1.0
                }
        } else {
            0.0
        };
        let u_bolt = if bolt_active && rt.wx.bolt_kind == BoltKind::Bolt {
            [rt.wx.bolt_az, bolt_age_raw, wx.thunder, rt.wx.bolt_seed]
        } else {
            [0.0, -1.0, 0.0, rt.wx.bolt_seed]
        };

        // Grass rings & flowers (verbatim app.js on T1-T3; 2-ring O(1) cards on T0)
        let cam_mod = [rt.cam.x, wmod(rt.cam.z)];
        let horiz = cam_f[0].hypot(cam_f[2]).max(1e-4);
        let fw = [cam_f[0] / horiz, cam_f[2] / horiz];
        let g_r = match ctx.frame.tier {
            DeviceTier::T0 => 26.0,
            DeviceTier::T1 => 44.0,
            DeviceTier::T2 | DeviceTier::T3 => 72.0,
        };
        let ahead = |d: f32| -> [f32; 2] { [cam_mod[0] + fw[0] * d, cam_mod[1] + fw[1] * d] };
        rt.grass_den.s += (rt.grass_den.k - rt.grass_den.s) * (dt * 0.5).min(1.0);
        let gk = rt.grass_den.s;
        let near_d = gk.clamp(0.85, 1.25);
        let mid_d = gk.clamp(0.5, 1.15);
        let far_d = (gk * gk).clamp(0.35, 1.1);
        let per =
            |b: f32, d: f32, cap: f32| -> f32 { (b * d.min(1.15) - 0.01).ceil().clamp(2.0, cap) };
        let grass_rings: [[f32; 8]; 3] = match ctx.frame.tier {
            DeviceTier::T2 | DeviceTier::T3 => [
                {
                    let c = ahead(10.0);
                    [
                        c[0],
                        c[1],
                        -1.0,
                        14.0,
                        4.0,
                        per(16.0, near_d, 16.0),
                        near_d,
                        0.0,
                    ]
                },
                {
                    let c = ahead(30.0);
                    [
                        c[0],
                        c[1],
                        11.0,
                        42.0,
                        5.0,
                        per(8.0, mid_d, 10.0),
                        mid_d,
                        ((1.0 - gk) * 1.4).clamp(0.0, 0.6),
                    ]
                },
                {
                    let c = ahead(48.0);
                    [
                        c[0],
                        c[1],
                        42.0,
                        g_r + 1.0,
                        8.0,
                        per(10.0, far_d, 10.0),
                        far_d,
                        ((1.0 - gk) * 1.8).clamp(0.0, 0.7),
                    ]
                },
            ],
            DeviceTier::T1 => [
                // T1: skip BladeNear ring 0 + TF stalls; cover 0..44m with 2 lush O(1) card rings
                [cam_mod[0], cam_mod[1], 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
                {
                    let c = ahead(9.0);
                    [
                        c[0],
                        c[1],
                        -1.0,
                        16.0,
                        3.5,
                        per(4.0, near_d, 4.0),
                        near_d,
                        ((1.0 - gk) * 1.2).clamp(0.0, 0.5),
                    ]
                },
                {
                    let c = ahead(28.0);
                    [
                        c[0],
                        c[1],
                        14.0,
                        g_r + 1.0,
                        6.0,
                        per(3.0, mid_d, 3.0),
                        mid_d,
                        ((1.0 - gk) * 1.6).clamp(0.0, 0.65),
                    ]
                },
            ],
            DeviceTier::T0 => [
                // T0: skip BladeNear ring 0; cover 0..26m with 2 O(1) 20-blade card rings
                [cam_mod[0], cam_mod[1], 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
                {
                    let c = ahead(7.0);
                    [
                        c[0],
                        c[1],
                        -1.0,
                        12.0,
                        2.5,
                        per(2.0, mid_d, 2.0),
                        mid_d,
                        ((1.0 - gk) * 1.4).clamp(0.0, 0.6),
                    ]
                },
                {
                    let c = ahead(18.0);
                    [
                        c[0],
                        c[1],
                        11.0,
                        g_r + 1.0,
                        3.5,
                        per(2.0, far_d, 2.0),
                        far_d,
                        ((1.0 - gk) * 1.8).clamp(0.0, 0.7),
                    ]
                },
            ],
        };
        let fl_c = ahead(match ctx.frame.tier {
            DeviceTier::T0 => 10.0,
            DeviceTier::T1 => 16.0,
            DeviceTier::T2 | DeviceTier::T3 => 24.0,
        });
        let fl_near_c = ahead(5.0);
        let fl_r = match ctx.frame.tier {
            DeviceTier::T0 => 12.0,
            DeviceTier::T1 => 22.0,
            DeviceTier::T2 | DeviceTier::T3 => 30.0,
        };
        let fl_per = match ctx.frame.tier {
            DeviceTier::T0 => 3.0,
            DeviceTier::T1 => 5.0,
            DeviceTier::T2 | DeviceTier::T3 => 7.0,
        };
        let fl_g = match ctx.frame.tier {
            DeviceTier::T0 => 24.0,
            DeviceTier::T1 => 44.0,
            DeviceTier::T2 | DeviceTier::T3 => 60.0,
        };
        let fl_near_g = 22.0f32;

        // God rays & shadow strength (verbatim app.js)
        let mats = matrices(cam_f, ctx.frame.aspect.max(0.1));
        let ray_for = |l: [f32; 3], vis: f32, col: [f32; 3]| -> Option<(f32, f32, f32, [f32; 3])> {
            let f = l[0] * cam_f[0] + l[1] * cam_f[1] + l[2] * cam_f[2];
            if f < 0.08 || vis < 0.01 {
                return None;
            }
            let x = (l[0] * mats.r[0] + l[1] * mats.r[1] + l[2] * mats.r[2]) / f / mats.tan[0];
            let y = (l[0] * mats.u[0] + l[1] * mats.u[1] + l[2] * mats.u[2]) / f / mats.tan[1];
            if x.abs() > 2.2 || y.abs() > 2.2 {
                return None;
            }
            let m = col[0].max(col[1]).max(col[2]).max(1e-3);
            Some((
                x * 0.5 + 0.5,
                y * 0.5 + 0.5,
                vis * smooth(0.08, 0.6, f),
                l3(s3(col, 1.0 / m), [1.0, 1.0, 1.0], 0.25),
            ))
        };
        let haze = (fog_dens * 50.0 + mist * 0.8).min(1.0);
        let sun_r = ray_for(
            sun_pos,
            smooth(-0.04, 0.06, el) * (1.0 - 0.7 * rt.theme_w[8]) * (1.0 - 0.6 * rt.theme_w[7]),
            sun_col,
        );
        let moon_r = ray_for(moon_pos, smooth(0.4, 0.9, night) * 0.3, [0.55, 0.62, 0.8]);
        let (mut rays, is_sun_ray) = if quality_hi {
            match (sun_r, moon_r) {
                (Some(sr), Some(mr)) => {
                    if sr.2 >= mr.2 {
                        (Some(sr), true)
                    } else {
                        (Some(mr), false)
                    }
                }
                (Some(sr), None) => (Some(sr), true),
                (None, Some(mr)) => (Some(mr), false),
                (None, None) => (None, false),
            }
        } else {
            (None, false)
        };
        let mut ray_reach = 7.0f32;
        if let Some(ref mut r) = rays {
            let low_k =
                0.55 + 0.75 * (1.0 - smooth(0.12, 0.7, el)) * if is_sun_ray { 1.0 } else { 0.0 };
            r.2 *= 0.32
                * low_k
                * (0.65 + 0.85 * haze)
                * (1.0 - 0.85 * cloud * cloud)
                * (1.0 + 0.15 * kick_env);
            ray_reach = 7.0 / (1.0 + 0.6 * haze);
        }
        let shadow_strength = if quality_hi {
            0.6 * (1.0 - cloud * 0.85)
                * (1.0 - night * 0.8)
                * smooth(0.0, 0.15, el.max(if night > 0.5 { 0.15 } else { el }))
        } else {
            0.0
        };

        // Pack Themes UBO (both bank A and bank B)
        let (z_b1, z_b2, sv_b, sv_c) = rt.pack_zones_ubo();

        // Build all active particle emitters (k = 0..=11)
        let particles = rt.build_particles(wind, dt, ctx.frame.tier, sv_b, sv_c);

        // Sky & atmosphere auxiliary uniforms
        let sun_vis = smooth(-0.08, 0.06, el) * (1.0 - rt.theme_w[8] * 0.9);
        let moon_vis = smooth(0.3, 0.85, night) * (1.0 - rt.theme_w[7] * 0.9);
        let u_sky2 = [sun_vis, moon_vis, tod.stars, cloud];
        let u_realm = [rt.theme_w[5], rt.theme_w[4], rt.fx.aurora, rt.theme_w[8]];
        let u_sky_wx = [
            rt.fx.cloud_off[0],
            rt.fx.cloud_off[1],
            rt.fx.scud_off[0],
            rt.fx.scud_off[1],
        ];
        let virga = (rt.wx.rain_now * (0.35 + 0.65 * wx.storm) + wx.dust * 0.4).min(1.0);
        let scud = (wx.storm * 0.85 + wx.blow * 0.5).min(1.0);
        let bolt_dir_z = rt.wx.bolt_az.cos();
        let bolt_dir_x = rt.wx.bolt_az.sin();
        let u_sky_wx2 = [virga, scud, bolt_dir_z, bolt_dir_x];
        let bow_vis = wx.bow * smooth(-0.02, 0.08, el) * (1.0 - night);
        let u_bow = [bow_vis, -sun_pos[0], -sun_pos[1], -sun_pos[2]];
        let fog_sun_k = 0.35 * (1.0 - cloud) * smooth(-0.04, 0.12, el);

        let since_k = if rt.beats.kick_t > -9.0 {
            (eval_t - rt.beats.kick_t).max(0.0)
        } else {
            -1.0
        };
        let since_g = if rt.beats.g_t > -9.0 {
            (wall - rt.beats.g_t).max(0.0)
        } else {
            -1.0
        };
        let since_a = if rt.beats.acc_t > -9.0 {
            (eval_t - rt.beats.acc_t).max(0.0)
        } else {
            -1.0
        };

        let u_wave = if rt.fx.wave_t >= 0.0 && wall - rt.fx.wave_t < 24.0 {
            [wall - rt.fx.wave_t, 0.0, 0.0, 0.0]
        } else {
            [-1.0, 0.0, 0.0, 0.0]
        };

        let (u_trans, u_trans_c, u_trans_g) =
            if let (Some(tr), Some(fr)) = (rt.trans, trans_front_r) {
                let tg = smooth(0.5, 0.86, ((now_ms - tr.t0_ms) / ZONE_FADE_MS) as f32);
                (
                    [fr, 1.0, tr.x, wmod(tr.z)],
                    [tr.col[0], tr.col[1], tr.col[2], 1.5],
                    tg,
                )
            } else {
                ([0.0, 0.0, 0.0, 0.0], [1.0, 0.9, 0.7, 0.0], 0.0)
            };

        let mut out = Vec::with_capacity(1250);
        // [0..2]: seed
        out.push((rt.seed & 0xFFFF) as f32);
        out.push(((rt.seed >> 16) & 0xFFFF) as f32);
        // [2]: px_scale
        out.push(px_scale);
        // [3..6]: cam.{x, y, z}. The eye dips with `build` in this frame's output only; `rt.cam`
        // is not changed, so the dip cannot add up over frames.
        let dip = BUILD_LEAN * build_at(ctx.inputs, IN_BUILD) * EYE;
        out.extend_from_slice(&[rt.cam.x, rt.cam.y - dip, rt.cam.z]);
        // [6..8]: cam.{yaw, pitch}
        out.extend_from_slice(&[cam_yaw, cam_pitch]);
        // [8..11]: cam_f
        out.extend_from_slice(&cam_f);
        // [11..14]: cam_vel
        out.extend_from_slice(&rt.cam.vel);
        // [14..16]: cam_mod
        out.extend_from_slice(&cam_mod);
        // [16..18]: fw
        out.extend_from_slice(&fw);
        // [18]: view_d
        out.push(max_d);
        // [19]: shadow_strength
        out.push(shadow_strength);
        // [20]: u_time
        out.push(wall % 7200.0);
        // [21]: u_wind_t
        out.push(rt.wind_st.t);
        // [22..25]: u_sun_dir
        out.extend_from_slice(&light_dir);
        // [25..28]: u_sun_col (linear)
        out.extend_from_slice(&sun_col);
        // [28..31]: u_amb_sky (linear)
        out.extend_from_slice(&amb_sky);
        // [31..34]: u_amb_gnd (linear)
        out.extend_from_slice(&amb_gnd);
        // [34..37]: u_fog_col (linear)
        out.extend_from_slice(&fog_col);
        // [37..41]: u_fog
        out.extend_from_slice(&[fog_dens, mist, max_d, fog_sun_k]);
        // [41..45]: u_wx (x=wet, y=cover, z=rain_now, w=cloud)
        out.extend_from_slice(&[rt.wx.wet, rt.wx.cover, rt.wx.rain_now, cloud]);
        // [45..49]: u_wx2 (x=fog, yz=fog_off, w=0)
        out.extend_from_slice(&[wx.fog, rt.fx.fog_off[0], rt.fx.fog_off[1], 0.0]);
        // [49..53]: u_beat
        out.extend_from_slice(&[kick_env, hat_env, acc_env, bolt_flash]);
        // [53..57]: u_beat_t
        out.extend_from_slice(&[since_k, since_g, since_a, rt.beats.kick_s]);
        // [57..61]: u_gust
        out.extend_from_slice(&[
            rt.beats.gust[0],
            rt.beats.gust[1],
            rt.beats.g_s,
            rt.wind_st.s,
        ]);
        // [61..65]: u_wave
        out.extend_from_slice(&u_wave);
        // [65]: u_night
        out.push(night);
        // [66..70]: u_zone
        out.extend_from_slice(&[z_b1, z_b2, ZONE_HALF, 0.0]);
        // [70..74]: u_trans
        out.extend_from_slice(&u_trans);
        // [74..78]: u_trans_c
        out.extend_from_slice(&u_trans_c);
        // [78]: u_trans_g
        out.push(u_trans_g);
        // [79..82]: u_zen (linear)
        out.extend_from_slice(&zen);
        // [82..85]: u_hor (linear)
        out.extend_from_slice(&hor);
        // [85..88]: u_sun_pos
        out.extend_from_slice(&sun_pos);
        // [88..91]: u_moon_pos
        out.extend_from_slice(&moon_pos);
        // [91..95]: u_sky2
        out.extend_from_slice(&u_sky2);
        // [95..99]: u_realm
        out.extend_from_slice(&u_realm);
        // [99..103]: u_bolt
        out.extend_from_slice(&u_bolt);
        // [103..107]: u_sky_wx
        out.extend_from_slice(&u_sky_wx);
        // [107..111]: u_sky_wx2
        out.extend_from_slice(&u_sky_wx2);
        // [111..115]: u_bow
        out.extend_from_slice(&u_bow);
        // [115..118]: u_cloud_col (linear)
        out.extend_from_slice(&cloud_col);
        // [118..122]: flash_col + flash
        out.extend_from_slice(&[0.85, 0.9, 1.0, bolt_flash * 0.35]);
        // [122..130]: rays
        if let Some((ru, rv, rk, rcol)) = rays {
            out.extend_from_slice(&[1.0, ru, rv, rk, ray_reach, rcol[0], rcol[1], rcol[2]]);
        } else {
            out.extend_from_slice(&[0.0; 8]);
        }
        // [130..250]: meteors (12*4 uMet + 12*3 uMetS + 12*3 uMetE)
        for i in 0..NUM_METEORS {
            if let Some(m) = rt.fx.met.get(i) {
                let t = ((wall - m.t0) / m.dur).clamp(0.0, 1.0);
                out.extend_from_slice(&[m.col[0], m.col[1], m.col[2], t]);
            } else {
                out.extend_from_slice(&[0.0, 0.0, 0.0, 0.0]);
            }
        }
        for i in 0..NUM_METEORS {
            if let Some(m) = rt.fx.met.get(i) {
                out.extend_from_slice(&m.s);
            } else {
                out.extend_from_slice(&[0.0, 0.0, 0.0]);
            }
        }
        for i in 0..NUM_METEORS {
            if let Some(m) = rt.fx.met.get(i) {
                out.extend_from_slice(&m.e);
            } else {
                out.extend_from_slice(&[0.0, 0.0, 0.0]);
            }
        }
        // [250..274]: grass_rings (3 * 8)
        for ring in &grass_rings {
            out.extend_from_slice(ring);
        }
        // [274]: g_r
        out.push(g_r);
        // [275..284]: flowers (9)
        out.extend_from_slice(&[
            fl_c[0],
            fl_c[1],
            fl_near_c[0],
            fl_near_c[1],
            fl_r,
            fl_per,
            fl_g,
            fl_near_g,
            1.0,
        ]);
        // [284..290]: meta
        out.extend_from_slice(&[
            (world_lock + 1) as f32,
            if rt.trans.is_some() { 1.0 } else { 0.0 },
            rt.fx.refresh_seq,
            if quality_hi { 1.0 } else { 0.0 },
            rt.zones.lock as f32,
            0.0,
        ]);
        // [290..962]: th_buf (NSLOT * 3 * 4 * 2 = 672)
        out.extend_from_slice(&rt.th_buf[..]);
        // [962]: part_count (<= 12)
        out.push(particles.len() as f32);
        // [963..963 + part_count * 23]
        for em in &particles {
            out.extend_from_slice(&em.pk);
            out.extend_from_slice(&em.pk2);
            out.extend_from_slice(&em.pv);
            out.extend_from_slice(&em.poff);
            out.extend_from_slice(&em.c0);
            out.extend_from_slice(&em.c1);
            out.push(em.pi);
            out.push(em.count as f32);
        }

        debug_assert!(out.len() <= 1250);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::trees::build_template;
    use super::world::{NUM_SPECIES, SpeciesId, WRAP, pack_theme, stream_w, stream_x};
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
            lyrics: None,
        }
    }

    #[test]
    fn js_numerical_parity_world_and_species() {
        // 1. Mulberry32 exact JS Math.imul parity for seed 12345
        let mut r = mulberry(12345);
        let js_step = |state: &mut u32| -> u32 {
            *state = state.wrapping_add(0x6D2B_79F5);
            let mut t = (*state ^ (*state >> 15)).wrapping_mul(1 | *state);
            t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
            t ^ (t >> 14)
        };
        let mut st = 12345u32;
        for _ in 0..16 {
            assert_eq!(r.next_u32(), js_step(&mut st));
        }

        // 2. path_x, stream_x, stream_w, Terrain::height parity (< 1e-4)
        let terrain = Terrain::new(12345);
        for &(x, z) in &[
            (0.0f32, 0.0f32),
            (12.5, 256.75),
            (-44.0, 1500.25),
            (33.3, 3999.5),
        ] {
            let wz = wmod(z);
            let px_ref = 22.0 * (wz * (TAU / 1024.0)).sin()
                + 8.0 * (wz * (TAU / 256.0) + 1.3).sin()
                + 3.0 * (wz * (TAU / 128.0) + 0.4).sin();
            assert!((path_x(wz) - px_ref).abs() < 1e-4);

            let sx_ref = px_ref
                + 19.0
                + 5.0 * (wz * (TAU / 512.0) + 0.7).sin()
                + 2.5 * (wz * (TAU / 128.0) + 2.1).sin();
            assert!((stream_x(wz) - sx_ref).abs() < 1e-4);

            let sw_on = smooth(-0.15, 0.25, (wz * (TAU / 2048.0) + 0.5).sin() + 0.3);
            let sw_ref = sw_on * (2.0 + 1.0 * (wz * (TAU / 1024.0) + 3.0).sin());
            assert!((stream_w(wz) - sw_ref).abs() < 1e-4);

            let h1 = terrain.height(x, z);
            let h2 = terrain.height(x, z + WRAP);
            assert!(h1.is_finite());
            assert!((h1 - h2).abs() < 1e-4);
        }

        // 3. pack_theme parity
        for (i, t) in THEMES.iter().enumerate() {
            let p = pack_theme(t);
            assert_eq!(p.len(), NSLOT * 4);
            assert!((p[3] - t.grass_h).abs() < 1e-6, "theme {i} grass_h");
            assert!((p[7] - t.flower).abs() < 1e-6, "theme {i} flower");
            assert!((p[11] - t.snow).abs() < 1e-6, "theme {i} snow");
            assert!((p[15] - t.bare).abs() < 1e-6, "theme {i} bare");
            let gb = hex(t.grass_base);
            assert!((p[0] - gb[0]).abs() < 1e-4);
            assert!((p[1] - gb[1]).abs() < 1e-4);
            assert!((p[2] - gb[2]).abs() < 1e-4);
        }

        // 4. All 47 GROW species exist in trees.rs and produce geometry
        assert_eq!(NUM_SPECIES, 47);
        assert_eq!(SpeciesId::ALL.len(), 47);
        for (i, &sp) in SpeciesId::ALL.iter().enumerate() {
            let tpl = build_template(sp, 777 + i as u32 * 31);
            assert!(
                !tpl.mv.is_empty() || !tpl.blobs.is_empty(),
                "species {:?} missing geometry",
                sp
            );
        }
    }

    #[test]
    fn frustum_planes_never_cull_visible_points() {
        let m = matrices([0.0, 0.0, 1.0], 16.0 / 9.0);
        let planes = frustum_planes(&m.vp);
        for &dist in &[1.0f32, 12.0, 80.0, 300.0] {
            for &nx in &[-0.9f32, 0.0, 0.9] {
                for &ny in &[-0.9f32, 0.0, 0.9] {
                    let x = nx * m.tan[0] * dist;
                    let y = ny * m.tan[1] * dist;
                    assert!(
                        in_planes(&planes, x, y, dist, 0.0),
                        "visible point culled at dist={dist} nx={nx} ny={ny}"
                    );
                }
            }
        }
    }

    #[test]
    fn state_reentry_idempotent_and_ubo_dual_banks_populated() {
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

        // Verify both bank A and bank B of th_buf are populated and identical when no transition is active
        let bank_a = &out1[290..290 + NSLOT * 12];
        let bank_b = &out1[290 + NSLOT * 12..962];
        assert_eq!(bank_a, bank_b);
        assert!(bank_a.iter().any(|&v| v > 0.0));

        // Verify accessors return valid Terrain and Zones without duplicating state
        assert!(s1.terrain().is_some());
        assert!(s1.zones().is_some());
        assert!(s1.noise_table().is_some());
        assert!(
            s1.terrain_rel_height(out1[3], out1[4], out1[5], 0.0, 0.0)
                .is_some()
        );
    }

    /// `build` dips the eye in the frame's output only: of the whole state only the camera height
    /// (slot 4) differs, by `BUILD_LEAN * EYE` at full build, and the camera `rt.cam` keeps its
    /// value bit for bit, so the dip cannot add up over frames.
    #[test]
    fn build_dips_the_eye_in_slot_4_and_leaves_the_camera_alone() {
        let params = [0.0, 0.0, 0.0, 1.0, 3.0];
        let music = MusicValues {
            tempo: 120.0,
            ..Default::default()
        };
        let mut rest = MeadowState::default();
        let mut full = MeadowState::default();
        let (mut post_a, mut post_b) = (vec![0.0f32; 32], vec![0.0f32; 32]);
        for i in 0..20u32 {
            let b = if i < 10 { 0.0 } else { 1.0 };
            let inputs_a = [0.5, 0.4, 0.3, 0.2, 0.0, 12.0, 0.0];
            let inputs_b = [0.5, 0.4, 0.3, 0.2, 0.0, 12.0, b];
            let mut ctx_a = make_ctx(i, 1.0 / 60.0, &params, &inputs_a, &music, &mut post_a);
            let mut ctx_b = make_ctx(i, 1.0 / 60.0, &params, &inputs_b, &music, &mut post_b);
            let (a, c) = (rest.update(&mut ctx_a), full.update(&mut ctx_b));
            assert_eq!(a.len(), c.len());
            for (at, (x, y)) in a.iter().zip(&c).enumerate() {
                if at != 4 {
                    assert_eq!(x.to_bits(), y.to_bits(), "frame {i}, slot {at}");
                }
            }
            let (cam_a, cam_b) = (
                &rest.rt.as_ref().unwrap().cam,
                &full.rt.as_ref().unwrap().cam,
            );
            for (x, y) in [(cam_a.x, cam_b.x), (cam_a.y, cam_b.y), (cam_a.z, cam_b.z)] {
                assert_eq!(x.to_bits(), y.to_bits(), "frame {i}: rt.cam moved");
            }
            let dip = a[4] - c[4];
            assert!(
                (dip - BUILD_LEAN * b * EYE).abs() < 1e-5,
                "frame {i}: dip {dip}"
            );
        }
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
        let mut timeline = MeadowTimeline::new();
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
