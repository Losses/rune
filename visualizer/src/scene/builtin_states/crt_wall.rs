//! 1:1 CPU state simulation port of `HEAD:visualizer/scenes/crt-wall/{state.wgsl,update.wgsl,plan.wgsl}`.

use super::{BUILD_LEAN, build_at};
use crate::scene::rv::{
    UpdateContext, V2, V3, V4, fract, mix, rv_linear_to_oklab, rv_oklab_to_linear, rv_unit,
    smoothstep, v2, v3,
};

fn effective_distance(ctx: &UpdateContext) -> f32 {
    p_at(ctx.params, P_DISTANCE) * mix(0.55, 1.0, smoothstep(0.15, 0.75, ctx.frame.quality))
}

const MODELS: usize = 7;
const BY_WIDTH: [usize; 7] = [3, 0, 6, 5, 1, 4, 2];
const SIZES: [V3; 7] = [
    V3(0.46, 0.4, 0.4),
    V3(0.66, 0.54, 0.5),
    V3(0.86, 0.66, 0.6),
    V3(0.34, 0.32, 0.34),
    V3(0.8, 0.56, 0.5),
    V3(0.58, 0.5, 0.52),
    V3(0.52, 0.7, 0.48),
];
const WIDTH_BY_RANK: [f32; 7] = [0.34, 0.46, 0.52, 0.58, 0.66, 0.8, 0.86];
const HEIGHT_BY_RANK: [f32; 7] = [0.32, 0.4, 0.7, 0.5, 0.54, 0.56, 0.66];
const SCREEN_RECTS: [V4; 7] = [
    V4(0.03, 0.04, 0.345, 0.36),
    V4(0.04, 0.05, 0.5, 0.49),
    V4(0.05, 0.16, 0.81, 0.62),
    V4(0.025, 0.07, 0.315, 0.3),
    V4(0.3, 0.05, 0.77, 0.51),
    V4(0.04, 0.12, 0.54, 0.47),
    V4(0.05, 0.3, 0.47, 0.66),
];

const BAY_W: f32 = 2.4;
const BLOCK_H: f32 = 1.6;
const SIDE_GAP: f32 = 0.04;
const STACK_GAP: f32 = 0.012;

const PLAN_BAYS: usize = 8;
const PLAN_BLOCKS: usize = 8;
const PLAN_ROWS: usize = 64;
/// Floats per pile in a plan row: y[8], two floats of packed models, plinth, push.
const PILE_STRIDE: usize = 12;
/// Floats per plan row: 12-float bay header (key, y0, pad, x[6], packed widths, count), five piles.
const PLAN_STRIDE: usize = 12 + 5 * PILE_STRIDE;
const PLAN_POOLS: usize = 8;
const POOL_CELL: V2 = V2(3.2, 2.8);
const SCOPE_POINTS: usize = 96;
const SCOPE_RUNS: usize = 12;

const BURST_SHOWS: [u32; 4] = [0, 2, 1, 3];

// Inputs order from crt-wall/scene.toml (7 inputs).
const IN_BEAT: usize = 0;
const IN_SECTION: usize = 1;
const IN_WAY: usize = 2;
const IN_PACE: usize = 3;
const IN_AUDIBLE: usize = 4;
const IN_SECTION_LEVEL: usize = 5;
const IN_ENERGY: usize = 6;
const IN_BEAT_PACE: usize = 7;
const IN_BUILD: usize = 8;

// Params order from crt-wall/scene.toml (40 params -> 41 floats).
const P_SHARE: usize = 0;
const P_CHANGE_TIME: usize = 1;
const P_CHANGE_WAY: usize = 2;
const P_SNOW: usize = 3;
const P_SCOPE: usize = 4;
const P_COVER: usize = 5;
const P_COVER_GREY: usize = 6;
const P_NOW_PLAYING: usize = 7;
const P_COVER_LIGHT: usize = 8;
const P_GROUP: usize = 9;
const P_OFF_ALWAYS: usize = 10;
const P_OFF: usize = 11;
const P_BRIGHTNESS: usize = 12;
const P_ENERGY_LIGHT: usize = 13;
const P_PERSIST: usize = 14;
const P_GAPS: usize = 15;
const P_CABINET: usize = 16;
const P_WEAR: usize = 17;
const P_ODD: usize = 18;
const P_SURFACE: usize = 19;
const P_GLASS: usize = 20;
const P_KEY: usize = 21;
const P_SHADOWS: usize = 22;
const P_SPILL: usize = 23;
const P_POOLS: usize = 24;
const P_FILL: usize = 25;
const P_DISTANCE: usize = 26;
const P_SIDE_ANGLE: usize = 27;
const P_CRUISE: usize = 28;
const P_PUSH: usize = 29;
const P_EASE: usize = 30;
const P_ACCEL: usize = 31;
const P_ENERGY_SPEED: usize = 32;
const P_PLAYER_COLOUR: usize = 33;
const P_TINT: usize = 34; // 34, 35, 36
const P_CHROMA: usize = 37;
const P_EXPOSURE: usize = 38;
const P_GLOW: usize = 39;
const P_GRAIN: usize = 40;

#[allow(dead_code)]
const _UNUSED_CONSTS_OK: usize = P_SHARE
    + P_CHANGE_TIME
    + P_CHANGE_WAY
    + P_SNOW
    + P_SCOPE
    + P_COVER
    + P_NOW_PLAYING
    + P_COVER_LIGHT
    + P_GROUP
    + P_BRIGHTNESS
    + P_ENERGY_LIGHT
    + P_PERSIST
    + P_CABINET
    + P_WEAR
    + P_ODD
    + P_SURFACE
    + P_GLASS
    + P_SHADOWS
    + P_SPILL
    + P_POOLS
    + P_FILL;

#[derive(Clone, Copy, Default)]
struct Bay {
    x: [f32; 6],
    widest: [usize; 5],
    count: usize,
}

#[derive(Clone, Copy, Default)]
struct Column {
    x0: f32,
    x1: f32,
    widest: usize,
    j: usize,
    id: f32,
    y0: f32,
    push: f32,
}

#[derive(Clone, Copy, Default)]
struct Pile {
    y: [f32; 8],
    model: [usize; 7],
    count: usize,
    plinth: f32,
}

#[derive(Clone, Copy, Default)]
struct Set {
    centre: V3,
    half: V3,
    model: usize,
    id: V2,
    on: bool,
    y0: f32,
    y1: f32,
    plinth: f32,
}

pub struct CrtWallState {
    cam: V3,
    yaw: f32,
    pitch: f32,
    lens: f32,
    view: f32,
    cuts: u32,
    roll: f32,
    dir: f32,
    vel: f32,
    vtgt: f32,
    count: f32,
    step_age: f32,
    bar: f32,
    trig: f32,
    gain: f32,
    dark: f32,
    section: f32,
    way: f32,
    hero_on: f32,
    hero_id: V2,
    hero_kind: f32,
    hero_pick: f32,
    aim: V3,
    reach: f32,
    push: f32,
    side: f32,
    phosphor: V3,
    key: V3,
    colour: f32,
    theme_ramp: [V4; 4],
    cover_w: f32,
}

impl Default for CrtWallState {
    fn default() -> Self {
        Self {
            cam: V3(0.0, 10.0, -4.0),
            yaw: 0.0,
            pitch: 0.0,
            lens: 0.5,
            view: 0.0,
            cuts: 0,
            roll: 0.0,
            dir: 1.0,
            vel: 0.35,
            vtgt: 0.35,
            count: 0.0,
            step_age: 1000.0,
            bar: 0.0,
            trig: 0.0,
            gain: 4.0,
            dark: 0.2,
            section: 0.0,
            way: 0.0,
            hero_on: 0.0,
            hero_id: V2::ZERO,
            hero_kind: 0.0,
            hero_pick: 0.0,
            aim: V3::ZERO,
            reach: 4.0,
            push: 0.0,
            side: 0.0,
            phosphor: v3(0.5, 0.85, 0.65),
            key: v3(0.82, 0.9, 1.0),
            colour: 0.0,
            theme_ramp: [V4::default(); 4],
            cover_w: 1.0,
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
fn bay_lift(b: f32) -> f32 {
    hash2(v2(b, 3.7)) * BLOCK_H
}

fn bay_of(b: f32, kb: f32) -> Bay {
    let seed = b * 7.3 + kb * 1.71;
    let mut bay = Bay::default();
    let mut widths = [0.0f32; 5];
    let mut used = 0.0f32;
    let mut n = 0usize;
    for (j, width) in widths.iter_mut().enumerate() {
        let mut c = (hash2(v2(seed, j as f32 + 0.5)).powf(1.25) * 7.0) as usize;
        let mut fits = 0usize;
        for (r, &wr) in WIDTH_BY_RANK.iter().enumerate().skip(1) {
            if used + wr + SIDE_GAP <= BAY_W {
                fits = r;
            }
        }
        c = c.min(fits);
        let w = WIDTH_BY_RANK[c] + SIDE_GAP;
        if used + w > BAY_W {
            break;
        }
        bay.widest[j] = c;
        *width = w;
        used += w;
        n += 1;
    }
    let first = (hash2(v2(seed, 7.7)) * 5.0) as usize;
    for _round in 0..2 {
        for kk in 0..10usize {
            let j = kk % 5;
            if kk >= first && kk < first + 5 && j < n && bay.widest[j] < MODELS - 1 {
                let grow = WIDTH_BY_RANK[bay.widest[j] + 1] - WIDTH_BY_RANK[bay.widest[j]];
                if used + grow <= BAY_W {
                    bay.widest[j] += 1;
                    widths[j] += grow;
                    used += grow;
                }
            }
        }
    }
    let spare = (BAY_W - used) / n.max(1) as f32;
    let mut x = b * BAY_W;
    for (j, &width) in widths.iter().enumerate() {
        bay.x[j] = x;
        if j < n {
            x += width + spare;
        }
    }
    bay.x[5] = x;
    if n <= 5 {
        bay.x[n] = (b + 1.0) * BAY_W;
    }
    bay.count = n;
    bay
}

fn column_in(bay: &Bay, b: f32, kb: f32, x: f32) -> Column {
    let mut j = 0usize;
    let mut c = Column {
        x0: bay.x[0],
        x1: bay.x[1],
        widest: bay.widest[0],
        j: 0,
        id: 0.0,
        y0: kb * BLOCK_H + bay_lift(b),
        push: 0.0,
    };
    for col_k in 1..5usize {
        if col_k < bay.count && x >= bay.x[col_k] {
            j = col_k;
            c.x0 = bay.x[col_k];
            c.x1 = bay.x[col_k + 1];
            c.widest = bay.widest[col_k];
        }
    }
    c.j = j;
    c.id = b * 8.0 + j as f32 + kb * 1009.0;
    let h = hash2(v2(c.id, 5.1));
    c.push = if h > 0.8 {
        0.25
    } else if h > 0.45 {
        0.1
    } else {
        0.0
    };
    c
}

fn column_j(bay: &Bay, b: f32, kb: f32, j: usize) -> Column {
    let x = bay.x[j.min(5)];
    column_in(bay, b, kb, x)
}

fn pile_of(c: &Column) -> Pile {
    let mut pile = Pile::default();
    let mut y = c.y0;
    let top = y + BLOCK_H;
    let mut n = 0usize;
    for (i, slot) in pile.model.iter_mut().enumerate() {
        let narrower =
            (hash2(v2(c.id * 1.3, i as f32 + 0.25)).powf(2.5) * (c.widest + 1) as f32) as usize;
        let mut m = BY_WIDTH[c.widest - narrower.min(c.widest)];
        if y + SIZES[m].1 + STACK_GAP > top {
            let mut best = 99usize;
            let mut tallest = 0.0f32;
            for (w, &h) in HEIGHT_BY_RANK.iter().enumerate() {
                if w <= c.widest && y + h + STACK_GAP <= top && h > tallest {
                    tallest = h;
                    best = BY_WIDTH[w];
                }
            }
            if best == 99 {
                break;
            }
            m = best;
        }
        *slot = m;
        y += SIZES[m].1 + STACK_GAP;
        n += 1;
    }
    pile.count = n;
    pile.plinth = if n > 0 { (top - y) / n as f32 } else { 0.0 };
    y = c.y0;
    for i in 0..8usize {
        pile.y[i] = y;
        if i < n {
            y += SIZES[pile.model[i]].1 + pile.plinth + STACK_GAP;
        }
    }
    pile
}

fn set_at(c: &Column, pile: &Pile, y: f32, gaps: f32) -> Set {
    let mut s = Set {
        y0: c.y0,
        y1: c.y0 + BLOCK_H,
        ..Set::default()
    };
    let mut y0 = pile.y[0];
    let mut y1 = pile.y[1];
    let mut model = pile.model[0];
    for j in 1..7usize {
        if j < pile.count && y >= pile.y[j] {
            y0 = pile.y[j];
            y1 = pile.y[j + 1];
            model = pile.model[j];
        }
    }
    let end = pile.y[pile.count.min(7)];
    if pile.count == 0 || y < pile.y[0] {
        return s;
    }
    if y >= end {
        s.y0 = end;
        return s;
    }
    s.y0 = y0;
    s.y1 = y1;
    s.model = model;
    let m = SIZES[s.model];
    s.id = v2(c.id, (s.y0 * 7.0).floor());
    s.on = hash2(v2(s.id.0 + 0.37, s.id.1 + 0.37)) >= gaps;
    let room = c.x1 - c.x0 - SIDE_GAP - m.0;
    let side = (hash2(v2(s.id.0 + 0.71, s.id.1 + 0.71)) * 3.0).floor() * 0.5;
    let x = c.x0 + 0.5 * SIDE_GAP + room * side + 0.5 * m.0;
    let depth = m.2 + c.push + 0.08 * hash2(v2(s.id.0 + 0.93, s.id.1 + 0.93));
    let height = m.1 + pile.plinth;
    s.plinth = pile.plinth;
    s.centre = v3(x, s.y0 + 0.5 * height, -0.5 * depth);
    s.half = v3(0.5 * m.0, 0.5 * height, 0.5 * depth);
    s
}

fn set_here(x: f32, y: f32, gaps: f32) -> Set {
    let b = (x / BAY_W).floor();
    let lift = bay_lift(b);
    let kb = ((y - lift) / BLOCK_H).floor();
    let bay = bay_of(b, kb);
    let c = column_in(&bay, b, kb, x);
    let pile = pile_of(&c);
    set_at(&c, &pile, y, gaps)
}

#[inline]
fn sample_waveform(waveform: &[[f32; 2]], x: f32) -> V2 {
    if waveform.is_empty() {
        return V2::ZERO;
    }
    let n = waveform.len();
    let f = x.clamp(0.0, 1.0) * (n - 1) as f32;
    let i0 = (f.floor() as usize).min(n - 1);
    let i1 = (i0 + 1).min(n - 1);
    let t = f - i0 as f32;
    let a = waveform[i0];
    let b = waveform[i1];
    v2(a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t)
}

impl CrtWallState {
    #[inline]
    fn random(&self, ctx: &UpdateContext, n: u32) -> f32 {
        let s = (ctx.shot.seed * 16_777_215.0).max(0.0) as u32;
        rv_unit(s.wrapping_mul(2_654_435_761).wrapping_add(n))
    }

    fn hero_suits(&self, s: &Set, fill: u32, yaw: f32, gaps: f32) -> bool {
        if !s.on {
            return false;
        }
        let scr = SCREEN_RECTS[s.model];
        if scr.3 - scr.1 < 0.3 {
            return false;
        }
        if fill <= 2 {
            let front = s.centre.2 - s.half.2;
            let sy = yaw.signum();
            for i in 0..2 {
                let n = set_here(
                    s.centre.0 - sy * (s.half.0 + 0.12 + 0.35 * i as f32),
                    s.centre.1,
                    gaps,
                );
                if n.on && n.centre.2 - n.half.2 < front - 0.03 {
                    return false;
                }
            }
        }
        true
    }

    fn choose_burst(&mut self, ctx: &UpdateContext) {
        let fill = ctx.shot.fill;
        self.view = 4.0;
        self.roll = ctx.shot.roll;
        let way = if self.random(ctx, 2) < 0.5 { -1.0 } else { 1.0 };
        if fill == 1 || self.side == 0.0 {
            self.side = way;
        } else if fill == 2 {
            self.side = -self.side;
        }
        let mut yaw = 0.0f32;
        let mut lens = 0.3f32;
        if fill == 1 {
            yaw = self.side * 0.35;
        } else if fill == 2 {
            yaw = self.side * 0.44;
        } else {
            lens = 0.25;
        }
        self.yaw = yaw;
        self.pitch = (self.random(ctx, 3) - 0.5) * 0.04;
        self.lens = lens;
        self.dir = way;
        self.hero_kind = BURST_SHOWS[(fill - 1).min(3) as usize] as f32;
        self.hero_pick = self.random(ctx, 4);

        let place = v2(
            self.cam.0
                + (40.0 + 200.0 * self.random(ctx, 5))
                    * if self.random(ctx, 6) < 0.5 { -1.0 } else { 1.0 },
            1.0 + 60.0 * self.random(ctx, 7),
        );
        let gaps = p_at(ctx.params, P_GAPS);
        let mut s = Set::default();
        let mut found = false;
        for i in 0..24u32 {
            let c = set_here(
                place.0 + (self.random(ctx, 20 + i) - 0.5) * 6.0,
                place.1 + (self.random(ctx, 60 + i) - 0.5) * 4.0,
                gaps,
            );
            if self.hero_suits(&c, fill, yaw, gaps) {
                s = c;
                found = true;
                break;
            }
        }
        self.hero_on = if found { 1.0 } else { 0.0 };
        self.hero_id = s.id;
        self.push = 0.0;
        if !found {
            self.aim = place.extend(-0.5);
            self.reach = effective_distance(ctx) * 0.85;
            self.cam = self.aim - v3(yaw.sin(), 0.0, yaw.cos()) * self.reach;
            return;
        }

        let scr = SCREEN_RECTS[s.model];
        let low = s.centre - s.half;
        let front = s.centre.2 - s.half.2;
        let screen_at = v3(
            low.0 + 0.5 * (scr.0 + scr.2),
            low.1 + s.plinth + 0.5 * (scr.1 + scr.3),
            front,
        );
        let screen_box = v2(scr.2 - scr.0, scr.3 - scr.1);
        let set_at_front = v3(s.centre.0, s.centre.1, front);
        let mut b_box = screen_box;
        let mut share = 0.7f32;
        self.aim = screen_at;
        if fill == 1 {
            b_box = v2(2.0 * s.half.0, 2.0 * s.half.1);
            share = 0.55;
            self.aim = set_at_front;
        } else if fill == 2 {
            b_box = v2(2.0 * s.half.0, 2.0 * s.half.1);
            share = 0.62;
            self.aim = set_at_front + (screen_at - set_at_front) * 0.4;
        } else if fill == 4 {
            share = (0.96 * ctx.frame.aspect * b_box.1 / b_box.0.max(1e-4)).min(0.95);
        }
        if fill <= 3 {
            let ratio = b_box.0 / b_box.1.max(1e-4);
            let c = self.roll.cos();
            let t = self.roll.sin().abs();
            let tall = 0.5 * share * (c + ratio * t);
            let wide = 0.5 * share * (ratio * c + t);
            share *= (0.46 / tall.max(1e-4))
                .min(0.46 * ctx.frame.aspect / wide.max(1e-4))
                .min(1.0);
        }
        self.reach = b_box.1 / (2.0 * lens * share);
        let f = v3(
            yaw.sin() * self.pitch.cos(),
            self.pitch.sin(),
            yaw.cos() * self.pitch.cos(),
        );
        self.cam = self.aim - f * self.reach;
    }

    fn choose_view(&mut self, ctx: &UpdateContext) {
        if ctx.shot.fill > 0 {
            self.choose_burst(ctx);
            return;
        }
        self.hero_on = 0.0;
        let r2 = self.random(ctx, 2);
        let r3 = self.random(ctx, 3);
        let v = ctx.shot.index.min(3) as f32;
        self.view = v;
        self.roll = ctx.shot.roll;
        let way = if r2 < 0.5 { -1.0 } else { 1.0 };
        let dist = effective_distance(ctx);
        if v < 0.5 {
            self.cam.2 = -dist;
            self.yaw = 0.015 * way;
            self.pitch = (r3 - 0.5) * 0.08;
            self.lens = 0.5;
            self.dir = way;
        } else if v < 1.5 {
            self.cam.2 = -dist * 0.7;
            self.yaw = way * p_at(ctx.params, P_SIDE_ANGLE) * 0.017_453_3;
            self.pitch = (r3 - 0.5) * 0.14;
            self.lens = 0.5;
            self.dir = way;
        } else if v < 2.5 {
            self.cam.2 = -dist * 0.85;
            self.yaw = way * 0.12;
            self.pitch = (r3 - 0.5) * 0.06;
            self.lens = 0.3;
            self.dir = way;
        } else {
            self.cam.2 = -dist * 0.6;
            self.yaw = way * 0.05;
            self.pitch = 0.52 + 0.17 * r3;
            self.lens = 0.6;
            self.roll = ctx.shot.roll * 0.33;
            self.dir = way;
        }
        self.cam.0 += (40.0 + 200.0 * self.random(ctx, 5))
            * if self.random(ctx, 6) < 0.5 { -1.0 } else { 1.0 };
        self.cam.1 = 1.0 + 60.0 * self.random(ctx, 7);
    }

    fn decide_wall(&mut self, ctx: &UpdateContext) {
        self.dark = p_at(ctx.params, P_OFF_ALWAYS)
            + p_at(ctx.params, P_OFF)
                * (1.0 - i_at(ctx.inputs, IN_SECTION_LEVEL))
                    .max(0.0)
                    .powf(1.5);
        self.section = i_at(ctx.inputs, IN_SECTION) + 101.0 * (ctx.shot.seed * 9973.0).floor();
        self.way = (i_at(ctx.inputs, IN_WAY) + 0.5).floor().clamp(0.0, 4.0);
        self.cover_w = if ctx.look.to == 0 {
            p_at(ctx.params, P_COVER_GREY).clamp(0.0, 1.0)
        } else {
            1.0
        };
    }

    fn set_colours(&mut self, ctx: &UpdateContext) {
        let player_colour = (p_at(ctx.params, P_PLAYER_COLOUR) + 0.5).max(0.0) as u32 == 1;
        let hue_of = if player_colour && ctx.frame.accent.3 > 0.5 {
            ctx.frame.accent.xyz()
        } else {
            v3(
                p_at(ctx.params, P_TINT),
                p_at(ctx.params, P_TINT + 1),
                p_at(ctx.params, P_TINT + 2),
            )
        };
        let lab = rv_linear_to_oklab(hue_of);
        let h = lab.2.atan2(lab.1);
        let c = v2(lab.1, lab.2).length().min(0.17) * p_at(ctx.params, P_CHROMA);
        self.phosphor = rv_oklab_to_linear(v3(0.72, c * h.cos(), c * h.sin())).max(V3::ZERO);
        self.key = v3(0.82, 0.9, 1.0) * p_at(ctx.params, P_KEY);
        self.theme_ramp[0] = rv_oklab_to_linear(v3(0.12, 0.03 * h.cos(), 0.03 * h.sin()))
            .max(V3::ZERO)
            .extend(1.0);
        self.theme_ramp[1] = rv_oklab_to_linear(v3(0.36, 0.14 * h.cos(), 0.14 * h.sin()))
            .max(V3::ZERO)
            .extend(1.0);
        self.theme_ramp[2] = rv_oklab_to_linear(v3(0.62, 0.19 * h.cos(), 0.19 * h.sin()))
            .max(V3::ZERO)
            .extend(1.0);
        self.theme_ramp[3] = rv_oklab_to_linear(v3(0.95, 0.03 * h.cos(), 0.03 * h.sin()))
            .max(V3::ZERO)
            .extend(1.0);
        self.colour = if ctx.look.prev == 1 {
            1.0 - ctx.look.mix
        } else {
            0.0
        } + if ctx.look.to == 1 { ctx.look.mix } else { 0.0 };
    }

    fn set_scope(&mut self, ctx: &UpdateContext, dt: f32) {
        let mut sum = 0.0f32;
        let mut found = -1.0f32;
        let mut last = 0.0f32;
        for i in 0..256 {
            let x = i as f32 / 255.0;
            let s = sample_waveform(ctx.waveform, x);
            let m = 0.5 * (s.0 + s.1);
            sum += s.dot(s);
            if found < 0.0 && i > 0 && x < 0.5 && last < 0.0 && m >= 0.0 {
                found = x;
            }
            last = m;
        }
        self.trig = found.max(0.0);
        let rms = (sum / 512.0).sqrt();
        let want = 0.6 / (rms * 2.5).max(0.02);
        self.gain += (want.min(40.0) - self.gain) * (1.0 - (-dt / 0.3).exp());
    }

    #[inline]
    fn plan_look(&self) -> V2 {
        let f = v3(
            self.yaw.sin() * self.pitch.cos(),
            self.pitch.sin(),
            self.yaw.cos() * self.pitch.cos(),
        );
        self.cam.xy() + f.xy() * ((-0.5 - self.cam.2) / f.2.max(0.05))
    }

    #[inline]
    fn stereo_point(&self, waveform: &[[f32; 2]], i: usize) -> V2 {
        let s = sample_waveform(waveform, i as f32 / (SCOPE_POINTS - 1) as f32) * self.gain;
        v2(s.0 - s.1, s.0 + s.1) * 0.62
    }

    pub fn update(&mut self, ctx: &mut UpdateContext) -> Vec<f32> {
        let dt = ctx.dt();
        if ctx.frame.first {
            let dist = effective_distance(ctx);
            let cruise = p_at(ctx.params, P_CRUISE);
            self.cam = v3(0.0, 10.0, -dist);
            self.gain = 4.0;
            self.cuts = ctx.shot.cuts;
            self.choose_view(ctx);
            self.decide_wall(ctx);
            if self.view < 3.5 {
                self.cam.0 += self.dir * cruise * ctx.frame.song;
            }
            self.vel = cruise;
            self.vtgt = cruise;
            self.step_age = 1000.0;
        }

        let pace = i_at(ctx.inputs, IN_PACE);
        let audible = i_at(ctx.inputs, IN_AUDIBLE);
        let energy = i_at(ctx.inputs, IN_ENERGY);
        let beat_len = 60.0 / (90.0 * i_at(ctx.inputs, IN_BEAT_PACE).max(1e-3));
        self.step_age = (self.step_age + dt).min(1000.0);
        let heard = audible > 0.3;
        let stepped = i_at(ctx.inputs, IN_BEAT) > 0.5 && heard && self.step_age >= 0.5 * beat_len;
        if stepped {
            self.count += 1.0;
            self.step_age = 0.0;
        }

        let mut fresh = false;
        if ctx.shot.cuts != self.cuts {
            self.cuts = ctx.shot.cuts;
            self.choose_view(ctx);
            self.decide_wall(ctx);
            fresh = true;
        }

        let cruise = p_at(ctx.params, P_CRUISE)
            * pace
            * (1.0 + p_at(ctx.params, P_ENERGY_SPEED) * (mix(0.6, 1.4, energy) - 1.0))
            * audible;
        let ease = p_at(ctx.params, P_EASE).max(0.05);
        self.vtgt = cruise
            + (self.vtgt - cruise) * (-dt / ease).exp()
            + if stepped { 1.0 } else { 0.0 } * p_at(ctx.params, P_PUSH) * cruise;
        if fresh {
            self.vel = self.vtgt;
        }
        let accel = p_at(ctx.params, P_ACCEL).max(0.01);
        self.vel += (self.vtgt - self.vel) * (1.0 - (-dt / accel).exp());

        let mut view_speed = 1.0f32;
        if self.view > 0.5 && self.view < 1.5 {
            view_speed = 1.6;
        } else if self.view > 1.5 && self.view < 2.5 {
            view_speed = 0.45;
        } else if self.view > 2.5 && self.view < 3.5 {
            view_speed = 1.2;
        }

        if self.view > 3.5 {
            self.push = (self.push + dt * audible).min(1.0);
            let f = v3(
                self.yaw.sin() * self.pitch.cos(),
                self.pitch.sin(),
                self.yaw.cos() * self.pitch.cos(),
            );
            let eased = 1.0 - (1.0 - self.push) * (1.0 - self.push);
            self.cam = self.aim - f * (self.reach * (1.0 - 0.04 * eased));
        } else {
            self.cam.0 += dt * self.dir * self.vel * view_speed;
        }

        self.bar += dt * audible;

        self.set_colours(ctx);
        self.set_scope(ctx, dt);

        if !ctx.post.is_empty() {
            ctx.post[0] = p_at(ctx.params, P_EXPOSURE);
        }
        if ctx.post.len() > 1 {
            ctx.post[1] = p_at(ctx.params, P_GLOW);
        }
        if ctx.post.len() > 6 {
            ctx.post[6] = p_at(ctx.params, P_GRAIN);
        }
        if ctx.post.len() > 4 {
            ctx.post[4] = 0.0;
        }

        self.to_state_vec(ctx)
    }

    fn to_state_vec(&self, ctx: &UpdateContext) -> Vec<f32> {
        let mut out = Vec::with_capacity(48 + 4 + 192 + 192 + 48 + 192 + PLAN_ROWS * PLAN_STRIDE);

        // 0..48: Scene scalars & theme ramp
        out.extend_from_slice(&[self.cam.0, self.cam.1, self.cam.2, self.yaw]);
        // The lean-in of an announced section is applied here, to the value written out: `self.lens`
        // carries over between frames (a burst picks it, the next cut starts from it) and stays clean.
        let lens = self.lens * (1.0 - BUILD_LEAN * build_at(ctx.inputs, IN_BUILD));
        out.extend_from_slice(&[self.pitch, lens, self.view, self.roll]);
        out.extend_from_slice(&[self.count, self.step_age, self.bar, self.trig]);
        out.extend_from_slice(&[self.gain, self.dark, self.section, self.way]);
        out.extend_from_slice(&[self.hero_on, self.hero_id.0, self.hero_id.1, self.hero_kind]);
        out.extend_from_slice(&[self.hero_pick, self.cover_w, self.colour, 0.0]);
        out.extend_from_slice(&[self.phosphor.0, self.phosphor.1, self.phosphor.2, 0.0]);
        out.extend_from_slice(&[self.key.0, self.key.1, self.key.2, 0.0]);
        for r in &self.theme_ramp {
            out.extend_from_slice(&[r.0, r.1, r.2, r.3]);
        }

        // 48..52: plan_corner.xy, first_pool.xy
        let at = self.plan_look();
        let corner = v2((at.0 / BAY_W).floor() - (PLAN_BAYS / 2) as f32, at.1);
        let first_pool = v2(
            (at.0 / POOL_CELL.0).floor() - (PLAN_POOLS / 2) as f32,
            (at.1 / POOL_CELL.1).floor() - (PLAN_POOLS / 2) as f32,
        );
        out.extend_from_slice(&[corner.0, corner.1, first_pool.0, first_pool.1]);

        // 52..76: CPU-precomputed per-frame camera basis and shading constants
        // packed into uHead[13..18] (previously unused pools[8][8] region).
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        let (sr, cr) = self.roll.sin_cos();
        let cam_f = v3(sy * cp, sp, cy * cp);
        let right0 = v3(cy, 0.0, -sy);
        let up0 = v3(
            cam_f.1 * right0.2 - cam_f.2 * right0.1,
            cam_f.2 * right0.0 - cam_f.0 * right0.2,
            cam_f.0 * right0.1 - cam_f.1 * right0.0,
        );
        let two_lens = 2.0 * lens;
        let cam_right2l = (right0 * cr + up0 * sr) * two_lens;
        let cam_up2l = (up0 * cr - right0 * sr) * two_lens;

        let s_light = p_at(ctx.params, P_BRIGHTNESS)
            * (1.0
                + p_at(ctx.params, P_ENERGY_LIGHT) * (0.45 * i_at(ctx.inputs, IN_ENERGY) - 0.25));
        let cw = (p_at(ctx.params, P_CHANGE_WAY) + 0.5).floor() as i32;
        let way_now = if cw > 0 {
            cw - 1
        } else {
            (self.way + 0.5).floor().clamp(0.0, 4.0) as i32
        };
        let snow_w = p_at(ctx.params, P_SNOW).max(0.0);
        let scope_w = p_at(ctx.params, P_SCOPE).max(0.0);
        let cover_p_base = (p_at(ctx.params, P_COVER) * self.cover_w).max(0.0);

        const GREY_DIM: f32 = 0.6;
        const GREY_TINT: f32 = 0.07;
        let luma = |c: V3| c.0 * 0.2126 + c.1 * 0.7152 + c.2 * 0.0722;
        let r2 = self.theme_ramp[2].xyz();
        let r2_luma = luma(r2).max(1e-3);
        let tint = v3(r2.0 / r2_luma, r2.1 / r2_luma, r2.2 / r2_luma);
        let mixed = v3(
            mix(1.0, tint.0, GREY_TINT),
            mix(1.0, tint.1, GREY_TINT),
            mix(1.0, tint.2, GREY_TINT),
        );
        let mixed_luma = luma(mixed).max(1e-4);
        let grey_tint = v3(
            mixed.0 / mixed_luma * GREY_DIM,
            mixed.1 / mixed_luma * GREY_DIM,
            mixed.2 / mixed_luma * GREY_DIM,
        );

        // uHead[13] (52..56): [cam_f.xyz, 2.0 * lens]
        out.extend_from_slice(&[cam_f.0, cam_f.1, cam_f.2, two_lens]);
        // uHead[14] (56..60): [cam_right2L.xyz, 0.0]
        out.extend_from_slice(&[cam_right2l.0, cam_right2l.1, cam_right2l.2, 0.0]);
        // uHead[15] (60..64): [cam_up2L.xyz, 0.0]
        out.extend_from_slice(&[cam_up2l.0, cam_up2l.1, cam_up2l.2, 0.0]);
        // uHead[16] (64..68): [sLight, float(wayNow), snowW, scopeW]
        out.extend_from_slice(&[s_light, way_now as f32, snow_w, scope_w]);
        // uHead[17] (68..72): [coverP_base, 0.0, 0.0, 0.0]
        out.extend_from_slice(&[cover_p_base, 0.0, 0.0, 0.0]);
        // uHead[18] (72..76): [greyTint.xyz, 0.0]
        out.extend_from_slice(&[grey_tint.0, grey_tint.1, grey_tint.2, 0.0]);
        // 76..244: zero-pad to preserve stereo_pts offset at 244 and state.len() == 5284.
        out.resize(244, 0.0);

        // 244..436: stereo_pts[96] (vec2 * 96 = 192)
        let mut stereo = [V2::ZERO; SCOPE_POINTS];
        for (i, slot) in stereo.iter_mut().enumerate() {
            *slot = self.stereo_point(ctx.waveform, i);
            out.push(slot.0);
            out.push(slot.1);
        }

        // 436..484: scope_runs[12] (vec4 * 12 = 48)
        for r in 0..SCOPE_RUNS {
            let first = r * 8;
            let mut low = stereo[first];
            let mut high = low;
            let end = (first + 8).min(SCOPE_POINTS - 1);
            for pt in &stereo[(first + 1)..=end] {
                low = low.min(*pt);
                high = high.max(*pt);
            }
            out.extend_from_slice(&[low.0, low.1, high.0, high.1]);
        }

        // 484..676: wave_pts[96] (vec2 * 96 = 192)
        for i in 0..SCOPE_POINTS {
            let x = i as f32 / (SCOPE_POINTS - 1) as f32;
            let s = sample_waveform(ctx.waveform, self.trig + x * 0.5);
            out.push(x * 2.0 - 1.0);
            out.push(0.5 * (s.0 + s.1) * self.gain);
        }

        // 676..5284: plan_rows[64] (stride 72, 4-float aligned). Each row starts
        // with a 12-float (3x vec4) bay header: [b, kb, kb*BLOCK_H + bay_lift(b), 0.0],
        // x[0..4], [x[4], x[5], widest_bits, count]. Then five 12-float (3x vec4)
        // piles: y[0..4], y[4..8], [models 0..3, models 4..6 + count, plinth, push].
        // The small whole numbers share floats so the shader's walk reads fewer
        // texels; each stays below 2^15, which Float24 holds exactly.
        for row in 0..PLAN_ROWS {
            let b = corner.0 + (row % PLAN_BAYS) as f32;
            let lift = bay_lift(b);
            let kb = ((corner.1 - lift) / BLOCK_H).floor() - (PLAN_BLOCKS / 2) as f32
                + (row / PLAN_BAYS) as f32;
            let bay = bay_of(b, kb);

            out.extend_from_slice(&[b, kb, kb * BLOCK_H + lift, 0.0]);
            out.extend_from_slice(&bay.x[0..4]);
            out.extend_from_slice(&[
                bay.x[4],
                bay.x[5],
                three_bits(&bay.widest),
                bay.count as f32,
            ]);

            for j in 0..5usize {
                if j < bay.count {
                    let col = column_j(&bay, b, kb, j);
                    let pile = pile_of(&col);
                    out.extend_from_slice(&pile.y[0..4]);
                    out.extend_from_slice(&pile.y[4..8]);
                    out.extend_from_slice(&[
                        three_bits(&pile.model[..4]),
                        three_bits(&[pile.model[4], pile.model[5], pile.model[6], pile.count]),
                        pile.plinth,
                        col.push,
                    ]);
                } else {
                    out.extend_from_slice(&[0.0; PILE_STRIDE]);
                }
            }
        }

        out
    }
}

/// Small whole numbers (each below 8), three bits each with the first lowest,
/// as one float.
fn three_bits(values: &[usize]) -> f32 {
    values.iter().rev().fold(0usize, |acc, &v| {
        debug_assert!(v < 8, "{v} does not fit three bits");
        acc * 8 + v
    }) as f32
}

#[cfg(test)]
mod tests {
    use crate::builtin;
    use crate::rhythm::Rhythm;
    use crate::scene::{DeviceTier, FrameInput, Scene};
    use std::time::Instant;

    #[test]
    fn crt_wall_manifest_and_120_frames() {
        let b = builtin::find("CRT Wall").expect("CRT Wall scene");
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
                    covers_count: 4,
                    wall: Instant::now(),
                    local_time: None,
                    cover_bytes: None,
                    lyrics: None,
                    tier: DeviceTier::T3,
                },
                1.0,
            );
            assert_eq!(
                step.params.len(),
                41,
                "unexpected crt-wall param float count"
            );
            assert_eq!(
                step.state.len(),
                5284,
                "unexpected crt-wall state float count"
            );
            assert!(
                step.state.iter().all(|v| v.is_finite()),
                "frame {i} non-finite"
            );
            if i == 119 {
                last_state = step.state;
                last_post = step.post;
            }
        }
        assert!(last_state.iter().any(|&v| v != 0.0));
        assert!(last_post.len() >= 7);
        assert!((last_post[0] - (-1.6)).abs() < 1e-6);

        // Verify uHead[13..18] (floats 52..76) camera basis and zero-padding 76..244.
        let yaw = last_state[3];
        let pitch = last_state[4];
        let lens = last_state[5];
        let roll = last_state[7];
        let f_exp = [
            yaw.sin() * pitch.cos(),
            pitch.sin(),
            yaw.cos() * pitch.cos(),
        ];
        for k in 0..3 {
            assert!((last_state[52 + k] - f_exp[k]).abs() < 1e-6);
        }
        assert!((last_state[55] - 2.0 * lens).abs() < 1e-6);

        let r0 = [yaw.cos(), 0.0, -yaw.sin()];
        let u0 = [
            f_exp[1] * r0[2] - f_exp[2] * r0[1],
            f_exp[2] * r0[0] - f_exp[0] * r0[2],
            f_exp[0] * r0[1] - f_exp[1] * r0[0],
        ];
        for k in 0..3 {
            let right_2l = (roll.cos() * r0[k] + roll.sin() * u0[k]) * 2.0 * lens;
            let up_2l = (roll.cos() * u0[k] - roll.sin() * r0[k]) * 2.0 * lens;
            assert!((last_state[56 + k] - right_2l).abs() < 1e-6);
            assert!((last_state[60 + k] - up_2l).abs() < 1e-6);
        }
        assert!(last_state[64] > 0.0, "sLight should be positive");
        assert!(
            (0.0..=4.0).contains(&last_state[65]),
            "wayNow should be in 0..=4"
        );
        assert!(last_state[72..75].iter().all(|&v| v > 0.0));
        assert!(
            last_state[76..244].iter().all(|&v| v == 0.0),
            "floats 76..244 must be zero-padded"
        );
    }
}

#[cfg(test)]
mod build_lean {
    use super::*;
    use crate::scene::builtin_states::testkit::{Parts, run};

    /// Where the state vector holds the lens.
    const LENS_AT: usize = 5;

    #[test]
    fn a_full_build_leans_in_what_is_written_out_and_keeps_the_lens_clean() {
        let parts = Parts::of("CRT Wall");
        let at = |b: f32| {
            let (state, outs) = run(
                &parts,
                CrtWallState::default(),
                |_| (b, 0),
                40,
                |s, c| s.update(c),
            );
            (state.lens, outs.last().unwrap().state[LENS_AT])
        };
        let ((rest_lens, rest_out), (full_lens, full_out)) = (at(0.0), at(1.0));
        assert_eq!(full_lens.to_bits(), rest_lens.to_bits(), "the kept lens");
        assert!(full_out < rest_out, "{full_out} against {rest_out}");
    }

    #[test]
    fn the_lean_leaves_nothing_behind_after_a_cut() {
        let parts = Parts::of("CRT Wall");
        let plan = |b: f32| move |i: u32| (if i < 30 { b } else { 0.0 }, u32::from(i >= 30));
        let end = |b: f32| {
            let (state, outs) = run(&parts, CrtWallState::default(), plan(b), 60, |s, c| {
                s.update(c)
            });
            let last = outs.last().unwrap();
            (
                state.lens.to_bits(),
                last.state.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            )
        };
        assert_eq!(end(1.0), end(0.0));
    }

    /// The camera basis the GL scene reads (floats 55..64) is made with the lens the frame writes
    /// to slot 5, the leaned one, at any `build`.
    #[test]
    fn the_camera_basis_follows_the_leaned_lens_at_any_build() {
        let parts = Parts::of("CRT Wall");
        let mut leaned = Vec::new();
        for b in [0.0f32, 0.3, 0.7, 1.0] {
            let (_, outs) = run(
                &parts,
                CrtWallState::default(),
                |_| (b, 0),
                40,
                |s, c| s.update(c),
            );
            let state = &outs.last().unwrap().state;
            let lens = state[LENS_AT];
            leaned.push(lens);
            assert!((state[55] - 2.0 * lens).abs() < 1e-6, "build {b}: slot 55");
            let (yaw, pitch, roll) = (state[3], state[4], state[7]);
            let f = [
                yaw.sin() * pitch.cos(),
                pitch.sin(),
                yaw.cos() * pitch.cos(),
            ];
            let r0 = [yaw.cos(), 0.0, -yaw.sin()];
            let u0 = [
                f[1] * r0[2] - f[2] * r0[1],
                f[2] * r0[0] - f[0] * r0[2],
                f[0] * r0[1] - f[1] * r0[0],
            ];
            for k in 0..3 {
                let right = (roll.cos() * r0[k] + roll.sin() * u0[k]) * 2.0 * lens;
                let up = (roll.cos() * u0[k] - roll.sin() * r0[k]) * 2.0 * lens;
                assert!((state[56 + k] - right).abs() < 1e-6, "build {b}: right {k}");
                assert!((state[60 + k] - up).abs() < 1e-6, "build {b}: up {k}");
            }
        }
        assert!(leaned.windows(2).all(|w| w[1] < w[0]), "{leaned:?}");
    }
}
