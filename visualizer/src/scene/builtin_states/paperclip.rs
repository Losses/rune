//! 1:1 CPU state simulation port of `HEAD:visualizer/scenes/paperclip/{state.wgsl,update.wgsl}`.

use std::f32::consts::{PI, TAU};

use crate::scene::rv::{
    UpdateContext, V2, V3, V4, fract, rv_linear_to_oklab, rv_oklab_to_linear, rv_rotate, v2, v3, v4,
};

const GROUPS: usize = 9;
const WIRE: usize = 26;
const POINTS: usize = 32;

const WIRE_R: f32 = 0.03;
const EYE_R: f32 = 0.082;
const HOLD: f32 = 1.2;
const BLINK_THROUGH: f32 = 0.07;
const TURN: f32 = 1.0;

const PATH: [V2; WIRE] = [
    V2(0.0700, 0.2700),
    V2(0.0700, 0.4900),
    V2(0.0700, 0.7100),
    V2(0.0495, 0.7595),
    V2(0.0000, 0.7800),
    V2(-0.0495, 0.7595),
    V2(-0.0700, 0.7100),
    V2(-0.0700, 0.5100),
    V2(-0.0700, 0.3100),
    V2(-0.0700, 0.1100),
    V2(-0.0490, 0.0453),
    V2(0.0060, 0.0054),
    V2(0.0740, 0.0054),
    V2(0.1290, 0.0453),
    V2(0.1500, 0.1100),
    V2(0.1500, 0.3333),
    V2(0.1500, 0.5567),
    V2(0.1500, 0.7800),
    V2(0.1299, 0.8550),
    V2(0.0750, 0.9099),
    V2(0.0000, 0.9300),
    V2(-0.0750, 0.9099),
    V2(-0.1299, 0.8550),
    V2(-0.1500, 0.7800),
    V2(-0.1500, 0.5150),
    V2(-0.1500, 0.2500),
];

const CELL: f32 = 1.3;

#[derive(Clone, Copy, Default)]
struct Pose {
    squash: f32,
    sway: f32,
    bow: f32,
    twist: f32,
    flip: f32,
    spin: f32,
    hop: f32,
}

struct ViewShot {
    pol: V3,
    aim: V3,
    lens: f32,
}

pub struct PaperclipState {
    cam: V3,
    lens: f32,
    aim: V3,
    glide: f32,
    pol: V3,
    glide_len: f32,
    aim_base: V3,
    view: f32,
    pol_from: V3,
    lens_from: f32,
    aim_from: V3,
    roll_from: f32,
    side: f32,
    travel: f32,
    roll: f32,
    ring: f32,
    lift: f32,
    cuts: u32,
    level: f32,
    brow: f32,
    section: f32,
    face_from: f32,
    face_to: f32,
    face_beat: f32,
    mood: f32,
    mood_prev: f32,
    mood_beat: f32,
    surprise: f32,
    amp: f32,
    burst_side: f32,
    rec_bar: [f32; 4],
    rec_move: [f32; 4],
    rec_side: [f32; 4],
    rec_dizzy: [f32; 4],
    rec_amp: [f32; 4],
    gate_last: f32,
    move_bar: f32,
    move_gap: f32,
    // The trailing dancers follow the leader by up to one beat.
    beat_weights: [f32; 2],
    hit_t: [f32; 8],
    hit_n: u32,
    hit_last: f32,
    paper: V3,
    pts: [V4; GROUPS * POINTS],
    bound: [V4; GROUPS],
    faces: [V4; GROUPS],
}

impl Default for PaperclipState {
    fn default() -> Self {
        Self {
            cam: V3::ZERO,
            lens: 0.42,
            aim: V3::ZERO,
            glide: 0.0,
            pol: V3::ZERO,
            glide_len: 1.0,
            aim_base: V3::ZERO,
            view: 0.0,
            pol_from: V3::ZERO,
            lens_from: 0.42,
            aim_from: V3::ZERO,
            roll_from: 0.0,
            side: 1.0,
            travel: 0.0,
            roll: 0.0,
            ring: 0.0,
            lift: 0.0,
            cuts: 0,
            level: 0.0,
            brow: 0.0,
            section: 0.0,
            face_from: 0.0,
            face_to: 0.0,
            face_beat: 0.0,
            mood: 0.0,
            mood_prev: 0.0,
            mood_beat: 0.0,
            surprise: 0.0,
            amp: 0.0,
            burst_side: 1.0,
            rec_bar: [-1.0; 4],
            rec_move: [0.0; 4],
            rec_side: [1.0; 4],
            rec_dizzy: [0.0; 4],
            rec_amp: [0.0; 4],
            gate_last: 0.0,
            move_bar: -1000.0,
            move_gap: 1.0,
            beat_weights: [1.0; 2],
            hit_t: [0.0; 8],
            hit_n: 0,
            hit_last: -1000.0,
            paper: V3::ZERO,
            pts: [V4::default(); GROUPS * POINTS],
            bound: [V4::default(); GROUPS],
            faces: [V4::default(); GROUPS],
        }
    }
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
fn ease(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

#[inline]
fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn inp(ctx: &UpdateContext, idx: usize) -> f32 {
    ctx.inputs.get(idx).copied().unwrap_or(0.0)
}

#[inline]
fn prm(ctx: &UpdateContext, idx: usize) -> f32 {
    ctx.params.get(idx).copied().unwrap_or(0.0)
}

// Inputs order from paperclip/scene.toml:
// 0:clock, 1:tempo, 2:meter, 3:locked, 4:audible, 5:moves, 6:energy, 7:hit,
// 8:level, 9:label, 10:new_section, 11:cue_weak, 12:section, 13:impact_env, 14:lift_env
const IN_CLOCK: usize = 0;
const IN_TEMPO: usize = 1;
const IN_METER: usize = 2;
const IN_LOCKED: usize = 3;
const IN_AUDIBLE: usize = 4;
const IN_MOVES: usize = 5;
const IN_ENERGY: usize = 6;
const IN_HIT: usize = 7;
const IN_LEVEL: usize = 8;
const IN_LABEL: usize = 9;
const IN_NEW_SECTION: usize = 10;
const IN_CUE_WEAK: usize = 11;
const IN_SECTION: usize = 12;
const IN_IMPACT_ENV: usize = 13;
const IN_LIFT_ENV: usize = 14;

// Params order from paperclip/scene.toml (Color expands to 3 floats):
const PM_DANCE: usize = 0;
const PM_ENERGY_DANCE: usize = 1;
const PM_CHORUS: usize = 2;
const PM_TURN_BEATS: usize = 4;
const PM_DIZZY: usize = 5;
const PM_MOVE_EVERY: usize = 6;
const PM_FLIP_LEVEL: usize = 7;
const PM_FACE_LOCK: usize = 8;
const PM_PEAK: usize = 9;
const PM_VIEW_LOCK: usize = 11;
const PM_RING_BARS: usize = 12;
const PM_GLIDE: usize = 13;
const PM_VIEW_BARS: usize = 14;
const PM_DRIFT: usize = 15;
const PM_PAPER_RGB: usize = 19; // 19, 20, 21
const PM_PLAYER_COLOUR: usize = 22;

impl PaperclipState {
    fn beat_len(ctx: &UpdateContext) -> f32 {
        60.0 / inp(ctx, IN_TEMPO).max(1.0)
    }

    fn strength(ctx: &UpdateContext) -> f32 {
        prm(ctx, PM_DANCE)
            * mix(
                1.0,
                mix(0.5, 1.25, inp(ctx, IN_ENERGY)),
                prm(ctx, PM_ENERGY_DANCE),
            )
    }

    fn posed(p: V3, pose: Pose) -> V3 {
        let mut q = v3(
            p.0 * (1.0 - 0.5 * pose.squash),
            p.1 * (1.0 + pose.squash),
            p.2 * (1.0 - 0.5 * pose.squash),
        );
        let rxy = rv_rotate(v2(q.0, q.1), -pose.sway * q.1);
        q = v3(rxy.0, rxy.1, q.2);
        let ryz = rv_rotate(v2(q.1, q.2), -pose.bow * q.1);
        q = v3(q.0, ryz.0, ryz.1);
        let over = rv_rotate(v2(q.1 - 0.5, q.2), pose.flip);
        q = v3(q.0, over.0 + 0.5, over.1);
        let rxz = rv_rotate(v2(q.0, q.2), pose.twist * q.1 + pose.spin);
        q = v3(rxz.0, q.1, rxz.1);
        q + v3(0.0, pose.hop + WIRE_R + 0.005, 0.0)
    }

    fn rec_slot(&self, n: f32) -> i32 {
        let slot = (n.max(0.0) as usize) % 4;
        if self.rec_bar[slot] == n {
            slot as i32
        } else {
            -1
        }
    }

    fn move_of(&self, n: f32) -> u32 {
        let s = self.rec_slot(n);
        if s >= 0 {
            self.rec_move[s as usize].max(0.0) as u32
        } else {
            0
        }
    }

    fn side_of(&self, n: f32) -> f32 {
        let s = self.rec_slot(n);
        if s >= 0 {
            self.rec_side[s as usize]
        } else {
            1.0
        }
    }

    fn move_amp_of(&self, n: f32) -> f32 {
        let s = self.rec_slot(n);
        if s >= 0 {
            self.rec_amp[s as usize]
        } else {
            0.0
        }
    }

    fn dizzy(&self, n: f32) -> bool {
        let s = self.rec_slot(n);
        s >= 0 && self.rec_dizzy[s as usize] > 0.5
    }

    fn decide_bar(&mut self, ctx: &UpdateContext, n: f32) {
        let slot = (n.max(0.0) as usize) % 4;
        let mut mv = 0u32;
        let mut dz = 0.0;
        let side = if hash2(v2(n, 3.3)) < 0.5 { -1.0 } else { 1.0 };
        if inp(ctx, IN_MOVES) > 0.5 {
            let before = self.move_of(n - 1.0);
            let mut since = n - self.move_bar;
            if since < 0.0 {
                since = 1e9;
            }
            if (before == 3 || before == 6)
                && hash2(v2(n, self.section * 0.29 + 12.3)) < prm(ctx, PM_DIZZY)
            {
                dz = 1.0;
            } else if since >= self.move_gap
                && hash2(v2(n, self.section * 0.37 + 1.3)) <= self.level * 1.1 - 0.15
            {
                mv = 1 + ((hash2(v2(n, self.section * 0.61 + 7.7)) * 6.0) as u32) % 6;
                if mv == 6 && self.level < prm(ctx, PM_FLIP_LEVEL) {
                    mv = 2;
                }
            }
        }
        if mv > 0 {
            self.move_bar = n;
            self.move_gap = prm(ctx, PM_MOVE_EVERY).round().max(1.0)
                + if mv == 3 || mv == 6 { 1.0 } else { 0.0 };
        }
        self.rec_bar[slot] = n;
        self.rec_move[slot] = mv as f32;
        self.rec_side[slot] = side;
        self.rec_dizzy[slot] = dz;
        self.rec_amp[slot] = Self::strength(ctx);
    }

    fn envelope(ctx: &UpdateContext, u: f32) -> f32 {
        let w = (1.0 / inp(ctx, IN_METER).max(1.0)).clamp(0.05, 0.5);
        ease(u / w) * ease((1.0 - u) / w)
    }

    fn dip_at(a: f32) -> f32 {
        if a < 0.1 {
            ease(a / 0.1)
        } else {
            (-(a - 0.1) * 6.0).exp()
        }
    }

    fn dip_on_beat(b: f32) -> f32 {
        let a = fract(b + 0.15) - 0.15;
        if a < 0.0 {
            ease((a + 0.15) / 0.15)
        } else {
            (-a * 6.0).exp()
        }
    }

    fn groove_at(&self, ctx: &UpdateContext, late: f32) -> V3 {
        let clock = inp(ctx, IN_CLOCK);
        let b = clock - late;
        let weight = self.beat_weights[usize::from(late > fract(clock))];
        let on_beat = v3(Self::dip_on_beat(b), (fract(b) * PI).sin(), (PI * b).cos()) * weight;
        let locked = inp(ctx, IN_LOCKED);
        if locked >= 1.0 {
            return on_beat;
        }
        let bl = Self::beat_len(ctx);
        let t = ctx.frame.time - late * bl;
        let mut on_hits = V3::ZERO;
        let count = self.hit_n.min(8);
        for m in 0..count {
            let slot = ((self.hit_n + 7 - m) % 8) as usize;
            let ht = self.hit_t[slot];
            if ht <= t {
                let age = (t - ht) / bl;
                let from_side = if (self.hit_n - m - 1) % 2 == 1 {
                    -1.0
                } else {
                    1.0
                };
                let swing = from_side * (PI * (age * 2.0).clamp(0.0, 1.0)).cos();
                on_hits = v3(
                    Self::dip_at(age),
                    (PI * age.clamp(0.0, 1.0)).sin(),
                    swing * (1.0 - smoothstep(2.0, 4.0, age)),
                );
                break;
            }
        }
        on_hits * (1.0 - locked) + on_beat * locked
    }

    fn pose_at(&self, ctx: &UpdateContext, late: f32, scale: f32) -> Pose {
        let mut p = Pose::default();
        let amp = self.amp * scale;
        let b = inp(ctx, IN_CLOCK) - late;
        let meter = inp(ctx, IN_METER).max(1.0);
        let bar = ctx.music.bar_clock() - late / meter;
        let n = bar.floor();
        let u = fract(bar);
        let mv = self.move_of(n);
        let audible = inp(ctx, IN_AUDIBLE);
        let mamp = self.move_amp_of(n) * scale * audible;

        let groove = self.groove_at(ctx, late);
        let own = Self::envelope(ctx, u) * if mv > 0 { 1.0 } else { 0.0 };
        p.squash = (-0.16 * amp * groove.0 + 0.04 * amp * groove.1) * (1.0 - 0.7 * own);
        p.sway = 0.28 * amp * groove.2 * (1.0 - own);
        p.bow = 0.1 * amp * groove.0 * (1.0 - 0.7 * own);

        if self.dizzy(n) {
            let t = (ctx.frame.song - late * Self::beat_len(ctx)) * 4.4;
            let fade = smoothstep(0.0, 0.1, u) * (1.0 - smoothstep(0.85, 1.0, u));
            p.squash = -0.06 * fade * (0.5 + 0.5 * (t * 1.3).sin()) * audible;
            p.sway = mix(p.sway, 0.38 * t.sin() * audible, fade);
            p.bow = mix(p.bow, 0.32 * t.cos() * audible, fade);
        }

        let fill = ease(u / 0.3) * ease((1.0 - u) / 0.3);
        let side = self.side_of(n);
        let turn_beats = prm(ctx, PM_TURN_BEATS).max(0.25);
        let turn = ((b - self.face_beat) / turn_beats).clamp(0.0, 1.0);
        let s1 = turn - 1.0;
        let swing = 1.0 + 2.70158 * s1 * s1 * s1 + 1.70158 * s1 * s1;
        p.spin = mix(self.face_from, self.face_to, swing);
        p.hop += 0.12 * amp * (PI * turn).sin();

        match mv {
            1 => {
                p.bow += 0.9 * mamp * fill;
            }
            2 => {
                let crouch = ease(u / 0.1) * (1.0 - ease((u - 0.1) / 0.05));
                let air = (1.5 / meter).min(0.6);
                let x = ((u - 0.15) / air).clamp(0.0, 1.0);
                let land = ease((u - 0.15 - air) / 0.03) * (1.0 - ease((u - 0.18 - air) / 0.2));
                p.hop += 0.45 * mamp * 4.0 * x * (1.0 - x);
                p.squash +=
                    -0.15 * mamp * crouch - 0.15 * mamp * land + 0.12 * mamp * (PI * x).sin();
            }
            3 => {
                p.spin += TAU * side * smoothstep(0.0, 0.75, u);
            }
            4 => {
                p.sway += 1.0 * mamp * side * fill;
            }
            5 => {
                p.twist += 1.6
                    * mamp
                    * (TAU * u * 2.0).sin()
                    * ease(u / 0.12)
                    * (1.0 - ease((u - 0.2) / 0.8));
            }
            6 => {
                let crouch = smoothstep(0.0, 0.12, u) * (1.0 - smoothstep(0.12, 0.18, u));
                let x = ((u - 0.15) / 0.6).clamp(0.0, 1.0);
                let land = smoothstep(0.74, 0.78, u) * (1.0 - smoothstep(0.78, 0.97, u));
                p.squash += -0.25 * crouch - 0.2 * land + 0.1 * (PI * x).sin();
                p.hop += (0.4 + 0.6 * mamp) * 4.0 * x * (1.0 - x);
                p.flip = TAU * smoothstep(0.0, 1.0, x);
            }
            _ => {}
        }
        p
    }

    fn face_at(&self, ctx: &UpdateContext, late: f32, seed: f32) -> V2 {
        let face_lock = prm(ctx, PM_FACE_LOCK);
        if face_lock > 0.5 {
            return v2(face_lock - 1.0, 1.0);
        }
        let b = inp(ctx, IN_CLOCK) - late;
        let meter = inp(ctx, IN_METER).max(1.0);
        let bar = ctx.music.bar_clock() - late / meter;
        let n = bar.floor();
        let mood = if b < self.mood_beat {
            self.mood_prev
        } else {
            self.mood
        };
        let turn_beats = prm(ctx, PM_TURN_BEATS).max(0.25);
        let turn = (b - self.face_beat) / turn_beats;
        if (turn > -0.15 && turn < 1.1) || (self.move_of(n) == 3 && fract(bar) < 0.8) {
            let locked_mood = if mood == 1.0 || mood == 2.0 || mood == 5.0 {
                mood
            } else {
                2.0
            };
            return v2(locked_mood, 1.0);
        }
        if self.move_of(n) == 6 && fract(bar) < 0.92 {
            return v2(1.0, 1.0);
        }
        if self.dizzy(n) {
            return v2(3.0, 1.0);
        }
        if self.surprise > 0.5 && late < 0.5 {
            return v2(4.0, 0.0);
        }
        let blink = ctx.frame.song / 7.0 + seed;
        if mood == 0.0 && fract(blink) < 0.02 && hash2(v2(blink.floor(), seed)) < 0.8 {
            return v2(7.0, 0.0);
        }
        v2(mood, 0.0)
    }

    fn show_face(&mut self, ctx: &UpdateContext, g: usize, want: V2) -> f32 {
        let mut f = self.faces[g];
        if want.0 != f.0 {
            let firm = want.1 > 0.5 || f.3 > 0.5;
            if firm || f.0 == 7.0 || ctx.frame.time - f.1 > HOLD {
                f = v4(want.0, ctx.frame.time, f.0, want.1);
                self.faces[g] = f;
            }
        }
        let open_now = f.0 == 0.0 || f.0 == 3.0 || f.0 == 4.0 || f.0 == 6.0;
        let open_before = f.2 == 0.0 || f.2 == 3.0 || f.2 == 4.0 || f.2 == 6.0;
        let through = (open_now || open_before) && f.0 != 7.0 && f.2 != 7.0;
        if through && ctx.frame.time - f.1 < BLINK_THROUGH && prm(ctx, PM_FACE_LOCK) < 0.5 {
            7.0
        } else {
            f.0
        }
    }

    fn choose_mood(&mut self, ctx: &UpdateContext, level: f32, pick: f32, keep: bool) {
        let mut a = 0.0;
        let mut b = 0.0;
        let mut share = 0.5;
        if level > prm(ctx, PM_PEAK) {
            a = 1.0;
            b = 6.0;
            share = 0.2;
        } else if level > 0.45 {
            b = 2.0;
        } else if level < 0.3 {
            b = 5.0;
        }
        let mut mood = if pick < share { b } else { a };
        if keep && (self.mood == a || self.mood == b) {
            mood = self.mood;
        }
        if mood != self.mood {
            self.mood_prev = self.mood;
            self.mood = mood;
            self.mood_beat = inp(ctx, IN_CLOCK);
        }
    }

    fn write_group(&mut self, ctx: &UpdateContext, g: usize, pose: Pose, late: f32) -> f32 {
        let base = g * POINTS;
        let mut lo = V3::splat(1e9);
        let mut hi = V3::splat(-1e9);
        for (i, &path_pt) in PATH.iter().enumerate() {
            let q = Self::posed(v3(path_pt.0, path_pt.1, 0.0), pose);
            self.pts[base + i] = v4(q.0, q.1, q.2, 0.0);
            lo = lo.min(q - V3::splat(WIRE_R));
            hi = hi.max(q + V3::splat(WIRE_R));
        }

        let t = ctx.frame.song + g as f32 * 0.7;
        let look = v2(
            0.35 * (t * 0.43).sin() * (t * 0.19).sin(),
            0.15 * (t * 0.31).sin(),
        );
        let want = self.face_at(ctx, late, g as f32 * 0.13);
        let face = self.show_face(ctx, g, want);

        let head = Self::posed(v3(0.0, 0.7, -0.06), pose);
        let fwd = (Self::posed(v3(0.0, 0.7, -0.07), pose) - head).normalize();
        let up = (Self::posed(v3(0.0, 0.71, -0.06), pose) - head).normalize();
        self.pts[base].3 = fwd.0;
        self.pts[base + 1].3 = fwd.1;
        self.pts[base + 2].3 = fwd.2;
        self.pts[base + 3].3 = up.0;
        self.pts[base + 4].3 = up.1;
        self.pts[base + 5].3 = up.2;

        let lift = 0.05 * self.brow + 0.015 * self.groove_at(ctx, late).0 * inp(ctx, IN_AUDIBLE);
        for e in 0..2 {
            let s = if e == 1 { 1.0 } else { -1.0 };
            let eye = Self::posed(v3(0.08 * s, 0.7, -0.06), pose);
            self.pts[base + WIRE + e] =
                v4(eye.0, eye.1, eye.2, if e == 1 { look.1 } else { look.0 });
            let a = Self::posed(v3(0.08 * s - 0.05, 0.83 + lift, -0.07), pose);
            let c = Self::posed(
                v3(
                    0.08 * s + 0.05,
                    0.83 + lift + 0.025 * s * (1.0 - 2.0 * self.brow),
                    -0.07,
                ),
                pose,
            );
            self.pts[base + WIRE + 2 + e * 2] = v4(a.0, a.1, a.2, face);
            self.pts[base + WIRE + 3 + e * 2] = v4(c.0, c.1, c.2, 0.0);
            lo = lo.min(eye - V3::splat(EYE_R));
            hi = hi.max(eye + V3::splat(EYE_R));
        }

        let mid = (lo + hi) * 0.5;
        let rad = (hi - lo).length() * 0.5 + 0.02;
        self.bound[g] = v4(mid.0, mid.1, mid.2, rad);
        (-lo.0).max(hi.0).max((-lo.2).max(hi.2))
    }

    fn pose_group(&mut self, ctx: &UpdateContext, g: usize) {
        let late = if g == 0 { 0.0 } else { g as f32 * 0.125 };
        let mut scale = if g == 0 { 1.0 } else { prm(ctx, PM_CHORUS) };
        let room = 0.5 * CELL - 0.02;
        for _ in 0..3 {
            let pose = self.pose_at(ctx, late, scale);
            let reach = self.write_group(ctx, g, pose, late);
            if g == 0 || reach <= room || reach <= 1e-6 {
                break;
            }
            scale *= (room / reach) * 0.97;
        }
    }

    fn view_shot(&self, ctx: &UpdateContext, v: f32, side: f32, s: f32) -> ViewShot {
        let mut aim = v3(0.0, 0.6, 0.0);
        let mut lens = 0.42;
        let (a, b) = if v < 0.5 {
            (v3(-0.12 * side, 3.3, 0.75), v3(0.12 * side, 2.7, 0.75))
        } else if v < 1.5 {
            aim = v3(0.0, 0.75, 0.6);
            lens = 0.5;
            (v3(0.45 * side, 2.7, 0.25), v3(0.75 * side, 2.5, 0.3))
        } else if v < 2.5 {
            aim = v3(0.0, 0.2, 4.0);
            lens = 0.5;
            (v3(0.35 * side, 5.6, 4.6), v3(0.15 * side, 4.9, 3.9))
        } else if v < 3.5 {
            lens = 0.36;
            (v3(0.5 * side, 1.8, 0.85), v3(0.85 * side, 1.6, 0.85))
        } else if v < 4.5 {
            aim = v3(0.0, 0.4, 0.0);
            lens = 0.45;
            (
                v3((PI - 0.38) * side, 8.6, 3.2),
                v3((PI - 0.22) * side, 8.0, 2.7),
            )
        } else if v < 5.5 {
            let p = v3(self.ring, 2.8, 0.9 + 1.6 * (0.5 - 0.5 * self.ring.cos()));
            (p, p)
        } else if v < 6.5 {
            aim = v3(0.0, 0.55, 0.4);
            lens = 0.4;
            let p = v3(0.18 * side, 2.0, 0.65);
            (p, p)
        } else if v < 7.5 {
            aim = v3(0.0, 0.72, 0.0);
            lens = 0.42;
            let p = v3(1.2 * side, 1.4, 0.8);
            (p, p)
        } else if v < 8.5 {
            aim = v3(0.0, 0.76, 0.0);
            lens = 0.21;
            let p = v3(0.5 * side, 2.7, 0.8);
            (p, p)
        } else {
            aim = v3(0.0, 0.0, 1.6);
            lens = 0.5;
            let p = v3(0.3 * side, 1.0, 7.0);
            (p, p)
        };
        let blend = 0.5 + (s - 0.5) * prm(ctx, PM_DRIFT);
        ViewShot {
            pol: a + (b - a) * blend,
            aim,
            lens,
        }
    }

    fn choose_view(&mut self, ctx: &UpdateContext, index: u32, seed: f32, len: f32) {
        let mut v = index as f32;
        let view_lock = prm(ctx, PM_VIEW_LOCK);
        if view_lock > 0.5 {
            v = view_lock - 1.0;
        }
        self.view = v;
        self.side = if fract(seed * 7.31 + 0.37) < 0.5 {
            -1.0
        } else {
            1.0
        };
        self.ring = self.pol.0;
        self.pol_from = self.pol;
        self.aim_from = self.aim_base;
        self.lens_from = self.lens;
        self.roll_from = self.roll;
        self.glide = 0.0;
        self.glide_len = len;
        self.travel = 0.0;
    }

    pub fn update(&mut self, ctx: &mut UpdateContext) -> Vec<f32> {
        let dt = ctx.dt();
        let t = ctx.frame.time;
        let meter = inp(ctx, IN_METER).max(1.0);
        let clock = inp(ctx, IN_CLOCK);
        let now_bar = ctx.music.bar_clock();

        if ctx.frame.first {
            self.level = 0.5;
            self.choose_view(ctx, ctx.shot.index, ctx.shot.seed, 1.0);
            self.cuts = ctx.shot.cuts;
            self.glide = 1.0;
            self.rec_bar = [-1.0; 4];
            self.move_bar = -1000.0;
            self.move_gap = 1.0;
            self.gate_last = now_bar.floor() - 1.0;
            self.hit_last = -1000.0;
        }

        let bar_len = meter * Self::beat_len(ctx);

        self.level = inp(ctx, IN_LEVEL) * prm(ctx, PM_DANCE);
        self.amp = Self::strength(ctx) * inp(ctx, IN_AUDIBLE);
        if ctx.frame.first || ctx.music.bpm <= 0.0 {
            self.beat_weights = [1.0; 2];
        }
        if ctx.music.beats > 0 {
            self.beat_weights = [ctx.music.beat_weight(), self.beat_weights[0]];
        }

        // A chart can change meter or lose the pulse without crossing a bar line.
        let changed = now_bar.floor() != self.gate_last;
        let downbeat = if ctx.chart.is_some() {
            ctx.music.bars > 0
        } else {
            changed
        };
        if changed || downbeat {
            let n = now_bar.floor();
            if downbeat && fract(now_bar) < 0.25 {
                self.decide_bar(ctx, n);
            } else {
                let slot = (n.max(0.0) as usize) % 4;
                self.rec_bar[slot] = n;
                self.rec_move[slot] = 0.0;
                self.rec_dizzy[slot] = 0.0;
            }
            self.gate_last = n;
        }

        if inp(ctx, IN_HIT) > 0.5
            && (ctx.music.beats > 0 || t - self.hit_last >= 0.5 * Self::beat_len(ctx))
        {
            let slot = (self.hit_n % 8) as usize;
            self.hit_t[slot] = t;
            self.hit_n = self.hit_n.wrapping_add(1);
            self.hit_last = t;
        }

        let new_section = inp(ctx, IN_NEW_SECTION) > 0.5;
        let cued = inp(ctx, IN_CUE_WEAK) > 0.5;
        if new_section {
            self.section = inp(ctx, IN_SECTION);
        }
        self.brow = inp(ctx, IN_IMPACT_ENV).max(inp(ctx, IN_LIFT_ENV));
        self.surprise = inp(ctx, IN_LIFT_ENV);

        if ctx.frame.first {
            self.mood = -1.0;
            self.choose_mood(ctx, self.level, 1.0, false);
            self.mood_prev = self.mood;
        } else if new_section {
            self.choose_mood(
                ctx,
                self.level,
                fract((inp(ctx, IN_LABEL) + 1.0) * 0.5698403 + 0.41),
                false,
            );
        } else if cued {
            self.section += 101.0;
            let pick = hash2(v2(t, 2.1));
            let keep = hash2(v2(t, 5.3)) < 0.65;
            self.choose_mood(ctx, self.level, pick, keep);
        }

        if ctx.shot.cuts != self.cuts {
            self.cuts = ctx.shot.cuts;
            let mut glide_len = prm(ctx, PM_GLIDE) * bar_len;
            if ctx.shot.length >= 0.0 {
                glide_len = glide_len.min(0.5 * ctx.shot.length);
            }
            self.choose_view(ctx, ctx.shot.index, ctx.shot.seed, glide_len);
            if ctx.shot.fill == 2 {
                self.burst_side = self.side;
            } else if ctx.shot.fill == 3 {
                self.side = -self.burst_side;
            }
            if ctx.shot.hard == 1 {
                self.glide = 1.0;
            }
        }

        if self.view > 4.5 && self.view < 5.5 {
            self.ring += self.side * dt * TAU * inp(ctx, IN_AUDIBLE)
                / (prm(ctx, PM_RING_BARS) * bar_len).max(1.0);
        }

        self.glide = (self.glide + dt / self.glide_len.max(0.1)).min(1.0);
        self.travel = (self.travel
            + dt * inp(ctx, IN_AUDIBLE) / (prm(ctx, PM_VIEW_BARS) * bar_len).max(1.0))
        .min(1.0);
        let s = 1.0 - (1.0 - self.travel) * (1.0 - self.travel);
        let to = self.view_shot(ctx, self.view, self.side, s);
        let k = smoothstep(0.0, 1.0, self.glide);
        let round_by = (to.pol.0 - self.pol_from.0)
            .sin()
            .atan2((to.pol.0 - self.pol_from.0).cos());
        self.pol = v3(
            self.pol_from.0 + round_by * k,
            mix(self.pol_from.1, to.pol.1, k),
            mix(self.pol_from.2, to.pol.2, k),
        );
        self.cam = v3(
            self.pol.0.sin() * self.pol.1,
            self.pol.2,
            -self.pol.0.cos() * self.pol.1,
        );
        self.aim_base = self.aim_from + (to.aim - self.aim_from) * k;
        self.lens = mix(self.lens_from, to.lens, k);
        let target_roll = if prm(ctx, PM_VIEW_LOCK) > 0.5 {
            0.0
        } else {
            ctx.shot.roll
        };
        self.roll = mix(self.roll_from, target_roll, k);
        let lead_hop = self.pose_at(ctx, 0.0, 1.0).hop;
        self.lift += (lead_hop - self.lift) * (1.0 - (-dt / 0.15).exp());
        self.aim = self.aim_base + v3(0.0, 0.6 * self.lift, 0.0);

        let off = (self.pol.0 - self.face_to)
            .sin()
            .atan2((self.pol.0 - self.face_to).cos());
        let settled = clock - self.face_beat > prm(ctx, PM_TURN_BEATS) + 1.5;
        if off.abs() > TURN && settled && downbeat && !ctx.frame.first {
            self.face_from = self.face_to;
            self.face_to += off
                + if self.view > 4.5 && self.view < 5.5 {
                    0.6 * self.side
                } else {
                    0.0
                };
            self.face_beat = clock.floor();
        }

        let mut paper = v3(
            prm(ctx, PM_PAPER_RGB),
            prm(ctx, PM_PAPER_RGB + 1),
            prm(ctx, PM_PAPER_RGB + 2),
        );
        if prm(ctx, PM_PLAYER_COLOUR) > 0.5 && ctx.frame.accent.3 > 0.5 {
            let lab = rv_linear_to_oklab(ctx.frame.accent.xyz());
            let h = lab.2.atan2(lab.1);
            paper = rv_oklab_to_linear(v3(0.86, 0.07 * h.cos(), 0.07 * h.sin())).max(V3::ZERO);
        }
        self.paper = paper;

        for g in 0..GROUPS {
            self.pose_group(ctx, g);
        }

        self.to_state_vec()
    }

    fn to_state_vec(&self) -> Vec<f32> {
        let mut out = Vec::with_capacity(48 + GROUPS * POINTS * 4);
        out.extend_from_slice(&[
            self.cam.0,
            self.cam.1,
            self.cam.2,
            self.lens,
            self.aim.0,
            self.aim.1,
            self.aim.2,
            self.roll,
            self.paper.0,
            self.paper.1,
            self.paper.2,
            0.0,
        ]);
        for b in &self.bound {
            out.extend_from_slice(&[b.0, b.1, b.2, b.3]);
        }
        for p in &self.pts {
            out.extend_from_slice(&[p.0, p.1, p.2, p.3]);
        }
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
    fn paperclip_manifest_and_120_frames() {
        let b = builtin::find("Paperclip").expect("Paperclip scene");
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
                30,
                "unexpected paperclip param float count"
            );
            assert_eq!(step.state.len(), 1200);
            assert!(step.state.len() <= 64_512);
            assert!(
                step.state.iter().all(|v| v.is_finite()),
                "frame {i} has non-finite value"
            );
            if i == 119 {
                last_state = step.state;
            }
        }
        assert!(last_state.iter().any(|&v| v != 0.0));
    }
}
