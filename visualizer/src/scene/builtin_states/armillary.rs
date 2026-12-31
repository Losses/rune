//! 1:1 CPU state simulation port of `HEAD:visualizer/scenes/armillary/{state.wgsl,update.wgsl}`.

use std::f32::consts::TAU;

use super::{BUILD_LEAN, build_at};
use crate::scene::rv::{UpdateContext, V2, V3, V4, fract, rv_linear_to_oklab, rv_unit, v2, v3, v4};

const CENTRE: V3 = V3(0.0, 0.0, 0.0);
const RINGS: usize = 5;
const SHAPES: usize = 96;
const BATCHES: usize = 4;
const IN_BATCH: usize = 24;

const GREY_TINT: f32 = 0.15;
const GREY_DIM: f32 = 0.85;

const HOLD: f32 = 4.0;
const COAST: f32 = 0.12;
const DRIVE: f32 = 0.25;
const TURN: f32 = 6.4;

pub struct ArmillaryState {
    count: f32,
    beat_age: f32,
    phase: f32,
    colour: f32,
    bars: f32,
    phrases: f32,
    sections: f32,
    beat_in_bar: f32,
    lits: f32,
    layer: f32,
    layer_mix: f32,
    view: f32,
    cuts_seen: f32,
    side: f32,
    kick_prev: f32,
    last_batch: f32,
    burst_a: f32,
    burst_phi: f32,
    burst_dist: f32,
    burst_dir: V3,
    burst_off: V3,
    burst_seen: V3,
    burst_hold: f32,
    core_size: f32,
    core_vel: f32,
    cam_pos: V3,
    cam_fwd: V3,
    cam_right: V3,
    cam_up: V3,
    focal: f32,
    ring_x: [V4; RINGS],
    ring_y: [V4; RINGS],
    ring_z: [V4; RINGS],
    ring_rest_a: [V4; RINGS],
    ring_rest_b: [V4; RINGS],
    ring_turn: [V4; RINGS],
    ring_about: [V4; RINGS],
    ring_wait: [V4; RINGS],
    ring_on: [V4; RINGS],
    spec_ring: f32,
    ring_spec: [V4; RINGS],
    shape_pos: [V4; SHAPES],
    shape_n: [V4; SHAPES],
    shape_u: [V4; SHAPES],
    shape_look: [V4; SHAPES],
    shape_scr: [V4; SHAPES],
    batch_axis: [V4; BATCHES],
    batch_look: [V4; BATCHES],
    palette: [V4; 8],
    ring_tint: [V4; RINGS],
    shape_tint: [V4; SHAPES],
    hit_n: u32,
    hit: [V4; SHAPES],
}

impl Default for ArmillaryState {
    fn default() -> Self {
        Self {
            count: 0.0,
            beat_age: 1000.0,
            phase: 0.0,
            colour: 0.0,
            bars: 0.0,
            phrases: 0.0,
            sections: 0.0,
            beat_in_bar: 0.0,
            lits: 0.0,
            layer: 0.0,
            layer_mix: 0.0,
            view: 0.0,
            cuts_seen: 0.0,
            side: 1.0,
            kick_prev: 0.0,
            last_batch: -1.0,
            burst_a: 0.0,
            burst_phi: 0.0,
            burst_dist: 1.0,
            burst_dir: v3(0.0, 0.0, -1.0),
            burst_off: V3::ZERO,
            burst_seen: V3::ZERO,
            burst_hold: 0.0,
            core_size: 1.0,
            core_vel: 0.0,
            cam_pos: v3(4.4, -1.8, -5.6),
            cam_fwd: v3(0.0, 0.0, 1.0),
            cam_right: v3(1.0, 0.0, 0.0),
            cam_up: v3(0.0, 1.0, 0.0),
            focal: 0.9,
            ring_x: [V4::default(); RINGS],
            ring_y: [V4::default(); RINGS],
            ring_z: [V4::default(); RINGS],
            ring_rest_a: [V4::default(); RINGS],
            ring_rest_b: [V4::default(); RINGS],
            ring_turn: [V4::default(); RINGS],
            ring_about: [V4::default(); RINGS],
            ring_wait: [V4::default(); RINGS],
            ring_on: [V4::default(); RINGS],
            spec_ring: 4.0,
            ring_spec: [V4::default(); RINGS],
            shape_pos: [V4::default(); SHAPES],
            shape_n: [V4::default(); SHAPES],
            shape_u: [V4::default(); SHAPES],
            shape_look: [V4::default(); SHAPES],
            shape_scr: [V4::default(); SHAPES],
            batch_axis: [v4(0.0, 0.0, 1.0, 0.0); BATCHES],
            batch_look: [V4::default(); BATCHES],
            palette: [V4::default(); 8],
            ring_tint: [V4::default(); RINGS],
            shape_tint: [V4::default(); SHAPES],
            hit_n: 0,
            hit: [V4::default(); SHAPES],
        }
    }
}

// Inputs order from armillary/scene.toml:
const IN_AUDIBLE: usize = 0;
const IN_ENERGY: usize = 1;
const IN_HIT: usize = 2;
const IN_BAR_LINE: usize = 3;
const IN_FOLLOWED: usize = 4;
const IN_KICK: usize = 5;
const IN_SECTION: usize = 6;
const IN_CORE_BASS: usize = 7;
const IN_BEAT_TEMPO: usize = 16;
const IN_BUILD: usize = 17;
const IN_SPIN: usize = 12;
const IN_CAM_DRIFT: usize = 13;

// Params order from armillary/scene.toml (theme Color = 4, 5, 6):
const PM_WHIRL_TIME: usize = 0;
const PM_SWAY: usize = 1;
const PM_FOLLOW: usize = 3;
const PM_THEME_RGB: usize = 4; // 4, 5, 6
const PM_CORE_KICK: usize = 8;
const PM_LATITUDE: usize = 9;
const PM_ACCENT: usize = 10;
const PM_LIT_BEATS: usize = 11;
const PM_LAYER_BARS: usize = 12;
const PM_LIGHT_REACH: usize = 18;
const PM_LIGHT_SPREAD: usize = 19;
const PM_KICK_LIGHT: usize = 20;
const PM_LIGHT_BEATS: usize = 21;
const PM_PLANET: usize = 22;
const PM_SHAPES: usize = 25;
const PM_SHAPE_SIZE: usize = 26;
const PM_LENS: usize = 28;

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

#[inline]
fn turn(v: V3, a: V3, t: f32) -> V3 {
    let c = t.cos();
    let s = t.sin();
    v * c + a.cross(v) * s + a * a.dot(v) * (1.0 - c)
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

fn tint(lightness: f32, chroma: f32, hue: f32) -> V4 {
    let c = oklch(lightness, chroma, hue);
    let m = c.0.max(c.1).max(c.2).max(1e-4);
    let s = c / m;
    v4(s.0, s.1, s.2, 0.0)
}

fn spring(x: &mut f32, v: &mut f32, to: f32, dt: f32, snap: f32, damping: f32) {
    let k = snap * snap;
    let c = snap * 2.0 * damping;
    let h = dt / 4.0;
    for _ in 0..4 {
        *v += (k * (to - *x) - c * *v) * h;
        *x += *v * h;
    }
}

fn ring_size(i: usize) -> V2 {
    const SIZES: [V2; RINGS] = [
        V2(3.5, 0.22),
        V2(2.85, 0.15),
        V2(2.2, 0.24),
        V2(1.6, 0.08),
        V2(4.2, 0.12),
    ];
    SIZES[i]
}

fn ring_lit_first(n: usize) -> usize {
    const ORDER: [usize; 5] = [2, 0, 3, 1, 4];
    ORDER[n % 5]
}

fn ring_lit_second(n: usize) -> usize {
    const ORDER: [usize; 5] = [2, 0, 3, 1, 4];
    ORDER[(n + 2) % 5]
}

fn frame_dist(r: f32, rho: f32, f: f32) -> f32 {
    let reach = f * r / rho.max(1e-4);
    (r * r + reach * reach).sqrt()
}

fn burst_ring_radius(i: usize) -> f32 {
    let sz = ring_size(i);
    sz.0 - sz.1 * 0.5
}

impl ArmillaryState {
    fn pole(ctx: &UpdateContext) -> V3 {
        let lat = prm(ctx, PM_LATITUDE).to_radians();
        v3(0.0, lat.sin(), lat.cos())
    }

    fn planet_radius(&self, ctx: &UpdateContext) -> f32 {
        prm(ctx, PM_PLANET) * (0.82 + 0.35 * (self.core_size - 1.0).clamp(0.0, 0.8))
    }

    fn random(ctx: &UpdateContext, n: u32) -> f32 {
        rv_unit(ctx.frame.seed.wrapping_mul(2654435761).wrapping_add(n))
    }

    fn random_cut(ctx: &UpdateContext, n: u32) -> f32 {
        let base = (ctx.shot.seed * 16_777_215.0).max(0.0) as u32;
        rv_unit(
            base.wrapping_mul(2654435761)
                .wrapping_add(n.wrapping_mul(40503))
                .wrapping_add(977),
        )
    }

    fn theme(&self, ctx: &UpdateContext) -> V2 {
        let follow = prm(ctx, PM_FOLLOW) > 0.5 && ctx.frame.accent.3 > 0.5;
        let base_rgb = if follow {
            ctx.frame.accent.xyz()
        } else {
            v3(
                prm(ctx, PM_THEME_RGB),
                prm(ctx, PM_THEME_RGB + 1),
                prm(ctx, PM_THEME_RGB + 2),
            )
        };
        let lab = rv_linear_to_oklab(base_rgb);
        v2(lab.2.atan2(lab.1), v2(lab.1, lab.2).length().min(0.12))
    }

    fn grade_chroma(&self, c: f32) -> f32 {
        c * mix(GREY_TINT, 1.0, self.colour)
    }

    fn grade_light(&self) -> f32 {
        mix(GREY_DIM, 1.0, self.colour)
    }

    fn set_palette(&mut self, th: V2) {
        let h = th.0;
        let c = self.grade_chroma(th.1);
        let dim = self.grade_light();
        self.palette[0] = tint(0.92, c * 0.45, h) * dim;
        self.palette[1] = tint(0.8, c, h) * dim;
        self.palette[2] = tint(0.8, c, h);
        let bg = oklch(0.13, c * 0.25, h) * dim;
        self.palette[5] = v4(bg.0, bg.1, bg.2, 0.0);
        self.palette[6] = tint(0.93, c * 0.15, h - 0.5) * dim;
        self.palette[7] = tint(0.93, c * 0.25, h + 0.5) * dim;
        for (i, slot) in self.ring_tint.iter_mut().enumerate() {
            *slot = tint(0.92, c * 0.45, h + (i as f32 - 2.0) * 0.07) * dim;
        }
    }

    fn home_a(ctx: &UpdateContext, i: usize) -> V3 {
        let p = Self::pole(ctx);
        match i {
            0 => v3(0.0, 1.0, 0.0),
            1 => v3(1.0, 0.0, 0.0),
            2 => turn(p, v3(1.0, 0.0, 0.0), 23.44_f32.to_radians()),
            3 => v3(0.3, 0.9, 0.3).normalize(),
            _ => v3(-0.5, 0.4, 0.75).normalize(),
        }
    }

    fn home_b(ctx: &UpdateContext, i: usize) -> V3 {
        let p = Self::pole(ctx);
        match i {
            0 => v3(0.0, 0.0, 1.0),
            1 => p,
            2 => p.cross(v3(1.0, 0.0, 0.0)),
            3 => v3(0.0, 0.0, 1.0),
            _ => v3(1.0, 0.0, 0.0),
        }
    }

    fn ring_time(ctx: &UpdateContext, i: usize) -> f32 {
        prm(ctx, PM_WHIRL_TIME).max(0.1) * mix(0.8, 1.25, (ring_size(i).0 - 1.6) / 2.6)
    }

    fn push(&mut self, ctx: &UpdateContext, i: usize, angle: f32) {
        let time = Self::ring_time(ctx, i);
        self.ring_turn[i].2 += angle / (COAST * time * DRIVE * time);
    }

    fn push_later(&mut self, i: usize, angle: f32, delay: f32, whole: bool, across: f32) {
        self.ring_wait[i] = v4(
            angle,
            delay.max(1e-4),
            if whole { 1.0 } else { 0.0 },
            across,
        );
    }

    fn settled(&self, i: usize) -> bool {
        (self.ring_turn[i].0 * 0.5).sin().abs() < 0.25
    }

    fn whirl(&mut self, ctx: &UpdateContext, i: usize, way: f32, across: f32) {
        if !self.settled(i) {
            return;
        }
        let m = self.ring_turn[i];
        let about = self.ring_about[i].xyz();
        let a = turn(self.ring_rest_a[i].xyz(), about, m.0);
        let b = turn(self.ring_rest_b[i].xyz(), about, m.0);
        self.ring_rest_a[i] = v4(a.0, a.1, a.2, 0.0);
        self.ring_rest_b[i] = v4(b.0, b.1, b.2, 0.0);
        let line = self.cam_right * across.cos() + self.cam_up * across.sin();
        let mut onplane = line - a * line.dot(a);
        if onplane.length() < 0.3 {
            onplane = a.cross(self.cam_fwd);
        }
        let axis = (onplane.normalize() + a * 0.3).normalize() * way;
        self.ring_about[i] = v4(axis.0, axis.1, axis.2, 0.0);
        self.ring_turn[i] = V4::default();
        self.push(ctx, i, TURN);
    }

    fn whirl_one(&mut self, ctx: &UpdateContext, k: usize, way: f32, across: f32) {
        self.whirl(ctx, k, way, across);
        for i in 0..RINGS {
            let apart = (i as f32 - k as f32).abs();
            if apart > 0.5 && apart < 2.5 {
                let fac = if apart < 1.5 { 0.4 } else { 0.15 };
                self.push_later(i, -way * fac, 0.08 * apart, false, 0.0);
            }
        }
    }

    fn move_ring(&mut self, ctx: &UpdateContext, i: usize, dt: f32) {
        let mut w = self.ring_wait[i];
        if w.1 > 0.0 {
            w.1 -= dt;
            if w.1 <= 0.0 {
                self.ring_wait[i] = V4::default();
                if w.2 > 0.5 {
                    self.whirl(ctx, i, w.0, w.3);
                } else {
                    self.push(ctx, i, w.0);
                }
            } else {
                self.ring_wait[i] = w;
            }
        }
        let mut m = self.ring_turn[i];
        let time = Self::ring_time(ctx, i);
        let hold = (HOLD / time) * (HOLD / time);
        let coast = COAST * time;
        let drive = DRIVE * time;
        let h = dt / 4.0;
        for _ in 0..4 {
            m.1 += (m.2 - m.1 / coast - hold * m.0.sin()) * h;
            m.0 += m.1 * h;
            m.2 *= (-h / drive).exp();
        }
        self.ring_turn[i] = m;
        let ease = 1.0 - (-dt / 8.0).exp();
        let ra = self.ring_rest_a[i].xyz();
        let rb = self.ring_rest_b[i].xyz();
        let ha = Self::home_a(ctx, i);
        let hb = Self::home_b(ctx, i);
        let na = (ra + (ha - ra) * ease).normalize();
        let nb = (rb + (hb - rb) * ease).normalize();
        self.ring_rest_a[i] = v4(na.0, na.1, na.2, 0.0);
        self.ring_rest_b[i] = v4(nb.0, nb.1, nb.2, 0.0);
    }

    fn ring_frame(&mut self, i: usize, axis: V3, along: V3) {
        let size = ring_size(i);
        let z = axis.normalize();
        let x = (along - z * along.dot(z)).normalize();
        let y = z.cross(x);
        self.ring_x[i] = v4(x.0, x.1, x.2, size.0);
        self.ring_y[i] = v4(y.0, y.1, y.2, size.1);
        self.ring_z[i] = v4(z.0, z.1, z.2, 0.0);
    }

    fn rest_rings(&mut self, ctx: &UpdateContext) {
        for i in 0..RINGS {
            let ha = Self::home_a(ctx, i);
            let hb = Self::home_b(ctx, i);
            let nb = hb.normalize();
            self.ring_rest_a[i] = v4(ha.0, ha.1, ha.2, 0.0);
            self.ring_rest_b[i] = v4(hb.0, hb.1, hb.2, 0.0);
            self.ring_about[i] = v4(nb.0, nb.1, nb.2, 0.0);
            self.ring_turn[i] = V4::default();
            self.ring_wait[i] = V4::default();
        }
    }

    fn set_rings(&mut self, ctx: &UpdateContext) {
        let p = Self::pole(ctx);
        let spin = inp(ctx, IN_SPIN);
        for i in 0..RINGS {
            let m = self.ring_turn[i];
            let about = self.ring_about[i].xyz();
            let mut a = turn(self.ring_rest_a[i].xyz(), about, m.0);
            let mut b = turn(self.ring_rest_b[i].xyz(), about, m.0);
            if i == 2 {
                a = turn(a, p, spin);
                b = turn(b, p, spin);
            }
            self.ring_frame(i, a, b);
        }
    }

    fn light_ring(&mut self, ctx: &UpdateContext, i: usize, strength: f32, n: u32) {
        let on = self.ring_on[i];
        self.ring_on[i] = v4(
            Self::random(ctx, 60 + n),
            on.1,
            on.2.max(strength),
            0.5 * prm(ctx, PM_LIGHT_REACH),
        );
    }

    fn light(&mut self, ctx: &UpdateContext, strength: f32) {
        self.lits += 1.0;
        let n = self.lits as usize;
        if self.layer < 0.5 {
            let mut r0 = ring_lit_first(n);
            let mut r1 = ring_lit_second(n);
            if ctx.frame.quality < 0.60 {
                r0 %= 3;
                r1 %= 3;
            }
            self.light_ring(ctx, r0, strength, 0);
            if strength > 0.85 {
                self.light_ring(ctx, r1, strength * 0.7, 1);
            }
            return;
        }
        self.light_shapes(ctx, strength, n);
    }

    fn light_shapes(&mut self, ctx: &UpdateContext, strength: f32, n: usize) {
        let batch = n % BATCHES;
        self.last_batch = batch as f32;
        let tip = (v3(
            Self::random(ctx, 50),
            Self::random(ctx, 51),
            Self::random(ctx, 52),
        ) - V3::splat(0.5))
            * 1.2;
        let ax = (-self.cam_fwd + tip).normalize();
        self.batch_axis[batch] = v4(ax.0, ax.1, ax.2, 0.0);
        let most = IN_BATCH as f32 * prm(ctx, PM_SHAPES);
        let count = (most * mix(0.35, 1.0, Self::random(ctx, 53)) * mix(0.7, 1.0, strength))
            .round()
            .clamp(2.0, IN_BATCH as f32);
        let far = ((self.cam_pos - CENTRE).length() / 8.0).clamp(1.0, 2.0);
        self.batch_look[batch] = v4(count, far, 0.0, 0.0);
        for (i, look) in self.shape_look.iter_mut().enumerate() {
            if i % BATCHES == batch {
                look.2 += 1.0;
                look.1 = strength;
            } else {
                look.1 *= 0.35;
            }
        }
    }

    fn kick_light(&mut self, ctx: &UpdateContext, strength: f32) {
        if self.layer < 0.5 {
            self.lits += 1.0;
            let mut first = ring_lit_first(self.lits as usize);
            if ctx.frame.quality < 0.60 {
                first %= 3;
            }
            self.light_ring(ctx, first, strength, 0);
            return;
        }
        if self.last_batch < -0.5 {
            return;
        }
        let batch = self.last_batch as usize;
        for (i, look) in self.shape_look.iter_mut().enumerate() {
            if i % BATCHES == batch && look.1 >= 0.02 && strength > look.1 {
                look.1 = strength;
            }
        }
    }

    fn place(&mut self, ctx: &UpdateContext, i: usize, th: V2) {
        let batch = i % BATCHES;
        let place_in = i / BATCHES;
        let made = self.batch_look[batch];
        let many = (made.0.max(0.0) as usize).max(1);
        let present = if place_in < many { 1.0 } else { 0.0 };
        let id = v2(i as f32, 3.7 + self.shape_look[i].2 * 17.31);
        let band_id = v2(batch as f32, 5.3 + self.shape_look[i].2 * 17.31);
        let t = self.phase;
        let axis = self.batch_axis[batch].xyz();
        let ref_up = if axis.1.abs() > 0.9 {
            v3(1.0, 0.0, 0.0)
        } else {
            v3(0.0, 1.0, 0.0)
        };
        let e1 = axis.cross(ref_up).normalize();
        let e2 = axis.cross(e1);
        let round_at = hash2(band_id + V2::splat(0.3)) * TAU
            + (place_in as f32 + 0.85 * (hash2(id + V2::splat(0.4)) - 0.5)) * TAU / many as f32;
        let lift = (hash2(id + V2::splat(0.2)) - 0.5) * 1.0;
        let out = ((e1 * round_at.cos() + e2 * round_at.sin()) * lift.cos() + axis * lift.sin())
            .normalize();
        let r = mix(4.6, 6.1, hash2(id + V2::splat(0.1)));
        let shape_scale = if ctx.frame.quality < 0.30 {
            1.25
        } else if ctx.frame.quality < 0.60 {
            1.12
        } else {
            1.0
        };
        let size = mix(0.25, 0.95, hash2(id + V2::splat(0.5)).powf(1.5))
            * made.1
            * prm(ctx, PM_SHAPE_SIZE)
            * shape_scale;
        let pos = CENTRE + out * r;
        self.shape_pos[i] = v4(pos.0, pos.1, pos.2, size * present);

        let n = (out
            + (v3(
                hash2(id + V2::splat(2.1)),
                hash2(id + V2::splat(2.2)),
                hash2(id + V2::splat(2.3)),
            ) - V3::splat(0.5))
                * 1.1)
            .normalize();
        let u_ref = if n.1.abs() > 0.9 {
            v3(1.0, 0.0, 0.0)
        } else {
            v3(0.0, 1.0, 0.0)
        };
        let u0 = n.cross(u_ref).normalize();
        let dir_sign = if hash2(id + V2::splat(0.3)) < 0.5 {
            -1.0
        } else {
            1.0
        };
        let angle = t * mix(0.12, 0.3, hash2(id + V2::splat(2.7))) * dir_sign
            + hash2(id + V2::splat(2.8)) * TAU;
        let sides = 3.0 + (hash2(id + V2::splat(2.9)) * 4.0).floor();
        self.shape_n[i] = v4(n.0, n.1, n.2, sides);
        let turned_u = turn(u0, n, angle);
        self.shape_u[i] = v4(turned_u.0, turned_u.1, turned_u.2, 0.0);
        self.shape_tint[i] = tint(
            0.92 + 0.05 * (hash2(id + V2::splat(3.1)) - 0.5),
            self.grade_chroma(th.1) * 0.5,
            th.0 + (hash2(id + V2::splat(3.2)) - 0.5) * 0.35,
        ) * self.grade_light();
    }

    fn project(&mut self, ctx: &UpdateContext, i: usize) -> V4 {
        let none = v4(0.0, 0.0, -1.0, 0.0);
        let p = self.shape_pos[i];
        if p.3 <= 0.0 {
            self.shape_scr[i] = v4(0.0, 0.0, -1.0, -1.0);
            return none;
        }
        let v = p.xyz() - self.cam_pos;
        let zc = v.dot(self.cam_fwd);
        let z_min = if self.view > 4.5 && self.view < 5.5 {
            0.6
        } else {
            3.0
        };
        if zc < z_min {
            self.shape_scr[i] = v4(0.0, 0.0, -1.0, -1.0);
            return none;
        }
        let aspect = ctx.frame.aspect;
        let c = v2(v.dot(self.cam_right), v.dot(self.cam_up)) * (self.focal / zc);
        let rad = self.focal * p.3 * 1.05 / zc + 10.0 / ctx.frame.resolution.1.max(1.0);
        self.shape_scr[i] = v4(c.0, c.1, rad, zc);
        if c.0.abs() - rad > aspect * 0.5 || c.1.abs() - rad > 0.5 {
            return none;
        }
        v4(c.0, c.1, rad, i as f32)
    }

    fn choose_burst(&mut self, ctx: &UpdateContext, fill: u32, th: V2) {
        let u = ctx.frame.aspect.min(1.0);
        let f = prm(ctx, PM_LENS).max(0.1);
        let up = v3(0.0, 1.0, 0.0);
        self.burst_off = V3::ZERO;
        self.burst_hold = 0.0;
        if fill == 1 {
            self.lits += 1.0;
            let ring = ring_lit_first(self.lits as usize);
            self.light_ring(ctx, ring, 1.0, 0);
            self.burst_a = ring as f32;
            self.burst_phi = Self::random_cut(ctx, 1) * TAU;
            self.burst_hold = 1.0;
            self.burst_seen = V3::ZERO;
        } else if fill == 2 {
            let side = v3(
                (Self::random_cut(ctx, 2) * TAU).cos(),
                0.25,
                (Self::random_cut(ctx, 2) * TAU).sin(),
            );
            let sn = side.normalize();
            self.cam_fwd = -sn;
            self.cam_pos = CENTRE + sn * 9.0;
            self.lits += 1.0;
            self.light_shapes(ctx, mix(0.55, 1.0, inp(ctx, IN_ENERGY)), self.lits as usize);
            let batch = self.last_batch.max(0.0) as usize;
            let many = (self.batch_look[batch].0.max(0.0) as usize).max(1);
            let pick_in = ((Self::random_cut(ctx, 3) * many as f32) as usize).min(many - 1);
            let pick = batch + BATCHES * pick_in;
            for k in 0..many {
                self.place(ctx, batch + BATCHES * k, th);
            }
            let p = self.shape_pos[pick];
            let out = (p.xyz() - CENTRE).normalize();
            let n = self.shape_n[pick].xyz();
            let face = n * if n.dot(out) >= 0.0 { 1.0 } else { -1.0 };
            let mut across = face.cross(up);
            if across.length() < 0.2 {
                across = face.cross(v3(1.0, 0.0, 0.0));
            }
            self.burst_dir =
                (face * 0.8660254 + across.normalize() * (self.side * 0.5)).normalize();
            self.burst_a = pick as f32;
            self.burst_dist = frame_dist(p.3.max(0.05), 0.36 * u, f);
            self.burst_hold = 1.0;
            self.burst_seen += (p.xyz() + self.burst_dir * self.burst_dist - CENTRE).normalize();
        } else if fill == 3 {
            let pole = Self::pole(ctx);
            self.burst_dir = pole;
            self.burst_dist = frame_dist(ring_size(4).0, 0.44 * u, f);
            self.burst_seen += pole;
        } else {
            let r = self.planet_radius(ctx).max(0.05);
            let wander = v3(
                Self::random_cut(ctx, 5) - 0.5,
                Self::random_cut(ctx, 6) - 0.5,
                Self::random_cut(ctx, 7) - 0.5,
            )
            .add_z_eps()
            .normalize();
            self.burst_dir = if self.burst_seen.length() > 0.2 {
                (wander * 0.35 - self.burst_seen.normalize()).normalize()
            } else {
                wander
            };
            self.burst_dist = frame_dist(r, 0.35 * u, f);
            let mut across = self.burst_dir.cross(up);
            if across.length() < 0.2 {
                across = v3(1.0, 0.0, 0.0);
            }
            self.burst_off = across.normalize() * (0.12 * r) + up * (0.05 * r);
        }
    }

    pub fn update(&mut self, ctx: &mut UpdateContext) -> Vec<f32> {
        let dt = ctx.dt();
        if ctx.frame.first {
            self.core_size = 1.0;
            self.rest_rings(ctx);
            self.spec_ring = 4.0;
            self.last_batch = -1.0;
            self.beat_age = 1000.0;
        }

        let beat_time = 60.0 / inp(ctx, IN_BEAT_TEMPO).max(40.0);
        let lp = if ctx.look.prev == 1 {
            1.0 - ctx.look.mix
        } else {
            0.0
        };
        let lt = if ctx.look.to == 1 { ctx.look.mix } else { 0.0 };
        self.colour = lp + lt;

        let audible = inp(ctx, IN_AUDIBLE);
        self.phase += dt * audible;
        let heard = audible > 0.3;

        self.beat_age = (self.beat_age + dt).min(1000.0);
        let beat = inp(ctx, IN_HIT) > 0.5 && heard && self.beat_age >= 0.5 * beat_time;
        if beat {
            self.count += 1.0;
            self.beat_age = 0.0;
            self.core_vel += prm(ctx, PM_CORE_KICK);
        }

        let followed = inp(ctx, IN_FOLLOWED) > 0.5;
        let barred = if followed {
            inp(ctx, IN_BAR_LINE) > 0.5 && heard
        } else {
            beat && self.beat_in_bar + 1.0 >= 4.0
        };

        let section = inp(ctx, IN_SECTION) > 0.5 && !ctx.frame.first && heard;
        if barred {
            self.bars += 1.0;
            let bar = self.bars as usize;
            if bar.is_multiple_of(4) {
                self.phrases += 1.0;
                const OTHERS: [usize; 4] = [0, 1, 3, 4];
                let mut pick = OTHERS[(Self::random(ctx, 60) * 4.0) as usize % 4];
                if pick as f32 == self.spec_ring {
                    let shift = 1 + ((Self::random(ctx, 61) * 3.0) as usize % 3);
                    pick = OTHERS[((Self::random(ctx, 60) * 4.0) as usize + shift) % 4];
                }
                self.spec_ring = pick as f32;
                if !section {
                    const ORDER: [usize; 5] = [4, 2, 0, 3, 1];
                    let phr = self.phrases as usize;
                    let way = if phr.is_multiple_of(2) { 1.0 } else { -1.0 };
                    self.whirl_one(ctx, ORDER[phr % 5], way, Self::random(ctx, 4) * TAU);
                }
            } else {
                let k = (bar * 2 + 1) % RINGS;
                let sign = if bar.is_multiple_of(2) { 1.0 } else { -1.0 };
                let sway = prm(ctx, PM_SWAY).to_radians();
                self.push(
                    ctx,
                    k,
                    sway * 1.5 * sign * mix(0.6, 1.4, inp(ctx, IN_ENERGY)),
                );
            }
        }

        if section {
            self.sections += 1.0;
            let across = Self::random(ctx, 5) * TAU;
            let first = self.sections as usize % RINGS;
            for k in 0..3 {
                let i = (first + 2 * k) % RINGS;
                let mut inner = 0.0;
                for m in 0..RINGS {
                    if ring_size(m).0 < ring_size(i).0 {
                        inner += 1.0;
                    }
                }
                let way = if k % 2 == 0 { 1.0 } else { -1.0 };
                self.push_later(i, way, 0.12 * inner, true, across + k as f32 * 1.885);
            }
        }

        if barred {
            self.beat_in_bar = 0.0;
        } else if beat {
            self.beat_in_bar += 1.0;
        }

        let layer_bars = prm(ctx, PM_LAYER_BARS).max(1.0) as usize;
        if barred && (self.bars as usize).is_multiple_of(layer_bars) {
            self.layer = 1.0 - self.layer;
        }
        self.layer_mix += (self.layer - self.layer_mix) * (1.0 - (-dt / 0.4).exp());
        for i in 0..RINGS {
            self.move_ring(ctx, i, dt);
        }

        let th = self.theme(ctx);
        let mut burst_lit = false;
        if ctx.frame.first || ctx.shot.cuts != self.cuts_seen as u32 {
            self.cuts_seen = ctx.shot.cuts as f32;
            self.view = ctx.shot.index as f32;
            self.side = if ctx.shot.seed < 0.5 { -1.0 } else { 1.0 };
            if ctx.shot.fill > 0 {
                self.choose_burst(ctx, ctx.shot.fill, th);
                burst_lit = ctx.shot.fill <= 2;
            }
        }
        let view = self.view;

        if beat {
            let at = (self.beat_in_bar as usize) % 4;
            let weight = if at == 0 {
                1.0
            } else if at == 2 {
                0.75
            } else {
                0.5
            };
            let accent = weight * mix(0.55, 1.0, inp(ctx, IN_ENERGY));
            if accent > prm(ctx, PM_ACCENT) && !burst_lit {
                self.light(ctx, accent);
            }
        }

        let kick = inp(ctx, IN_KICK);
        let jump = kick - self.kick_prev;
        self.kick_prev = kick;
        if jump > 0.3
            && heard
            && !beat
            && self.beat_age >= 0.25 * beat_time
            && self.beat_age <= 0.75 * beat_time
        {
            let strength = prm(ctx, PM_KICK_LIGHT) * kick * mix(0.55, 1.0, inp(ctx, IN_ENERGY));
            self.kick_light(ctx, strength);
        }

        let fade = (-dt * 0.693 / (prm(ctx, PM_LIT_BEATS) * beat_time).max(1e-4)).exp();
        let on_fade = (-dt / (prm(ctx, PM_LIGHT_BEATS) * beat_time).max(1e-4)).exp();
        for i in 0..RINGS {
            let mut on = self.ring_on[i];
            if !(self.burst_hold > 0.5 && view > 3.5 && view < 4.5 && i == self.burst_a as usize) {
                on.2 *= on_fade;
            }
            let rise = 1.0 - (-dt * 3.0 / (prm(ctx, PM_LIGHT_SPREAD) * beat_time).max(0.01)).exp();
            on.1 = if on.2 > on.1 {
                on.1 + (on.2 - on.1) * rise
            } else {
                on.2
            };
            self.ring_on[i] = on;
            let to = if i as f32 == self.spec_ring { 1.0 } else { 0.0 };
            self.ring_spec[i].0 += (to - self.ring_spec[i].0) * (1.0 - (-dt / 0.6).exp());
        }

        let big = 1.0 + 0.35 * inp(ctx, IN_ENERGY) + 0.12 * inp(ctx, IN_CORE_BASS);
        let mut size = self.core_size;
        let mut size_vel = self.core_vel;
        spring(&mut size, &mut size_vel, big, dt, 12.0, 0.35);
        self.core_size = size;
        self.core_vel = size_vel;

        self.set_rings(ctx);

        let c = CENTRE;
        let s = self.side;
        let held = inp(ctx, IN_CAM_DRIFT);
        let round = s * held;
        let up = v3(0.0, 1.0, 0.0);
        let mut upward = up;
        let push =
            0.04 * smoothstep(
                0.0,
                1.0,
                (ctx.shot.age / ctx.shot.length.max(0.25)).clamp(0.0, 1.0),
            ) * audible;

        let (mut cam, aim, mut focal) = if view < 0.5 {
            let aim = c + v3(0.0, 0.3, 0.0);
            let cam0 = c + v3(4.4 * s, -1.8, -5.6);
            let t = 0.3 * (1.0 - (-held / 30.0).exp());
            (cam0 + (aim - cam0) * t, aim, 0.9)
        } else if view < 1.5 {
            (
                c + turn(v3(5.64 * s, 0.0, -2.05), up, round * 0.015),
                c,
                1.0,
            )
        } else if view < 2.5 {
            (
                c + turn(v3(2.6 * s, 1.0, -3.4), up, round * 0.02),
                c + turn(v3(-0.3 * s, -0.2, 0.0), up, round * 0.02),
                1.0,
            )
        } else if view < 3.5 {
            (c + turn(v3(1.6 * s, 8.0, -4.2), up, round * 0.015), c, 1.0)
        } else if view < 4.5 {
            let i = (self.burst_a.max(0.0) as usize).min(RINGS - 1);
            let x = self.ring_x[i].xyz();
            let y = self.ring_y[i].xyz();
            let z = self.ring_z[i].xyz();
            let out = x * self.burst_phi.cos() + y * self.burst_phi.sin();
            let along = (y * self.burst_phi.cos() - x * self.burst_phi.sin()) * s;
            let zup = z * if z.dot(up) >= 0.0 { 1.0 } else { -1.0 };
            let tall = ctx.frame.aspect < 1.0;
            let turn_in: f32 = if tall { 1.1345 } else { 0.9599 };
            let heading = (along * turn_in.cos() - out * turn_in.sin()).normalize();
            let cam = c + out * (burst_ring_radius(i) + 1.2) + zup * 0.5 + heading * (2.0 * push);
            let aim = cam + heading * 6.0 - zup * 0.5;
            upward = if tall { -out } else { zup };
            (cam, aim, if tall { 0.55 } else { 0.6 })
        } else if view < 5.5 {
            let p = self.shape_pos[(self.burst_a.max(0.0) as usize).min(SHAPES - 1)].xyz();
            (
                p + self.burst_dir * self.burst_dist * (1.0 - push),
                p,
                prm(ctx, PM_LENS),
            )
        } else if view < 6.5 {
            upward = (up - self.burst_dir * up.dot(self.burst_dir)).normalize();
            (
                c + self.burst_dir * self.burst_dist * (1.0 - push),
                c,
                prm(ctx, PM_LENS),
            )
        } else {
            (
                c + self.burst_dir * self.burst_dist * (1.0 - push),
                c + self.burst_off,
                prm(ctx, PM_LENS),
            )
        };

        if view < 3.5 {
            let lens = prm(ctx, PM_LENS);
            cam = aim + (cam - aim) * lens;
            focal *= lens;
        }

        let fwd = (aim - cam).normalize();
        let level_right = upward.cross(fwd).normalize();
        let level_up = fwd.cross(level_right);
        let roll = ctx.shot.roll;
        self.cam_pos = cam;
        self.cam_fwd = fwd;
        self.cam_right = level_right * roll.cos() + level_up * roll.sin();
        self.cam_up = level_up * roll.cos() - level_right * roll.sin();
        // The lean-in of an announced section: this frame's value only, `focal` is rebuilt every frame.
        self.focal = focal / (1.0 - BUILD_LEAN * build_at(ctx.inputs, IN_BUILD));

        if ctx.post.len() > 4 {
            ctx.post[4] = 0.003;
        }

        self.set_palette(th);

        let shape_cap = if ctx.frame.quality < 0.30 {
            18
        } else if ctx.frame.quality < 0.60 {
            40
        } else {
            SHAPES
        };
        let mut hits = 0usize;
        for i in 0..SHAPES {
            let held_shape =
                self.burst_hold > 0.5 && view > 4.5 && view < 5.5 && i == self.burst_a as usize;
            let lit = if held_shape {
                self.shape_look[i].1
            } else {
                self.shape_look[i].1 * fade
            };
            self.shape_look[i].1 = lit;
            if lit < 0.02 || hits >= shape_cap {
                continue;
            }
            self.place(ctx, i, th);
            let at = self.project(ctx, i);
            if at.2 >= 0.0 {
                self.hit[hits] = at;
                hits += 1;
            }
        }
        self.hit_n = hits as u32;

        self.to_state_vec()
    }

    fn to_state_vec(&self) -> Vec<f32> {
        let mut out = Vec::with_capacity(2848);
        // 0..4: core_size, layer_mix, focal, hit_n
        out.extend_from_slice(&[
            self.core_size,
            self.layer_mix,
            self.focal,
            self.hit_n as f32,
        ]);
        // 4..20: cam_pos, cam_fwd, cam_right, cam_up (vec4 each)
        out.extend_from_slice(&[self.cam_pos.0, self.cam_pos.1, self.cam_pos.2, 0.0]);
        out.extend_from_slice(&[self.cam_fwd.0, self.cam_fwd.1, self.cam_fwd.2, 0.0]);
        out.extend_from_slice(&[self.cam_right.0, self.cam_right.1, self.cam_right.2, 0.0]);
        out.extend_from_slice(&[self.cam_up.0, self.cam_up.1, self.cam_up.2, 0.0]);
        // 20..40, 40..60, 60..80, 80..100: ring_x, ring_y, ring_z, ring_on
        for r in &self.ring_x {
            out.extend_from_slice(&[r.0, r.1, r.2, r.3]);
        }
        for r in &self.ring_y {
            out.extend_from_slice(&[r.0, r.1, r.2, r.3]);
        }
        for r in &self.ring_z {
            out.extend_from_slice(&[r.0, r.1, r.2, r.3]);
        }
        for r in &self.ring_on {
            out.extend_from_slice(&[r.0, r.1, r.2, r.3]);
        }
        // 100..108: ring_spec[0..5].x + 3 padding
        for r in &self.ring_spec {
            out.push(r.0);
        }
        out.extend_from_slice(&[0.0, 0.0, 0.0]);
        // 108..140: palette[0..8]
        for p in &self.palette {
            out.extend_from_slice(&[p.0, p.1, p.2, p.3]);
        }
        // 140..160: ring_tint[0..5]
        for t in &self.ring_tint {
            out.extend_from_slice(&[t.0, t.1, t.2, t.3]);
        }
        // 160..544: hit[0..96]
        for h in &self.hit {
            out.extend_from_slice(&[h.0, h.1, h.2, h.3]);
        }
        // 544..928: shape_pos[0..96]
        for s in &self.shape_pos {
            out.extend_from_slice(&[s.0, s.1, s.2, s.3]);
        }
        // 928..1312: shape_n[0..96]
        for s in &self.shape_n {
            out.extend_from_slice(&[s.0, s.1, s.2, s.3]);
        }
        // 1312..1696: shape_u[0..96]
        for s in &self.shape_u {
            out.extend_from_slice(&[s.0, s.1, s.2, s.3]);
        }
        // 1696..2080: shape_look[0..96]
        for s in &self.shape_look {
            out.extend_from_slice(&[s.0, s.1, s.2, s.3]);
        }
        // 2080..2464: shape_scr[0..96]
        for s in &self.shape_scr {
            out.extend_from_slice(&[s.0, s.1, s.2, s.3]);
        }
        // 2464..2848: shape_tint[0..96]
        for s in &self.shape_tint {
            out.extend_from_slice(&[s.0, s.1, s.2, s.3]);
        }
        out
    }
}

trait AddZEps {
    fn add_z_eps(self) -> Self;
}

impl AddZEps for V3 {
    fn add_z_eps(self) -> Self {
        v3(self.0, self.1, self.2 + 0.01)
    }
}

#[cfg(test)]
mod tests {
    use crate::builtin;
    use crate::rhythm::Rhythm;
    use crate::scene::{DeviceTier, FrameInput, Scene};
    use std::time::Instant;

    #[test]
    fn armillary_manifest_and_120_frames() {
        let b = builtin::find("Armillary").expect("Armillary scene");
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
                    lyrics: None,
                    tier: DeviceTier::T3,
                },
                1.0,
            );
            assert_eq!(
                step.params.len(),
                31,
                "unexpected armillary param float count"
            );
            assert_eq!(step.state.len(), 2848);
            assert!(step.state.len() <= 64_512);
            assert!((step.post[4] - 0.003).abs() < 1e-6);
            assert!(
                step.state.iter().all(|v| v.is_finite()),
                "frame {i} non-finite"
            );
            if i == 119 {
                last_state = step.state;
            }
        }
        assert!(last_state.iter().any(|&v| v != 0.0));
    }

    #[test]
    fn armillary_spin_and_planet_turn_wrap_over_long_playback() {
        use crate::bind::{Bindings, Frame};
        use crate::scene::{Files, MusicValues};

        const WRAP: f32 = super::TAU;
        const IN_PLANET_TURN: usize = 15;
        // The scene's own input table: `beat_tempo` is input 16, the planet turn 15.
        assert_eq!(super::IN_BEAT_TEMPO, 16);

        let b = builtin::find("Armillary").expect("Armillary scene");
        let files = Files::read(&b.source).unwrap();
        let manifest = &files.manifest;
        let params = files.param_numbers();
        let mut bindings =
            Bindings::with_scope(&manifest.inputs, &manifest.params, &manifest.binds).unwrap();

        let music = MusicValues {
            playing: 1,
            bpm: 120.0,
            tempo: 120.0,
            loudness: 0.7,
            audible: 1.0,
            energy: 0.7,
            intensity: 0.6,
            ..MusicValues::default()
        };

        // Simulate >11 hours of continuous playback (40,000 s).
        for step in 0..40_000 {
            let values = bindings.tick_frame(1.0, &music, &params, 1, Frame::default());
            let spin = values[super::IN_SPIN];
            let planet_turn = values[IN_PLANET_TURN];
            assert!(
                (0.0..WRAP).contains(&spin),
                "spin out of [0, 2pi) at t={step}s: {spin}"
            );
            assert!(
                (0.0..WRAP).contains(&planet_turn),
                "planet_turn out of [0, 2pi) at t={step}s: {planet_turn}"
            );
        }

        // At 60 fps after 11+ hours, both angles must keep advancing in the positive
        // direction at their expected per-frame rate without f32 precision stall.
        const IN_SPIN_PACE: usize = 9;
        const IN_PLANET_PACE: usize = 11;
        const IN_HEARD_TEMPO: usize = 14;
        let dt = 1.0 / 60.0;
        let baseline = bindings.tick_frame(dt, &music, &params, 1, Frame::default());
        let expected_spin_step = baseline[IN_SPIN_PACE] * baseline[super::IN_AUDIBLE] * 0.06 * dt;
        let expected_planet_step =
            baseline[IN_PLANET_PACE] * baseline[IN_HEARD_TEMPO] * (super::TAU / 1440.0) * dt;
        assert!(expected_spin_step > 1e-4 && expected_spin_step < 0.05);
        assert!(expected_planet_step > 1e-3 && expected_planet_step < 0.05);

        let mut prev_spin = baseline[super::IN_SPIN];
        let mut prev_planet = baseline[IN_PLANET_TURN];
        for frame in 0..120 {
            let values = bindings.tick_frame(dt, &music, &params, 1, Frame::default());
            let spin = values[super::IN_SPIN];
            let planet_turn = values[IN_PLANET_TURN];
            assert!((0.0..WRAP).contains(&spin));
            assert!((0.0..WRAP).contains(&planet_turn));
            let spin_delta = (spin - prev_spin).rem_euclid(WRAP);
            let planet_delta = (planet_turn - prev_planet).rem_euclid(WRAP);
            assert!(
                (spin_delta - expected_spin_step).abs() < 1e-4,
                "spin delta mismatch on frame {frame}: prev={prev_spin} cur={spin} delta={spin_delta} expected={expected_spin_step}"
            );
            assert!(
                (planet_delta - expected_planet_step).abs() < 1e-4,
                "planet_turn delta mismatch on frame {frame}: prev={prev_planet} cur={planet_turn} delta={planet_delta} expected={expected_planet_step}"
            );
            prev_spin = spin;
            prev_planet = planet_turn;
        }
    }
}

#[cfg(test)]
mod build_lean {
    use super::*;
    use crate::scene::builtin_states::testkit::{Parts, run};

    /// While the next section is announced, the camera leans in: `focal` grows.
    #[test]
    fn a_full_build_leans_the_camera_in() {
        let parts = Parts::of("Armillary");
        let at = |b: f32| {
            let (state, _) = run(
                &parts,
                ArmillaryState::default(),
                |_| (b, 0),
                4,
                |s, c| s.update(c),
            );
            state.focal
        };
        let (rest, full) = (at(0.0), at(1.0));
        assert!(full > rest, "{full} against {rest}");
    }
}
