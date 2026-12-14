//! 1:1 CPU state simulation port of `HEAD:visualizer/scenes/torii-sea/{state.wgsl,update.wgsl}`
//! with compact lossless CSR tile list serialization.

use std::f32::consts::{PI, TAU};

use crate::scene::rv::{
    UpdateContext, V2, V3, V4, fract, mix, rv_approach, rv_linear_to_oklab, rv_rotate, rv_unit,
    smoothstep, v2, v3, v4,
};

const TORII: usize = 384;
const TX: usize = 32;
const TY: usize = 18;
const TILES: usize = TX * TY;
const LIST: usize = 96;

const SPIRITS: usize = 5;
const POINTS: usize = 40;
const CHUNK: usize = 5;
const MAX_STATE_FLOATS: usize = 64_512;

// Inputs order from torii-sea/scene.toml (28 inputs).
const IN_BEAT: usize = 0;
const IN_TICK: usize = 1;
const IN_CUE: usize = 2;
const IN_BAR_LINE: usize = 3;
const IN_LIFT: usize = 4;
const IN_IMPACT: usize = 5;
const IN_SURGE_ENV: usize = 6;
const IN_SWELL_LIFT: usize = 7;
const IN_SWELL_HIT: usize = 8;
const IN_BEAT_NO: usize = 9;
const IN_BEAT_POS: usize = 10;
const IN_CLOCK: usize = 11;
const IN_BAR: usize = 12;
const IN_TEMPO: usize = 13;
const IN_PACE: usize = 14;
const IN_METER: usize = 15;
const IN_LOCKED: usize = 16;
const IN_MORE_SPIRITS: usize = 17;
const IN_BLOOM: usize = 18;
const IN_KICK: usize = 19;
const IN_SNARE_HIT: usize = 20;
const IN_BAND_LOW: usize = 21;
const IN_BAND_MID: usize = 22;
const IN_BAND_HIGH: usize = 23;
const IN_WAVE: usize = 24;
const IN_ENERGY: usize = 25;
const IN_AUDIBLE: usize = 26;
const IN_PATTERN: usize = 27;

// Param float offsets from torii-sea/scene.toml (76 params -> 78 floats).
const P_HITS: usize = 0;
const P_KICK_DECAY: usize = 1;
const P_BEAT_LOCK: usize = 2;
const P_LANTERNS: usize = 3;
const P_LANTERN_SWING: usize = 4;
const P_SEA_BEATS: usize = 5;
const P_WAVE_KICK: usize = 6;
const P_GLOW: usize = 7;
const P_MODE: usize = 8;
const P_MIN_SPIRITS: usize = 9;
const P_MODE_BARS: usize = 10;
const P_SPREAD: usize = 11;
const P_PINCH: usize = 12;
const P_ORBIT: usize = 13;
const P_STAGGER: usize = 14;
const P_STIFF: usize = 15;
const P_DAMP: usize = 16;
const P_WEAVE: usize = 17;
const P_BREATHE: usize = 18;
const P_POSE_BEATS: usize = 19;
const P_KICK_BURST: usize = 20;
const P_ENERGY_MOTION: usize = 21;
const P_WANDER: usize = 22;
const P_TRIP_CHANCE: usize = 23;
const P_SURGE: usize = 24;
const P_SURGE_DECAY: usize = 25;
const P_REACT: usize = 26;
const P_FLICK: usize = 27;
const P_LEAP: usize = 28;
const P_LEAP_TIME: usize = 29;
const P_TRAIL_TIME: usize = 30;
const P_TRAIL_WIDTH: usize = 31;
const P_TWIST: usize = 32;
const P_ZIGZAG: usize = 33;
const P_TRAIL_FADE: usize = 34;
const P_TRAIL_GLOW: usize = 35;
const P_GLITTER_AMOUNT: usize = 36;
const P_GLITTER_SIZE: usize = 37;
const P_FLAKE_FALL: usize = 38;
const P_CRUISE: usize = 39;
const P_ENERGY_SPEED: usize = 40;
const P_THROUGH: usize = 41;
const P_REAR_HEIGHT: usize = 42;
const P_HIGH: usize = 43;
const P_SIDE_OFFSET: usize = 44;
const P_CAM_DIST: usize = 45;
const P_SPACING: usize = 46;
const P_WINDING: usize = 47;
const P_STONE: usize = 48;
const P_OLD: usize = 49;
const P_BROKEN: usize = 50;
const P_LINE_JITTER: usize = 51;
const P_LINE_RUIN: usize = 52;
const P_LINE_CROOKED: usize = 53;
const P_MISSING: usize = 54;
const P_SCATTER: usize = 55;
const P_SUNK: usize = 56;
const P_STRAY_REACH: usize = 57;
const P_STRAYS: usize = 58;
const P_GRAND_EVERY: usize = 59;
const P_WAVE_HEIGHT: usize = 60;
const P_WAVE_ENERGY: usize = 61;
const P_SWELL: usize = 62;
const P_STACKS: usize = 63;
const P_LIGHT_MODE: usize = 64;
const P_SHADOWS: usize = 65;
const P_SPIRIT_LIGHT: usize = 66;
const P_FACET: usize = 67;
const P_FACET_ROUGH: usize = 68;
const P_EXPOSURE: usize = 69;
const P_SEA_LOOK: usize = 70;
const P_MARK_SIZE: usize = 71;
const P_MARK_GLOW: usize = 72;
const P_PLAYER_COLOUR: usize = 73;
const P_THEME: usize = 74; // 74, 75, 76
const P_COLOURFUL: usize = 77;

#[allow(dead_code)]
const _UNUSED_CONSTS_OK: usize = P_HITS
    + P_LANTERNS
    + P_LANTERN_SWING
    + P_GLOW
    + P_SURGE_DECAY
    + P_TRAIL_FADE
    + P_TRAIL_GLOW
    + P_STACKS
    + P_LIGHT_MODE
    + P_SHADOWS
    + P_SPIRIT_LIGHT
    + P_FACET
    + P_FACET_ROUGH
    + P_MARK_SIZE
    + P_MARK_GLOW
    + P_COLOURFUL
    + P_KICK_DECAY;

#[derive(Clone, Copy, Default)]
struct Gate {
    kind: f32,
    broken: f32,
    size: f32,
    x: f32,
    z: f32,
    base: f32,
    lean: f32,
    here: f32,
    turn: f32,
    askew: f32,
    lod: f32,
}

#[derive(Clone, Copy)]
struct Camera {
    pos: V3,
    fwd: V3,
    right: V3,
    up: V3,
    kx: f32,
    ky: f32,
}

pub struct ToriiSeaState {
    cam_pos: V3,
    roll: f32,
    cam_fwd: V3,
    lens: f32,
    s: f32,
    vel: f32,
    vtarget: f32,
    kick: f32,
    view: f32,
    cuts_seen: f32,
    lat: f32,
    wave: f32,
    swell: f32,
    swell_phase: f32,
    sea_gen: f32,
    sea_amp: f32,
    sea_last: f32,
    theme_hue: f32,
    /// Light and colours for this frame (`LOOK_BLOCK` floats at 220).
    look_block: [f32; LOOK_BLOCK],
    pattern_seen: f32,
    per_beat: f32,
    surge: f32,
    flick: f32,
    leap: f32,
    leap_power: f32,
    mode: f32,
    last_mode: f32,
    count: f32,
    slot: u32,
    until: f32,
    written: f32,
    cam_right: V3,
    cam_up: V3,
    spirit: [V4; SPIRITS],
    spirit_vel: [V4; SPIRITS],
    trip: [V4; SPIRITS],
    trip_len: [V4; SPIRITS],
    path: Vec<V4>,
    ribbon: Vec<V4>,
    ribbon_z: Vec<V4>,
    ribbon_n: Vec<V4>,
    flake: Vec<V4>,
    flake_n: Vec<V4>,
    bounds: [V4; SPIRITS],
    chunks: [V4; 40],
    torii_a: Vec<V4>,
    torii_b: Vec<V4>,
    torii_c: Vec<V4>,
    torii_n: u32,
    tile_n: [u32; TILES],
    tile: Vec<u32>,
}

impl Default for ToriiSeaState {
    fn default() -> Self {
        Self {
            cam_pos: V3::ZERO,
            roll: 0.0,
            cam_fwd: v3(0.0, 0.0, 1.0),
            lens: 1.0,
            s: 0.0,
            vel: 8.0,
            vtarget: 8.0,
            kick: 0.0,
            view: 0.0,
            cuts_seen: 0.0,
            lat: 1.0,
            wave: 0.6,
            swell: 0.0,
            swell_phase: 0.0,
            sea_gen: 0.0,
            sea_amp: 0.6,
            sea_last: 0.0,
            theme_hue: 0.0,
            look_block: [0.0; LOOK_BLOCK],
            pattern_seen: -2.0,
            per_beat: 0.0,
            surge: 0.0,
            flick: 0.0,
            leap: 0.0,
            leap_power: 0.0,
            mode: 0.0,
            last_mode: 0.0,
            count: 3.0,
            slot: 0,
            until: 0.0,
            written: 0.0,
            cam_right: v3(1.0, 0.0, 0.0),
            cam_up: v3(0.0, 1.0, 0.0),
            spirit: [V4::default(); SPIRITS],
            spirit_vel: [V4::default(); SPIRITS],
            trip: [V4::default(); SPIRITS],
            trip_len: [V4::default(); SPIRITS],
            path: vec![V4::default(); SPIRITS * POINTS],
            ribbon: vec![V4::default(); SPIRITS * POINTS],
            ribbon_z: vec![V4::default(); SPIRITS * POINTS],
            ribbon_n: vec![V4::default(); SPIRITS * POINTS * 2],
            flake: vec![V4::default(); SPIRITS * POINTS],
            flake_n: vec![V4::default(); SPIRITS * POINTS],
            bounds: [V4::default(); SPIRITS],
            chunks: [V4::default(); 40],
            torii_a: vec![V4::default(); TORII],
            torii_b: vec![V4::default(); TORII],
            torii_c: vec![V4::default(); TORII],
            torii_n: 0,
            tile_n: [0; TILES],
            tile: vec![0; TILES * LIST],
        }
    }
}

#[inline]
fn hash2(p: V2) -> f32 {
    let mut p3 = V3(p.0 * 0.1031, p.1 * 0.1031, p.0 * 0.1031);
    p3 = V3(fract(p3.0), fract(p3.1), fract(p3.2));
    let d = p3.dot(V3(p3.1 + 33.33, p3.2 + 33.33, p3.0 + 33.33));
    p3 = V3(p3.0 + d, p3.1 + d, p3.2 + d);
    fract((p3.0 + p3.1) * p3.2)
}

#[inline]
fn p_at(params: &[f32], idx: usize) -> f32 {
    params.get(idx).copied().unwrap_or(0.0)
}

#[inline]
fn i_at(inputs: &[f32], idx: usize) -> f32 {
    inputs.get(idx).copied().unwrap_or(0.0)
}

#[inline]
fn path_x(z: f32, params: &[f32]) -> f32 {
    let w = p_at(params, P_WINDING);
    w * (7.0 * (z * 0.011).sin() + 3.5 * (z * 0.027 + 1.3).sin() + 1.2 * (z * 0.061 + 0.4).sin())
}

#[inline]
fn path_dx(z: f32, params: &[f32]) -> f32 {
    let w = p_at(params, P_WINDING);
    w * (7.0 * 0.011 * (z * 0.011).cos()
        + 3.5 * 0.027 * (z * 0.027 + 1.3).cos()
        + 1.2 * 0.061 * (z * 0.061 + 0.4).cos())
}

#[inline]
fn kind_of(i: f32, salt: f32, params: &[f32]) -> f32 {
    let r = hash2(v2(i, 3.7 + salt));
    let stone = p_at(params, P_STONE);
    let old = p_at(params, P_OLD);
    if r < stone {
        1.0
    } else if r < stone + old {
        2.0
    } else {
        0.0
    }
}

#[inline]
fn gate_z(i: f32, params: &[f32]) -> f32 {
    (i + (hash2(v2(i, 33.1)) - 0.5) * p_at(params, P_LINE_JITTER)) * p_at(params, P_SPACING)
}

fn gate_pos(z: f32, params: &[f32]) -> f32 {
    let spacing = p_at(params, P_SPACING);
    let mut i = (z / spacing).floor();
    if gate_z(i, params) > z {
        i -= 1.0;
    } else if gate_z(i + 1.0, params) <= z {
        i += 1.0;
    }
    let a = gate_z(i, params);
    let b = gate_z(i + 1.0, params);
    i + ((z - a) / (b - a).max(1e-3)).clamp(0.0, 1.0)
}

fn gate(i: f32, params: &[f32]) -> Gate {
    let mut g = Gate {
        kind: kind_of(i, 0.0, params),
        broken: 0.0,
        size: mix(0.85, 1.5, hash2(v2(i, 6.6)).powf(1.3)),
        z: gate_z(i, params),
        x: 0.0,
        base: -mix(0.3, 1.8, hash2(v2(i, 1.3))),
        lean: (hash2(v2(i, 4.8)) - 0.5) * 0.04,
        here: 1.0,
        turn: 0.0,
        askew: 0.0,
        lod: 0.0,
    };
    g.x = path_x(g.z, params) + (hash2(v2(i, 2.2)) - 0.5) * 2.0 * p_at(params, P_SCATTER);
    g.base = g.base.max(p_at(params, P_THROUGH) + 1.0 - 4.28 * g.size);
    let r = hash2(v2(i, 21.3));
    if r < p_at(params, P_LINE_CROOKED) {
        g.lean = (hash2(v2(i, 22.1)) - 0.5) * 0.36;
        g.turn = (hash2(v2(i, 23.4)) - 0.5) * 0.6;
        g.askew = (hash2(v2(i, 24.2)) - 0.5) * 0.3;
    }
    let b = hash2(v2(i, 25.7));
    let line_ruin = p_at(params, P_LINE_RUIN);
    g.broken = if b < line_ruin * 0.25 {
        3.0
    } else if b < line_ruin * 0.6 {
        2.0
    } else if b < line_ruin {
        1.0
    } else {
        0.0
    };
    let grand_every = p_at(params, P_GRAND_EVERY);
    let grand = grand_every > 0.5 && i - grand_every * (i / grand_every).floor() < 0.5;
    if grand {
        g.size = 1.8;
        g.kind = 0.0;
        g.broken = 0.0;
        g.base = -0.6;
        g.x = path_x(g.z, params);
        g.lean = 0.0;
        g.turn = 0.0;
        g.askew = 0.0;
    }
    g.here = if hash2(v2(i, 5.3)) > p_at(params, P_MISSING) || grand {
        1.0
    } else {
        0.0
    };
    g
}

fn stray_place(j: f32, params: &[f32]) -> V4 {
    let i = (j * 0.5).floor();
    let side = if j - 2.0 * i > 0.5 { 1.0 } else { -1.0 };
    let size = mix(0.6, 1.6, hash2(v2(j, 16.6)));
    let z = (i + hash2(v2(j, 12.7)) - 0.5) * p_at(params, P_SPACING);
    let x = path_x(z, params)
        + side * (11.0 + 3.2 * size + p_at(params, P_STRAY_REACH) * hash2(v2(j, 12.2)).powf(1.5));
    let cluster = smoothstep(
        -0.3,
        0.3,
        (i * 0.23 + side * 2.1).sin() * (i * 0.087 + side * 0.7 + 1.0).sin(),
    );
    let here = if hash2(v2(j, 15.3)) < p_at(params, P_STRAYS) * mix(0.15, 1.4, cluster) {
        1.0
    } else {
        0.0
    };
    v4(x, z, size, here)
}

fn stray(j: f32, params: &[f32]) -> Gate {
    let place = stray_place(j, params);
    let kind = if hash2(v2(j, 17.7)) < 0.4 {
        2.0
    } else {
        kind_of(j, 10.0, params)
    };
    let b = hash2(v2(j, 18.1));
    let broken_p = p_at(params, P_BROKEN);
    let broken = if b < broken_p * 0.4 {
        3.0
    } else if b < broken_p * 0.7 {
        2.0
    } else if b < broken_p {
        1.0
    } else {
        0.0
    };
    let size = place.2;
    let z = place.1;
    let x = place.0;
    let w = hash2(v2(j, 19.4));
    let base = if w < p_at(params, P_SUNK) {
        -mix(0.3, 0.65, hash2(v2(j, 11.3))) * 5.6 * size
    } else {
        -mix(0.2, 1.8, hash2(v2(j, 11.3)))
    };
    let mut lean = (hash2(v2(j, 14.8)) - 0.5) * 0.6;
    if hash2(v2(j, 14.1)) < 0.15 {
        lean = lean.signum() * mix(0.4, 0.7, hash2(v2(j, 14.3)));
    }
    Gate {
        kind,
        broken,
        size,
        x,
        z,
        base,
        lean,
        here: place.3,
        turn: (hash2(v2(j, 26.1)) - 0.5) * 3.2,
        askew: (hash2(v2(j, 27.3)) - 0.5) * 0.5,
        lod: 0.0,
    }
}

#[inline]
fn gate_top(g: Gate) -> f32 {
    g.base + 6.3 * g.size
}

#[inline]
fn gate_x(i: f32, params: &[f32]) -> f32 {
    let g = gate(i, params);
    g.x + (p_at(params, P_THROUGH) - g.base) * g.lean.tan()
}

#[inline]
fn way_x(z: f32, params: &[f32]) -> f32 {
    let f = gate_pos(z, params);
    let i = f.floor();
    mix(
        gate_x(i, params),
        gate_x(i + 1.0, params),
        smoothstep(0.0, 1.0, f - i),
    )
}

#[inline]
fn may_see(c: V3, r: f32, cam: Camera) -> bool {
    let q = c - cam.pos;
    let z = q.dot(cam.fwd);
    if z + r < 0.0 {
        return false;
    }
    if z - r < 0.3 {
        return true;
    }
    q.dot(cam.right).abs() - cam.kx * z <= r * (1.0 + cam.kx * cam.kx).sqrt()
        && q.dot(cam.up).abs() - cam.ky * z <= r * (1.0 + cam.ky * cam.ky).sqrt()
}

#[inline]
fn mix3(a: V3, b: V3, t: f32) -> V3 {
    a + (b - a) * t
}

impl ToriiSeaState {
    #[inline]
    fn random(&self, ctx: &UpdateContext, n: u32) -> f32 {
        rv_unit(ctx.frame.seed.wrapping_mul(2_654_435_761).wrapping_add(n))
    }

    #[inline]
    fn song_random(&self, ctx: &UpdateContext, n: u32) -> f32 {
        rv_unit(
            ctx.frame
                .song_seed
                .wrapping_mul(2_654_435_761)
                .wrapping_add(n),
        )
    }

    #[inline]
    fn band(&self, ctx: &UpdateContext, i: usize) -> f32 {
        match i {
            1 => i_at(ctx.inputs, IN_BAND_MID),
            2 => i_at(ctx.inputs, IN_BAND_HIGH),
            _ => i_at(ctx.inputs, IN_BAND_LOW),
        }
    }

    #[inline]
    fn track(&self, z: f32, params: &[f32]) -> V3 {
        v3(way_x(z, params), p_at(params, P_THROUGH), z)
    }

    #[inline]
    fn project(&self, p: V3) -> V3 {
        let rel = p - self.cam_pos;
        let z = rel.dot(self.cam_fwd);
        let q = v2(rel.dot(self.cam_right), rel.dot(self.cam_up)) / z.max(1e-3) / (self.lens * 0.8);
        let r = rv_rotate(q, -self.roll);
        v3(r.0, r.1, z)
    }

    fn take_shot(&mut self, ctx: &UpdateContext) {
        self.view = ctx.shot.index as f32;
        self.lat = if ctx.shot.seed < 0.5 { -1.0 } else { 1.0 };
        if ctx.shot.fill > 0 {
            self.lat = if ctx.shot.fill % 2 == 1 { 1.0 } else { -1.0 };
        }
        self.cuts_seen = ctx.shot.cuts as f32;
    }

    fn choose_mode(&mut self, ctx: &UpdateContext, draw: f32, crowd: f32) {
        let mut m = draw.min(3.0);
        let p_mode = (p_at(ctx.params, P_MODE) + 0.5).max(0.0) as u32;
        if p_mode > 0 {
            m = (p_mode - 1) as f32;
        }
        self.mode = m;
        self.count = mix(p_at(ctx.params, P_MIN_SPIRITS), SPIRITS as f32, crowd);
        self.last_mode = ctx.frame.time;
    }

    fn choose_mode_of(&mut self, ctx: &UpdateContext, draw: f32) {
        self.choose_mode(ctx, draw, fract(draw * 0.618_034 + 0.7));
    }

    #[inline]
    fn path_point(&self, h: usize, j: usize) -> V3 {
        if j == 0 {
            return self.spirit[h].xyz();
        }
        let k = j.min(POINTS - 1);
        let idx = (self.slot as usize + POINTS - (k - 1)) % POINTS;
        self.path[h * POINTS + idx].xyz()
    }

    fn build_ribbon(&mut self, ctx: &UpdateContext, h: usize) {
        let present = self.spirit[h].3 > 0.01;
        let trail_time = p_at(ctx.params, P_TRAIL_TIME);
        let interval = trail_time / (POINTS - 1) as f32;
        let frac = (1.0 - self.until / interval.max(1e-3)).clamp(0.0, 1.0);
        let live = mix(
            1.0,
            (0.2 + 0.8 * self.band(ctx, h % 3))
                .clamp(0.2, 2.1)
                .powf(1.5),
            p_at(ctx.params, P_REACT),
        );
        let mut e1 = [V3::ZERO; POINTS];
        let mut e2 = [V3::ZERO; POINTS];
        let mut lo = V2(1e9, 1e9);
        let mut hi = V2(-1e9, -1e9);
        let mut clo = [V2(1e9, 1e9); 8];
        let mut chi = [V2(-1e9, -1e9); 8];

        let twist = p_at(ctx.params, P_TWIST);
        let trail_width = p_at(ctx.params, P_TRAIL_WIDTH);
        let zigzag = p_at(ctx.params, P_ZIGZAG);
        let glitter_scale = if ctx.frame.quality < 0.30 {
            0.0
        } else if ctx.frame.quality < 0.60 {
            0.35
        } else {
            1.0
        };
        let glitter_amount = p_at(ctx.params, P_GLITTER_AMOUNT) * glitter_scale;
        let glitter_size = p_at(ctx.params, P_GLITTER_SIZE);
        let flake_fall = p_at(ctx.params, P_FLAKE_FALL);

        for j in 0..POINTS {
            let p = self.path_point(h, j);
            let ahead = self.path_point(h, j.max(1) - 1);
            let behind = self.path_point(h, (j + 1).min(POINTS - 1));
            let mut tng = ahead - behind;
            if tng.dot(tng) < 1e-8 {
                tng = v3(0.0, 0.0, 1.0);
            }
            tng = tng.normalize();
            let mut side = tng.cross(v3(0.0, 1.0, 0.0));
            if side.dot(side) < 1e-6 {
                side = v3(1.0, 0.0, 0.0);
            }
            side = side.normalize();
            let up = side.cross(tng);
            let serial = if j == 0 {
                self.written + frac
            } else {
                self.written - j as f32 + 1.0
            };
            let turn = serial * twist + h as f32 * 1.9;
            let across = side * turn.cos() + up * turn.sin();
            let age = ((j as f32 - 1.0 + frac) / (POINTS - 1) as f32).clamp(0.0, 1.0);
            let w = trail_width
                * 0.5
                * mix(0.35, 1.0, smoothstep(0.0, 0.12, age))
                * (1.0 - age).powf(0.6)
                * (0.75 + 0.25 * live)
                * (1.0 + 0.6 * self.surge * (1.0 - age));
            let fold = zigzag * w * if fract(serial * 0.5) < 0.5 { 0.6 } else { -0.6 };
            e1[j] = p + across * (fold + w);
            e2[j] = p + across * (fold - w);
            let q1 = self.project(e1[j]);
            let q2 = self.project(e2[j]);
            let front = present && q1.2 > 0.3 && q2.2 > 0.3;
            self.ribbon[h * POINTS + j] = v4(q1.0, q1.1, q2.0, q2.1);
            self.ribbon_z[h * POINTS + j] = v4(q1.2, q2.2, if front { 1.0 } else { 0.0 }, age);
            if front {
                let a = q1.xy().min(q2.xy());
                let b = q1.xy().max(q2.xy());
                lo = lo.min(a);
                hi = hi.max(b);
                let k = (j / CHUNK).min(7);
                clo[k] = clo[k].min(a);
                chi[k] = chi[k].max(b);
                if j % CHUNK == 0 && j > 0 {
                    clo[k - 1] = clo[k - 1].min(a);
                    chi[k - 1] = chi[k - 1].max(b);
                }
            }

            let mut size = 0.0;
            let r = hash2(v2(serial * 0.731, h as f32 * 3.1));
            if j >= 2 && r < glitter_amount && present {
                let t_age = age * trail_time;
                let r2 = hash2(v2(serial * 1.37, h as f32 + 7.0));
                let r3 = hash2(v2(serial * 2.11, h as f32 + 13.0));
                let mut q = p + across * (fold + w * (2.0 * r2 - 1.0));
                let fall = flake_fall * (0.6 + 0.8 * r3);
                q.1 = (q.1 - fall * t_age).max(0.15 + 0.4 * self.wave);
                q += v3(
                    (t_age * 2.3 + r * 6.3).sin(),
                    0.0,
                    (t_age * 1.7 + r2 * 6.3).cos(),
                ) * (0.25 * t_age.min(1.0));
                let a = t_age * (2.0 + 4.0 * r2) + r * 6.3;
                let b = t_age * (1.0 + 3.0 * r3) + r2 * 6.3;
                let n = v3(a.sin() * b.cos(), a.cos(), a.sin() * b.sin());
                let sq = self.project(q);
                if sq.2 > 0.3 {
                    size = glitter_size / (sq.2 * self.lens * 0.8)
                        * (1.0 - smoothstep(0.75, 1.0, age))
                        * smoothstep(0.0, 0.05, age);
                    self.flake[h * POINTS + j] = v4(sq.0, sq.1, sq.2, t_age * (1.5 + 3.0 * r3));
                    self.flake_n[h * POINTS + j] = v4(n.0, n.1, n.2, size);
                    let sv = V2(size, size);
                    lo = lo.min(sq.xy() - sv);
                    hi = hi.max(sq.xy() + sv);
                    let k = (j / CHUNK).min(7);
                    clo[k] = clo[k].min(sq.xy() - sv);
                    chi[k] = chi[k].max(sq.xy() + sv);
                }
            }
            if size <= 0.0 {
                self.flake_n[h * POINTS + j] = v4(0.0, 1.0, 0.0, 0.0);
            }
        }

        for j in 0..(POINTS - 1) {
            let n1 = (e2[j] - e1[j]).cross(e1[j + 1] - e1[j]);
            let n2 = (e2[j + 1] - e2[j]).cross(e1[j + 1] - e2[j]);
            self.ribbon_n[2 * (h * POINTS + j)] = (n1 + v3(0.0, 1e-6, 0.0)).normalize().extend(0.0);
            self.ribbon_n[2 * (h * POINTS + j) + 1] =
                (n2 + v3(0.0, 1e-6, 0.0)).normalize().extend(0.0);
        }
        self.bounds[h] = v4(lo.0 - 0.01, lo.1 - 0.01, hi.0 + 0.01, hi.1 + 0.01);
        for k in 0..8 {
            self.chunks[h * 8 + k] = v4(
                clo[k].0 - 0.01,
                clo[k].1 - 0.01,
                chi[k].0 + 0.01,
                chi[k].1 + 0.01,
            );
        }
    }

    fn see_torii(&mut self, ctx: &UpdateContext, mut g: Gate, slot: f32) {
        let torii_cap = if ctx.frame.quality < 0.30 {
            72
        } else if ctx.frame.quality < 0.60 {
            160
        } else {
            TORII
        };
        let n = self.torii_n as usize;
        if g.here < 0.5 || n >= torii_cap {
            return;
        }
        if ctx.frame.quality < 0.30 {
            g.size *= 1.22;
        } else if ctx.frame.quality < 0.60 {
            g.size *= 1.10;
        }
        let centre = v3(g.x, g.base + 3.0 * g.size, g.z);
        let r = 5.0 * g.size;
        let v = centre - self.cam_pos;
        let zc = v.dot(self.cam_fwd);
        if zc < -r {
            return;
        }
        let focal = 1.0 / (self.lens * 0.8);
        let span = if g.broken > 1.5 {
            v3(4.4, 3.4, 3.4)
        } else {
            v3(3.6, 3.4, 0.5)
        };
        let ya = path_dx(g.z, ctx.params).atan() + g.turn;
        let la = g.lean;
        let mut lo_s = V2(1e9, 1e9);
        let mut hi_s = V2(-1e9, -1e9);
        let mut whole = false;
        let (sla, cla) = (la.sin(), la.cos());
        let (sya, cya) = (ya.sin(), ya.cos());
        for k in 0..8usize {
            let corner = v3(0.0, 3.0, 0.0)
                + v3(
                    span.0 * ((k & 1) as f32 * 2.0 - 1.0),
                    span.1 * (((k >> 1) & 1) as f32 * 2.0 - 1.0),
                    span.2 * (((k >> 2) & 1) as f32 * 2.0 - 1.0),
                );
            let u = v3(
                corner.0 * cla + corner.1 * sla,
                -corner.0 * sla + corner.1 * cla,
                corner.2,
            );
            let w = v3(u.0 * cya + u.2 * sya, u.1, -u.0 * sya + u.2 * cya) * g.size
                + v3(g.x, g.base, g.z);
            let q = w - self.cam_pos;
            let qz = q.dot(self.cam_fwd);
            if qz < 0.3 {
                whole = true;
                break;
            }
            let s = rv_rotate(
                v2(q.dot(self.cam_right), q.dot(self.cam_up)) * (focal / qz),
                -self.roll,
            );
            lo_s = lo_s.min(s);
            hi_s = hi_s.max(s);
        }
        if whole {
            let mut c = V2::ZERO;
            let mut rad = 10.0;
            if zc > r * 1.05 {
                c = rv_rotate(
                    v2(v.dot(self.cam_right), v.dot(self.cam_up)) * (focal / zc),
                    -self.roll,
                );
                rad = focal * r / (zc * zc - r * r).sqrt();
            }
            lo_s = c - V2(rad, rad);
            hi_s = c + V2(rad, rad);
        }
        let aspect = ctx.frame.aspect;
        if lo_s.0 > aspect * 0.5 || hi_s.0 < -aspect * 0.5 || lo_s.1 > 0.5 || hi_s.1 < -0.5 {
            return;
        }
        g.lod = if (hi_s.0 - lo_s.0).max(hi_s.1 - lo_s.1) < 0.08 {
            1.0
        } else {
            0.0
        };
        self.torii_a[n] = v4(g.kind, g.broken, g.size, g.x);
        self.torii_b[n] = v4(g.z, g.base, g.lean, (v.length() - r).max(0.0));
        self.torii_c[n] = v4(g.turn, g.askew, g.lod, slot);
        self.torii_n = (n + 1) as u32;

        let lo_x = lo_s.0 / aspect + 0.5;
        let lo_y = 0.5 - hi_s.1;
        let hi_x = hi_s.0 / aspect + 0.5;
        let hi_y = 0.5 - lo_s.1;
        let x0 = (lo_x * TX as f32).floor().clamp(0.0, (TX - 1) as f32) as usize;
        let x1 = (hi_x * TX as f32).floor().clamp(0.0, (TX - 1) as f32) as usize;
        let y0 = (lo_y * TY as f32).floor().clamp(0.0, (TY - 1) as f32) as usize;
        let y1 = (hi_y * TY as f32).floor().clamp(0.0, (TY - 1) as f32) as usize;
        let tile_list_cap = if ctx.frame.quality < 0.30 {
            16
        } else if ctx.frame.quality < 0.60 {
            32
        } else {
            LIST
        };
        for ty in y0..=y1 {
            for tx in x0..=x1 {
                let k = ty * TX + tx;
                let m = self.tile_n[k] as usize;
                if m < tile_list_cap {
                    self.tile[k * LIST + m] = n as u32;
                    self.tile_n[k] = (m + 1) as u32;
                }
            }
        }
    }

    fn list_torii(&mut self, ctx: &UpdateContext) {
        self.tile_n.fill(0);
        self.torii_n = 0;

        let through = p_at(ctx.params, P_THROUGH);
        let scatter = p_at(ctx.params, P_SCATTER);
        let sp = p_at(ctx.params, P_SPACING);
        // T0 draws no strays: they cost a tenth of its frame on the Mali-G52.
        let stray_keep = if ctx.frame.quality < 0.30 {
            0.0
        } else if ctx.frame.quality < 0.60 {
            0.55
        } else {
            1.0
        };
        // T0 keeps every third gate of the line, a fifth less of its frame.
        let gate_stride: i64 = if ctx.frame.quality < 0.30 { 3 } else { 1 };

        let low = (-0.3f32).max(through + 1.0 - 4.28 * 0.85);
        let reach =
            8.48 * 1.8 + (scatter * scatter + 0.25 * (low + 1.8) * (low + 1.8)).sqrt() + 0.1;
        let ky = 0.5 * self.lens * 0.8;
        let kx = ctx.frame.aspect * ky;
        let cr = self.roll.cos().abs();
        let sr = self.roll.sin().abs();
        let cam = Camera {
            pos: self.cam_pos,
            fwd: self.cam_fwd,
            right: self.cam_right,
            up: self.cam_up,
            kx: cr * kx + sr * ky,
            ky: sr * kx + cr * ky,
        };
        let here = (self.cam_pos.2 / sp).floor();
        for ki in 0..=160 {
            let k = ki as f32;
            for way in [1.0f32, -1.0f32] {
                if way < 0.0 && k < 0.5 {
                    continue;
                }
                let i = here + k * way;
                // T0 keeps every third gate by the gate's own number: counted
                // from the camera's gate, the kept gates would swap for others
                // each time the camera passed one, and every gate would jump.
                // Gates come in at FAR, half a pixel tall at T0's size, so
                // none appears out of nothing.
                if (i as i64).rem_euclid(gate_stride) != 0 {
                    continue;
                }
                let gz = gate_z(i, ctx.params);
                if may_see(
                    v3(path_x(gz, ctx.params), 0.5 * (low - 1.8), gz),
                    reach,
                    cam,
                ) {
                    let g = gate(i, ctx.params);
                    self.see_torii(ctx, g, i);
                }
                if k * sp < 400.0 && stray_keep > 0.0 {
                    for sd in [0.0f32, 1.0f32] {
                        let j = 2.0 * i + sd;
                        if stray_keep < 1.0 && hash2(v2(j, 91.7)) > stray_keep {
                            continue;
                        }
                        let place = stray_place(j, ctx.params);
                        let deep = (-3.64 * place.2).min(-1.8);
                        if place.3 > 0.5
                            && may_see(
                                v3(place.0, 0.5 * (deep - 0.2), place.1),
                                8.48 * place.2 + 0.5 * (-0.2 - deep) + 0.1,
                                cam,
                            )
                        {
                            let sg = stray(j, ctx.params);
                            self.see_torii(ctx, sg, -1.0 - j);
                        }
                    }
                }
            }
        }
    }

    pub fn update(&mut self, ctx: &mut UpdateContext) -> Vec<f32> {
        let dt = ctx.dt();
        let t = ctx.frame.time;

        if ctx.frame.first {
            let cruise = p_at(ctx.params, P_CRUISE);
            self.s = self.song_random(ctx, 4) * 3000.0 + cruise * ctx.frame.song;
            self.vel = cruise;
            self.vtarget = cruise;
            self.lens = 1.0;
            self.wave = p_at(ctx.params, P_WAVE_HEIGHT);
            self.take_shot(ctx);
            let d = (self.song_random(ctx, 31) * 5.0).floor();
            let c = self.song_random(ctx, 32);
            self.choose_mode(ctx, d, c);
            self.pattern_seen = -2.0;
        }

        let beat = i_at(ctx.inputs, IN_BEAT);
        let onset = i_at(ctx.inputs, IN_BEAT) > 0.5 && i_at(ctx.inputs, IN_TICK) < 0.5;
        let locked = i_at(ctx.inputs, IN_LOCKED);

        let kin = (beat * ctx.music.beat_weight()).max(i_at(ctx.inputs, IN_KICK));
        self.kick = (self.kick * (-dt / p_at(ctx.params, P_KICK_DECAY).max(1e-4)).exp()).max(kin);
        self.surge = i_at(ctx.inputs, IN_SURGE_ENV);
        if i_at(ctx.inputs, IN_SNARE_HIT) > 0.5 && self.flick < 0.3 {
            self.flick = 1.0;
        }
        self.flick *= (-dt / 0.18).exp();

        self.wave = p_at(ctx.params, P_WAVE_HEIGHT)
            * (0.35 + 1.3 * p_at(ctx.params, P_WAVE_ENERGY) * i_at(ctx.inputs, IN_WAVE));
        let mut accent = 0.0f32;
        if i_at(ctx.inputs, IN_LIFT) > 0.5 {
            accent = 1.0;
        }
        let impact = i_at(ctx.inputs, IN_IMPACT);
        if impact > 0.0 {
            accent = accent.max(0.75 * impact);
        }
        self.swell = i_at(ctx.inputs, IN_SWELL_LIFT).max(0.75 * i_at(ctx.inputs, IN_SWELL_HIT))
            * p_at(ctx.params, P_SWELL);
        if accent > 0.0 && (self.leap <= 0.0 || self.leap >= 1.0) {
            self.leap = 0.001;
            self.leap_power = accent;
        }

        let beat_no = i_at(ctx.inputs, IN_BEAT_NO).max(0.0) as u32;
        let sea_beats = p_at(ctx.params, P_SEA_BEATS).round().max(1.0) as u32;
        let turns = if i_at(ctx.inputs, IN_TICK) > 0.5 {
            let beats = ctx.music.beats.max(1);
            // Count full periods and a boundary crossed by the remaining beats.
            beats / sea_beats + u32::from(beat_no % sea_beats < beats % sea_beats)
        } else {
            0
        };
        let refresh = ctx.frame.first || accent > 0.0 || (onset && t - self.sea_last > 1.2);
        let turns = turns.max(u32::from(refresh));
        if turns > 0 {
            self.sea_gen = ((self.sea_gen as u32 + turns) % 4096) as f32;
            self.sea_amp =
                self.wave * (1.0 + p_at(ctx.params, P_WAVE_KICK) * kin) + 1.2 * self.swell;
            self.sea_last = t;
        }
        self.swell_phase = fract(self.swell_phase - dt * 0.12);
        if self.leap > 0.0 && self.leap < 1.0 {
            self.leap = (self.leap + dt / p_at(ctx.params, P_LEAP_TIME).max(0.2)).min(1.0);
        }

        if ctx.shot.cuts != self.cuts_seen.max(0.0) as u32 {
            self.take_shot(ctx);
        }
        let pattern = i_at(ctx.inputs, IN_PATTERN);
        if pattern != self.pattern_seen {
            self.pattern_seen = pattern;
            if pattern >= 0.0 {
                self.choose_mode_of(ctx, pattern);
            }
        } else if i_at(ctx.inputs, IN_CUE) < 0.5 && i_at(ctx.inputs, IN_BAR_LINE) > 0.5 {
            let bar = i_at(ctx.inputs, IN_BAR).floor().max(0.0) as u32;
            let mode_bars = (p_at(ctx.params, P_MODE_BARS).max(0.0) + 0.5) as u32;
            if t - self.last_mode > 4.0 && (bar + 2).is_multiple_of(mode_bars.max(1)) {
                let next =
                    ((self.mode.max(0.0) as u32) + 1 + (self.random(ctx, 31 + bar) * 3.0) as u32)
                        % 4;
                let crowd = self.random(ctx, 32 + bar);
                self.choose_mode(ctx, next as f32, crowd);
            }
        }

        let pace = i_at(ctx.inputs, IN_PACE);
        let energy = i_at(ctx.inputs, IN_ENERGY);
        let audible = i_at(ctx.inputs, IN_AUDIBLE);
        let by_energy = mix(1.0, mix(0.5, 1.2, energy), p_at(ctx.params, P_ENERGY_SPEED));
        let cruise = p_at(ctx.params, P_CRUISE) * pace * by_energy * mix(0.2, 1.0, audible);
        self.vtarget = cruise + (self.vtarget - cruise) * (-dt / 0.6).exp();
        let spacing = p_at(ctx.params, P_SPACING);
        let tempo = i_at(ctx.inputs, IN_TEMPO);
        let one = spacing * tempo / 60.0;
        let want = (self.vtarget.max(0.1) / one.max(1e-4))
            .log2()
            .round()
            .clamp(-2.0, 1.0);
        if self.per_beat <= 0.0
            || (i_at(ctx.inputs, IN_BAR_LINE) > 0.5 && (want - self.per_beat.log2()).abs() > 0.5)
        {
            self.per_beat = want.exp2();
        }
        let mut err = fract(i_at(ctx.inputs, IN_CLOCK) * self.per_beat) - fract(self.s / spacing);
        err -= err.round();
        let want_vel = one * self.per_beat + err * spacing / 0.7;
        let goal = mix(
            self.vtarget,
            want_vel,
            locked * p_at(ctx.params, P_BEAT_LOCK),
        );
        self.vel = rv_approach(self.vel, goal, dt, mix(0.5, 0.2, locked));
        self.s += dt * self.vel.max(0.0);

        let s = self.s;
        let n = (self.count + i_at(ctx.inputs, IN_MORE_SPIRITS))
            .round()
            .clamp(1.0, SPIRITS as f32);
        let drive = mix(
            1.0,
            mix(0.35, 1.6, energy),
            p_at(ctx.params, P_ENERGY_MOTION),
        ) * mix(0.4, 1.0, audible);
        let k = p_at(ctx.params, P_STIFF) * mix(0.7, 1.3, ((drive - 0.35) / 1.25).clamp(0.0, 1.0));
        let c = 2.0 * k.sqrt() * p_at(ctx.params, P_DAMP);
        let spring_steps = ((dt * 60.0).ceil().max(1.0)) as u32;
        let spring_dt = dt / spring_steps as f32;
        let travel = v3(0.0, 0.0, self.vel);
        let between = (PI * fract(gate_pos(s, ctx.params))).sin();
        let open = mix(p_at(ctx.params, P_PINCH), 1.0, between * between);
        let leap_h = if self.leap > 0.0 && self.leap < 1.0 {
            (PI * self.leap).sin() * p_at(ctx.params, P_LEAP) * self.leap_power
        } else {
            0.0
        };
        let stepped = i_at(ctx.inputs, IN_BEAT_POS);
        let fb = i_at(ctx.inputs, IN_BEAT_NO);
        let snap = stepped - fb;
        let every = p_at(ctx.params, P_POSE_BEATS).max(1.0);
        let pb = (fb / every).floor();
        let since_pose = fb - pb * every;
        let pose_snap = 1.0 - (1.0 - (since_pose + snap).clamp(0.0, 1.0)).powf(3.0);
        // Sample both ends of the blend at their own pose starts. A pose
        // may last across several bar lines or a change of meter.
        let pose_scale = |back: f32| {
            let downbeat = match (ctx.chart, ctx.music.action_clock) {
                (Some(chart), Some(clock)) if ctx.music.bpm > 0.0 => {
                    let index = clock.floor() - f64::from(back);
                    let i = index as usize;
                    index >= 0.0
                        && chart.action_at(i).is_some_and(|a| {
                            a.bar >= 0
                                && (i == 0
                                    || chart.action_at(i - 1).is_some_and(|prev| prev.bar < a.bar))
                        })
                }
                (Some(_), _) => {
                    ctx.music.has_meter()
                        && (ctx.music.beat_in_bar() as f32 - back)
                            .rem_euclid(ctx.music.meter.max(1.0))
                            < 0.5
                }
                (None, _) => {
                    (fb - back).rem_euclid(i_at(ctx.inputs, IN_METER).floor().max(1.0)) < 0.5
                }
            };
            if downbeat { 1.6 } else { 1.0 }
        };
        let pose_scale_now = pose_scale(since_pose);
        let pose_scale_was = if ctx.chart.is_some() {
            pose_scale(since_pose + every)
        } else {
            1.0
        };
        let through = p_at(ctx.params, P_THROUGH);
        let spread = p_at(ctx.params, P_SPREAD);
        let orbit = p_at(ctx.params, P_ORBIT);
        let stagger = p_at(ctx.params, P_STAGGER);

        let mut previous = [V3::ZERO; SPIRITS];
        for (h, prev) in previous.iter_mut().enumerate().take(SPIRITS) {
            let fh = h as f32;
            let on = if fh < n { 1.0 } else { 0.0 };
            let mut p = self.spirit[h].xyz();
            let mut v = self.spirit_vel[h].xyz();
            let mut w = self.spirit[h].3;
            if on > 0.5 && w < 0.02 {
                p = self.track(s - 2.0, ctx.params);
                v = v3(0.0, 0.0, self.vel);
                for j in 0..POINTS {
                    self.path[h * POINTS + j] = p.extend(0.0);
                }
            }
            *prev = p;
            w += (on - w) * (1.0 - (-dt / 0.4).exp());

            let mut z = s;
            let mut ang = fh / n.max(1.0) * TAU;
            let mut rad = spread * open * (0.7 + 0.3 * drive);
            if self.mode < 0.5 {
                ang += stepped * orbit * 1.2;
            } else if self.mode < 1.5 {
                z = s - fh * stagger * 2.0;
                let b2 = (PI * fract(gate_pos(z, ctx.params))).sin();
                ang = stepped * orbit * 0.8 + fh * 0.9;
                rad = spread * mix(p_at(ctx.params, P_PINCH), 1.0, b2 * b2) * 0.8;
            } else if self.mode < 2.5 {
                ang += stepped * orbit * 0.5;
                rad *= 1.3;
                z = s - fh * stagger * 0.5;
            }

            let mut trip = self.trip[h];
            if beat > 0.5
                && trip.3 <= 0.0
                && self.random(ctx, 40 + h as u32) < p_at(ctx.params, P_TRIP_CHANCE) * drive
            {
                let r = self.random(ctx, 50 + h as u32);
                let side = if self.random(ctx, 60 + h as u32) < 0.5 {
                    -1.0
                } else {
                    1.0
                };
                let ahead_gate = gate(gate_pos(s, ctx.params).floor() + 1.0, ctx.params);
                let mut off = v3(0.0, gate_top(ahead_gate) + 1.8 - through, 2.0);
                if r > 0.75 {
                    off = v3(0.0, 1.0, 9.0 + 4.0 * self.random(ctx, 70 + h as u32));
                } else if r > 0.5 {
                    off = v3(side * 2.5, 0.9 - through, 3.0);
                } else if r > 0.25 {
                    off = v3(
                        side * (5.0 + 4.0 * self.random(ctx, 70 + h as u32)),
                        1.0 + 2.0 * self.random(ctx, 80 + h as u32),
                        0.0,
                    );
                }
                trip = off.extend(0.001);
                let beat_s = 60.0 / tempo.max(1.0);
                self.trip_len[h] = v4(
                    beat_s * mix(1.5, 3.0, self.random(ctx, 90 + h as u32)),
                    0.0,
                    0.0,
                    0.0,
                );
            }
            let mut away = 0.0;
            if trip.3 > 0.0 {
                trip.3 += dt / self.trip_len[h].0.max(0.1);
                if trip.3 >= 1.0 {
                    trip.3 = 0.0;
                }
                away = (PI * trip.3).sin();
            }
            self.trip[h] = trip;
            rad = mix(rad, spread, away);
            let swell_k = (0.4
                + 0.7 * (i_at(ctx.inputs, IN_BAND_LOW) + i_at(ctx.inputs, IN_BAND_MID)) * 0.5)
                .clamp(0.4, 1.8);
            rad *= mix(1.0, swell_k, p_at(ctx.params, P_BREATHE));

            let pose_now = (v3(
                hash2(v2(fh, pb)),
                hash2(v2(fh + 7.0, pb)),
                hash2(v2(fh + 13.0, pb)),
            ) * 2.0
                - V3::splat(1.0))
                * pose_scale_now;
            let pose_was = (v3(
                hash2(v2(fh, pb - 1.0)),
                hash2(v2(fh + 7.0, pb - 1.0)),
                hash2(v2(fh + 13.0, pb - 1.0)),
            ) * 2.0
                - V3::splat(1.0))
                * pose_scale_was;
            let wander = mix3(pose_was, pose_now, pose_snap)
                * v3(1.0, 0.7, 1.5)
                * (p_at(ctx.params, P_WANDER) * 1.2 * drive);
            rad *= 1.0 + p_at(ctx.params, P_KICK_BURST) * self.kick * drive;
            let base = self.track(z, ctx.params);
            let mut place = base
                + v3(ang.cos(), ang.sin() * 0.8, 0.0) * rad
                + wander * (1.0 - 0.6 * (1.0 - open) * (1.0 - away))
                + trip.xyz() * away;
            if self.mode > 2.5 {
                let zz = s - fh * stagger * 0.7;
                let g = gate_pos(zz, ctx.params);
                let swing_x = (PI * g + fh * 1.9).sin() * (PI * g).sin();
                let swing_y = (PI * g).sin() * (PI * g * 0.5 + fh * 2.7).sin();
                let weave = p_at(ctx.params, P_WEAVE);
                let side_w = if hash2(v2(fh, 2.9)) < 0.5 { -1.0 } else { 1.0 };
                let reach_x =
                    weave * mix(3.0, 6.0, hash2(v2(fh, 1.7))) * side_w * (0.6 + 0.4 * drive);
                let reach_y = weave * mix(0.5, 4.0, hash2(v2(fh, 3.3))) * (0.6 + 0.4 * drive);
                place = self.track(zz, ctx.params)
                    + v3(swing_x * reach_x, swing_y.abs() * reach_y, 0.0)
                    + wander * (0.3 * (1.0 - away))
                    + trip.xyz() * away;
            }
            let fa = hash2(v2(fh, (t * 4.0).floor())) * TAU;
            place += v3(fa.cos(), fa.sin(), 0.0) * (self.flick * p_at(ctx.params, P_FLICK) * drive);
            place.2 += self.surge * p_at(ctx.params, P_SURGE) * drive;
            place.1 += leap_h * (1.0 + 0.15 * fh);
            for _ in 0..spring_steps {
                v += ((place - p) * k - (v - travel) * c) * spring_dt;
                p += v * spring_dt;
            }
            p.1 = p.1.max(0.6 + self.wave);
            self.spirit[h] = p.extend(w);
            self.spirit_vel[h] = v.extend(0.0);
        }

        let interval = p_at(ctx.params, P_TRAIL_TIME) / (POINTS - 1) as f32;
        self.until -= dt;
        let mut _steps = 0;
        while _steps < POINTS && dt > 0.0 && self.until <= 0.0 {
            let along = (1.0 + self.until / dt).clamp(0.0, 1.0);
            self.slot = (self.slot + 1) % POINTS as u32;
            self.written += 1.0;
            for (h, &prev) in previous.iter().enumerate().take(SPIRITS) {
                let sp = self.spirit[h];
                self.path[h * POINTS + self.slot as usize] =
                    mix3(prev, sp.xyz(), along).extend(sp.3);
            }
            self.until += interval;
            _steps += 1;
        }

        let (cam, aim_at, lens) = if self.view > 6.5 {
            let cz = s - 4.0;
            (
                v3(path_x(cz, ctx.params) + self.lat * 4.0, through + 30.0, cz),
                v3(path_x(s + 12.0, ctx.params), 0.0, s + 12.0),
                1.0,
            )
        } else if self.view > 5.5 {
            let cz = s + 14.0;
            (
                v3(path_x(cz, ctx.params) - self.lat * 0.8, through + 0.4, cz),
                v3(path_x(s, ctx.params), through + 0.3, s),
                0.4,
            )
        } else if self.view > 4.5 {
            let cz = s + 0.5;
            (
                v3(path_x(cz, ctx.params) + self.lat * 3.2, through + 0.3, cz),
                v3(path_x(s + 0.5, ctx.params), through + 0.2, s + 0.5),
                0.85,
            )
        } else if self.view > 3.5 {
            let cz = s - 7.0;
            (
                v3(path_x(cz, ctx.params) + self.lat * 6.0, through + 4.5, cz),
                v3(path_x(s + 3.0, ctx.params), through, s + 3.0),
                0.9,
            )
        } else if self.view > 2.5 {
            let cz = s + 20.0;
            (
                v3(path_x(cz, ctx.params) + self.lat * 8.0, through + 8.1, cz),
                v3(path_x(s, ctx.params), through + 0.3, s),
                0.55,
            )
        } else if self.view > 1.5 {
            let cz = s + 2.5;
            (
                v3(path_x(cz, ctx.params) + self.lat * 12.0, through + 4.7, cz),
                v3(path_x(s - 0.5, ctx.params), through + 0.2, s - 0.5),
                0.95,
            )
        } else if self.view > 0.5 {
            let cz = s - 18.0;
            (
                v3(
                    path_x(cz, ctx.params) + self.lat * 9.0,
                    p_at(ctx.params, P_REAR_HEIGHT),
                    cz,
                ),
                v3(path_x(s + 30.0, ctx.params), 1.0, s + 30.0),
                0.75,
            )
        } else {
            let cam_dist_scale = if ctx.frame.quality < 0.30 {
                0.72
            } else if ctx.frame.quality < 0.60 {
                0.86
            } else {
                1.0
            };
            let cz = s - p_at(ctx.params, P_CAM_DIST) * 3.0 * cam_dist_scale;
            (
                v3(
                    path_x(cz, ctx.params) - p_at(ctx.params, P_SIDE_OFFSET) * 1.6,
                    p_at(ctx.params, P_HIGH),
                    cz,
                ),
                v3(path_x(s + 40.0, ctx.params), 0.0, s + 40.0),
                1.05,
            )
        };
        self.cam_pos = cam;
        self.cam_fwd = (aim_at - cam).normalize();
        self.roll = ctx.shot.roll;
        self.lens = lens;
        let right = v3(0.0, 1.0, 0.0).cross(self.cam_fwd).normalize();
        self.cam_right = right;
        self.cam_up = self.cam_fwd.cross(right);

        let spirit_cap = if ctx.frame.quality < 0.30 {
            2
        } else if ctx.frame.quality < 0.60 {
            3
        } else {
            SPIRITS
        };
        for h in 0..spirit_cap {
            self.build_ribbon(ctx, h);
        }
        for slot in &mut self.spirit[spirit_cap..SPIRITS] {
            slot.3 = 0.0;
        }
        self.list_torii(ctx);

        let player_colour = (p_at(ctx.params, P_PLAYER_COLOUR) + 0.5).max(0.0) as u32 == 1;
        let follow = player_colour && ctx.frame.accent.3 > 0.5;
        let theme_rgb = if follow {
            ctx.frame.accent.xyz()
        } else {
            v3(
                p_at(ctx.params, P_THEME),
                p_at(ctx.params, P_THEME + 1),
                p_at(ctx.params, P_THEME + 2),
            )
        };
        let theme = rv_linear_to_oklab(theme_rgb);
        self.theme_hue = theme.2.atan2(theme.1);
        self.look_block = look_block(ctx, self.theme_hue);

        if ctx.post.len() > 1 {
            ctx.post[1] = i_at(ctx.inputs, IN_BLOOM);
        }
        if !ctx.post.is_empty() {
            ctx.post[0] = p_at(ctx.params, P_EXPOSURE);
        }
        if ctx.post.len() > 4 {
            let sea_look = (p_at(ctx.params, P_SEA_LOOK) + 0.5).max(0.0) as u32;
            ctx.post[4] = if sea_look == 0 { 0.0022 } else { 0.0 };
        }

        self.to_state_vec()
    }

    fn to_state_vec(&self) -> Vec<f32> {
        let base_len = 10_820;
        let raw_csr_len: usize = self.tile_n.iter().map(|&n| n as usize).sum();
        let csr_budget = MAX_STATE_FLOATS.saturating_sub(base_len);
        let mut out = Vec::with_capacity(base_len + raw_csr_len.min(csr_budget));

        // 0..20: camera & sea scalars
        out.extend_from_slice(&[self.cam_pos.0, self.cam_pos.1, self.cam_pos.2, self.roll]);
        out.extend_from_slice(&[self.cam_fwd.0, self.cam_fwd.1, self.cam_fwd.2, self.lens]);
        out.extend_from_slice(&[
            self.cam_right.0,
            self.cam_right.1,
            self.cam_right.2,
            self.sea_gen,
        ]);
        out.extend_from_slice(&[self.cam_up.0, self.cam_up.1, self.cam_up.2, self.sea_amp]);
        out.extend_from_slice(&[self.theme_hue, self.torii_n as f32, 0.0, 0.0]);

        // 20..40: spirit[5]
        for s in &self.spirit {
            out.extend_from_slice(&[s.0, s.1, s.2, s.3]);
        }
        // 40..60: bounds[5]
        for b in &self.bounds {
            out.extend_from_slice(&[b.0, b.1, b.2, b.3]);
        }
        // 60..220: chunks[40]
        for c in &self.chunks {
            out.extend_from_slice(&[c.0, c.1, c.2, c.3]);
        }
        // 220..260: this frame's light and colours (see look_block)
        out.extend_from_slice(&self.look_block);
        // 260..1060: ribbon[200]
        for r in &self.ribbon {
            out.extend_from_slice(&[r.0, r.1, r.2, r.3]);
        }
        // 1060..1860: ribbon_z[200]
        for z in &self.ribbon_z {
            out.extend_from_slice(&[z.0, z.1, z.2, z.3]);
        }
        // 1860..3460: ribbon_n[400] (vec4 xyz0)
        for n in &self.ribbon_n {
            out.extend_from_slice(&[n.0, n.1, n.2, n.3]);
        }
        // 3460..4260: flake[200]
        for f in &self.flake {
            out.extend_from_slice(&[f.0, f.1, f.2, f.3]);
        }
        // 4260..5060: flake_n[200]
        for f in &self.flake_n {
            out.extend_from_slice(&[f.0, f.1, f.2, f.3]);
        }
        // 5060..6596: torii_a[384]
        for a in &self.torii_a {
            out.extend_from_slice(&[a.0, a.1, a.2, a.3]);
        }
        // 6596..8132: torii_b[384]
        for b in &self.torii_b {
            out.extend_from_slice(&[b.0, b.1, b.2, b.3]);
        }
        // 8132..9668: torii_c[384]
        for c in &self.torii_c {
            out.extend_from_slice(&[c.0, c.1, c.2, c.3]);
        }

        // 9668..10820: tile_meta[576] = (csr_offset, count), capped to MAX_STATE_FLOATS
        let mut cursor = 0usize;
        let mut capped_counts = [0usize; TILES];
        for (k, &cnt_u32) in self.tile_n.iter().enumerate() {
            let room = csr_budget.saturating_sub(cursor);
            let cnt = (cnt_u32 as usize).min(room);
            capped_counts[k] = cnt;
            out.push(cursor as f32);
            out.push(cnt as f32);
            cursor += cnt;
        }
        debug_assert_eq!(out.len(), base_len);

        // 10820..: CSR tile_ids
        for (k, &cnt) in capped_counts.iter().enumerate() {
            let row_start = k * LIST;
            for j in 0..cnt {
                out.push(self.tile[row_start + j] as f32);
            }
        }
        out
    }
}

/// Floats in the light-and-colour block at state 220.
const LOOK_BLOCK: usize = 40;

/// A sky and sun preset (`Light` in `torii_sea_body.glsl`).
#[derive(Clone, Copy)]
struct Light {
    sun: V3,
    sun_colour: V3,
    zenith: V3,
    horizon: V3,
    ambient: V3,
    clouds: f32,
    night: f32,
    sky_sun: V3,
    sky_colour: V3,
    disc: f32,
}

/// The light of look `m`: day, dusk, twilight or night (`lightOf`).
fn light_of(m: f32) -> Light {
    let (sun, sun_colour, zenith, horizon, ambient, clouds, night, disc) = if m < 0.5 {
        (
            v3(-0.4, 0.32, 1.0),
            v3(1.0, 0.95, 0.85) * 3.0,
            v3(0.2, 0.4, 0.78),
            v3(0.7, 0.8, 0.9),
            v3(0.26, 0.34, 0.5),
            0.4,
            0.0,
            1.0,
        )
    } else if m < 1.5 {
        (
            v3(0.08, 0.06, 1.0),
            v3(1.0, 0.62, 0.36) * 3.6,
            v3(0.2, 0.22, 0.38),
            v3(0.95, 0.66, 0.46),
            v3(0.3, 0.26, 0.3),
            0.5,
            0.0,
            1.0,
        )
    } else if m < 2.5 {
        (
            v3(0.35, 0.1, 1.0),
            v3(1.0, 0.55, 0.42) * 1.1,
            v3(0.025, 0.05, 0.14),
            v3(0.42, 0.3, 0.38),
            v3(0.12, 0.16, 0.3),
            0.25,
            0.6,
            0.0,
        )
    } else {
        (
            v3(0.35, 0.42, 1.0),
            v3(0.55, 0.65, 0.9) * 0.55,
            v3(0.006, 0.01, 0.025),
            v3(0.03, 0.04, 0.07),
            v3(0.05, 0.065, 0.1),
            0.35,
            1.0,
            1.0,
        )
    };
    let sun = sun.normalize();
    Light {
        sun,
        sun_colour,
        zenith,
        horizon,
        ambient,
        clouds,
        night,
        sky_sun: sun,
        sky_colour: sun_colour,
        disc,
    }
}

/// The looks blended now as `(from, to, mix)`: a pinned look, or the song's (`looksNow`).
fn looks_now(ctx: &UpdateContext) -> V3 {
    let pinned = (p_at(ctx.params, P_LIGHT_MODE) + 0.5).floor();
    if pinned > 0.5 {
        return v3(pinned - 1.0, pinned - 1.0, 1.0);
    }
    v3(ctx.look.prev as f32, ctx.look.to as f32, ctx.look.mix)
}

/// The light now, crossing from the previous look (`lightNow`).
fn light_now(ctx: &UpdateContext) -> Light {
    let now = looks_now(ctx);
    let mut l = light_of(now.1);
    l.sky_sun = l.sun;
    l.sky_colour = l.sun_colour;
    if now.2 < 1.0 && (now.0 - now.1).abs() > 0.5 {
        let a = light_of(now.0);
        if now.2 < 0.5 {
            l.sky_sun = a.sun;
            l.sky_colour = a.sun_colour;
            l.disc = a.disc;
        }
        l.sky_colour *= (2.0 * now.2 - 1.0).abs();
        l.sun = mix3(a.sun, l.sun, now.2).normalize();
        l.sun_colour = mix3(a.sun_colour, l.sun_colour, now.2);
        l.zenith = mix3(a.zenith, l.zenith, now.2);
        l.horizon = mix3(a.horizon, l.horizon, now.2);
        l.ambient = mix3(a.ambient, l.ambient, now.2);
        l.clouds = mix(a.clouds, l.clouds, now.2);
        l.night = mix(a.night, l.night, now.2);
    }
    l
}

/// Colour `lightness` with `chroma` at `hue` (`tsOklch`).
fn oklch(ctx: &UpdateContext, lightness: f32, chroma: f32, hue: f32) -> V3 {
    let colourful = p_at(ctx.params, P_COLOURFUL);
    let a = chroma * colourful * hue.cos();
    let b = chroma * colourful * hue.sin();
    let l = lightness + 0.396_337_8 * a + 0.215_803_76 * b;
    let m = lightness - 0.105_561_35 * a - 0.063_854_17 * b;
    let s = lightness - 0.089_484_18 * a - 1.291_485_5 * b;
    let (l, m, s) = (l * l * l, m * m * m, s * s * s);
    v3(
        (4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_93 * s).max(0.0),
        (-1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * s).max(0.0),
        (-0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s).max(0.0),
    )
}

/// `c`'s lightness in the theme's hue (`tsThemed`).
fn themed(ctx: &UpdateContext, c: V3, chroma: f32, theme_hue: f32) -> V3 {
    oklch(ctx, rv_linear_to_oklab(c).0, chroma, theme_hue)
}

/// The spirits' colour in look `m` (`spiritOf`).
fn spirit_of(m: f32) -> V3 {
    if m < 0.5 {
        v3(0.72, 0.97, 0.95)
    } else if m < 1.5 {
        v3(0.78, 0.96, 0.9)
    } else if m < 2.5 {
        v3(0.6, 0.94, 1.0)
    } else {
        v3(0.5, 0.88, 1.0)
    }
}

/// The frame's light and the colours made from it, which the view shader used to
/// work out in every pixel: the light (`lightNow`), the spirits' tint
/// (`spiritColour`) and the marks sea's light and water (`seaInMarks`).
fn look_block(ctx: &UpdateContext, theme_hue: f32) -> [f32; LOOK_BLOCK] {
    let l = light_now(ctx);
    let now = looks_now(ctx);
    let spirit = themed(
        ctx,
        mix3(spirit_of(now.0), spirit_of(now.1), now.2),
        0.14,
        theme_hue,
    );
    let marks_light = themed(ctx, l.sun_colour * 0.6 + l.ambient * 1.6, 0.035, theme_hue);
    let marks_water = themed(
        ctx,
        v3(0.004, 0.009, 0.016) * (l.ambient * 2.0 + 0.5),
        0.008,
        theme_hue,
    );
    let rows: [(V3, f32); 10] = [
        (l.sun, l.clouds),
        (l.sun_colour, l.night),
        (l.zenith, l.disc),
        (l.horizon, 0.0),
        (l.ambient, 0.0),
        (l.sky_sun, 0.0),
        (l.sky_colour, 0.0),
        (spirit, 0.0),
        (marks_light, 0.0),
        (marks_water, 0.0),
    ];
    let mut out = [0.0; LOOK_BLOCK];
    for (i, (v, w)) in rows.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&[v.0, v.1, v.2, *w]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{LOOK_BLOCK, P_COLOURFUL, P_LIGHT_MODE, light_of, look_block, mix3};
    use crate::builtin;
    use crate::rhythm::Rhythm;
    use crate::scene::inputs::MusicValues;
    use crate::scene::rv::{FrameInfo, LookInfo, ShotInfo, UpdateContext, V3, v2, v3, v4};
    use crate::scene::{DeviceTier, FrameInput, Scene};
    use std::time::Instant;

    fn block_for(params: &[f32], look: LookInfo) -> [f32; LOOK_BLOCK] {
        let music = MusicValues::default();
        let mut post = vec![0.0; 16];
        let ctx = UpdateContext {
            frame: FrameInfo {
                time: 0.0,
                dt: 0.0,
                index: 0,
                first: false,
                resolution: v2(640.0, 480.0),
                aspect: 4.0 / 3.0,
                seed: 0,
                accent: v4(0.0, 0.0, 0.0, 0.0),
                covers: 0,
                quality: 1.0,
                tier: DeviceTier::T3,
                song: 0.0,
                song_seed: 0,
            },
            music: &music,
            inputs: &[],
            params,
            shot: ShotInfo::default(),
            look,
            spectrum: &[],
            waveform: &[],
            post: &mut post,
            chart: None,
            surface: None,
            cover_bytes: None,
        };
        look_block(&ctx, 0.0)
    }

    fn row(block: &[f32; LOOK_BLOCK], i: usize) -> V3 {
        v3(block[i * 4], block[i * 4 + 1], block[i * 4 + 2])
    }

    #[test]
    fn look_block_crosses_looks_as_the_view_shader_did() {
        let mut params = vec![0.0; 128];
        params[P_COLOURFUL] = 1.0;
        let crossing = LookInfo {
            prev: 0,
            to: 3,
            mix: 0.25,
            changes: 1,
        };
        let b = block_for(&params, crossing);
        let (day, night) = (light_of(0.0), light_of(3.0));
        // The sun and its colour move a quarter of the way to night.
        assert_eq!(row(&b, 0), mix3(day.sun, night.sun, 0.25).normalize());
        assert_eq!(row(&b, 1), mix3(day.sun_colour, night.sun_colour, 0.25));
        assert_eq!(b[7], 0.25, "night");
        // Before halfway the sky keeps the look it leaves, dimmed by |2 mix - 1|.
        assert_eq!(row(&b, 5), day.sun);
        assert_eq!(row(&b, 6), day.sun_colour * 0.5);
        assert_eq!(b[11], day.disc);

        // A pinned look (light mode n means look n - 1) ignores the song's looks.
        params[P_LIGHT_MODE] = 2.0;
        let pinned = block_for(&params, crossing);
        let dusk = light_of(1.0);
        assert_eq!(row(&pinned, 0), dusk.sun);
        assert_eq!(row(&pinned, 6), dusk.sun_colour);
        assert_eq!(pinned[7], 0.0, "night");
    }

    #[test]
    fn t0_keeps_every_third_gate_and_no_strays_as_the_camera_passes() {
        let b = builtin::find("Torii Sea").expect("Torii Sea scene");
        let mut scene = Scene::load_from(b.source, 48000).unwrap();
        let rhythm = Rhythm::default();
        let mut passed = std::collections::BTreeSet::new();
        for f in 0..600 {
            let t = f as f64 / 60.0;
            let step = scene.step(
                &FrameInput {
                    time: t,
                    rhythm: &rhythm,
                    chart: None,
                    song: (t, true),
                    song_chart: None,
                    song_seed: Some(0x1234_5678),
                    accent: None,
                    resolution: [224.0, 168.0],
                    covers_count: 0,
                    wall: Instant::now(),
                    local_time: None,
                    cover_bytes: None,
                    tier: DeviceTier::T0,
                },
                0.15,
            );
            let s = &step.state;
            let spacing = step.params[super::P_SPACING];
            passed.insert((s[2] / spacing).floor() as i64);
            let listed = s[17] as usize;
            assert!(listed > 0, "frame {f} lists no gates");
            // Under T0's cap of 72, no listed gate is cut, so none pops in
            // nearer than FAR.
            assert!(listed < 72, "frame {f} lists {listed} gates");
            for n in 0..listed {
                // torii_c[n].w: the gate's number, or -1 - j for stray j.
                let slot = s[8132 + 4 * n + 3];
                assert!(slot >= 0.0, "frame {f}: T0 lists stray {slot}");
                let number = slot as i64;
                assert_eq!(
                    number.rem_euclid(3),
                    0,
                    "frame {f}: gate {number} is not one of the kept third"
                );
            }
        }
        assert!(passed.len() > 2, "the camera passed {} gates", passed.len());
    }

    #[test]
    fn torii_sea_manifest_and_120_frames() {
        let b = builtin::find("Torii Sea").expect("Torii Sea scene");
        let mut scene = Scene::load_from(b.source, 48000).unwrap();
        let rhythm = Rhythm::default();
        let mut last_state = Vec::new();
        let mut last_post = Vec::new();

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
                78,
                "unexpected torii-sea param float count"
            );
            assert!(
                step.state.len() >= 10_820 && step.state.len() <= 64_512,
                "frame {i} state len out of range: {}",
                step.state.len()
            );
            assert!(
                step.state.iter().all(|v| v.is_finite()),
                "frame {i} non-finite"
            );
            assert!(step.state[17] > 0.0, "frame {i} should list visible torii");
            if i == 119 {
                last_state = step.state;
                last_post = step.post;
            }
        }
        assert!(last_state.iter().any(|&v| v != 0.0));
        assert!(last_post.len() >= 5);
        assert!((last_post[4] - 0.0022).abs() < 1e-6);
    }
}
