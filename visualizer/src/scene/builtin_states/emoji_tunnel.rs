//! 1:1 CPU state simulation port of `HEAD:visualizer/scenes/emoji-tunnel/{state.wgsl,update.wgsl}`
//! with compact lossless CSR tile list serialization.

use std::f32::consts::{PI, TAU};

use crate::scene::rv::{UpdateContext, V2, V3, V4, fract, rv_linear_to_oklab, rv_unit, v2, v3, v4};

const SLOTS: usize = 64;
const PER: usize = 3;
const HERO: usize = 192;
const ITEMS: usize = 193;
const SLOT_LEN: f32 = 1.6;
const TX: usize = 16;
const TY: usize = 9;
const TILES: usize = TX * TY;
const LIST: usize = 32;

const BADGE: f32 = 0.0;
const CUBE: f32 = 1.0;
const SPARK: f32 = 2.0;
const EMOJI: f32 = 3.0;
const LIGHT: f32 = 4.0;
const LIGHT_LEAST: f32 = 10.0;
const CRESTS: f32 = 12.0;
const MOMENTS: usize = 128;

const FLAKE_HALF_EXTENTS: V3 = V3(1.0, 1.0, 0.08);

const BURST_LOOK: [V4; 4] = [
    V4(0.60, -0.04, 0.40, 0.0),
    V4(1.50, 0.04, 0.50, 1.05),
    V4(0.10, 1.10, 0.42, 0.0),
    V4(2.80, 0.0, 0.90, 0.0),
];
const BURST_AT: [V2; 4] = [V2(0.05, 0.03), V2(0.07, 0.0), V2(0.0, 0.0), V2(0.0, 0.0)];

#[derive(Clone, Copy, Default)]
struct Pose {
    turn: V4,
    at: V4,
}

pub struct EmojiTunnelState {
    s: f32,
    speed: f32,
    phase: f32,
    count: f32,
    step_age: f32,
    kick: f32,
    surge: f32,
    turn_val: f32,
    view: f32,
    side: f32,
    roll_to: f32,
    cuts: u32,
    last_view: f32,
    set_off: Pose,
    glide: f32,
    hero_on: f32,
    hero_id: V2,
    hero_slot: f32,
    hero_q: f32,
    hero_push: f32,
    hero_share: f32,
    hero_at: V2,
    hero_turn: f32,
    hero_used: [f32; 4],
    cam_pos: V3,
    cam_fwd: V3,
    cam_right: V3,
    cam_up: V3,
    focal: f32,
    pos: Vec<V4>,
    rx: Vec<V4>,
    ry: Vec<V4>,
    rz: Vec<V4>,
    scr: Vec<V4>,
    moments: Vec<V4>,
    moment_count: f32,
    bar_age: f32,
    note_rate: f32,
    last_slot: f32,
    slot_set: Vec<V2>,
    colours: [V4; 24],
    theme_ramp: [V4; 4],
    colour: f32,
    tile_n: [u32; TILES],
    tile: Vec<u32>,
}

impl Default for EmojiTunnelState {
    fn default() -> Self {
        Self {
            s: 0.0,
            speed: 1.0,
            phase: 0.0,
            count: 0.0,
            step_age: 1000.0,
            kick: 0.0,
            surge: 0.0,
            turn_val: 0.0,
            view: 0.0,
            side: 1.0,
            roll_to: 0.0,
            cuts: 0,
            last_view: 0.0,
            set_off: Pose::default(),
            glide: 1.0,
            hero_on: 0.0,
            hero_id: V2::ZERO,
            hero_slot: -1e9,
            hero_q: 0.0,
            hero_push: 0.0,
            hero_share: 0.4,
            hero_at: V2::ZERO,
            hero_turn: 0.0,
            hero_used: [-1.0; 4],
            cam_pos: V3::ZERO,
            cam_fwd: v3(0.0, 0.0, 1.0),
            cam_right: v3(1.0, 0.0, 0.0),
            cam_up: v3(0.0, 1.0, 0.0),
            focal: 0.65,
            pos: vec![V4::default(); ITEMS],
            rx: vec![V4::default(); ITEMS],
            ry: vec![V4::default(); ITEMS],
            rz: vec![V4::default(); ITEMS],
            scr: vec![V4::default(); ITEMS],
            moments: vec![V4::default(); MOMENTS],
            moment_count: 0.0,
            bar_age: 1000.0,
            note_rate: 0.0,
            last_slot: 0.0,
            slot_set: vec![V2::ZERO; 128],
            colours: [V4::default(); 24],
            theme_ramp: [V4::default(); 4],
            colour: 0.0,
            tile_n: [0; TILES],
            tile: vec![0; TILES * LIST],
        }
    }
}

// Inputs order from emoji-tunnel/scene.toml:
const IN_HIT: usize = 0;
const IN_NOTE: usize = 1;
const IN_BAR_LINE: usize = 2;
const IN_AUDIBLE: usize = 3;
const IN_ENERGY: usize = 4;
const IN_FLIGHT: usize = 5;
const IN_CROWD_BY_ENERGY: usize = 6;
const IN_TEMPO: usize = 7;
const IN_METER: usize = 8;

// Params order from emoji-tunnel/scene.toml (tint Color = 23, 24, 25):
const PM_ENERGY_SPEED: usize = 1;
const PM_SURGE: usize = 2;
const PM_CONTENT: usize = 3;
const PM_SPIN: usize = 4;
const PM_ROCK: usize = 5;
const PM_DANCE: usize = 6;
const PM_MELODY: usize = 7;
const PM_MOVE_TIME: usize = 8;
const PM_BADGES: usize = 9;
const PM_CROWD: usize = 10;
const PM_BADGE_SIZE: usize = 11;
const PM_TUMBLE: usize = 12;
const PM_CUBES: usize = 13;
const PM_SPARKS: usize = 14;
const PM_INNER: usize = 15;
const PM_OUTER: usize = 16;
const PM_LIGHTS: usize = 19;
const PM_PLAYER_COLOUR: usize = 22;
const PM_TINT_RGB: usize = 23;
const PM_FOCAL: usize = 26;
const PM_GLIDE_BARS: usize = 27;
const PM_DRIFT: usize = 28;

#[inline]
fn inp(ctx: &UpdateContext, idx: usize) -> f32 {
    ctx.inputs.get(idx).copied().unwrap_or(0.0)
}

#[inline]
fn prm(ctx: &UpdateContext, idx: usize) -> f32 {
    ctx.params.get(idx).copied().unwrap_or(0.0)
}

#[inline]
fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn hash2(p: V2) -> f32 {
    let mut p3 = v3(
        fract(p.0 * 0.1031),
        fract(p.1 * 0.1031),
        fract(p.0 * 0.1031),
    );
    let d = p3.dot(v3(p3.1 + 33.33, p3.2 + 33.33, p3.0 + 33.33));
    p3 += V3::splat(d);
    fract((p3.0 + p3.1) * p3.2)
}

#[allow(clippy::excessive_precision)]
fn oklch(lightness: f32, chroma: f32, hue: f32) -> V3 {
    let a = chroma * hue.cos();
    let b = chroma * hue.sin();
    let l = (lightness + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let m = (lightness - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let s = (lightness - 0.0894841775 * a - 1.2914855480 * b).powi(3);
    v3(
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
    )
    .max(V3::ZERO)
}

#[inline]
fn turn_vec(v: V3, a: V3, t: f32) -> V3 {
    let c = t.cos();
    let s = t.sin();
    v * c + a.cross(v) * s + a * a.dot(v) * (1.0 - c)
}

#[inline]
fn turned(a: f32, b: f32, c: f32) -> [V3; 3] {
    let mut m = [
        v3(c.cos(), c.sin(), 0.0),
        v3(-c.sin(), c.cos(), 0.0),
        v3(0.0, 0.0, 1.0),
    ];
    for v in &mut m {
        let x = v3(
            v.0,
            v.1 * a.cos() - v.2 * a.sin(),
            v.1 * a.sin() + v.2 * a.cos(),
        );
        *v = v3(
            x.0 * b.cos() + x.2 * b.sin(),
            x.1,
            -x.0 * b.sin() + x.2 * b.cos(),
        );
    }
    m
}

fn colour_made(k: usize) -> V3 {
    const TABLE: [V3; 24] = [
        V3(0.002, 0.003, 0.01),
        V3(0.006, 0.012, 0.04),
        V3(0.6, 0.75, 1.0),
        V3(0.12, 0.2, 0.6),
        V3(0.5, 0.65, 1.0),
        V3(0.7, 0.8, 1.0),
        V3(1.0, 1.0, 1.0),
        V3(0.4, 0.9, 1.0),
        V3(1.0, 0.5, 0.8),
        V3(1.0, 0.8, 0.35),
        V3(0.35, 0.22, 0.9),
        V3(0.85, 0.9, 1.0),
        V3(0.012, 0.011, 0.012),
        V3(0.42, 0.04, 0.02),
        V3(0.02, 0.04, 0.12),
        V3(1.0, 0.74, 0.36),
        V3(0.86, 0.88, 0.92),
        V3(0.01, 0.015, 0.04),
        V3(0.08, 0.1, 0.22),
        V3(0.7, 0.82, 1.0),
        V3(0.85, 0.88, 1.0),
        V3(1.0, 0.98, 0.95),
        V3(0.8, 0.9, 1.0),
        V3(1.0, 0.97, 0.92),
    ];
    TABLE[k]
}

fn slot_cell(n: f32) -> usize {
    ((n as i32).rem_euclid(128)) as usize
}

fn screen_uv(p: V2, aspect: f32) -> V2 {
    v2(p.0 / aspect + 0.5, 0.5 - p.1)
}

fn look_of(id: V2) -> f32 {
    if hash2(id + V2::splat(12.1)) < 0.25 {
        1.0
    } else {
        0.0
    }
}

fn picture_of(id: V2, kind: f32) -> f32 {
    let n = if kind == EMOJI { 64.0 } else { CRESTS };
    (hash2(id + V2::splat(13.1)) * n).floor()
}

fn pose_of(view: usize, side: f32, roll: f32) -> Pose {
    const TURN_TBL: [V4; 10] = [
        V4(0.42, -0.14, 0.1, 1.0),
        V4(0.18, 0.3, -0.14, 1.0),
        V4(0.7, 0.1, 0.3, 1.0),
        V4(0.25, 0.06, 0.55, 1.0),
        V4(0.15, -0.08, 0.05, 1.7),
        V4(2.76, -0.06, 0.12, 1.0),
        V4(0.60, -0.04, 0.0, 1.0),
        V4(1.50, 0.04, 0.0, 1.0),
        V4(0.10, 1.10, 0.0, 1.0),
        V4(2.80, 0.0, 0.0, 1.0),
    ];
    const AT_TBL: [V2; 10] = [
        V2(0.0, 0.0),
        V2(0.0, -0.6),
        V2(-0.7, -0.15),
        V2(0.0, 0.0),
        V2(0.0, 0.35),
        V2(0.0, 0.2),
        V2(0.0, 0.0),
        V2(0.0, 0.0),
        V2(0.0, 0.0),
        V2(0.0, 0.0),
    ];
    let idx = view.min(9);
    let q = TURN_TBL[idx];
    let a = AT_TBL[idx];
    let tilt = if idx == 3 { roll * 0.33 } else { roll };
    Pose {
        turn: v4(q.0 * side, q.1, q.2 * side, q.3),
        at: v4(a.0 * side, a.1, tilt, 0.0),
    }
}

impl EmojiTunnelState {
    fn random(ctx: &UpdateContext, n: u32) -> f32 {
        rv_unit(ctx.frame.seed.wrapping_mul(2654435761).wrapping_add(n))
    }

    fn set_colours(&mut self, ctx: &UpdateContext) {
        for (k, slot) in self.colours.iter_mut().enumerate() {
            let c = colour_made(k);
            *slot = v4(c.0, c.1, c.2, 0.0);
        }
        let mut hue_of = v3(
            prm(ctx, PM_TINT_RGB),
            prm(ctx, PM_TINT_RGB + 1),
            prm(ctx, PM_TINT_RGB + 2),
        );
        if prm(ctx, PM_PLAYER_COLOUR) > 0.5 && ctx.frame.accent.3 > 0.5 {
            hue_of = ctx.frame.accent.xyz();
        }
        let theme = rv_linear_to_oklab(hue_of);
        let h = theme.2.atan2(theme.1);
        let s0 = oklch(0.12, 0.03, h);
        let s1 = oklch(0.36, 0.14, h);
        let s2 = oklch(0.62, 0.19, h);
        let s3 = oklch(0.95, 0.03, h);
        self.theme_ramp[0] = v4(s0.0, s0.1, s0.2, 1.0);
        self.theme_ramp[1] = v4(s1.0, s1.1, s1.2, 1.0);
        self.theme_ramp[2] = v4(s2.0, s2.1, s2.2, 1.0);
        self.theme_ramp[3] = v4(s3.0, s3.1, s3.2, 1.0);

        let lp = if ctx.look.prev == 1 {
            1.0 - ctx.look.mix
        } else {
            0.0
        };
        let lt = if ctx.look.to == 1 { ctx.look.mix } else { 0.0 };
        self.colour = lp + lt;
    }

    fn moment_for(&self, ctx: &UpdateContext, id: V2) -> V2 {
        let count = self.moment_count as usize;
        let move_time = prm(ctx, PM_MOVE_TIME);
        for k in 0..count.min(MOMENTS) {
            let n = count - k;
            let e = self.moments[n % MOMENTS];
            let age = ctx.frame.time - e.0;
            if age > move_time {
                break;
            }
            if hash2(id + v2(n as f32 * 1.618, 3.1)) < e.2 {
                return v2(age, e.1);
            }
        }
        v2(1e3, 0.0)
    }

    fn push_moment(&mut self, t: f32, strength: f32, share: f32) {
        self.moment_count += 1.0;
        let idx = (self.moment_count as usize) % MOMENTS;
        self.moments[idx] = v4(t, strength, share.clamp(0.0, 1.0), 0.0);
    }

    fn kind_at(&self, ctx: &UpdateContext, slot: f32, q: usize) -> f32 {
        let id = v2(slot, q as f32 * 17.0);
        let h = hash2(id + V2::splat(0.7));
        let given = self.slot_set[slot_cell(slot)];
        let crowd_scale = if ctx.frame.quality < 0.30 {
            0.45
        } else if ctx.frame.quality < 0.60 {
            0.70
        } else {
            1.0
        };
        let badges = prm(ctx, PM_BADGES) * given.0 * crowd_scale;
        let cubes = prm(ctx, PM_CUBES) * crowd_scale;
        let sparks = prm(ctx, PM_SPARKS) * crowd_scale;
        let lights = prm(ctx, PM_LIGHTS) * crowd_scale;
        let mut kind = if q == 0 {
            if h < badges { BADGE } else { -1.0 }
        } else if q == 1 {
            if h < 0.5 * badges {
                BADGE
            } else if h < 0.5 * badges + 0.3 * cubes {
                CUBE
            } else {
                -1.0
            }
        } else {
            let mut k = if h < sparks {
                SPARK
            } else if h < sparks + 0.2 * cubes {
                CUBE
            } else {
                -1.0
            };
            if hash2(id + V2::splat(15.3)) < lights * given.1 {
                k = LIGHT;
            }
            k
        };
        if kind == BADGE && prm(ctx, PM_CONTENT) < 0.5 {
            kind = EMOJI;
        }
        kind
    }

    fn hide(&mut self, i: usize) {
        self.pos[i] = v4(0.0, 0.0, -1e6, 0.0);
        self.rx[i] = v4(1.0, 0.0, 0.0, -10.0);
    }

    fn place(&mut self, ctx: &UpdateContext, i: usize, slot: f32, q: usize) {
        let mut kind = self.kind_at(ctx, slot, q);
        if self.hero_on > 0.5 && slot == self.hero_slot && q as f32 == self.hero_q {
            kind = -1.0;
        }
        if kind < 0.0 {
            self.hide(i);
            return;
        }
        self.build(ctx, i, v2(slot, q as f32 * 17.0), kind, false);
    }

    fn hero_position(&self, size: f32) -> V3 {
        let z = 2.0 * size * self.focal / self.hero_share.max(0.05)
            * (1.0 - 0.05 * (1.0 - (1.0 - self.hero_push).powi(2)));
        let k = z / self.focal.max(0.05);
        self.cam_pos
            + self.cam_fwd * z
            + self.cam_right * (self.hero_at.0 * k)
            + self.cam_up * (self.hero_at.1 * k)
    }

    fn build(&mut self, ctx: &UpdateContext, i: usize, id: V2, kind: f32, hero: bool) {
        let t = self.phase;
        let slot = id.0;
        let z = (slot + hash2(id + V2::splat(1.1))) * SLOT_LEN;
        let th = hash2(id + V2::splat(2.2)) * TAU;
        let hr = hash2(id + V2::splat(3.3)).sqrt();
        let inner = prm(ctx, PM_INNER);
        let outer = prm(ctx, PM_OUTER);
        let obj_scale = if ctx.frame.quality < 0.30 {
            1.22
        } else if ctx.frame.quality < 0.60 {
            1.10
        } else {
            1.0
        };
        let badge_size = prm(ctx, PM_BADGE_SIZE) * obj_scale;

        let (r, mut size) = if kind == BADGE || kind == EMOJI {
            (
                mix(inner, outer, hr),
                if hash2(id + V2::splat(4.4)) > 0.65 {
                    0.85
                } else {
                    0.5
                } * badge_size,
            )
        } else if kind == CUBE {
            (
                mix(1.0, outer + 3.0, hr),
                mix(0.05, 0.12, hash2(id + V2::splat(4.4))),
            )
        } else if kind == LIGHT {
            (
                mix(inner, outer + 2.0, hr),
                mix(0.5, 0.9, hash2(id + V2::splat(4.4))),
            )
        } else {
            (
                mix(0.6, outer + 5.0, hr),
                mix(0.07, 0.2, hash2(id + V2::splat(4.4))),
            )
        };

        self.pos[i] = v4(r * th.cos(), r * th.sin(), z, size);
        if hero {
            let hp = self.hero_position(size);
            self.pos[i] = v4(hp.0, hp.1, hp.2, size);
        }

        let mut shape = 0.0;
        let m: [V3; 3] = if kind == BADGE && hero {
            let mut ax = self.cam_right;
            let mut ay = self.cam_up;
            let mut az = self.cam_fwd;
            let ty = (hash2(id + V2::splat(6.6)) - 0.5) * 0.4 + self.hero_turn;
            let tx = (hash2(id + V2::splat(8.8)) - 0.5) * 0.4;
            ax = turn_vec(ax, ay, ty);
            az = turn_vec(az, ay, ty);
            ay = turn_vec(ay, ax, tx);
            az = turn_vec(az, ax, tx);
            shape = 6.0;
            [ax, ay, az]
        } else if kind == BADGE {
            let ht = hash2(id + V2::splat(5.5));
            let mut b = (hash2(id + V2::splat(6.6)) - 0.5) * 1.1;
            if ht < prm(ctx, PM_TUMBLE) {
                let dir = if hash2(id + V2::splat(7.9)) < 0.5 {
                    -1.0
                } else {
                    1.0
                };
                b += t * mix(0.6, 1.6, hash2(id + V2::splat(7.7))) * dir;
            }
            let a = (hash2(id + V2::splat(8.8)) - 0.5) * 1.0;
            let c = (hash2(id + V2::splat(10.1)) - 0.5) * 0.5;
            shape = 6.0;
            turned(a, b, c)
        } else if kind == EMOJI {
            let way = if hash2(id + V2::splat(9.9)) < 0.5 {
                -1.0
            } else {
                1.0
            };
            let mut c = hash2(id + V2::splat(10.1)) * TAU
                + way
                    * (t * prm(ctx, PM_SPIN) * mix(0.4, 1.2, hash2(id + V2::splat(7.7)))
                        + prm(ctx, PM_ROCK) * self.kick);
            let act = (hash2(id + V2::splat(14.2)) * 6.0).floor();
            let heard = self.moment_for(ctx, id);
            let p = heard.0 / prm(ctx, PM_MOVE_TIME).max(0.05);
            let done = p.clamp(0.0, 1.0);
            let eased = done * done * (3.0 - 2.0 * done);
            let mut flip = V2::ZERO;
            if act < 0.5 {
                size *= 1.0 + 0.6 * heard.1 * (PI * (p * 1.6).clamp(0.0, 1.0)).sin();
            } else if act < 1.5 {
                c += way * TAU * (1.0 - (1.0 - done).powi(3));
            } else if act < 2.5 {
                flip.1 = way * TAU * eased;
            } else if act < 3.5 {
                flip.0 = way * TAU * eased;
            } else if act < 4.5 {
                let offset =
                    self.cam_up * (size * 0.8 * heard.1 * (PI * (p * 1.4).clamp(0.0, 1.0)).sin());
                let cur = self.pos[i].xyz() + offset;
                self.pos[i] = v4(cur.0, cur.1, cur.2, size);
            } else {
                flip.1 = 0.7 * heard.1 * (done * (3.0 * PI)).sin() * (1.0 - done);
            }
            if hero {
                flip.1 += self.hero_turn;
            }
            let mut ax = self.cam_right * c.cos() + self.cam_up * c.sin();
            let mut ay = self.cam_up * c.cos() - self.cam_right * c.sin();
            let mut az = self.cam_fwd;
            ax = turn_vec(ax, ay, flip.1);
            az = turn_vec(az, ay, flip.1);
            ay = turn_vec(ay, ax, flip.0);
            az = turn_vec(az, ax, flip.0);
            self.pos[i].3 = size;
            [ax, ay, az]
        } else if kind == LIGHT {
            [v3(1.0, 0.0, 0.0), v3(0.0, 1.0, 0.0), v3(0.0, 0.0, 1.0)]
        } else {
            turned(
                hash2(id + V2::splat(5.5)) * TAU + t * 1.3,
                hash2(id + V2::splat(6.6)) * TAU + t * 0.9,
                hash2(id + V2::splat(8.8)) * TAU,
            )
        };

        self.rx[i] = v4(m[0].0, m[0].1, m[0].2, kind * 10.0 + shape);
        let ry_w = if kind == LIGHT {
            0.8 + 0.4 * hash2(id + V2::splat(16.6))
        } else {
            look_of(id)
        };
        self.ry[i] = v4(m[1].0, m[1].1, m[1].2, ry_w);
        let crest = (hash2(id + V2::splat(13.1)) * CRESTS).floor();
        let mut last = crest
            + if hash2(id + V2::splat(9.9)) < 0.5 {
                16.0
            } else {
                0.0
            };
        if kind == EMOJI {
            last = (hash2(id + V2::splat(13.1)) * 64.0).floor();
        }
        self.rz[i] = v4(m[2].0, m[2].1, m[2].2, last);
    }

    fn project(&mut self, ctx: &UpdateContext, i: usize) {
        let p = self.pos[i];
        let kind = (self.rx[i].3 / 10.0).floor();
        if p.3 <= 0.0 {
            self.scr[i] = v4(0.0, 0.0, -1.0, -1.0);
            return;
        }
        let v = p.xyz() - self.cam_pos;
        let zc = v.dot(self.cam_fwd);
        let scale = if kind == CUBE {
            FLAKE_HALF_EXTENTS.length()
        } else if kind == BADGE {
            1.25
        } else if kind == EMOJI {
            1.42
        } else {
            1.0
        };
        let bound = p.3 * scale;
        if zc < -bound
            || (kind == SPARK && zc < 1.0)
            || (kind == LIGHT && zc < 3.0)
            || (kind == CUBE && zc < 0.8)
        {
            self.scr[i] = v4(0.0, 0.0, -1.0, -1.0);
            return;
        }
        let aspect = ctx.frame.aspect;
        let res_y = ctx.frame.resolution.1.max(1.0);
        let (c, rad) = if zc > bound * 1.05 {
            let c = v2(v.dot(self.cam_right), v.dot(self.cam_up)) * (self.focal / zc);
            let mut rad = self.focal * bound / (zc * zc - bound * bound).sqrt();
            if kind == CUBE {
                let t = bound / zc;
                let t2 = 1.0 - t * t;
                rad = t * (t * c.length() + (c.dot(c) + self.focal * self.focal * t2).sqrt()) / t2;
            }
            if kind == SPARK {
                rad = (rad * 3.0).max(4.0 / res_y);
            }
            if kind == LIGHT {
                rad = rad.max(LIGHT_LEAST / res_y);
            }
            (c, rad)
        } else {
            (V2::ZERO, 10.0)
        };
        self.scr[i] = v4(c.0, c.1, rad, zc);
        if c.0.abs() - rad > aspect * 0.5 || c.1.abs() - rad > 0.5 {
            return;
        }
        let lo = screen_uv(c + v2(-rad, rad), aspect);
        let hi = screen_uv(c + v2(rad, -rad), aspect);
        let x0 = (lo.0 * TX as f32).floor().clamp(0.0, (TX - 1) as f32) as usize;
        let x1 = (hi.0 * TX as f32).floor().clamp(0.0, (TX - 1) as f32) as usize;
        let y0 = (lo.1 * TY as f32).floor().clamp(0.0, (TY - 1) as f32) as usize;
        let y1 = (hi.1 * TY as f32).floor().clamp(0.0, (TY - 1) as f32) as usize;
        let tile_list_cap = if ctx.frame.quality < 0.30 {
            8
        } else if ctx.frame.quality < 0.60 {
            16
        } else {
            LIST
        };
        for ty in y0..=y1 {
            for tx in x0..=x1 {
                let k = ty * TX + tx;
                let n = self.tile_n[k] as usize;
                if n < tile_list_cap {
                    self.tile[k * LIST + n] = i as u32;
                    self.tile_n[k] = (n + 1) as u32;
                }
            }
        }
    }

    fn choose_hero(&mut self, ctx: &UpdateContext, fill: usize) {
        let main = if prm(ctx, PM_CONTENT) < 0.5 {
            EMOJI
        } else {
            BADGE
        };
        if fill <= 1 {
            self.hero_used = [-1.0; 4];
        }
        let here = (self.s / SLOT_LEN).floor();
        let shot_n = (ctx.shot.seed * 9973.0).max(0.0) as u32;
        let start = (30.0 * Self::random(ctx, 300 + 7 * shot_n + fill as u32)) as usize;
        let mut found = false;
        let mut id = V2::ZERO;
        for n in 0..60 {
            if found {
                break;
            }
            let slot = here + 5.0 + ((start + n) % 30) as f32;
            let q = n % 3;
            if self.kind_at(ctx, slot, q) == main {
                let c = v2(slot, q as f32 * 17.0);
                let p = picture_of(c, main);
                let mut fresh = true;
                for used in self.hero_used.iter().take(fill.saturating_sub(1)) {
                    if *used == p {
                        fresh = false;
                    }
                }
                if fresh {
                    id = c;
                    found = true;
                }
            }
        }
        self.hero_slot = if found { id.0 } else { -1e9 };
        self.hero_q = if found { id.1 / 17.0 } else { 0.0 };
        if !found {
            for m in 0..200 {
                let c = v2(5000.0 + 37.0 * (m as u32 + 11 * shot_n) as f32, 0.0);
                let p = picture_of(c, main);
                let mut fresh = true;
                for used in self.hero_used.iter().take(fill.saturating_sub(1)) {
                    if *used == p {
                        fresh = false;
                    }
                }
                id = c;
                if fresh {
                    break;
                }
            }
        }
        self.hero_id = id;
        self.hero_used[(fill - 1).min(3)] = picture_of(id, main);
        self.hero_push = 0.0;
    }

    fn pose_now(&self, t: f32) -> Pose {
        let to = pose_of(self.view as usize, self.side, self.roll_to);
        let k = ((t - self.last_view) / self.glide.max(1e-3)).clamp(0.0, 1.0);
        let e = k * k * k * (k * (k * 6.0 - 15.0) + 10.0);
        Pose {
            turn: self.set_off.turn + (to.turn - self.set_off.turn) * e,
            at: self.set_off.at + (to.at - self.set_off.at) * e,
        }
    }

    pub fn update(&mut self, ctx: &mut UpdateContext) -> Vec<f32> {
        let dt = ctx.dt();
        let t = ctx.frame.time;
        let flight = inp(ctx, IN_FLIGHT);
        let audible = inp(ctx, IN_AUDIBLE);
        if ctx.frame.first {
            self.s = flight * ctx.frame.song;
            self.phase = ctx.frame.song;
            self.speed = flight;
            self.step_age = 1000.0;
            self.bar_age = 1000.0;
        }

        self.phase += dt * audible;
        let heard = audible > 0.3;

        self.note_rate *= (-dt / 2.0).exp();
        let note = inp(ctx, IN_NOTE);
        if note > 0.0 && heard {
            self.push_moment(
                t,
                note.max(0.3),
                prm(ctx, PM_MELODY) * (self.note_rate / 4.0).clamp(0.0, 1.0),
            );
            self.note_rate += 0.5;
        }

        let busy = (self.note_rate / 4.0).clamp(0.0, 1.0);
        let crowd_by_energy = inp(ctx, IN_CROWD_BY_ENERGY);
        let share = mix(
            1.0,
            crowd_by_energy * mix(0.75, 1.25, busy),
            prm(ctx, PM_CROWD),
        );

        let tempo = inp(ctx, IN_TEMPO).max(20.0);
        let beat_len = 60.0 / tempo;
        self.step_age = (self.step_age + dt).min(1000.0);
        self.bar_age = if inp(ctx, IN_BAR_LINE) > 0.5 {
            0.0
        } else {
            (self.bar_age + dt).min(1000.0)
        };
        if inp(ctx, IN_HIT) > 0.5
            && heard
            && (ctx.music.beats > 0 || self.step_age >= 0.5 * beat_len)
        {
            self.count += ctx.music.beats.max(1) as f32;
            self.step_age = 0.0;
            let bar = if self.bar_age < 0.12 { 1.5 } else { 1.0 };
            self.push_moment(
                t,
                mix(0.6, 1.1, inp(ctx, IN_ENERGY)) * ctx.music.beat_weight(),
                prm(ctx, PM_DANCE) * mix(0.35, 1.0, inp(ctx, IN_ENERGY)) * bar,
            );
        }
        self.kick = (-self.step_age / 0.25).exp();
        self.surge = (-self.step_age / 0.3).exp();
        let arrived = (self.step_age / 0.15).clamp(0.0, 1.0);
        self.turn_val =
            self.count - 1.0 + (1.0 - (-3.0 * arrived).exp()) / (1.0 - (-3.0_f32).exp());

        let want =
            flight * (1.0 + prm(ctx, PM_ENERGY_SPEED) * (mix(0.6, 1.4, inp(ctx, IN_ENERGY)) - 1.0));
        self.speed += (want - self.speed) * (1.0 - (-dt / 0.6).exp());
        self.s += self.speed * (1.0 + prm(ctx, PM_SURGE) * self.surge) * dt;

        if ctx.frame.first {
            self.view = ctx.shot.index as f32;
            self.side = if ctx.shot.seed < 0.5 { -1.0 } else { 1.0 };
            self.roll_to = ctx.shot.roll;
            self.set_off = pose_of(self.view as usize, self.side, self.roll_to);
            self.last_view = t;
            self.glide = 1.0;
            self.cuts = ctx.shot.cuts;
            self.hero_on = if self.view > 5.5 { 1.0 } else { 0.0 };
            if self.view > 5.5 {
                self.choose_hero(ctx, (self.view as usize).saturating_sub(5));
            }
        }

        let bar_time = inp(ctx, IN_METER).max(1.0) * 60.0 / tempo;
        let mut go = -1.0;
        let mut glide = 1.0;
        if ctx.shot.cuts != self.cuts {
            go = ctx.shot.index as f32;
            if go == 0.0 && ctx.shot.seed < 0.5 {
                self.side = -self.side;
            }
            self.roll_to = ctx.shot.roll;
            glide = prm(ctx, PM_GLIDE_BARS) * bar_time;
            if ctx.shot.length >= 0.0 {
                glide = glide.min(0.5 * ctx.shot.length);
            }
            glide = glide.max(0.25);
            if ctx.shot.hard == 1 {
                glide = 0.001;
            }
        }
        self.cuts = ctx.shot.cuts;
        if go >= 0.0 {
            self.set_off = self.pose_now(t);
            self.view = go;
            self.last_view = t;
            self.glide = glide;
            self.hero_on = if go > 5.5 { 1.0 } else { 0.0 };
            if go > 5.5 {
                self.side = if ctx.shot.seed < 0.5 { -1.0 } else { 1.0 };
                self.choose_hero(ctx, (go as usize).saturating_sub(5));
            }
        }

        let pose = self.pose_now(t);
        let ph = self.phase;
        let drift = v3(
            0.03 * (ph * 0.21).sin(),
            0.015 * (ph * 0.17 + 1.0).sin(),
            0.04 * (ph * 0.13 + 2.0).sin(),
        ) * prm(ctx, PM_DRIFT);
        let yaw = pose.turn.0 + drift.0;
        let pitch = pose.turn.1 + drift.1;
        let roll = pose.turn.2 + pose.at.2 + drift.2;
        self.cam_pos = v3(pose.at.0, pose.at.1, self.s);
        let fwd = v3(
            yaw.sin() * pitch.cos(),
            pitch.sin(),
            yaw.cos() * pitch.cos(),
        );
        let right0 = v3(0.0, 1.0, 0.0).cross(fwd).normalize();
        let up0 = fwd.cross(right0);
        self.cam_fwd = fwd;
        self.cam_right = right0 * roll.cos() + up0 * roll.sin();
        self.cam_up = up0 * roll.cos() - right0 * roll.sin();
        self.focal = prm(ctx, PM_FOCAL) * pose.turn.3;

        self.set_colours(ctx);

        self.tile_n.fill(0);

        if self.hero_on > 0.5 {
            let fill = ((self.view as usize).saturating_sub(5)).clamp(1, 4);
            let look = BURST_LOOK[fill - 1];
            let at = BURST_AT[fill - 1];
            self.hero_turn = look.3 * self.side;
            self.hero_at = v2(at.0 * self.side, at.1);
            let max_share = if fill == 4 { 0.96 } else { 0.64 } * ctx.frame.aspect;
            self.hero_share = look.2.min(max_share);
            self.hero_push = (self.hero_push + dt * audible / beat_len.max(0.2)).min(1.0);
            let kind = if prm(ctx, PM_CONTENT) < 0.5 {
                EMOJI
            } else {
                BADGE
            };
            self.build(ctx, HERO, self.hero_id, kind, true);
        } else {
            self.hide(HERO);
        }
        self.project(ctx, HERO);

        let here = (self.s / SLOT_LEN).floor();
        let away = fwd.2.clamp(-1.0, 1.0).acos();
        let base = here - 4.0 - ((SLOTS - 8) as f32 * smoothstep(1.1, 2.04, away)).floor();
        let farthest = here + SLOTS as f32 - 5.0;
        if ctx.frame.first {
            self.last_slot = here - SLOTS as f32 - 1.0;
        }
        let mut n = (self.last_slot + 1.0).max(here - SLOTS as f32);
        while n <= farthest {
            self.slot_set[slot_cell(n)] = v2(share, crowd_by_energy);
            n += 1.0;
        }
        self.last_slot = self.last_slot.max(farthest);

        for j in 0..SLOTS {
            for q in 0..PER {
                let i = j * PER + q;
                self.place(ctx, i, base + j as f32, q);
                self.project(ctx, i);
            }
        }

        self.to_state_vec()
    }

    fn to_state_vec(&self) -> Vec<f32> {
        let csr_len: usize = self.tile_n.iter().map(|&n| n as usize).sum();
        let mut out = Vec::with_capacity(4280 + csr_len);
        // 0..4: phase, turn, colour, focal
        out.extend_from_slice(&[self.phase, self.turn_val, self.colour, self.focal]);
        // 4..20: cam_pos, cam_fwd, cam_right, cam_up (vec4 each)
        out.extend_from_slice(&[self.cam_pos.0, self.cam_pos.1, self.cam_pos.2, 0.0]);
        out.extend_from_slice(&[self.cam_fwd.0, self.cam_fwd.1, self.cam_fwd.2, 0.0]);
        out.extend_from_slice(&[self.cam_right.0, self.cam_right.1, self.cam_right.2, 0.0]);
        out.extend_from_slice(&[self.cam_up.0, self.cam_up.1, self.cam_up.2, 0.0]);
        // 20..116: colours[0..24]
        for c in &self.colours {
            out.extend_from_slice(&[c.0, c.1, c.2, c.3]);
        }
        // 116..132: theme_ramp[0..4]
        for r in &self.theme_ramp {
            out.extend_from_slice(&[r.0, r.1, r.2, r.3]);
        }
        // 132..904: pos[0..193]
        for p in &self.pos {
            out.extend_from_slice(&[p.0, p.1, p.2, p.3]);
        }
        // 904..1676: rx[0..193]
        for v in &self.rx {
            out.extend_from_slice(&[v.0, v.1, v.2, v.3]);
        }
        // 1676..2448: ry[0..193]
        for v in &self.ry {
            out.extend_from_slice(&[v.0, v.1, v.2, v.3]);
        }
        // 2448..3220: rz[0..193]
        for v in &self.rz {
            out.extend_from_slice(&[v.0, v.1, v.2, v.3]);
        }
        // 3220..3992: scr[0..193]
        for v in &self.scr {
            out.extend_from_slice(&[v.0, v.1, v.2, v.3]);
        }
        // 3992..4280: tile_meta[0..144] = (csr_offset, solid_count + fx_count * 64)
        // 4280..: compact lossless CSR item list partitioned per tile as
        //   [solid/emoji items sorted front-to-back by zc | SPARK/LIGHT items in original order]
        let mut csr_items: Vec<f32> = Vec::with_capacity(csr_len);
        let mut solids: [usize; LIST] = [0; LIST];
        let mut fxs: [usize; LIST] = [0; LIST];
        for k in 0..TILES {
            let cnt = self.tile_n[k] as usize;
            let row_start = k * LIST;
            let mut solid_cnt = 0usize;
            let mut fx_cnt = 0usize;
            for j in 0..cnt {
                let item = self.tile[row_start + j] as usize;
                let kind = (self.rx[item].3 / 10.0).floor();
                if kind == SPARK || kind == LIGHT {
                    fxs[fx_cnt] = item;
                    fx_cnt += 1;
                } else {
                    solids[solid_cnt] = item;
                    solid_cnt += 1;
                }
            }
            solids[..solid_cnt].sort_by(|&a, &b| self.scr[a].3.total_cmp(&self.scr[b].3));
            let cursor = csr_items.len();
            out.push(cursor as f32);
            out.push((solid_cnt + fx_cnt * 64) as f32);
            for &item in &solids[..solid_cnt] {
                csr_items.push(item as f32);
            }
            for &item in &fxs[..fx_cnt] {
                csr_items.push(item as f32);
            }
        }
        out.extend_from_slice(&csr_items);
        out
    }
}

#[cfg(test)]
mod tests {
    use crate::builtin;
    use crate::rhythm::Rhythm;
    use crate::scene::{DeviceTier, FrameInput, Scene};
    use std::time::Instant;

    #[test]
    fn emoji_tunnel_manifest_and_120_frames() {
        let b = builtin::find("Emoji Tunnel").expect("Emoji Tunnel scene");
        let mut scene = Scene::load_from(b.source, 48000).unwrap();
        let rhythm = Rhythm::default();
        let mut last_state = Vec::new();

        for i in 0..120 {
            let t = i as f64 / 60.0;
            let step = scene.step(
                &FrameInput {
                    time: t,
                    rhythm: &rhythm,
                    chart: None,
                    song: (t, true),
                    song_chart: None,
                    song_seed: Some(0x1234_5678),
                    accent: Some([0.3, 0.6, 0.9]),
                    resolution: [1280.0, 720.0],
                    covers_count: 0,
                    wall: Instant::now(),
                    local_time: None,
                    cover_bytes: None,
                    tier: DeviceTier::T3,
                },
                1.0,
            );
            assert_eq!(
                step.params.len(),
                29,
                "unexpected emoji-tunnel param float count"
            );
            assert!(step.state.len() >= 4280 && step.state.len() <= 64_512);
            assert!(
                step.state.iter().all(|v| v.is_finite()),
                "frame {i} non-finite"
            );
            if i == 119 {
                last_state = step.state;
            }
        }
        assert!(last_state.iter().any(|&v| v != 0.0));

        // Verify partitioned CSR tile layout: [solids sorted by ascending zc | SPARK/LIGHT].
        let mut total_solids = 0usize;
        let mut total_fxs = 0usize;
        for tile_k in 0..super::TILES {
            let csr_off = last_state[3992 + tile_k * 2] as usize;
            let packed = last_state[3992 + tile_k * 2 + 1].round() as usize;
            let fx_cnt = packed / 64;
            let solid_cnt = packed % 64;
            assert!(solid_cnt + fx_cnt <= super::LIST);
            total_solids += solid_cnt;
            total_fxs += fx_cnt;
            let mut prev_zc = f32::NEG_INFINITY;
            for j in 0..solid_cnt {
                let item = last_state[4280 + csr_off + j].round() as usize;
                let rx_w = last_state[904 + item * 4 + 3];
                let kind = (rx_w / 10.0).floor();
                assert!(
                    kind != super::SPARK && kind != super::LIGHT,
                    "solid partition contained SPARK/LIGHT"
                );
                let zc = last_state[3220 + item * 4 + 3];
                assert!(zc >= prev_zc, "solids not sorted front-to-back");
                prev_zc = zc;
            }
            for j in 0..fx_cnt {
                let item = last_state[4280 + csr_off + solid_cnt + j].round() as usize;
                let rx_w = last_state[904 + item * 4 + 3];
                let kind = (rx_w / 10.0).floor();
                assert!(
                    kind == super::SPARK || kind == super::LIGHT,
                    "fx partition contained non-SPARK/LIGHT"
                );
            }
        }
        assert!(total_solids > 0, "expected solid/emoji tile items");
        assert!(total_fxs > 0, "expected spark/light tile items");
    }
}
