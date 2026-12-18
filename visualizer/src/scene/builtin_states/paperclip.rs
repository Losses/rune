//! 1:1 CPU state simulation port of `HEAD:visualizer/scenes/paperclip/{state.wgsl,update.wgsl}`.

use std::f32::consts::{PI, TAU};

use crate::scene::rv::{
    UpdateContext, V2, V3, V4, fract, rv_approach, rv_linear_to_oklab, rv_oklab_to_linear,
    rv_rotate, v2, v3, v4,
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
    /// Lagging deflection of the upper wire (cantilever first bending mode).
    sway_flex: f32,
    bow_flex: f32,
    /// Bar bookkeeping of a target pose (unused for drawn poses): which bar and move it
    /// belongs to and how much of the spin / flip angle comes from the move itself.
    bar_n: f32,
    mv: u32,
    mv_spin: f32,
    mv_flip: f32,
    groove_dip: f32,
}

/// Exact closed-form step of a damped harmonic oscillator (second-order system).
/// Unconditionally stable for any `dt > 0`; `dt <= 0` keeps the state.
#[derive(Clone, Copy, Default)]
struct Spring1D {
    x: f32,
    v: f32,
}

impl Spring1D {
    fn step(&mut self, target: f32, omega: f32, zeta: f32, dt: f32) {
        if dt <= 0.0 || !dt.is_finite() {
            return;
        }
        let y0 = (self.x - target) as f64;
        let v0 = self.v as f64;
        let (w, z, dt) = (omega as f64, zeta as f64, dt as f64);
        let (y, v) = if z < 0.999 {
            let wd = w * (1.0 - z * z).sqrt();
            let e = (-z * w * dt).exp();
            let (s, c) = (wd * dt).sin_cos();
            let b = (v0 + z * w * y0) / wd;
            (
                e * (y0 * c + b * s),
                e * ((b * wd - z * w * y0) * c - (y0 * wd + z * w * b) * s),
            )
        } else {
            let e = (-w * dt).exp();
            let b = v0 + w * y0;
            (e * (y0 + b * dt), e * (b - w * (y0 + b * dt)))
        };
        self.x = target + y as f32;
        self.v = v as f32;
    }

    fn snap(&mut self, x: f32) {
        self.x = x;
        self.v = 0.0;
    }
}

/// Per-dancer dynamics: bridge springs from the choreographed target pose to the drawn pose,
/// plus the smoothed beat-strength weights.
#[derive(Clone, Copy, Default)]
struct GroupDyn {
    squash: Spring1D,
    sway: Spring1D,
    bow: Spring1D,
    twist: Spring1D,
    spin: Spring1D,
    flip: Spring1D,
    hop: Spring1D,
    wire_sway: Spring1D,
    wire_bow: Spring1D,
    prev_bar: f32,
    prev_mv: u32,
    prev_mv_spin: f32,
    prev_mv_flip: f32,
    brow_lag: f32,
    weight_dip: f32,
    weight_sway: f32,
    init: bool,
}

impl GroupDyn {
    fn snap(&mut self, t: &Pose) {
        self.squash.snap(t.squash);
        self.sway.snap(t.sway);
        self.bow.snap(t.bow);
        self.twist.snap(t.twist);
        self.spin.snap(t.spin);
        self.flip.snap(t.flip);
        self.hop.snap(t.hop);
        self.wire_sway.snap(t.sway);
        self.wire_bow.snap(t.bow);
        self.prev_bar = t.bar_n;
        self.prev_mv = t.mv;
        self.prev_mv_spin = t.mv_spin;
        self.prev_mv_flip = t.mv_flip;
        self.brow_lag = 0.0;
        self.init = true;
    }

    fn step(&mut self, t: &Pose, dt: f32, tempo_scale: f32) {
        // Frozen frame (paused): springs, previous poses and the brow lag must not move.
        if dt <= 0.0 {
            return;
        }
        // E-class visual feel tuning: 18 Hz pose spring (about 14 ms lag), zeta 0.78 keeps a
        // hair of overshoot without ringing.
        let omega_p = TAU * 18.0 * tempo_scale;
        // E-class visual feel tuning: 20 Hz hop spring, zeta 0.95 (near critical, no bounce).
        let omega_hop = TAU * 20.0 * tempo_scale;
        // E-class visual feel tuning: 11.5 Hz stiff wire follow-through, zeta 0.45 (springy steel).
        let omega_w = TAU * 11.5 * tempo_scale;
        self.squash.step(t.squash, omega_p, 0.78, dt);
        self.sway.step(t.sway, omega_p, 0.78, dt);
        self.bow.step(t.bow, omega_p, 0.78, dt);
        self.twist.step(t.twist, omega_p, 0.78, dt);
        // A move's spin / flip angle (up to TAU) appears or vanishes from the target when the bar
        // or the move changes. Shift the spring by that exact turn, and only then, so a big
        // single-frame advance inside a move (slow frame, fast turn) is never mistaken for a wrap.
        if t.bar_n != self.prev_bar || t.mv != self.prev_mv {
            // Symmetric: leaving a finished move (-TAU), stepping back into its tail (+TAU)
            // and a move erased inside its own bar all shift by the exact turn that the
            // move's own angle gained or lost.
            let d_spin = t.mv_spin - self.prev_mv_spin;
            if d_spin.abs() > PI {
                self.spin.x += TAU * (d_spin / TAU).round();
            }
            let d_flip = t.mv_flip - self.prev_mv_flip;
            if d_flip.abs() > PI {
                self.flip.x += TAU * (d_flip / TAU).round();
            }
        }
        self.prev_bar = t.bar_n;
        self.prev_mv = t.mv;
        self.prev_mv_spin = t.mv_spin;
        self.prev_mv_flip = t.mv_flip;
        self.spin.step(t.spin, omega_p, 0.84, dt);
        self.flip.step(t.flip, omega_p, 0.84, dt);
        self.hop.step(t.hop, omega_hop, 0.95, dt);
        if self.hop.x < 0.0 {
            // Ground contact: keep the foot on the paper, push the landing speed into squash.
            let impact = (-self.hop.v).max(0.0);
            self.hop.x = 0.0;
            self.hop.v = 0.0;
            self.squash.v -= (impact * 0.35).min(0.6);
        }
        self.wire_sway.step(self.sway.x, omega_w, 0.45, dt);
        self.wire_bow.step(self.bow.x, omega_w, 0.45, dt);
        // Brows lag the vertical velocity (secondary motion), smoothed so touchdown is not a step.
        let brow_goal = (-self.hop.v * 0.014).clamp(-0.025, 0.025);
        self.brow_lag = rv_approach(self.brow_lag, brow_goal, dt, 0.03);
    }

    fn pose(&self) -> Pose {
        Pose {
            squash: self.squash.x,
            sway: self.sway.x,
            bow: self.bow.x,
            twist: self.twist.x,
            flip: self.flip.x,
            spin: self.spin.x,
            hop: self.hop.x,
            sway_flex: (self.wire_sway.x - self.sway.x).clamp(-0.45, 0.45),
            bow_flex: (self.wire_bow.x - self.bow.x).clamp(-0.45, 0.45),
            ..Pose::default()
        }
    }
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
    hit_t: [f32; 8],
    hit_n: u32,
    hit_last: f32,
    last_song: f32,
    last_time: f32,
    last_song_seed: u32,
    was_paused: bool,
    /// Song position when the pause began (or the last paused snap): slow drags accumulate against it.
    pause_anchor: f32,
    dynm: [GroupDyn; GROUPS],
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
            hit_t: [0.0; 8],
            hit_n: 0,
            hit_last: -1000.0,
            last_song: 0.0,
            last_time: 0.0,
            last_song_seed: 0,
            was_paused: false,
            pause_anchor: 0.0,
            dynm: [GroupDyn::default(); GROUPS],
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

/// C¹ soft limiter for a swing that must stay inside `room`: identity up to the knee,
/// then a tanh roll-off that approaches `0.995 * room` and never reaches the cell edge.
fn soft_knee(reach: f32, room: f32) -> f32 {
    let knee = 0.88 * room;
    let cap = 0.995 * room;
    if reach <= knee {
        reach
    } else {
        knee + (cap - knee) * ((reach - knee) / (cap - knee)).tanh()
    }
}

/// Symmetric C¹ soft cap: identity up to `knee`, then a tanh roll-off that stays below `cap`.
fn soft_cap_sym(x: f32, knee: f32, cap: f32) -> f32 {
    let a = x.abs();
    if a <= knee {
        x
    } else {
        x.signum() * (knee + (cap - knee) * ((a - knee) / (cap - knee)).tanh())
    }
}

/// C² raised-cosine bump: 0 outside `(a, b)`, 1 at the middle.
#[inline]
fn bell(u: f32, a: f32, b: f32) -> f32 {
    let t = (u - a) / (b - a);
    if t > 0.0 && t < 1.0 {
        0.5 - 0.5 * (TAU * t).cos()
    } else {
        0.0
    }
}

/// C² asymmetric bump: quintic rise `a..peak`, quintic fall `peak..b`.
#[inline]
fn asym_bell(u: f32, a: f32, peak: f32, b: f32) -> f32 {
    if u <= a || u >= b {
        0.0
    } else if u < peak {
        ease((u - a) / (peak - a))
    } else {
        1.0 - ease((u - peak) / (b - peak))
    }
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
        // Keep extreme dance strength from folding the wire back on itself.
        let squash = pose.squash.clamp(-0.42, 0.42);
        let mut q = v3(
            p.0 * (1.0 - 0.5 * squash),
            p.1 * (1.0 + squash),
            p.2 * (1.0 - 0.5 * squash),
        );
        // E-class visual feel tuning: the top-of-wire cantilever gets 20% of the angle, so the
        // fast body spring carries the beat and the wire only adds a short whip.
        // Euler-Bernoulli cantilever, first bending mode: deflection ~ y^2, so the foot (y = 0)
        // stays planted while the top lags.
        // The bend angle saturates below 90 degrees, so the wire can never fold through the
        // paper and the footprint grows monotonically with the swing.
        let k_sway = soft_cap_sym(pose.sway + 0.20 * pose.sway_flex * q.1, 1.15, 1.40);
        let a_sway = soft_cap_sym(k_sway * q.1, 0.95, 1.20);
        let rxy = rv_rotate(v2(q.0, q.1), -a_sway);
        q = v3(rxy.0, rxy.1, q.2);
        let k_bow = soft_cap_sym(pose.bow + 0.20 * pose.bow_flex * q.1, 1.15, 1.40);
        let a_bow = soft_cap_sym(k_bow * q.1, 0.95, 1.20);
        let ryz = rv_rotate(v2(q.1, q.2), -a_bow);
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
        let since_turn = inp(ctx, IN_CLOCK) - self.face_beat;
        let turn_len = (prm(ctx, PM_TURN_BEATS).max(0.25) * 0.55).max(0.25);
        let turning = since_turn >= -0.05 && since_turn < turn_len + 0.20;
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
        if turning {
            // Never stack a big move on a facing turn.
            mv = 0;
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

    /// Suppresses the groove while a move is active; ends at the move's own landing.
    fn move_envelope(u: f32, end_u: f32) -> f32 {
        ease(u / 0.07) * (1.0 - ease((u - (end_u - 0.12)) / 0.12))
    }

    /// Onset response of one free-segment hit: C² rise, C¹ rounded-top exponential decay.
    fn dip_at(age: f32) -> f32 {
        if age < 0.06 {
            ease(age / 0.06)
        } else {
            // E-class visual feel tuning: C1 rounded-top exponential decay (zero slope at a = 0,
            // then close to exp(-6a)), smoothly gated to zero at the tail.
            let a = age - 0.06;
            let decay = (-7.5 * a * a / (a + 0.022)).exp();
            decay * (1.0 - smoothstep(0.70, 0.94, a))
        }
    }

    /// Periodic C¹ on-beat pulse: quick rise before the beat, C¹ rounded-top exponential decay after.
    fn dip_on_beat(b: f32) -> f32 {
        let p = fract(b + 0.12);
        if p < 0.12 {
            ease(p / 0.12)
        } else {
            let a = p - 0.12;
            let decay = (-7.5 * a * a / (a + 0.022)).exp();
            decay * (1.0 - smoothstep(0.68, 0.88, a))
        }
    }

    fn weight_target(ctx: &UpdateContext, late: f32) -> f32 {
        let clock = inp(ctx, IN_CLOCK);
        ctx.music.action_weights()[usize::from(late > fract(clock))]
    }

    fn groove_at(&self, ctx: &UpdateContext, late: f32, w_dip: f32, w_sway: f32) -> V3 {
        let clock = inp(ctx, IN_CLOCK);
        let b = clock - late;
        let on_beat = v3(
            Self::dip_on_beat(b) * w_dip,
            (PI * fract(b)).sin().max(0.0).powf(1.35) * w_dip,
            (PI * b).cos() * w_sway,
        );
        let locked = inp(ctx, IN_LOCKED);
        if locked >= 1.0 {
            return on_beat;
        }
        let bl = Self::beat_len(ctx);
        let t = ctx.frame.time - late * bl;
        // Every recent hit contributes and the contributions blend smoothly, so a new hit
        // never replaces the old one in a single frame.
        let mut dip_rest = 1.0;
        let mut lift_rest = 1.0;
        let mut swing = 0.0;
        // Newest hit cross-fades over older ones, so alternating signs never cancel.
        let mut w_rem = 1.0;
        let count = self.hit_n.min(8);
        for m in 0..count {
            let slot = (self.hit_n.wrapping_add(7).wrapping_sub(m) % 8) as usize;
            let ht = self.hit_t[slot];
            if ht > t {
                continue;
            }
            let age = (t - ht) / bl;
            if age >= 4.0 {
                break;
            }
            if age < 1.1 {
                dip_rest *= 1.0 - Self::dip_at(age);
                lift_rest *= 1.0 - bell(age, 0.06, 1.04);
            }
            if w_rem > 1e-4 {
                let from_side = if self.hit_n.wrapping_sub(m + 1) % 2 == 1 {
                    -1.0
                } else {
                    1.0
                };
                let s = from_side
                    * (PI * (age * 2.0).clamp(0.0, 1.0)).cos()
                    * (1.0 - smoothstep(2.0, 4.0, age));
                let alpha = smoothstep(0.0, 0.12, age);
                swing += w_rem * alpha * s;
                w_rem *= 1.0 - alpha;
            }
        }
        let on_hits = v3(1.0 - dip_rest, 1.0 - lift_rest, swing);
        on_hits * (1.0 - locked) + on_beat * locked
    }

    fn pose_at(&self, ctx: &UpdateContext, g: usize, late: f32, scale: f32) -> Pose {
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
        let dynm = &self.dynm[g];
        p.bar_n = n;
        p.mv = mv;

        let groove = self.groove_at(ctx, late, dynm.weight_dip, dynm.weight_sway);
        let end_u = match mv {
            1 => 0.64,
            2 => (0.09 + (1.10 / meter).clamp(0.22, 0.34) + 0.20).min(0.90),
            3 => 0.62,
            4 => 0.66,
            5 => 0.78,
            6 => 0.72,
            _ => 1.0,
        };
        let own = Self::move_envelope(u, end_u) * if mv > 0 { 1.0 } else { 0.0 };
        p.squash = (-0.16 * amp * groove.0 + 0.04 * amp * groove.1) * (1.0 - 0.7 * own);
        p.sway = 0.28 * amp * groove.2 * (1.0 - own);
        p.bow = 0.1 * amp * groove.0 * (1.0 - 0.7 * own);
        // Quarter-cycle twist coupled to the sway turns the 2D metronome into a 3D rock.
        let lk = inp(ctx, IN_LOCKED).clamp(0.0, 1.0);
        let couple = lk * (PI * b).sin() * dynm.weight_sway + (1.0 - lk) * groove.1 * groove.2;
        p.twist = 0.10 * amp * couple * (1.0 - own);
        p.groove_dip = groove.0;

        if self.dizzy(n) {
            let t = (ctx.frame.song - late * Self::beat_len(ctx)) * 4.4;
            let fade = smoothstep(0.0, 0.1, u) * (1.0 - smoothstep(0.85, 1.0, u));
            p.squash = mix(
                p.squash,
                -0.06 * (0.5 + 0.5 * (t * 1.3).sin()) * audible,
                fade,
            );
            // Circular wobble plus a slower incommensurate stagger.
            let sway = 0.34 * t.sin() + 0.08 * (t * 1.73 + 0.6).sin();
            let bow = 0.28 * t.cos() + 0.07 * (t * 0.61).sin();
            p.sway = mix(p.sway, sway * audible, fade);
            p.bow = mix(p.bow, bow * audible, fade);
            // Shake the head clear at the end (Disney follow-through).
            // (about 4.5 Hz at 120 bpm: well inside the 18 Hz spring pass band)
            p.twist += 0.45
                * audible
                * scale
                * bell(u, 0.76, 0.94)
                * (TAU * 2.0 * ((u - 0.76) / 0.18)).sin();
        }

        let side = self.side_of(n);
        // E-class visual feel tuning: turns take 55% of the configured beats (min 0.25 beat).
        let turn_len = (prm(ctx, PM_TURN_BEATS).max(0.25) * 0.55).max(0.25);
        let turn = ((b - self.face_beat) / turn_len).clamp(0.0, 1.0);
        p.spin = mix(self.face_from, self.face_to, Self::turn_curve(turn));
        // Small hop with anticipation and cushion on landing.
        let hop_x = ((turn - 0.05) / 0.72).clamp(0.0, 1.0);
        let hop_s = (PI * hop_x).sin();
        p.hop += 0.12 * amp * hop_s * hop_s;
        p.squash += -0.05 * amp * (bell(turn, 0.0, 0.16) + bell(turn, 0.76, 1.0));

        match mv {
            1 => {
                // Bow: quick lean back, one brisk arc with a breath at the bottom, head up.
                let breath = bell(u, 0.16, 0.44) * (TAU * 1.5 * (u - 0.16) / 0.28).sin();
                p.bow += mamp
                    * (-0.08 * bell(u, 0.0, 0.07)
                        + 0.9 * asym_bell(u, 0.04, 0.20, 0.54)
                        + 0.05 * breath
                        - 0.09 * bell(u, 0.46, 0.64));
                p.squash += -0.08 * mamp * bell(u, 0.04, 0.56) + 0.03 * mamp * bell(u, 0.0, 0.07);
                p.sway +=
                    0.10 * mamp * side * bell(u, 0.04, 0.56) * (TAU * (u - 0.04) / 0.52).sin();
            }
            2 => {
                let u0 = 0.09;
                let air = (1.10 / meter).clamp(0.22, 0.34);
                let x = ((u - u0) / air).clamp(0.0, 1.0);
                let ul = u0 + air;
                let crouch = bell(u, 0.0, u0 + 0.02);
                let land = asym_bell(u, ul - 0.01, ul + 0.035, (ul + 0.13).min(0.95));
                let stretch = bell(x, 0.0, 0.42) + bell(x, 0.62, 1.0);
                p.hop += 0.45 * mamp * 4.0 * x * (1.0 - x);
                p.squash += -0.16 * mamp * crouch - 0.2 * mamp * land + 0.14 * mamp * stretch
                    - 0.04 * mamp * bell(x, 0.38, 0.66)
                    + 0.06 * mamp * bell(u, ul + 0.09, (ul + 0.20).min(0.98));
                p.bow += 0.12 * mamp * crouch;
                p.sway += 0.10 * mamp * side * bell(x, 0.0, 1.0);
                p.twist += 0.25 * mamp * side * bell(x, 0.0, 1.0);
            }
            3 => {
                // 360 spin: counter-wind, hopping rotation, soft overshoot back onto the line.
                let r = ((u - 0.05) / 0.40).clamp(0.0, 1.0);
                let wind = bell(u, 0.0, 0.07);
                p.mv_spin = side
                    * (TAU * smoothstep(0.0, 1.0, r) + 0.14 * bell(u, 0.42, 0.60) - 0.14 * wind);
                p.spin += p.mv_spin;
                p.twist += mamp * side * (-0.25 * wind + 0.30 * bell(u, 0.05, 0.56));
                p.squash += -0.10 * mamp * wind - 0.12 * mamp * asym_bell(u, 0.44, 0.49, 0.60);
                let hs = (PI * r).sin();
                p.hop += 0.15 * mamp * hs * hs;
                p.bow += 0.10 * mamp * bell(u, 0.05, 0.56);
            }
            4 => {
                // Big sway: quick counter-lean, full asymmetric arc with a live top,
                // reverse follow-through that hands over to the next beat.
                let arc = asym_bell(u, 0.04, 0.20, 0.56);
                let breath = bell(u, 0.16, 0.46) * (TAU * 1.5 * (u - 0.16) / 0.30).sin();
                p.sway += mamp
                    * side
                    * (-0.12 * bell(u, 0.0, 0.07) + arc + 0.06 * breath
                        - 0.12 * bell(u, 0.48, 0.66));
                p.twist += 0.35 * mamp * side * arc;
                p.squash += -0.10 * mamp * bell(u, 0.04, 0.58);
                p.bow += 0.08 * mamp * bell(u, 0.04, 0.58);
            }
            5 => {
                // Shimmy: whole cycles per bar so it closes on the beat.
                let cycles = meter.round().clamp(2.0, 6.0);
                let env = asym_bell(u, 0.0, 0.12, 0.78);
                let ph = TAU * cycles * u;
                p.twist += 1.6 * mamp * ph.sin() * env;
                p.sway += 0.14 * mamp * ph.cos() * env;
                p.squash += 0.06 * mamp * (2.0 * ph).sin() * env;
                p.bow += 0.06 * mamp * env;
            }
            6 => {
                // Backflip: shrink with volume and fade, but always finish the full turn.
                let amp_f = mamp.min(1.5);
                let crouch = bell(u, 0.0, 0.10);
                let x = ((u - 0.09) / 0.39).clamp(0.0, 1.0);
                let land = asym_bell(u, 0.48, 0.53, 0.64);
                let stretch = bell(x, 0.0, 0.3) + bell(x, 0.75, 1.0);
                p.squash += amp_f
                    * (-0.25 * crouch - 0.2 * land + 0.1 * stretch + 0.06 * bell(u, 0.60, 0.72));
                p.bow += 0.25 * amp_f * bell(x, 0.15, 0.85) + 0.14 * amp_f * (crouch + land);
                p.hop += (0.38 * audible + 0.58 * mamp) * 4.0 * x * (1.0 - x);
                p.flip = TAU * smoothstep(0.0, 1.0, x).powf(0.80);
                p.mv_flip = p.flip;
            }
            _ => {}
        }
        p
    }

    /// Facing turn: C¹ fast start with a light overshoot settle.
    fn turn_curve(t: f32) -> f32 {
        // E-class visual feel tuning: zero-velocity fast start (no reverse wind-up), light
        // overshoot that settles back.
        let t = t.clamp(0.0, 1.0);
        let base = if t > 0.0 {
            smoothstep(0.0, 1.0, t.powf(0.65))
        } else {
            0.0
        };
        base + 0.10 * bell(t, 0.55, 1.0)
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
        let turn_len = (prm(ctx, PM_TURN_BEATS).max(0.25) * 0.55).max(0.25);
        let turn = (b - self.face_beat) / turn_len;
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

    fn write_group(
        &mut self,
        ctx: &UpdateContext,
        g: usize,
        pose: Pose,
        late: f32,
        groove_dip: f32,
    ) {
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

        let lift =
            0.05 * self.brow + 0.015 * groove_dip * inp(ctx, IN_AUDIBLE) + self.dynm[g].brow_lag;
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
    }

    /// Horizontal half-extent of the posed dancer, eyes included.
    fn reach_of(pose: &Pose) -> f32 {
        let mut lo = V3::splat(1e9);
        let mut hi = V3::splat(-1e9);
        for &path_pt in PATH.iter() {
            let q = Self::posed(v3(path_pt.0, path_pt.1, 0.0), *pose);
            lo = lo.min(q - V3::splat(WIRE_R));
            hi = hi.max(q + V3::splat(WIRE_R));
        }
        for s in [-1.0, 1.0] {
            let eye = Self::posed(v3(0.08 * s, 0.7, -0.06), *pose);
            lo = lo.min(eye - V3::splat(EYE_R));
            hi = hi.max(eye + V3::splat(EYE_R));
        }
        (-lo.0).max(hi.0).max((-lo.2).max(hi.2))
    }

    /// Soft-knee the horizontal swing of a target pose (before the springs).
    fn knee_target(target: &mut Pose, room: f32) {
        let reach = Self::reach_of(target);
        if reach > 0.88 * room {
            Self::scale_swing(target, soft_knee(reach, room) / reach);
        }
    }

    /// Spring overshoot safety: pure geometric fit (no 0.97 step, no extra spring step).
    /// Bow near 90 degrees makes reach sub-linear in the swing, so bisect the factor.
    fn fit_drawn(pose: &mut Pose, room: f32) {
        if Self::reach_of(pose) <= room {
            return;
        }
        let full = *pose;
        let (mut lo, mut hi) = (0.0f32, 1.0f32);
        for _ in 0..8 {
            let mid = 0.5 * (lo + hi);
            let mut trial = full;
            Self::scale_swing(&mut trial, mid);
            if Self::reach_of(&trial) <= room {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        Self::scale_swing(pose, lo);
    }

    fn scale_swing(pose: &mut Pose, f: f32) {
        pose.sway *= f;
        pose.bow *= f;
        pose.twist *= f;
        pose.sway_flex *= f;
        pose.bow_flex *= f;
    }

    fn pose_group(&mut self, ctx: &UpdateContext, g: usize, dt: f32, snap: bool) {
        let late = if g == 0 { 0.0 } else { g as f32 * 0.125 };
        let scale = if g == 0 { 1.0 } else { prm(ctx, PM_CHORUS) };
        let room = 0.5 * CELL - 0.02;

        // Beat-strength weights follow the chart smoothly instead of switching on the beat.
        let wt = Self::weight_target(ctx, late);
        let bl = Self::beat_len(ctx);
        let d = &mut self.dynm[g];
        if snap || !d.init {
            d.weight_dip = wt;
            d.weight_sway = wt;
        } else {
            d.weight_dip = rv_approach(d.weight_dip, wt, dt, 0.03 * bl);
            d.weight_sway = rv_approach(d.weight_sway, wt, dt, 0.06 * bl);
        }

        let mut target = self.pose_at(ctx, g, late, scale);
        if g != 0 {
            // C1 soft knee on the horizontal swing, applied before the springs.
            Self::knee_target(&mut target, room);
        }

        let tempo_scale = (inp(ctx, IN_TEMPO).max(40.0) / 120.0)
            .sqrt()
            .clamp(0.95, 1.35);
        let mut d = self.dynm[g];
        if snap || !d.init {
            d.snap(&target);
        } else {
            d.step(&target, dt, tempo_scale);
        }
        let mut pose = d.pose();
        if g != 0 {
            // Soft knee again on the drawn pose (spring overshoot), then the hard safety fit.
            Self::knee_target(&mut pose, room);
            Self::fit_drawn(&mut pose, room);
        }
        self.dynm[g] = d;
        self.write_group(ctx, g, pose, late, target.groove_dip);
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

        let frame_dt = if ctx.frame.dt.is_finite() {
            ctx.frame.dt.clamp(0.0, 5.0)
        } else {
            0.0
        };
        // First frame, scrubbing or a track change: drop transient caches and snap the springs.
        // Judged on the audio timeline only: a wall-clock stall (paused, app in background)
        // keeps the move in progress.
        let song_dt = ctx.frame.song - self.last_song;
        let wall_dt = t - self.last_time;
        let song_switched = ctx.frame.song_seed != 0
            && self.last_song_seed != 0
            && ctx.frame.song_seed != self.last_song_seed;
        // 50 ms: above a one-frame pause race (8-16 ms), still catches a real paused drag.
        let paused_seek = self.was_paused
            && ctx.music.playing == 0
            && (ctx.frame.song - self.pause_anchor).abs() > 0.05;
        let forward_seek = song_dt > wall_dt.max(0.0) + 1.5;
        let jump = ctx.frame.first
            || song_switched
            || paused_seek
            || song_dt < -1.0
            || forward_seek
            || wall_dt < -1e-4;

        if ctx.frame.first {
            self.level = 0.5;
            self.choose_view(ctx, ctx.shot.index, ctx.shot.seed, 1.0);
            self.cuts = ctx.shot.cuts;
            self.glide = 1.0;
        }
        // Read before the jump rewrites `gate_last`: did the real bar line change?
        let crossed_bar = now_bar.floor() != self.gate_last;
        if jump {
            self.rec_bar = [-1.0; 4];
            self.move_bar = -1000.0;
            self.move_gap = 1.0;
            self.gate_last = now_bar.floor() - 1.0;
            self.hit_n = 0;
            self.hit_last = -1000.0;
            self.face_from = self.face_to;
            self.face_beat = clock - 1000.0;
            self.mood_beat = clock;
            self.mood_prev = self.mood;
            for f in &mut self.faces {
                f.1 = t - HOLD - 1.0;
            }
        }

        let bar_len = meter * Self::beat_len(ctx);

        self.level = inp(ctx, IN_LEVEL) * prm(ctx, PM_DANCE);
        self.amp = Self::strength(ctx) * inp(ctx, IN_AUDIBLE);

        // A chart can change meter or lose the pulse without crossing a bar line.
        let changed = now_bar.floor() != self.gate_last;
        let downbeat = if ctx.chart.is_some() {
            ctx.music.bars > 0
        } else {
            ctx.frame.first || crossed_bar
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
        let cur_mv = self.move_of(now_bar.floor());
        let busy = cur_mv > 0 || self.dizzy(now_bar.floor());
        let off = (self.pol.0 - self.face_to)
            .sin()
            .atan2((self.pol.0 - self.face_to).cos());
        let settled = clock - self.face_beat > prm(ctx, PM_TURN_BEATS) + 1.5;
        if off.abs() > TURN
            && settled
            && downbeat
            && !busy
            && !ctx.frame.first
            && ctx.music.playing != 0
        {
            self.face_from = self.face_to;
            self.face_to += off
                + if self.view > 4.5 && self.view < 5.5 {
                    0.6 * self.side
                } else {
                    0.0
                };
            self.face_beat = clock;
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

        // Paused: springs and the camera freeze (a snap on `jump` still applies).
        let spring_dt = if ctx.music.playing == 0 {
            0.0
        } else {
            frame_dt
        };
        for g in 0..GROUPS {
            self.pose_group(ctx, g, spring_dt, jump);
        }
        // The camera follows the lead dancer's actual (sprung) height.
        let lead_hop = self.dynm[0].hop.x;
        if ctx.music.playing != 0 {
            self.lift += (lead_hop - self.lift) * (1.0 - (-dt / 0.15).exp());
        }
        self.aim = self.aim_base + v3(0.0, 0.6 * self.lift, 0.0);
        if jump {
            // A seek must not leave the camera easing down from a stale jump height.
            self.lift = lead_hop;
            self.aim = self.aim_base + v3(0.0, 0.6 * self.lift, 0.0);
        }
        self.last_song = ctx.frame.song;
        self.last_time = t;
        if ctx.frame.song_seed != 0 {
            self.last_song_seed = ctx.frame.song_seed;
        }
        if ctx.music.playing == 0 && (!self.was_paused || jump) {
            self.pause_anchor = ctx.frame.song;
        }
        self.was_paused = ctx.music.playing == 0;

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

    // ---------------------------------------------------------------------------------------
    // Directed tests that drive `PaperclipState` directly (inputs, clock and chart weights are
    // set by hand so each case isolates one behaviour).
    // ---------------------------------------------------------------------------------------
    use super::{
        GROUPS, GroupDyn, HOLD, IN_AUDIBLE, IN_CLOCK, IN_HIT, IN_LEVEL, IN_LOCKED, IN_METER,
        IN_MOVES, IN_TEMPO, PATH, PM_CHORUS, PM_DANCE, PM_TURN_BEATS, POINTS, PaperclipState, Pose,
        Spring1D, TAU, WIRE, WIRE_R, bell, soft_knee,
    };
    use crate::scene::inputs::MusicValues;
    use crate::scene::rv::{FrameInfo, LookInfo, ShotInfo, UpdateContext, v2, v4};

    /// Brow capsule radius, as in `paperclip_view.frag`.
    const BROW_R: f32 = 0.012;
    const DT60: f32 = 1.0 / 60.0;
    const DEFAULT_PARAMS: [f32; 16] = [
        1.0, 1.0, 0.7, 0.06, 2.0, 0.3, 2.0, 0.6, 0.0, 0.65, 0.3, 0.0, 16.0, 2.0, 16.0, 1.0,
    ];

    struct H {
        st: PaperclipState,
        inputs: [f32; 15],
        params: [f32; 30],
        music: MusicValues,
        post: Vec<f32>,
        shot: ShotInfo,
        frames: u32,
        song_seed: u32,
    }

    #[allow(clippy::too_many_arguments)]
    fn mk_ctx<'a>(
        inputs: &'a [f32],
        params: &'a [f32],
        music: &'a MusicValues,
        post: &'a mut [f32],
        shot: ShotInfo,
        time: f32,
        song: f32,
        dt: f32,
        first: bool,
    ) -> UpdateContext<'a> {
        UpdateContext {
            frame: FrameInfo {
                time,
                dt,
                index: 0,
                first,
                resolution: v2(1280.0, 720.0),
                aspect: 16.0 / 9.0,
                seed: 1,
                accent: v4(0.0, 0.0, 0.0, 0.0),
                covers: 0,
                quality: 1.0,
                tier: DeviceTier::T3,
                song,
                song_seed: 42,
            },
            music,
            inputs,
            params,
            shot,
            look: LookInfo::default(),
            spectrum: &[],
            waveform: &[],
            post,
            chart: None,
            surface: None,
            cover_bytes: None,
        }
    }

    impl H {
        fn new() -> Self {
            let mut params = [0.0; 30];
            params[..16].copy_from_slice(&DEFAULT_PARAMS);
            let mut inputs = [0.0; 15];
            // Normal playback, like `Scene::step` passing `song: (t, true)`.
            let music = MusicValues {
                playing: 1,
                ..MusicValues::default()
            };
            inputs[IN_TEMPO] = 120.0;
            inputs[IN_METER] = 4.0;
            inputs[IN_LOCKED] = 1.0;
            inputs[IN_AUDIBLE] = 1.0;
            inputs[6] = 0.5;
            inputs[IN_LEVEL] = 0.5;
            Self {
                st: PaperclipState::default(),
                inputs,
                params,
                music,
                post: vec![0.0; 4],
                shot: ShotInfo::default(),
                frames: 0,
                song_seed: 42,
            }
        }

        fn set_clock(&mut self, song: f32) {
            let clock = song * self.inputs[IN_TEMPO] / 60.0;
            self.inputs[IN_CLOCK] = clock;
            self.music.clock = clock;
            self.music.meter = self.inputs[IN_METER];
            self.music.tempo = self.inputs[IN_TEMPO];
        }

        fn step(&mut self, time: f32, song: f32, dt: f32) -> Vec<f32> {
            self.set_clock(song);
            let first = self.frames == 0;
            self.frames += 1;
            let mut ctx = mk_ctx(
                &self.inputs,
                &self.params,
                &self.music,
                &mut self.post,
                self.shot,
                time,
                song,
                dt,
                first,
            );
            ctx.frame.song_seed = self.song_seed;
            self.st.update(&mut ctx)
        }

        /// Run the per-dancer pipeline only (no director logic).
        fn group(&mut self, g: usize, song: f32, dt: f32, snap: bool) {
            self.set_clock(song);
            let ctx = mk_ctx(
                &self.inputs,
                &self.params,
                &self.music,
                &mut self.post,
                self.shot,
                song,
                song,
                dt,
                false,
            );
            self.st.pose_group(&ctx, g, dt, snap);
        }

        /// The choreographed target pose for dancer `g` at this song time.
        fn target(&mut self, g: usize, song: f32) -> Pose {
            self.set_clock(song);
            let ctx = mk_ctx(
                &self.inputs,
                &self.params,
                &self.music,
                &mut self.post,
                self.shot,
                song,
                song,
                DT60,
                false,
            );
            let late = if g == 0 { 0.0 } else { g as f32 * 0.125 };
            let scale = if g == 0 { 1.0 } else { self.params[PM_CHORUS] };
            self.st.pose_at(&ctx, g, late, scale)
        }

        fn set_move(&mut self, n: f32, mv: u32, side: f32, dizzy: bool) {
            // Record the real strength the director would have used for this setup.
            let strength = {
                let ctx = mk_ctx(
                    &self.inputs,
                    &self.params,
                    &self.music,
                    &mut self.post,
                    self.shot,
                    0.0,
                    0.0,
                    DT60,
                    false,
                );
                PaperclipState::strength(&ctx)
            };
            let slot = (n.max(0.0) as usize) % 4;
            self.st.rec_bar[slot] = n;
            self.st.rec_move[slot] = mv as f32;
            self.st.rec_side[slot] = side;
            self.st.rec_dizzy[slot] = if dizzy { 1.0 } else { 0.0 };
            self.st.rec_amp[slot] = strength;
        }

        fn full_weights(&mut self) {
            for d in self.st.dynm.iter_mut() {
                d.weight_dip = 1.0;
                d.weight_sway = 1.0;
            }
        }
    }

    fn wrap(d: f32) -> f32 {
        d - TAU * (d / TAU).round()
    }

    fn pts_of(st: &PaperclipState) -> Vec<(f32, f32, f32)> {
        let mut v = Vec::new();
        for g in 0..GROUPS {
            for i in 0..WIRE + 4 {
                let p = st.pts[g * POINTS + i];
                v.push((p.0, p.1, p.2));
            }
        }
        v
    }

    fn max_disp(a: &[(f32, f32, f32)], b: &[(f32, f32, f32)]) -> f32 {
        a.iter()
            .zip(b)
            .map(|(p, q)| ((p.0 - q.0).powi(2) + (p.1 - q.1).powi(2) + (p.2 - q.2).powi(2)).sqrt())
            .fold(0.0, f32::max)
    }

    fn reach_from_pts(st: &PaperclipState, g: usize) -> f32 {
        let mut r = 0.0f32;
        for i in 0..WIRE + 2 {
            let p = st.pts[g * POINTS + i];
            let rad = if i < WIRE { WIRE_R } else { super::EYE_R };
            r = r.max(p.0.abs() + rad).max(p.2.abs() + rad);
        }
        r
    }

    #[test]
    fn paperclip_spring_matches_numeric_integration_and_is_stable() {
        for (omega, zeta) in [(TAU * 5.5, 0.88), (TAU * 5.5, 0.92), (TAU * 6.5, 1.0)] {
            let mut exact = Spring1D { x: 1.0, v: -2.0 };
            let (mut x, mut v) = (1.0f64, -2.0f64);
            // RK4 at 20 microsecond steps as reference.
            let h = 2e-5f64;
            let w = omega as f64;
            let z = zeta as f64;
            let acc = |x: f64, v: f64| -w * w * (x - 0.3) - 2.0 * z * w * v;
            let mut worst = 0.0f64;
            let mut worst_v = 0.0f64;
            for k in 1..=50_000 {
                let k1 = (v, acc(x, v));
                let k2 = (
                    v + 0.5 * h * k1.1,
                    acc(x + 0.5 * h * k1.0, v + 0.5 * h * k1.1),
                );
                let k3 = (
                    v + 0.5 * h * k2.1,
                    acc(x + 0.5 * h * k2.0, v + 0.5 * h * k2.1),
                );
                let k4 = (v + h * k3.1, acc(x + h * k3.0, v + h * k3.1));
                x += h / 6.0 * (k1.0 + 2.0 * k2.0 + 2.0 * k3.0 + k4.0);
                v += h / 6.0 * (k1.1 + 2.0 * k2.1 + 2.0 * k3.1 + k4.1);
                if k % 8334 == 0 {
                    // Jump to the reference time in one exact step from the start state.
                    let mut s = Spring1D { x: 1.0, v: -2.0 };
                    s.step(0.3, omega, zeta, k as f32 * h as f32);
                    worst = worst.max((s.x as f64 - x).abs());
                    worst_v = worst_v.max((s.v as f64 - v).abs());
                }
            }
            exact.step(0.3, omega, zeta, 1.0);
            eprintln!("spring zeta={zeta}: worst |exact - rk4| = {worst:.2e}, v {worst_v:.2e}");
            assert!(worst < 2e-4, "zeta {zeta}: {worst}");
            assert!(worst_v < 1e-3, "zeta {zeta}: velocity {worst_v}");
            assert!(
                (exact.v as f64 - v).abs() < 1e-3,
                "zeta {zeta}: final velocity {} vs {v}",
                exact.v
            );
            assert!((exact.x - 0.3).abs() < 1e-3 && exact.v.abs() < 1e-2);
        }
        // Slow frames of any size stay bounded; dt = 0 holds the state.
        let mut s = Spring1D { x: 5.0, v: 30.0 };
        for dt in [0.64, 1.5, 5.0, 1e-6] {
            s.step(1.0, TAU * 8.0, 0.88, dt);
            assert!(s.x.is_finite() && s.v.is_finite() && s.x.abs() < 10.0);
        }
        let before = (s.x, s.v);
        s.step(2.0, TAU * 8.0, 0.88, 0.0);
        assert_eq!(before, (s.x, s.v));
    }

    #[test]
    fn paperclip_weight_flip_on_beat_is_continuous() {
        // Strong/weak beats alternate on every whole beat: [1.0, 0.35] then [0.35, 1.0].
        let run = |hard: bool| {
            let mut h = H::new();
            h.params[PM_CHORUS] = 1.0;
            let mut prev = Vec::new();
            let (mut worst, mut worst_w, mut worst_t) = (0.0f32, 0.0f32, 0.0f32);
            let mut prev_t = Pose::default();
            for i in 0..720 {
                let t = i as f32 * DT60;
                let beat = (t * 2.0).floor() as i32;
                let w = if beat % 2 == 0 {
                    [1.0, 0.35]
                } else {
                    [0.35, 1.0]
                };
                h.music.weights = Some(w);
                if hard && i > 0 {
                    // Emulate the old behaviour: weights follow the chart without smoothing.
                    for (g, d) in h.st.dynm.iter_mut().enumerate() {
                        let late = if g == 0 { 0.0 } else { g as f32 * 0.125 };
                        let b = t * 2.0;
                        let target = w[usize::from(late > b - b.floor())];
                        d.weight_dip = target;
                        d.weight_sway = target;
                    }
                }
                let wd = h.st.dynm[0].weight_dip;
                h.step(t, t, DT60);
                let now = pts_of(&h.st);
                if i >= 30 {
                    worst = worst.max(max_disp(&prev, &now));
                    worst_w = worst_w.max((h.st.dynm[0].weight_dip - wd).abs());
                    // Choreographed target, before the bridge springs soften it.
                    let tp = h.target(0, t);
                    worst_t = worst_t
                        .max((tp.sway - prev_t.sway).abs())
                        .max((tp.squash - prev_t.squash).abs());
                    prev_t = tp;
                } else {
                    prev_t = h.target(0, t);
                }
                prev = now;
            }
            (worst, worst_w, worst_t)
        };
        let (smooth, smooth_w, smooth_t) = run(false);
        let (hard, _, hard_t) = run(true);
        eprintln!(
            "weight flip: max per-frame target step (sway|squash) smooth={smooth_t:.4} hard-step={hard_t:.4}; \
             drawn point displacement smooth={smooth:.5} hard={hard:.5}; max weight change/frame {smooth_w:.3}"
        );
        // Weight follows 2x faster (0.03 beat), so one 60 Hz frame moves up to ~0.44; a hard step is 1.0.
        assert!(smooth_w < 0.5, "weight moved {smooth_w} in one frame");
        assert!(smooth_t < 0.075, "smoothed target stepped {smooth_t}");
        assert!(smooth_t < 0.5 * hard_t, "no gain: {smooth_t} vs {hard_t}");
        assert!(
            smooth <= hard + 1e-4 && smooth < 0.07 && smooth < 0.75 * hard,
            "drawn {smooth} vs {hard}"
        );
    }

    #[test]
    fn paperclip_free_hits_blend_without_teleport() {
        let sway_run = |hit_frames: &[u32], rapid_beats: bool, frames: u32| {
            let mut h = H::new();
            h.inputs[IN_LOCKED] = 0.0;
            h.full_weights();
            let mut sways = Vec::new();
            for i in 0..frames {
                let t = i as f32 * DT60;
                h.inputs[IN_HIT] = if hit_frames.contains(&i) { 1.0 } else { 0.0 };
                h.music.beats = u32::from(rapid_beats && hit_frames.contains(&i));
                h.step(t, t, DT60);
                h.st.amp = 0.875;
                h.full_weights();
                sways.push(h.target(0, t).sway);
            }
            sways
        };
        let max_step = |v: &[f32]| {
            v.windows(2)
                .map(|w| (w[1] - w[0]).abs())
                .fold(0.0, f32::max)
        };
        // Rest longer than 3 beats (here 5.5 beats = 330 frames), then a hit.
        let a = sway_run(&[60, 390], false, 480);
        eprintln!(
            "after-rest: sway at hit frame {:.5}, max per-frame step {:.4}",
            a[390],
            max_step(&a)
        );
        assert!(
            a[390].abs() < 1e-4,
            "sway jumped to {} on the hit frame",
            a[390]
        );
        assert!(a[389].abs() < 0.02, "sway had not settled during the rest");
        assert!(max_step(&a) < 0.13);
        // Hits closer than half a beat (0.1 s = 0.2 beat).
        let hits: Vec<u32> = (0..6).map(|k| 60 + 6 * k).collect();
        let b = sway_run(&hits, true, 300);
        eprintln!("rapid hits: max per-frame sway step {:.4}", max_step(&b));
        assert!(max_step(&b) < 0.13, "rapid hits jumped {}", max_step(&b));
        let peak_b = b.iter().map(|x| x.abs()).fold(0.0f32, f32::max);
        eprintln!("rapid hits: peak |sway| {peak_b:.4}");
        assert!(peak_b > 0.2, "rapid hits produced no real sway: {peak_b}");
    }

    #[test]
    fn paperclip_dizzy_enter_and_exit_are_continuous() {
        let sweep = |dizzy: bool| {
            let mut h = H::new();
            h.full_weights();
            h.st.amp = 0.875;
            h.set_move(3.0, 0, 1.0, false);
            h.set_move(4.0, 0, 1.0, dizzy);
            h.set_move(5.0, 0, 1.0, false);
            let mut prev: Option<Pose> = None;
            let (mut sq, mut tw, mut sw, mut bw) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            // Bar 3.5 .. 5.5; the dizzy bar 4 starts at song 8.0 s and ends at 10.0 s.
            for i in 0..=(120 + 60 * 2) {
                let song = 7.0 + i as f32 * DT60;
                let p = h.target(0, song);
                let near_line = (song - 8.0).abs() < 2.5 * DT60 || (song - 10.0).abs() < 2.5 * DT60;
                if let (Some(q), true) = (prev, near_line) {
                    sq = sq.max((p.squash - q.squash).abs());
                    tw = tw.max((p.twist - q.twist).abs());
                    sw = sw.max((p.sway - q.sway).abs());
                    bw = bw.max((p.bow - q.bow).abs());
                }
                prev = Some(p);
            }
            (sq, tw, sw, bw)
        };
        let base = sweep(false);
        let dz = sweep(true);
        eprintln!(
            "dizzy bar lines: max per-frame (squash, twist, sway, bow) normal={base:?} dizzy={dz:?}"
        );
        assert!(
            dz.0 < base.0 + 0.01,
            "squash popped: {} vs {}",
            dz.0,
            base.0
        );
        // The old code replaced squash outright (a ~0.14 pop); wobble itself moves ~0.03/frame.
        assert!(dz.1 < 0.01 && dz.2 < 0.05 && dz.3 < 0.05);
    }

    fn move_window(mv: u32, pick: impl Fn(&Pose) -> f32) -> (f32, usize) {
        let mut h = H::new();
        h.st.amp = 0.0; // isolate the move from the groove
        h.set_move(4.0, mv, 1.0, false);
        let n = 240;
        let vals: Vec<f32> = (0..=n)
            .map(|k| {
                // Window over the active part of the (shortened) moves: u in [0.12, 0.52].
                let u = 0.12 + 0.40 * k as f32 / n as f32;
                // bar = clock / meter, clock = 2 * song
                let song = (4.0 + u) * 4.0 / 2.0;
                pick(&h.target(0, song))
            })
            .collect();
        let range = vals.iter().cloned().fold(f32::MIN, f32::max)
            - vals.iter().cloned().fold(f32::MAX, f32::min);
        let (mut run, mut longest) = (0usize, 0usize);
        for w in vals.windows(2) {
            if (w[1] - w[0]).abs() < 2e-4 {
                run += 1;
                longest = longest.max(run);
            } else {
                run = 0;
            }
        }
        (range, longest)
    }

    #[test]
    fn paperclip_bow_and_big_sway_have_no_dead_plateau() {
        let (r1, l1) = move_window(1, |p| p.bow);
        let (r4, l4) = move_window(4, |p| p.sway);
        eprintln!("mv1 bow range {r1:.3} longest flat run {l1}; mv4 sway range {r4:.3} run {l4}");
        assert!(
            r1 > 0.05 && l1 <= 12,
            "bow plateau: range {r1}, flat run {l1}"
        );
        assert!(
            r4 > 0.05 && l4 <= 12,
            "sway plateau: range {r4}, flat run {l4}"
        );
    }

    /// Drive the full pipeline over several bars while forcing the move of each bar.
    /// Returns per-frame (unwrapped spin, unwrapped flip, hop, squash).
    fn run_moves(
        mv_of_bar: impl Fn(i32) -> u32,
        audible: f32,
    ) -> (Vec<f32>, Vec<f32>, Vec<f32>, Vec<f32>) {
        let mut h = H::new();
        h.inputs[IN_AUDIBLE] = audible;
        h.st.amp = 0.0;
        let (mut spin, mut flip, mut hop, mut sq) = (vec![0.0], vec![0.0], vec![], vec![]);
        let mut prev: Option<(f32, f32)> = None;
        for i in 0..=290 {
            let song = 7.8 + i as f32 * DT60; // bar 3.9 .. 6.7
            let bar = song * 2.0 / 4.0;
            for k in 0..3 {
                let n = bar.floor() as i32 + k;
                h.set_move(n as f32, mv_of_bar(n), 1.0, false);
            }
            h.group(0, song, DT60, i == 0);
            let d: &GroupDyn = &h.st.dynm[0];
            if let Some((ps, pf)) = prev {
                spin.push(spin.last().unwrap() + wrap(d.spin.x - ps));
                flip.push(flip.last().unwrap() + wrap(d.flip.x - pf));
            }
            prev = Some((d.spin.x, d.flip.x));
            hop.push(d.hop.x);
            sq.push(d.squash.x);
        }
        (spin, flip, hop, sq)
    }

    fn drawdown(v: &[f32]) -> f32 {
        let (mut peak, mut worst) = (f32::MIN, 0.0f32);
        for &x in v {
            peak = peak.max(x);
            worst = worst.max(peak - x);
        }
        worst
    }

    #[test]
    fn paperclip_spin_and_flip_never_rewind_across_bars() {
        let (spin, _, hop, _) = run_moves(|n| if n == 4 { 3 } else { 0 }, 1.0);
        let end = *spin.last().unwrap();
        eprintln!(
            "mv3 spin: unwrapped total {end:.3} rad (TAU = {:.3}), min {:.3}, max drawdown {:.3}",
            TAU,
            spin.iter().cloned().fold(f32::MAX, f32::min),
            drawdown(&spin)
        );
        assert!((end - TAU).abs() < 0.2, "spin ended at {end}");
        assert!(spin.iter().all(|&x| x > -0.45 && x < TAU + 0.6));
        // Only the short counter-wind at the start may go backwards.
        assert!(
            drawdown(&spin) < 0.45,
            "spin rewound by {}",
            drawdown(&spin)
        );
        assert!(hop.iter().all(|&h| h >= 0.0));

        let (_, flip, hop, _) = run_moves(|n| if n == 4 { 6 } else { 0 }, 1.0);
        let end = *flip.last().unwrap();
        eprintln!(
            "mv6 flip: unwrapped total {end:.3}, min {:.3}, max drawdown {:.3}, max hop {:.3}",
            flip.iter().cloned().fold(f32::MAX, f32::min),
            drawdown(&flip),
            hop.iter().cloned().fold(0.0, f32::max)
        );
        assert!((end - TAU).abs() < 0.1, "flip ended at {end}");
        assert!(drawdown(&flip) < 0.1, "flip rewound by {}", drawdown(&flip));
        assert!(hop.iter().all(|&h| h >= 0.0), "dancer sank below the paper");
    }

    #[test]
    fn paperclip_backflip_with_silence_stays_flat_and_upright() {
        // Target pose over the whole bar with audible = 0.
        let mut h = H::new();
        h.inputs[IN_AUDIBLE] = 0.0;
        h.st.amp = 0.0;
        h.set_move(4.0, 6, 1.0, false);
        for k in 0..100 {
            let u = k as f32 / 100.0;
            let p = h.target(0, (4.0 + u) * 2.0);
            assert!(
                p.hop.abs() < 1e-6 && p.squash.abs() < 1e-6,
                "u={u}: {} {}",
                p.hop,
                p.squash
            );
            if u > 0.78 {
                assert!(
                    (p.flip - TAU).abs() < 1e-3,
                    "left inverted at u={u}: {}",
                    p.flip
                );
            }
        }
        let (_, flip, hop, sq) = run_moves(|n| if n == 4 { 6 } else { 0 }, 0.0);
        eprintln!(
            "audible=0 backflip: max hop {:.2e}, max |squash| {:.2e}, flip total {:.3}",
            hop.iter().cloned().fold(0.0, f32::max),
            sq.iter().map(|x| x.abs()).fold(0.0, f32::max),
            flip.last().unwrap()
        );
        assert!(hop.iter().all(|&x| (0.0..1e-4).contains(&x)));
        assert!(sq.iter().all(|x| x.abs() < 1e-4));
        assert!((flip.last().unwrap() - TAU).abs() < 0.1);
    }

    #[test]
    fn paperclip_all_moves_stay_on_or_above_the_paper() {
        // Worst case: dance 2, energy 1 (strength 2.5), chorus 1.5 (3.75 for the chorus).
        let mut worst = f32::MAX;
        for mv in 1..=6u32 {
            for meter in [2.0, 3.0, 4.0, 6.0] {
                let mut h = H::new();
                h.inputs[IN_METER] = meter;
                h.inputs[6] = 1.0;
                h.params[PM_DANCE] = 2.0;
                h.params[PM_CHORUS] = 1.5;
                h.st.amp = 2.5;
                let frames = (meter * 3.0 / 2.0 * 60.0) as i32;
                for i in 0..=frames {
                    let song = meter + i as f32 * DT60;
                    let bar = song * 2.0 / meter;
                    for g in 0..GROUPS {
                        for k in -1..=2 {
                            let n = bar.floor() as i32 + k;
                            h.set_move(n as f32, if n % 2 == 0 { mv } else { 0 }, 1.0, false);
                        }
                        h.group(g, song, DT60, i == 0);
                        assert!(h.st.dynm[g].hop.x >= 0.0);
                        let pts = &h.st.pts[g * POINTS..(g + 1) * POINTS];
                        for (j, p) in pts.iter().enumerate().take(WIRE) {
                            worst = worst.min(p.1 - WIRE_R);
                            assert!(
                                p.1 - WIRE_R >= -1e-4,
                                "mv {mv} m{meter} g{g}: wire {j} y={}",
                                p.1
                            );
                        }
                        for (j, p) in pts.iter().enumerate().skip(WIRE).take(2) {
                            worst = worst.min(p.1 - super::EYE_R);
                            assert!(
                                p.1 - super::EYE_R >= -1e-4,
                                "mv {mv} m{meter} g{g}: eye {j} y={}",
                                p.1
                            );
                        }
                        for p in pts.iter().skip(WIRE + 2).take(4) {
                            worst = worst.min(p.1 - BROW_R);
                            assert!(
                                p.1 - BROW_R >= -1e-4,
                                "mv {mv} m{meter} g{g}: brow y={}",
                                p.1
                            );
                        }
                    }
                }
            }
        }
        eprintln!(
            "lowest wire/eye/brow capsule bottom over all moves, meters and groups: {worst:.4}"
        );
    }

    #[test]
    fn paperclip_group_step_unwraps_only_on_bar_change() {
        let in_bar = |t_spin: f32| {
            let mut d = GroupDyn::default();
            d.snap(&Pose {
                bar_n: 4.0,
                mv: 3,
                ..Pose::default()
            });
            let target = Pose {
                bar_n: 4.0,
                mv: 3,
                spin: t_spin,
                mv_spin: t_spin,
                ..Pose::default()
            };
            let (mut prev, mut peak) = (0.0f32, 0.0f32);
            for _ in 0..40 {
                d.step(&target, DT60, 1.0);
                assert!(
                    d.spin.x >= prev - 0.05,
                    "spin reversed: {} -> {}",
                    prev,
                    d.spin.x
                );
                prev = d.spin.x;
                peak = peak.max(d.spin.x);
            }
            (peak, d.spin.x)
        };
        // One-frame advances of 4.59 rad (640 ms slow frame, mv3) and 3.96 rad (fast turn).
        for jump in [4.59f32, 3.96] {
            let (peak, end) = in_bar(jump);
            eprintln!("in-bar jump {jump}: peak {peak:.3}, end {end:.3}");
            assert!(peak < jump + 0.6 && (end - jump).abs() < 0.1);
        }
        // Bar line after a finished spin: spring shifted by exactly one turn.
        let mut d = GroupDyn::default();
        d.snap(&Pose {
            bar_n: 4.0,
            mv: 3,
            mv_spin: TAU,
            ..Pose::default()
        });
        d.spin.x = 6.0;
        d.step(
            &Pose {
                bar_n: 5.0,
                ..Pose::default()
            },
            DT60,
            1.0,
        );
        eprintln!("spin after bar line: {:.3}", d.spin.x);
        assert!(d.spin.x.abs() < 0.6);
        let mut d = GroupDyn::default();
        d.snap(&Pose {
            bar_n: 4.0,
            mv: 6,
            mv_flip: TAU,
            flip: TAU,
            ..Pose::default()
        });
        d.step(
            &Pose {
                bar_n: 5.0,
                ..Pose::default()
            },
            DT60,
            1.0,
        );
        eprintln!("flip after bar line: {:.3}", d.flip.x);
        assert!(d.flip.x.abs() < 0.6);
        // Same bar, target falls: no shift.
        let mut d = GroupDyn::default();
        d.snap(&Pose {
            bar_n: 4.0,
            mv: 6,
            mv_flip: TAU,
            flip: TAU,
            ..Pose::default()
        });
        d.step(
            &Pose {
                bar_n: 4.0,
                mv: 6,
                ..Pose::default()
            },
            DT60,
            1.0,
        );
        // A -TAU shift would land near 0; the 18 Hz spring alone only covers part of the way in one frame.
        assert!(d.flip.x > 1.5, "flip was shifted: {}", d.flip.x);
    }

    #[test]
    fn paperclip_slow_frames_never_rewind_spin_or_flip() {
        // Online path: frame.dt is clamped to 0.1 while time and song advance 0.64 s.
        for mv in [3u32, 6] {
            let mut h = H::new();
            h.st.amp = 0.0;
            let mut prev: Option<(f32, f32)> = None;
            let mut seen_cross = false;
            for i in 0..=18 {
                let song = 7.0 + i as f32 * 0.64;
                let bar = song * 2.0 / 4.0;
                for k in -1..=2 {
                    let n = bar.floor() as i32 + k;
                    h.set_move(n as f32, if n == 4 { mv } else { 0 }, 1.0, false);
                }
                h.group(0, song, 0.1, i == 0);
                let d = h.st.dynm[0];
                let x = if mv == 3 { d.spin.x } else { d.flip.x };
                assert!(x > -0.9 && x < TAU + 1.0, "mv {mv} frame {i}: x = {x}");
                if let Some((px, pbar)) = prev {
                    if pbar == d.prev_bar {
                        assert!(x >= px - 0.35, "mv {mv} frame {i}: rewound {px} -> {x}");
                    } else {
                        seen_cross = true;
                    }
                }
                prev = Some((x, d.prev_bar));
            }
            let d = h.st.dynm[0];
            let x = if mv == 3 { d.spin.x } else { d.flip.x };
            eprintln!("mv{mv} slow frames: crossed bar {seen_cross}, final x {x:.3}");
            assert!(seen_cross && x.abs() < 0.4);
        }
    }

    #[test]
    fn paperclip_backward_jitter_never_whirls_chorus() {
        // Raw spring angle of `g` in the move's turning direction, wrapped step per frame.
        let angle = |h: &H, g: usize, mv: u32| {
            let d = &h.st.dynm[g];
            if mv == 3 { d.spin.x } else { d.flip.x }
        };
        for mv in [3u32, 6] {
            for side in [1.0f32, -1.0] {
                let dir = if mv == 3 { side } else { 1.0 };
                // A: the last chorus dancer crosses into bar 5, then the song steps back 0.2 s
                // (no seek), which puts it back at u = 0.95 of bar 4.
                let mut h = H::new();
                h.st.amp = 0.0;
                let frames_to = ((10.6 - 8.0) / DT60) as i32;
                let mut song = 8.0;
                let run = |h: &mut H, song: f32, first: bool| {
                    let bar = song * 2.0 / 4.0;
                    for k in -2..=2 {
                        let n = bar.floor() as i32 + k;
                        h.set_move(n as f32, if n == 4 { mv } else { 0 }, side, false);
                    }
                    h.group(8, song, DT60, first);
                };
                for i in 0..=frames_to {
                    song = 8.0 + i as f32 * DT60;
                    run(&mut h, song, i == 0);
                }
                assert!(
                    h.st.dynm[8].prev_bar >= 5.0,
                    "g8 had not crossed into bar 5"
                );
                song -= 0.2;
                let (mut prev, mut worst_step, mut lo, mut hi) =
                    (angle(&h, 8, mv), 0.0f32, f32::MAX, f32::MIN);
                for _ in 0..90 {
                    run(&mut h, song, false);
                    let x = angle(&h, 8, mv);
                    worst_step = worst_step.max(wrap(x - prev).abs());
                    lo = lo.min(dir * x);
                    hi = hi.max(dir * x);
                    prev = x;
                    song += DT60;
                }
                eprintln!(
                    "jitter A mv{mv} side {side}: worst wrapped step {worst_step:.3}, angle range [{lo:.2}, {hi:.2}], final {:.3}",
                    angle(&h, 8, mv)
                );
                assert!(worst_step < 0.3, "whirled: {worst_step}");
                assert!(lo > -0.5 && hi < TAU + 0.7, "range [{lo}, {hi}]");
                assert!(
                    angle(&h, 8, mv).abs() < 0.3,
                    "ended at {}",
                    angle(&h, 8, mv)
                );

                // B: the move is erased inside its own bar, near its tail.
                let mut h = H::new();
                h.st.amp = 0.0;
                let mut prev = 0.0;
                let mut worst_step = 0.0f32;
                for i in 0..=((10.0 - 8.0) / DT60) as i32 + 40 {
                    let song = 8.0 + i as f32 * DT60;
                    let erased = song > 9.9 && song < 10.0;
                    let bar = song * 2.0 / 4.0;
                    for k in -1..=2 {
                        let n = bar.floor() as i32 + k;
                        let m = if n == 4 && !erased { mv } else { 0 };
                        h.set_move(n as f32, m, side, false);
                    }
                    h.group(0, song, DT60, i == 0);
                    let x = angle(&h, 0, mv);
                    if i > 0 {
                        worst_step = worst_step.max(wrap(x - prev).abs());
                    }
                    prev = x;
                }
                eprintln!(
                    "jitter B mv{mv} side {side}: worst wrapped step {worst_step:.3}, final {:.3}",
                    angle(&h, 0, mv)
                );
                assert!(worst_step < 0.3, "erasing the move whirled: {worst_step}");
                assert!(angle(&h, 0, mv).abs() < 0.5);
            }
        }
    }

    #[test]
    fn paperclip_fast_turn_at_low_fps_never_reverses() {
        let mut h = H::new();
        h.inputs[IN_MOVES] = 1.0;
        h.inputs[IN_LEVEL] = 1.0;
        h.inputs[IN_TEMPO] = 240.0;
        h.params[PM_TURN_BEATS] = 0.5;
        let mut log = Vec::new();
        let mut starts: Vec<(usize, f32)> = Vec::new();
        let mut prev_face = h.st.face_beat;
        for i in 0..600u32 {
            let t = 0.013 + i as f32 * 0.1;
            if i % 20 == 0 {
                h.shot.cuts += 1;
                h.shot.index = if h.shot.cuts % 2 == 1 { 4 } else { 0 };
                h.shot.seed = 0.1 + h.shot.cuts as f32 * 0.37;
                h.shot.hard = 1;
            }
            h.step(t, t, 0.1);
            log.push(h.st.dynm[0].spin.x);
            if h.st.face_beat != prev_face && i > 0 {
                starts.push((log.len() - 1, (h.st.face_to - h.st.face_from).signum()));
            }
            prev_face = h.st.face_beat;
        }
        eprintln!(
            "fast turns: {} starts at 10 fps, 240 bpm, 0.5 beat",
            starts.len()
        );
        assert!(starts.len() >= 3);
        for &(s, dir) in &starts {
            for k in 1..6 {
                if s + k < log.len() {
                    let d = dir * (log[s + k] - log[s + k - 1]);
                    assert!(d >= -0.3, "turn at frame {s} reversed by {d}");
                }
            }
        }
    }

    #[test]
    fn paperclip_background_stall_keeps_move_and_real_seek_resets_everything() {
        let mut h = H::new();
        let dt = DT60;
        h.step(8.2, 8.2, dt);
        h.set_move(4.0, 6, 1.0, false);
        let mut song = 8.2;
        while song < 8.64 {
            song += dt;
            h.step(song, song, dt);
        }
        let (hop0, flip0) = (h.st.dynm[0].hop.x, h.st.dynm[0].flip.x);
        assert_eq!(h.st.rec_move[0], 6.0);
        // Paused 3 s in the background: song stands still, wall time runs on.
        h.music.playing = 0;
        h.step(song + 3.0, song, 0.1);
        let (hop1, flip1) = (h.st.dynm[0].hop.x, h.st.dynm[0].flip.x);
        eprintln!(
            "stall: hop {hop0:.3}->{hop1:.3}, flip {flip0:.3}->{flip1:.3}, move kept {}",
            h.st.rec_move[0]
        );
        assert_eq!(h.st.rec_move[0], 6.0, "stall wiped the running move");
        assert!(hop1 > 0.3 && flip1 > 1.0 && flip1 < TAU - 0.5);

        // Real backward seek (playback resumes).
        h.music.playing = 1;
        let t = song + 3.2;
        h.step(t, 4.0, dt);
        let kept = h.st.rec_bar.iter().filter(|b| **b >= 0.0).count();
        assert_eq!(kept, 1, "seek kept stale bars {:?}", h.st.rec_bar);
        assert_eq!(h.st.mood_beat, h.inputs[IN_CLOCK]);
        assert_eq!(h.st.mood_prev, h.st.mood);
        for f in h.st.faces.iter() {
            assert!(
                f.1 == t - HOLD - 1.0 || f.1 == t,
                "face stamp {} would lock the face",
                f.1
            );
        }
        for d in h.st.dynm.iter() {
            assert!(
                [d.squash, d.sway, d.bow, d.twist, d.spin, d.flip, d.hop]
                    .iter()
                    .all(|s| s.v == 0.0)
            );
        }
        eprintln!("seek: bars kept {kept}, mood_beat {}", h.st.mood_beat);
    }

    #[test]
    fn paperclip_facing_turn_starts_smoothly_and_avoids_big_moves() {
        let mut h = H::new();
        h.inputs[IN_MOVES] = 1.0;
        h.inputs[IN_LEVEL] = 1.0;
        let turn_beats = h.params[PM_TURN_BEATS];
        let mut spin_log: Vec<f32> = Vec::new();
        let mut starts: Vec<usize> = Vec::new();
        let mut start_clock: Vec<f32> = Vec::new();
        let mut start_delta: Vec<f32> = Vec::new();
        let (mut big_bars, mut checked_bars, mut last_bar) = (0, 0, -1.0f32);
        let mut prev_face = h.st.face_beat;
        for i in 0..4200u32 {
            // Offset so bar lines never land exactly on a frame.
            let t = 0.0137 + i as f32 * DT60;
            if i % 240 == 0 {
                h.shot.cuts += 1;
                h.shot.index = if h.shot.cuts % 2 == 1 { 4 } else { 0 };
                h.shot.seed = 0.1 + h.shot.cuts as f32 * 0.37;
                h.shot.hard = 1;
            }
            let face_before = h.st.face_beat;
            h.step(t, t, DT60);
            spin_log.push(h.st.dynm[0].spin.x);
            let clock = t * 2.0;
            let bar = (clock / 4.0).floor();
            if h.st.face_beat != prev_face && i > 0 {
                let mv = h.st.move_of(bar);
                assert!(
                    !matches!(mv, 2 | 3 | 6) && !h.st.dizzy(bar),
                    "turn started on top of move {mv} (dizzy {}) in bar {bar}",
                    h.st.dizzy(bar)
                );
                starts.push(spin_log.len() - 1);
                start_clock.push(h.st.face_beat);
                start_delta.push(wrap(h.st.face_to - h.st.face_from));
            }
            prev_face = h.st.face_beat;
            if bar != last_bar {
                last_bar = bar;
                let mv = h.st.move_of(bar);
                if mv > 0 {
                    big_bars += 1;
                    assert!(
                        i == 0 || clock - face_before >= turn_beats + 0.25 - 0.1,
                        "move {mv} in bar {bar} overlaps a turn"
                    );
                }
                checked_bars += 1;
            }
        }
        eprintln!(
            "face turns: {} starts, fractional-beat starts {}, bars with big moves {big_bars}/{checked_bars}",
            starts.len(),
            start_clock
                .iter()
                .filter(|c| (c.fract()).abs() > 1e-3)
                .count()
        );
        assert!(starts.len() >= 4, "only {} turns happened", starts.len());
        assert!(big_bars >= 4);
        assert!(
            start_clock.iter().any(|c| c.fract().abs() > 1e-3),
            "all turns began on whole beats"
        );
        for (&s, &delta) in starts.iter().zip(&start_delta) {
            let first = wrap(spin_log[s] - spin_log[s - 1]).abs();
            let worst = spin_log[s - 1..s + 60]
                .windows(2)
                .map(|w| wrap(w[1] - w[0]).abs())
                .fold(0.0, f32::max);
            eprintln!("  turn at frame {s}: first-frame step {first:.4}, max step {worst:.4}");
            assert!(first < 0.03, "first frame jumped {first}");
            assert!(worst < 0.2, "turn whipped {worst} rad in one frame");
            // The turn must really rotate the dancer toward its target.
            let end = (s + 120).min(spin_log.len() - 1);
            let net: f32 = spin_log[s - 1..=end]
                .windows(2)
                .map(|w| wrap(w[1] - w[0]))
                .sum();
            eprintln!("  turn at frame {s}: target {delta:.3}, net spin {net:.3}");
            assert!(
                net * delta > 0.0 && net.abs() > 0.4_f32.min(0.5 * delta.abs()),
                "turn at {s} went {net} for target {delta}"
            );
        }
    }

    #[test]
    fn paperclip_chorus_soft_knee_is_c1_and_confines_swing() {
        let room = 0.5 * super::CELL - 0.02;
        let knee = 0.88 * room;
        let e = 1e-3;
        assert_eq!(soft_knee(knee * 0.5, room), knee * 0.5);
        let d_left = (soft_knee(knee, room) - soft_knee(knee - e, room)) / e;
        let d_right = (soft_knee(knee + e, room) - soft_knee(knee, room)) / e;
        eprintln!("soft knee slope left {d_left:.4} right {d_right:.4}");
        assert!((d_left - 1.0).abs() < 1e-3 && (d_right - 1.0).abs() < 5e-3);
        let mut prev = 0.0;
        for k in 0..2000 {
            let r = k as f32 * 0.002;
            let y = soft_knee(r, room);
            assert!(y >= prev - 1e-6 && y < room, "r={r} y={y}");
            prev = y;
        }

        let mut h = H::new();
        h.params[PM_DANCE] = 2.0;
        h.params[PM_CHORUS] = 1.5;
        h.inputs[6] = 1.0;
        h.inputs[IN_MOVES] = 1.0;
        h.inputs[IN_LEVEL] = 1.0;
        let (mut worst, mut near, mut step) = (0.0f32, 0, 0.0f32);
        let mut prev = [0.0f32; GROUPS];
        let mut prev2 = [0.0f32; GROUPS];
        let mut bend = 0.0f32;
        for i in 0..1800u32 {
            let t = i as f32 * DT60;
            h.step(t, t, DT60);
            for (g, prev_r) in prev.iter_mut().enumerate().skip(1) {
                let r = reach_from_pts(&h.st, g);
                worst = worst.max(r);
                if r > 0.9 * room {
                    near += 1;
                }
                if i > 0 {
                    step = step.max((r - *prev_r).abs());
                    if i > 1 {
                        // A fold-back or a limiter step shows up as a spike in the second
                        // difference; plain fast motion does not.
                        let sd = ((r - *prev_r) - (*prev_r - prev2[g])).abs();
                        // Only where the limiter works: the V-shaped dip of |x| as a
                        // dancer passes upright is plain geometry.
                        let near = r.min(*prev_r).min(prev2[g]) > 0.8 * room;
                        if !near {
                            prev2[g] = *prev_r;
                            *prev_r = r;
                            continue;
                        }
                        bend = bend.max(sd);
                    }
                }
                prev2[g] = *prev_r;
                *prev_r = r;
            }
        }
        eprintln!(
            "chorus dance=2 chorus=1.5: max reach {worst:.4} (limit {room:.4}); frames near limit {near}; max per-frame reach step {step:.4}"
        );
        assert!(worst <= room, "reach {worst} escaped the cell ({room})");
        assert!(near > 20, "limiter never engaged ({near})");

        // The limiter itself must add no step: sweep a growing swing through knee + fit and
        // compare against the raw reach.
        let (mut prev_raw, mut prev_fit) = (0.0f32, 0.0f32);
        let (mut worst_gain, mut worst_fit) = (0.0f32, 0.0f32);
        for k in 0..=1200 {
            let f = k as f32 * 0.0025;
            let mut p = Pose {
                bow: 1.1 * f,
                sway: 0.5 * f,
                twist: 0.4 * f,
                ..Pose::default()
            };
            let raw = PaperclipState::reach_of(&p);
            PaperclipState::knee_target(&mut p, room);
            PaperclipState::fit_drawn(&mut p, room);
            let fit = PaperclipState::reach_of(&p);
            assert!(fit <= room, "fit {fit} > room");
            if k > 0 {
                if (raw - prev_raw).abs() > 1e-3 {
                    worst_gain = worst_gain.max(((fit - prev_fit) / (raw - prev_raw)).abs());
                }
                worst_fit = worst_fit.max((fit - prev_fit).abs());
            }
            prev_raw = raw;
            prev_fit = fit;
        }
        // Raw reach grows monotonically with the (soft-capped) bend, no fold-back.
        let mut prev = 0.0f32;
        for k in 0..=600 {
            let f = k as f32 * 0.005;
            let r = PaperclipState::reach_of(&Pose {
                bow: 1.4 * f,
                sway: 1.4 * f,
                ..Pose::default()
            });
            assert!(
                r >= prev - 1e-5,
                "reach folded back at f={f}: {prev} -> {r}"
            );
            prev = r;
        }
        eprintln!("limiter sweep: max d(fit)/d(raw) {worst_gain:.3}, max step {worst_fit:.4}");
        assert!(worst_gain <= 1.05, "limiter amplified a step: {worst_gain}");
        eprintln!("chorus reach: max step {step:.4}, max second difference {bend:.4}");
        // Pose springs are 2x faster (18 Hz), so the per-frame second difference is a bit larger.
        assert!(bend < 0.14, "reach kinked by {bend}");
    }

    #[test]
    fn paperclip_stable_at_every_frame_rate_and_when_paused() {
        for dt in [1.0 / 120.0, DT60, 1.0 / 30.0, 0.1, 0.64] {
            let mut h = H::new();
            h.params[PM_DANCE] = 2.0;
            h.params[PM_CHORUS] = 1.5;
            h.inputs[IN_MOVES] = 1.0;
            h.inputs[IN_LEVEL] = 1.0;
            let n = (20.0 / dt) as usize;
            let mut peak = 0.0f32;
            for i in 0..n {
                let t = i as f32 * dt;
                let s = h.step(t, t, dt);
                assert_eq!(s.len(), 1200);
                assert!(
                    s.iter().all(|v| v.is_finite()),
                    "dt {dt}: non-finite at frame {i}"
                );
                peak = s.iter().fold(peak, |m, v| m.max(v.abs()));
                assert!(h.st.dynm.iter().all(|d| d.hop.x >= 0.0));
            }
            eprintln!("dt={dt:.4}: {n} frames finite, peak |value| {peak:.2}");
            assert!(peak < 60.0);
        }

        // Paused: same time and song with dt = 0 leaves the picture untouched.
        let mut h = H::new();
        h.inputs[IN_MOVES] = 1.0;
        for i in 0..300 {
            let t = i as f32 * DT60;
            h.step(t, t, DT60);
        }
        let t = 299.0 * DT60;
        h.music.playing = 0;
        let a = h.step(t, t, 0.0);
        let b = h.step(t, t, 0.0);
        let drift = a
            .iter()
            .zip(&b)
            .map(|(x, y)| (x - y).abs())
            .fold(0.0, f32::max);
        eprintln!("pause drift {drift:.2e}");
        assert!(drift < 1e-6);

        // Paused with springs still moving: positive-dt redraws (window resize) freeze them.
        let mut h = H::new();
        h.inputs[IN_MOVES] = 1.0;
        h.inputs[IN_LEVEL] = 1.0;
        let mut t = 0.0;
        for i in 0..300 {
            t = i as f32 * DT60;
            h.inputs[IN_HIT] = if i % 30 == 0 { 1.0 } else { 0.0 };
            h.step(t, t, DT60);
        }
        h.inputs[IN_HIT] = 0.0;
        h.music.playing = 0;
        let a = h.step(t, t, DT60);
        let moving = h.st.dynm.iter().any(|d| {
            [d.squash, d.sway, d.bow, d.twist, d.spin, d.flip, d.hop]
                .iter()
                .any(|s| s.v.abs() > 1e-3)
        });
        assert!(moving, "setup: springs were already at rest");
        for dt in [0.05, 0.1, 0.05] {
            let b = h.step(t, t, dt);
            // Only the dancers (points) are frozen; the orbit camera may keep drifting.
            let n = GROUPS * POINTS * 4;
            let drift = a[a.len() - n..]
                .iter()
                .zip(&b[b.len() - n..])
                .map(|(x, y)| (x - y).abs())
                .fold(0.0, f32::max);
            eprintln!("paused redraw dt {dt}: drift {drift:.2e}");
            assert!(drift < 1e-6, "paused frame with dt {dt} drifted {drift}");
        }
    }

    #[test]
    fn paperclip_seek_snaps_in_one_frame_and_slow_frames_do_not() {
        let mut h = H::new();
        h.inputs[IN_MOVES] = 1.0;
        h.inputs[IN_LEVEL] = 1.0;
        let mut t = 0.0;
        for i in 0..900 {
            t = i as f32 * DT60;
            h.inputs[IN_HIT] = if i % 30 == 0 { 1.0 } else { 0.0 };
            h.step(t, t, DT60);
        }
        assert!(h.st.hit_n > 0);
        h.inputs[IN_HIT] = 0.0;
        let hits = h.st.hit_n;

        // A 640 ms hiccup is a slow frame, not a seek.
        h.step(t + 0.64, t + 0.64, 0.64);
        assert_eq!(h.st.hit_n, hits, "slow frame was treated as a seek");
        let t = t + 0.64;

        // Backward and forward seeks (song jumps; wall time keeps running).
        for (k, target_song) in [(1, 3.0f32), (2, t + 7.0)] {
            let time = t + k as f32 * DT60;
            h.step(time, target_song, DT60);
            assert_eq!(h.st.hit_n, 0, "seek {k} kept stale hits");
            for g in 0..GROUPS {
                let d = h.st.dynm[g];
                assert!(
                    [d.squash, d.sway, d.bow, d.twist, d.spin, d.flip, d.hop]
                        .iter()
                        .all(|s| s.v == 0.0),
                    "seek {k}: spring {g} kept velocity"
                );
            }
            // The drawn pose equals the target pose of this frame (g = 0 has no knee).
            h.set_clock(target_song);
            let want = h.target(0, target_song);
            let d = h.st.dynm[0];
            let got = d.pose();
            eprintln!(
                "seek {k}: drawn vs target max diff {:.2e}",
                [
                    got.squash - want.squash,
                    got.sway - want.sway,
                    got.bow - want.bow,
                    got.twist - want.twist,
                    got.spin - want.spin,
                    got.flip - want.flip,
                    got.hop - want.hop
                ]
                .iter()
                .fold(0.0f32, |m, v| m.max(v.abs()))
            );
            assert!((got.sway - want.sway).abs() < 1e-5 && (got.hop - want.hop).abs() < 1e-5);
            assert!((got.squash - want.squash).abs() < 1e-5 && (got.bow - want.bow).abs() < 1e-5);
            assert!((got.spin - want.spin).abs() < 1e-5 && (got.flip - want.flip).abs() < 1e-5);
            assert!((got.twist - want.twist).abs() < 1e-5);
            assert!(
                h.step(time + DT60, target_song + DT60, DT60)
                    .iter()
                    .all(|v| v.is_finite())
            );
        }
    }

    /// Warm a harness up with hits and moves; returns the last wall/song time.
    fn warm_up(h: &mut H, frames: u32) -> f32 {
        h.inputs[IN_MOVES] = 1.0;
        h.inputs[IN_LEVEL] = 1.0;
        let mut t = 0.0;
        for i in 0..frames {
            t = i as f32 * DT60;
            h.inputs[IN_HIT] = if i % 30 == 0 { 1.0 } else { 0.0 };
            h.step(t, t, DT60);
        }
        h.inputs[IN_HIT] = 0.0;
        t
    }

    fn assert_snapped(h: &H, what: &str) {
        for (g, d) in h.st.dynm.iter().enumerate() {
            assert!(
                [d.squash, d.sway, d.bow, d.twist, d.spin, d.flip, d.hop]
                    .iter()
                    .all(|s| s.v == 0.0),
                "{what}: spring {g} kept velocity"
            );
        }
        assert_eq!(h.st.hit_n, 0, "{what}: kept stale hits");
        assert!(
            h.st.rec_bar.iter().filter(|b| **b >= 0.0).count() <= 1,
            "{what}: kept stale bars {:?}",
            h.st.rec_bar
        );
        assert!(
            (h.st.lift - h.st.dynm[0].hop.x).abs() < 1e-6,
            "{what}: camera lift {} vs hop {}",
            h.st.lift,
            h.st.dynm[0].hop.x
        );
    }

    #[test]
    fn paperclip_track_change_resets_even_for_a_short_backward_jump() {
        let mut h = H::new();
        let t = warm_up(&mut h, 900);
        assert!(h.st.hit_n > 0);
        // Same song, small backward step (-0.6 s, inside the plain seek threshold): no reset.
        let mut h2 = H::new();
        warm_up(&mut h2, 900);
        h2.step(t + DT60, t - 0.6, DT60);
        assert!(h2.st.hit_n > 0, "same-song small step reset the scene");

        // A new song seed with song time back at 0.6 s -> 0.0 s resets.
        let mut h = H::new();
        h.inputs[IN_MOVES] = 1.0;
        h.inputs[IN_LEVEL] = 1.0;
        for i in 0..=36 {
            let t = i as f32 * DT60;
            h.inputs[IN_HIT] = if i % 6 == 0 { 1.0 } else { 0.0 };
            h.step(t, t, DT60);
        }
        h.inputs[IN_HIT] = 0.0;
        assert!(h.st.hit_n > 0);
        h.song_seed = 7;
        h.step(0.62, 0.0, DT60);
        assert_snapped(&h, "track change");
        eprintln!("track change: hit_n {}, lift {:.4}", h.st.hit_n, h.st.lift);

        // song_seed == 0 means unknown: it must not reset.
        let mut h = H::new();
        h.inputs[IN_MOVES] = 1.0;
        h.inputs[IN_LEVEL] = 1.0;
        for i in 0..=36 {
            let t = i as f32 * DT60;
            h.inputs[IN_HIT] = if i % 6 == 0 { 1.0 } else { 0.0 };
            h.step(t, t, DT60);
        }
        h.inputs[IN_HIT] = 0.0;
        let hits = h.st.hit_n;
        assert!(hits > 0);
        h.song_seed = 0;
        h.step(0.62, 0.0, DT60);
        assert_eq!(h.st.hit_n, hits, "seed 0 triggered a reset");
        assert_eq!(h.st.last_song_seed, 42, "seed 0 overwrote the last seed");
    }

    #[test]
    fn paperclip_paused_drag_snaps_but_the_press_frame_does_not() {
        let mut h = H::new();
        let t = warm_up(&mut h, 900);
        let hits = h.st.hit_n;
        assert!(hits > 0);
        // Press pause: the first paused frame still carries the +16 ms tail.
        h.music.playing = 0;
        h.step(t + DT60, t + DT60, DT60);
        assert_eq!(h.st.hit_n, hits, "pause press frame reset the scene");
        // Two steady paused frames.
        h.step(t + DT60, t + DT60, 0.0);
        h.step(t + DT60, t + DT60, 0.0);
        assert_eq!(h.st.hit_n, hits);
        // A tiny 8 ms paused position jitter is a pause race, not a drag.
        h.step(t + DT60, t + DT60 + 0.008, 0.0);
        assert_eq!(h.st.hit_n, hits, "8 ms paused jitter reset the scene");
        // Drag +0.8 s while paused (< 1.5 s): one-frame snap.
        let to = t + DT60 + 0.8;
        h.step(t + DT60, to, 0.0);
        assert_snapped(&h, "paused drag");
        eprintln!("paused drag: hit_n {}, lift {:.4}", h.st.hit_n, h.st.lift);
    }

    #[test]
    fn paperclip_slow_paused_drag_accumulates_to_a_snap() {
        let mut h = H::new();
        let t = warm_up(&mut h, 900);
        let hits = h.st.hit_n;
        assert!(hits > 0);
        h.music.playing = 0;
        let mut song = t + DT60;
        h.step(t + DT60, song, DT60);
        h.step(t + DT60, song, 0.0);
        // Jitter below 50 ms does not reset.
        h.step(t + DT60, song + 0.008, 0.0);
        assert_eq!(h.st.hit_n, hits, "8 ms jitter reset the scene");
        // Three slow drag frames of +30 ms: 90 ms in total from the pause anchor.
        let base = song;
        for k in 1..=3 {
            song = base + 0.03 * k as f32;
            h.step(t + DT60, song, 0.0);
            if k < 2 {
                assert_eq!(h.st.hit_n, hits, "30 ms drag already reset");
            }
        }
        assert_snapped(&h, "accumulated slow paused drag");
        // The anchor moved: the next 30 ms frame alone does not snap again.
        assert_eq!(h.st.pause_anchor, base + 0.06);
    }

    #[test]
    fn paperclip_same_bar_paused_drag_does_not_start_turn() {
        let mut h = H::new();
        // No chart in the harness; bars are 2 s (120 BPM, meter 4). Play to 10.8 s: bar 5, fract 0.4.
        let mut t = 0.0f32;
        while t < 10.8 {
            h.step(t, t, DT60);
            t += DT60;
        }
        let bar = |h: &H, s: f32| {
            let c = s * h.inputs[IN_TEMPO] / 60.0 / h.inputs[IN_METER];
            (c.floor(), c - c.floor())
        };
        let (bar0, frac0) = bar(&h, t);
        assert!(frac0 >= 0.25, "setup: fract {frac0}");
        // Face far from the camera, ready to turn.
        h.st.face_to = h.st.pol.0 + 2.0;
        h.st.face_from = h.st.face_to;
        h.st.face_beat = h.inputs[IN_CLOCK] - 1000.0;
        let face_to = h.st.face_to;
        // Pause and settle.
        h.music.playing = 0;
        h.step(t, t, DT60);
        h.step(t, t, 0.0);
        // Drag forward 0.3 s inside the same bar.
        let to = t + 0.3;
        assert_eq!(bar(&h, to).0, bar0, "drag left the bar");
        h.step(t, to, 0.0);
        assert_eq!(h.st.face_to, face_to, "paused drag turned the dancer");
        // A seek rewinds the turn stamp far into the past; a turn would stamp the clock.
        let idle = |h: &H| h.st.face_beat < h.inputs[IN_CLOCK] - 500.0;
        assert!(idle(&h), "paused drag started a turn");
        h.step(t, to, 0.0);
        assert!(idle(&h));
        assert_eq!(h.st.face_to, face_to);
        // Slow paused drag (< 0.05 s) across a bar line: still no turn.
        let (_, f) = bar(&h, to);
        let end = to + (1.0 - f) * 2.0;
        let a = end - 0.015;
        h.step(t, a, 0.0);
        h.step(t, a, 0.0);
        h.step(t, a + 0.03, 0.0);
        assert_eq!(h.st.face_to, face_to, "slow paused cross-bar drag turned");
        assert!(idle(&h), "slow paused cross-bar drag started a turn");
        h.step(t, a + 0.03, 0.0);
        assert_eq!(h.st.face_to, face_to);
        assert!(idle(&h));
        let to = a + 0.03;
        let bar0 = bar(&h, to).0;
        // Resume and cross into the next bar: the real turn still happens.
        h.music.playing = 1;
        let mut s = to;
        let mut time = t;
        while s < (bar0 + 1.0) * 2.0 + 0.2 {
            s += DT60;
            time += DT60;
            h.step(time, s, DT60);
        }
        assert!(!idle(&h), "real bar crossing did not turn");
        assert_ne!(h.st.face_to, face_to);
    }

    #[test]
    fn paperclip_render_stall_while_playing_keeps_the_move_running() {
        let mut h = H::new();
        let dt = DT60;
        // Meter 8 at 120 BPM: a bar lasts 4 s, bar 4 spans 16..20 s; run 0.44 s into it.
        h.inputs[IN_METER] = 8.0;
        h.step(16.2, 16.2, dt);
        h.set_move(4.0, 6, 1.0, false);
        let mut song = 16.2;
        while song < 16.64 {
            song += dt;
            h.step(song, song, dt);
        }
        assert_eq!(h.st.rec_move[0], 6.0);
        let (hop0, flip0) = (h.st.dynm[0].hop.x, h.st.dynm[0].flip.x);
        // Playing, 2 s render hitch: wall and song both advance 2 s; upstream clamps dt to 0.1.
        assert_eq!(h.music.playing, 1);
        h.step(song + 2.0, song + 2.0, 0.1);
        eprintln!(
            "render stall: hop {hop0:.3}->{:.3}, flip {flip0:.3}->{:.3}, move {}",
            h.st.dynm[0].hop.x, h.st.dynm[0].flip.x, h.st.rec_move[0]
        );
        assert_eq!(h.st.rec_move[0], 6.0, "render stall wiped the move");
        let flip1 = h.st.dynm[0].flip.x;
        assert!(
            flip1 > flip0 + 0.5 && flip1 <= TAU + 1e-3,
            "back flip did not advance to the current phase: {flip0} -> {flip1}"
        );
    }

    #[test]
    fn paperclip_groove_is_snappy_and_free_hits_do_not_cancel() {
        // 120 BPM on-beat groove: the leading dancer's top point must keep a lively 3D speed.
        let mut h = H::new();
        h.inputs[IN_LOCKED] = 1.0;
        let frames = 60 * 8;
        let mut prev: Option<(f32, f32, f32)> = None;
        let mut peak = 0.0f32;
        // Default strength() at mid energy.
        let amp = 0.875;
        for i in 0..frames {
            let t = i as f32 * DT60;
            h.st.amp = amp;
            h.full_weights();
            h.group(0, t, DT60, i == 0);
            let pose = h.st.dynm[0].pose();
            let p = PaperclipState::posed(super::v3(PATH[20].0, PATH[20].1, 0.0), pose);
            if let (Some(q), true) = (prev, i > 120) {
                let v =
                    ((p.0 - q.0).powi(2) + (p.1 - q.1).powi(2) + (p.2 - q.2).powi(2)).sqrt() / DT60;
                peak = peak.max(v);
            }
            prev = Some((p.0, p.1, p.2));
        }
        eprintln!("top-point peak 3D speed {peak:.3}");
        assert!(peak >= 3.6, "groove regressed to a laggy feel: {peak}");

        // Free hits, one per beat (30 frames at 120 BPM): full swing, no cancellation.
        let mut h = H::new();
        h.inputs[IN_LOCKED] = 0.0;
        let (mut swing_peak, mut worst_step, mut last) = (0.0f32, 0.0f32, None::<f32>);
        for i in 0..600u32 {
            let t = i as f32 * DT60;
            h.inputs[IN_HIT] = if i >= 60 && (i - 60) % 30 == 0 {
                1.0
            } else {
                0.0
            };
            h.music.beats = u32::from(h.inputs[IN_HIT] > 0.5);
            h.step(t, t, DT60);
            h.set_clock(t);
            let ctx = mk_ctx(
                &h.inputs,
                &h.params,
                &h.music,
                &mut h.post,
                h.shot,
                t,
                t,
                DT60,
                false,
            );
            let sw: f32 = h.st.groove_at(&ctx, 0.0, 1.0, 1.0).2;
            if i > 150 {
                swing_peak = swing_peak.max(sw.abs());
                if let Some(l) = last {
                    worst_step = worst_step.max((sw - l).abs());
                }
            }
            last = Some(sw);
        }
        eprintln!("free hits: peak |swing| {swing_peak:.3}, worst step {worst_step:.3}");
        assert!(swing_peak >= 0.95, "swing cancelled: {swing_peak}");
        assert!(worst_step < 0.35, "swing jumped: {worst_step}");
    }

    #[test]
    fn paperclip_top_of_wire_lags_while_foot_stays_planted() {
        // Kinematics: first bending mode ~ y^2, so only the upper wire moves.
        let base = Pose {
            sway: 0.3,
            ..Pose::default()
        };
        let flexed = Pose {
            sway: 0.3,
            sway_flex: -0.2,
            ..Pose::default()
        };
        let at = |i: usize, p: Pose| {
            let q = PaperclipState::posed(super::v3(PATH[i].0, PATH[i].1, 0.0), p);
            (q.0, q.1)
        };
        let shift = |i: usize| {
            let (a, b) = (at(i, base), at(i, flexed));
            ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
        };
        let (foot, mid, top) = (shift(11), shift(8), shift(4));
        eprintln!("flex shift foot {foot:.5} mid {mid:.5} top {top:.5}");
        // Cantilever flex weight is 0.20 (was 0.55), so the absolute top shift is ~2.75x smaller.
        assert!(foot < 0.002 && top > 0.014 && top > 3.0 * mid && mid > foot);
        // Direction: negative flex while sway leans +x pulls the top back (lag).
        assert!(at(4, flexed).0 < at(4, base).0);

        // Dynamics: a sudden lean command makes the wire trail the primary pose.
        let mut d = GroupDyn::default();
        d.snap(&Pose::default());
        let target = Pose {
            sway: 0.5,
            ..Pose::default()
        };
        let (mut seen, mut best) = (0, 0.0f32);
        for _ in 0..12 {
            d.step(&target, DT60, 1.0);
            let p = d.pose();
            if d.sway.v > 0.05 {
                assert!(p.sway_flex < 0.0, "wire led the primary: {}", p.sway_flex);
                seen += 1;
            }
            best = best.min(p.sway_flex);
        }
        eprintln!("cantilever lag: {seen} accelerating frames, peak flex {best:.3}");
        // 18 Hz pose spring (was 9 Hz) halves the number of accelerating frames.
        assert!(seen >= 2 && best < -0.02);
        // Foot stays on the ground in the sprung full-pipeline state too.
        let mut h = H::new();
        h.inputs[IN_MOVES] = 1.0;
        h.inputs[IN_LEVEL] = 1.0;
        for i in 0..600 {
            let t = i as f32 * DT60;
            h.step(t, t, DT60);
            let hop = h.st.dynm[0].hop.x;
            let foot_y = h.st.pts[11].1;
            assert!(foot_y >= hop - 1e-4 && foot_y < hop + 0.12);
        }
    }

    #[test]
    fn paperclip_bell_is_zero_outside_and_smooth() {
        assert_eq!(bell(0.0, 0.0, 1.0), 0.0);
        assert_eq!(bell(1.0, 0.0, 1.0), 0.0);
        assert!((bell(0.5, 0.0, 1.0) - 1.0).abs() < 1e-6);
    }
}
