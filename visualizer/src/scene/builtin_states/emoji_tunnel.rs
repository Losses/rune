//! 1:1 CPU state simulation port of `HEAD:visualizer/scenes/emoji-tunnel/{state.wgsl,update.wgsl}`
//! with compact lossless CSR tile list serialization.

use std::f32::consts::{PI, TAU};

use super::{BUILD_LEAN, build_at};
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
/// Ring cells of the slot stamps: `slot_cell` wraps at this.
const CELLS: usize = 128;

const FLAKE_HALF_EXTENTS: V3 = V3(1.0, 1.0, 0.08);

// Tuning of the Fluent 3D look (E-class values, user-approved preview 2026-12-17). WCAG 2.3.1
// (at most 3 flashes a second) is a hard limit, not a taste: a beat wave starts at least
// WAVE_MIN_GAP apart (<= 2.94 a second) and a wall wave at least RING_COOLDOWN apart.
/// Shortest time between two beat waves.
const WAVE_MIN_GAP: f32 = 0.34;
/// Beat waves kept: `WAVES * WAVE_MIN_GAP` (2.72 s) outlasts the longest a wave still acts
/// (the 2.5 s pop), so a new wave never evicts one that is still running.
const WAVES: usize = 8;
/// Distance of a wave's front from the camera at its start (m), and its speed (m/s).
const WAVE_NEAR: f32 = 1.0;
const WAVE_SPEED: f32 = 46.0;
/// Width of a wave's front (m) and how fast it fades (s).
const WAVE_SIGMA: f32 = 2.65;
const WAVE_DECAY: f32 = 0.9;
/// A wave's strength ramps in over this long, so that nothing jumps by more than 0.35 in a frame.
const WAVE_ATTACK: f32 = 0.1;
/// Time constant of the beat kick following its target. The target jumps by 0.865 on a beat,
/// which turns every emoji by about 0.30 rad (17 degrees) in one frame, all together. A 35 ms lag
/// takes up about 38% of the step in the first frame at 60 fps (about 0.11 rad): no hard throw
/// of the whole screen, and the beat still lands crisp.
const KICK_SMOOTH: f32 = 0.035;
const POP_BREATHE: f32 = 0.35;
const POP_TILT: f32 = 0.38;
const POP_SCALE: f32 = 0.32;
const HERO_POP_SCALE: f32 = 0.18;
/// An expression pop needs the wave to be at least this strong when it passes, and lasts this long.
const EXPR_MIN_AMP: f32 = 0.5;
const EXPR_HOLD: f32 = 0.45;
/// Share of the eligible emoji that change their expression.
const EXPR_SHARE: f32 = 0.7;
/// Inside this depth (m) a non-close-up emoji is fully faded out, so it is not listed at all.
const EMOJI_NEAR_FADE: f32 = 1.2;
/// How far each mood's emoji follow the helix instead of a random angle.
const SPIRAL: [f32; 3] = [0.40, 0.55, 0.65];
/// Mood thresholds: Quiet to Normal and Normal to High going up, and back going down.
const MOOD_UP: [f32; 2] = [0.40, 0.74];
const MOOD_DOWN: [f32; 2] = [0.32, 0.66];
/// The wall light pulse: shortest time between two (s); outward (out of the core) and inward
/// (into the core) start and end distances from the camera (m) and duration (s); attack (s);
/// strengths by trigger; how long a trigger waits out a burst (s); the weakest cue that lifts
/// (outward) and the weakest that settles (inward).
const RING_COOLDOWN: f32 = 1.5;
const RING_OUT_FAR: f32 = 52.0;
const RING_OUT_NEAR: f32 = 4.2;
const RING_OUT_DUR: f32 = 1.45;
const RING_IN_NEAR: f32 = 4.8;
const RING_IN_FAR: f32 = 56.0;
const RING_IN_DUR: f32 = 1.75;
const RING_ATTACK: f32 = 0.15;
const RING_ENTRY_OUT: f32 = 1.0;
const RING_EXIT_IN: f32 = 0.72;
const RING_SECTION_OUT: f32 = 0.62;
const RING_SECTION_IN: f32 = 0.50;
const RING_LATCH: f32 = 2.0;
const CUE_LIFT_MIN: f32 = 0.85;
const CUE_SECTION_MIN: f32 = 0.45;

/// How busy the music is: it picks which emoji pool a slot draws from. A slot is given its mood
/// once, when it appears at the far end, so a new mood streams in from the vanishing point.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
enum Mood {
    #[default]
    Quiet = 0,
    Normal = 1,
    High = 2,
}

impl Mood {
    fn of(x: f32) -> Self {
        if x < 0.5 {
            Self::Quiet
        } else if x < 1.5 {
            Self::Normal
        } else {
            Self::High
        }
    }
}

/// One step of the mood with hysteresis (one tier a frame at most).
fn mood_step(prev: Mood, score: f32) -> Mood {
    match prev {
        Mood::Quiet if score > MOOD_UP[0] => Mood::Normal,
        Mood::Normal if score > MOOD_UP[1] => Mood::High,
        Mood::Normal if score < MOOD_DOWN[0] => Mood::Quiet,
        Mood::High if score < MOOD_DOWN[1] => Mood::Normal,
        other => other,
    }
}

/// A beat wave that runs down the tunnel from where the camera was when the beat came.
#[derive(Clone, Copy, Debug)]
struct Wave {
    t: f32,
    amp: f32,
    s0: f32,
    dir: f32,
}

impl Default for Wave {
    fn default() -> Self {
        Self {
            t: -1e3,
            amp: 0.0,
            s0: 0.0,
            dir: 1.0,
        }
    }
}

/// The wall light pulse: it runs the way the camera looked when it started, at a distance from
/// the camera, so its screen speed does not depend on the flight speed.
#[derive(Clone, Copy, Debug)]
struct Ring {
    t: f32,
    amp: f32,
    dir: f32,
    outward: bool,
}

impl Default for Ring {
    fn default() -> Self {
        Self {
            t: -1e3,
            amp: 0.0,
            dir: 1.0,
            outward: true,
        }
    }
}

/// How far a wave has lifted an emoji at world depth `z`, 0 to 1, at time `t`.
fn wave_pop(w: &Wave, z: f32, t: f32) -> f32 {
    let age = t - w.t;
    if !(0.0..=2.5).contains(&age) {
        return 0.0;
    }
    let along = (z - w.s0) * w.dir;
    let front = WAVE_NEAR + WAVE_SPEED * age;
    let g = (-(along - front).powi(2) / (2.0 * WAVE_SIGMA * WAVE_SIGMA)).exp();
    w.amp * smoothstep(0.0, WAVE_ATTACK, age) * (-age / WAVE_DECAY).exp() * g
}

/// True during the one short window in which wave `w` passes depth `z` strongly enough to change
/// an expression. `z` is fixed in the world, so each wave gives one on-off window and no flicker.
fn expression_window(w: &Wave, z: f32, t: f32) -> bool {
    let age_pass = ((z - w.s0) * w.dir - WAVE_NEAR) / WAVE_SPEED;
    if age_pass < 0.0 || w.amp * (-age_pass / WAVE_DECAY).exp() < EXPR_MIN_AMP {
        return false;
    }
    (0.0..=EXPR_HOLD).contains(&((t - w.t) - age_pass))
}

/// The picture an expression pop turns picture `pic` into, in a slot of mood `mood`.
fn pop_target(pic: u32, mood: Mood) -> Option<u32> {
    match (mood, pic) {
        (Mood::Quiet, 22) => Some(23),
        (Mood::Quiet, _) => None,
        (_, 22) | (_, 23) | (_, 30) => Some(48),
        (_, 31) => Some(49),
        (_, 32) => Some(50),
        (_, 33) => Some(61),
        _ => None,
    }
}

/// The picture shown: the base one, or its pop target while `popped`.
fn shown_picture(base: f32, mood: Mood, popped: bool) -> f32 {
    match pop_target(base as u32, mood) {
        Some(target) if popped => target as f32,
        _ => base,
    }
}

/// The burst close-up pops after its first half beat.
fn hero_pops(hero_on: f32, hero_push: f32) -> bool {
    hero_on > 0.5 && hero_push >= 0.5
}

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
    /// Per emoji cell and lane, the move it runs or last ran.
    moves: Vec<ActiveMove>,
    /// The same for the close-up.
    hero_move: ActiveMove,
    bar_age: f32,
    note_rate: f32,
    last_slot: f32,
    slot_set: Vec<V3>,
    mood: Mood,
    hero_mood: Mood,
    waves: [Wave; WAVES],
    /// Song time and seed of the last frame, to tell a seek from playing on.
    last_song: f32,
    last_song_seed: u32,
    last_playing: bool,
    ring: Ring,
    ring_pending: f32,
    ring_pending_t: f32,
    ring_pending_outward: bool,
    was_climax: bool,
    look_changes: u32,
    ring_z: f32,
    ring_e: f32,
    focus_zc: f32,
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
            moves: vec![ActiveMove::REST; CELLS * PER],
            hero_move: ActiveMove::REST,
            bar_age: 1000.0,
            note_rate: 0.0,
            last_slot: 0.0,
            slot_set: vec![V3::ZERO; 128],
            mood: Mood::Quiet,
            hero_mood: Mood::Quiet,
            waves: [Wave::default(); WAVES],
            last_song: 0.0,
            last_song_seed: 0,
            last_playing: false,
            ring: Ring::default(),
            ring_pending: 0.0,
            ring_pending_t: 0.0,
            ring_pending_outward: true,
            was_climax: false,
            look_changes: 0,
            ring_z: 0.0,
            ring_e: 0.0,
            focus_zc: 0.0,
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
const IN_BUILD: usize = 9;

// Params order from emoji-tunnel/scene.toml (tint Color = 23, 24, 25):
const PM_ENERGY_SPEED: usize = 1;
const PM_SURGE: usize = 2;
const PM_CONTENT: usize = 3;
const PM_SPIN: usize = 4;
const PM_ROCK: usize = 5;
const PM_DANCE: usize = 6;
const PM_MELODY: usize = 7;
const PM_MOVE_TIME: usize = 8;

/// One move of an emoji card: when it began, how strong it is, and how long it runs (the move
/// time at its start).
#[derive(Clone, Copy)]
struct ActiveMove {
    start: f32,
    strength: f32,
    len: f32,
}

impl ActiveMove {
    const REST: Self = Self {
        start: -1e9,
        strength: 0.0,
        len: 0.0,
    };
}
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
    ((n as i32).rem_euclid(CELLS as i32)) as usize
}

/// First slot of the sliding window of `SLOTS` slots, for travel `s` and camera forward `fwd_z`:
/// it sits just behind the camera, and slides back as the camera turns around.
fn window_base(s: f32, fwd_z: f32) -> f32 {
    let here = (s / SLOT_LEN).floor();
    let away = fwd_z.clamp(-1.0, 1.0).acos();
    here - 4.0 - ((SLOTS - 8) as f32 * smoothstep(1.1, 2.04, away)).floor()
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

/// The base picture of an emoji (atlas cell 0..64), drawn from the pool of its mood: Quiet from
/// [0, 24), Normal from [24, 48) with some of [0, 8), High from [48, 64) with some of [24, 30).
fn emoji_picture(id: V2, mood: Mood) -> f32 {
    let h = hash2(id + V2::splat(13.1));
    let sel = hash2(id + v2(19.7, 3.1));
    match mood {
        Mood::Quiet => (h * 24.0).floor(),
        Mood::Normal => {
            if sel < 0.80 {
                24.0 + (h * 24.0).floor()
            } else {
                (h * 8.0).floor()
            }
        }
        Mood::High => {
            if sel < 0.85 {
                48.0 + (h * 16.0).floor()
            } else {
                24.0 + (h * 6.0).floor()
            }
        }
    }
}

fn picture_of(id: V2, kind: f32, mood: Mood) -> f32 {
    if kind == EMOJI {
        emoji_picture(id, mood)
    } else {
        (hash2(id + V2::splat(13.1)) * CRESTS).floor()
    }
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

    /// The newest moment that reaches `id` and is still running: `(start time, strength, length)`.
    /// A moment expires after its own length, which `update` only ever shortens (to the move
    /// time), so a longer move time later on does not bring an expired moment back.
    fn moment_for(&self, ctx: &UpdateContext, id: V2) -> Option<(f32, f32, f32)> {
        let count = self.moment_count as usize;
        for k in 0..count.min(MOMENTS) {
            let n = count - k;
            let e = self.moments[n % MOMENTS];
            let age = ctx.frame.time - e.0;
            if age < 0.0 {
                continue;
            }
            if e.3 <= 0.0 || age > e.3 {
                continue;
            }
            if hash2(id + v2(n as f32 * 1.618, 3.1)) < e.2 {
                return Some((e.0, e.1, e.3));
            }
        }
        None
    }

    /// The move `id` runs now, `(progress 0 to 1, strength)`; `(1, 0)` when it is at rest. A move
    /// runs to its end: a moment that arrives half way does not restart it (that would snap the
    /// flip, turn, scale or jump back to its start in one frame), and one that came in
    /// the meantime is not made up for afterwards. A move keeps the length it started with, so
    /// changing the move time neither snaps a running move nor revives a finished one.
    fn move_for(&mut self, ctx: &UpdateContext, id: V2, hero: bool) -> V2 {
        let t = ctx.frame.time;
        let slot = if hero {
            None
        } else {
            Some(
                slot_cell(id.0) * PER + (id.1 / 17.0).round().clamp(0.0, (PER - 1) as f32) as usize,
            )
        };
        let mut cur = match slot {
            None => self.hero_move,
            Some(k) => self.moves[k],
        };
        if let Some((start, strength, len)) = self.moment_for(ctx, id)
            && start >= cur.start + cur.len
        {
            cur = ActiveMove {
                start,
                strength,
                len,
            };
            match slot {
                None => self.hero_move = cur,
                Some(k) => self.moves[k] = cur,
            }
        }
        let age = t - cur.start;
        if cur.len > 0.0 && (0.0..=cur.len).contains(&age) {
            v2(age / cur.len, cur.strength)
        } else {
            v2(1.0, 0.0)
        }
    }

    fn push_moment(&mut self, t: f32, strength: f32, share: f32, len: f32) {
        self.moment_count += 1.0;
        let idx = (self.moment_count as usize) % MOMENTS;
        self.moments[idx] = v4(t, strength, share.clamp(0.0, 1.0), len);
    }

    fn mood_of_slot(&self, slot: f32) -> Mood {
        Mood::of(self.slot_set[slot_cell(slot)].2)
    }

    /// How high the beat waves lift something at world depth `z`, 0 to 1 (0 in silence).
    fn pop_at(&self, ctx: &UpdateContext, z: f32) -> f32 {
        let t = ctx.frame.time;
        let heard = inp(ctx, IN_AUDIBLE).clamp(0.0, 1.0);
        self.waves
            .iter()
            .map(|w| wave_pop(w, z, t))
            .fold(0.0f32, f32::max)
            .clamp(0.0, 1.0)
            * heard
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
        let lane = (id.1 / 17.0).round();
        let slot_mood = if hero {
            self.hero_mood
        } else {
            self.mood_of_slot(slot)
        };
        let mut th = hash2(id + V2::splat(2.2)) * TAU;
        if kind == EMOJI && !hero {
            // Along a helix down the tunnel; it stands still with the phase in silence.
            let th_spiral =
                slot * 0.42 + lane * 2.094 + t * 0.14 + (hash2(id + V2::splat(2.7)) - 0.5) * 0.45;
            th = mix(th, th_spiral, SPIRAL[slot_mood as usize]);
        }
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

        let (mut r, mut size) = if kind == BADGE || kind == EMOJI {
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

        // The beat wave lifts an emoji as it passes its depth; the close-up is placed from its
        // base size and only drawn larger.
        let mut pop = 0.0;
        if kind == EMOJI {
            let z_here = if hero { self.hero_position(size).2 } else { z };
            pop = self.pop_at(ctx, z_here);
            if !hero {
                r += POP_BREATHE * pop;
            }
        }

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
            if !hero {
                c += way * POP_TILT * pop;
            }
            let act = (hash2(id + V2::splat(14.2)) * 6.0).floor();
            let heard = self.move_for(ctx, id, hero);
            let p = heard.0;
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
            size *= 1.0 + (if hero { HERO_POP_SCALE } else { POP_SCALE }) * pop;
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
        } else if kind == EMOJI {
            pop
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
            let base = emoji_picture(id, slot_mood);
            let popped = if hero {
                hero_pops(self.hero_on, self.hero_push)
            } else {
                inp(ctx, IN_AUDIBLE) > 0.3
                    && hash2(id + v2(31.7, 5.3)) < EXPR_SHARE
                    && self
                        .waves
                        .iter()
                        .any(|w| expression_window(w, z, ctx.frame.time))
            };
            let tier = if hero {
                slot_mood.max(Mood::Normal)
            } else {
                slot_mood
            };
            last = shown_picture(base, tier, popped);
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
            || (kind == EMOJI && i != HERO && zc <= EMOJI_NEAR_FADE)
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
        // Each tile list stays sorted nearest first (stable: equal depths keep their order) and,
        // when full, keeps the nearest items, so the shader composites front to back and a
        // crowded tile drops the farthest, not the last to be placed.
        for ty in y0..=y1 {
            for tx in x0..=x1 {
                let k = ty * TX + tx;
                let n = self.tile_n[k] as usize;
                let row = &mut self.tile[k * LIST..(k + 1) * LIST];
                let mut at = n;
                while at > 0 && self.scr[row[at - 1] as usize].3 > zc {
                    at -= 1;
                }
                if n < tile_list_cap {
                    row.copy_within(at..n, at + 1);
                    row[at] = i as u32;
                    self.tile_n[k] = (n + 1) as u32;
                } else if at < tile_list_cap {
                    row.copy_within(at..tile_list_cap - 1, at + 1);
                    row[at] = i as u32;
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
                let p = picture_of(c, main, self.mood_of_slot(slot));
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
                let p = picture_of(c, main, self.mood);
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
        self.hero_mood = if found {
            self.mood_of_slot(id.0)
        } else {
            self.mood
        };
        self.hero_used[(fill - 1).min(3)] = picture_of(id, main, self.hero_mood);
        self.hero_push = 0.0;
        self.hero_move = ActiveMove::REST;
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
        // The scene is not told of a seek in place: the song jumps back or far ahead, the song
        // changes, or the song moves while paused. (0.35 s and 1 s are just past what the stepper
        // waits for and steps through, `BEHIND` and `AHEAD`.)
        let playing = ctx.music.playing != 0;
        let sought = !ctx.frame.first
            && (ctx.frame.song_seed != self.last_song_seed
                || ctx.frame.song < self.last_song - 0.35
                || ctx.frame.song > self.last_song + 1.0
                || (!self.last_playing
                    && !playing
                    && (ctx.frame.song - self.last_song).abs() > 1e-3));
        self.last_song = ctx.frame.song;
        self.last_playing = playing;
        self.last_song_seed = ctx.frame.song_seed;
        let reset = ctx.frame.first || sought;
        if ctx.frame.first {
            self.s = flight * ctx.frame.song;
            self.phase = ctx.frame.song;
            self.speed = flight;
            self.mood = Mood::Quiet;
        }
        if reset {
            // The beat clocks belong to the old time line as well: a stale `step_age` would
            // jump the kick or block the first hit after the seek.
            self.step_age = 1000.0;
            self.bar_age = 1000.0;
            // A seek: forget the waves and the wall pulse of the old time line.
            self.waves = [Wave::default(); WAVES];
            self.ring = Ring::default();
            self.ring_pending = 0.0;
            self.ring_pending_outward = true;
            // The moments and the moves belong to the old time line too: left in, they would
            // start a move half way in the first frame.
            self.moment_count = 0.0;
            self.moves.fill(ActiveMove::REST);
            self.hero_move = ActiveMove::REST;
            self.was_climax = ctx.look.to == 1;
            self.look_changes = ctx.look.changes;
        }

        self.phase += dt * audible;
        let heard = audible > 0.3;
        // A lower move time shortens the moments still running for good: raising it again
        // must not bring one back to life.
        let move_time = prm(ctx, PM_MOVE_TIME).max(0.05);
        let live = self.moment_count as usize;
        for k in 0..live.min(MOMENTS) {
            let m = &mut self.moments[(live - k) % MOMENTS];
            m.3 = m.3.min(move_time);
        }

        self.note_rate *= (-dt / 2.0).exp();
        let note = inp(ctx, IN_NOTE);
        if note > 0.0 && heard {
            self.push_moment(
                t,
                note.max(0.3),
                prm(ctx, PM_MELODY) * (self.note_rate / 4.0).clamp(0.0, 1.0),
                move_time,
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

        // The mood follows how full and how strong the music is, with hysteresis; it holds in silence.
        if heard {
            let crowd_n = ((crowd_by_energy - 0.25) / 0.75).clamp(0.0, 1.0);
            let score = 0.75 * crowd_n + 0.25 * inp(ctx, IN_ENERGY);
            self.mood = mood_step(self.mood, score);
        }

        let tempo = inp(ctx, IN_TEMPO).max(20.0);
        let beat_len = 60.0 / tempo;
        self.step_age = (self.step_age + dt).min(1000.0);
        self.bar_age = if inp(ctx, IN_BAR_LINE) > 0.5 {
            0.0
        } else {
            (self.bar_age + dt).min(1000.0)
        };
        // The wave starts once this frame's camera is known (below), so it runs the way the
        // camera looks now, not the way it looked a frame ago.
        let mut pending_wave_amp: Option<f32> = None;
        if inp(ctx, IN_HIT) > 0.5 && heard && self.step_age >= 0.5 * beat_len {
            self.count += 1.0;
            self.step_age = 0.0;
            let bar = if self.bar_age < 0.12 { 1.5 } else { 1.0 };
            self.push_moment(
                t,
                mix(0.6, 1.1, inp(ctx, IN_ENERGY)),
                prm(ctx, PM_DANCE) * mix(0.35, 1.0, inp(ctx, IN_ENERGY)) * bar,
                move_time,
            );
            if t - self.waves[0].t >= WAVE_MIN_GAP {
                pending_wave_amp = Some(
                    (mix(0.45, 1.0, inp(ctx, IN_ENERGY))
                        * if self.bar_age < 0.12 { 1.2 } else { 1.0 })
                    .min(1.0),
                );
            }
        }
        let kick_to = (-self.step_age / 0.25).exp();
        self.kick = if reset {
            kick_to
        } else {
            self.kick + (kick_to - self.kick) * (1.0 - (-dt / KICK_SMOOTH).exp())
        };
        if self.kick < 1e-6 {
            self.kick = 0.0;
        }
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
            // Take the pose as it is now, before `side` and `roll_to` change: `pose_now` aims at
            // them, so taking it after would jump the camera in this one frame.
            self.set_off = self.pose_now(t);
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
        self.focal =
            prm(ctx, PM_FOCAL) * pose.turn.3 / (1.0 - BUILD_LEAN * build_at(ctx.inputs, IN_BUILD));

        if let Some(amp) = pending_wave_amp {
            self.waves.rotate_right(1);
            self.waves[0] = Wave {
                t,
                amp,
                s0: self.s,
                dir: if self.cam_fwd.2 >= 0.0 { 1.0 } else { -1.0 },
            };
        }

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
        self.focus_zc = if self.hero_on > 0.5 && self.pos[HERO].3 > 0.0 && self.scr[HERO].3 > 0.0 {
            self.scr[HERO].3
        } else {
            0.0
        };
        self.update_wall_wave(ctx, heard, audible, reset);

        let here = (self.s / SLOT_LEN).floor();
        let base = window_base(self.s, fwd.2);
        let farthest = here + SLOTS as f32 - 5.0;
        if ctx.frame.first {
            self.last_slot = here - SLOTS as f32 - 1.0;
        }
        let mut n = (self.last_slot + 1.0).max(here - SLOTS as f32);
        while n <= farthest {
            let cell = slot_cell(n);
            self.slot_set[cell] = v3(share, crowd_by_energy, self.mood as u8 as f32);
            // The cell is reused by a slot 128 on: its lanes start at rest.
            self.moves[cell * PER..(cell + 1) * PER].fill(ActiveMove::REST);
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

    /// The wall light pulse fires only at a structural boundary, never on a beat, a bar line, a
    /// burst cut or the first frame. Outward (out of the core): the climax look begins, or the
    /// energy lifts into a section. Inward (into the core): the climax look ends, or a section that does
    /// not lift starts. A trigger that comes during a burst waits for it to end (at most
    /// RING_LATCH).
    fn update_wall_wave(&mut self, ctx: &UpdateContext, heard: bool, audible: f32, reset: bool) {
        let t = ctx.frame.time;
        let first = reset;
        let climax = ctx.look.to == 1;
        let look_changed = !first && ctx.look.changes != self.look_changes;
        // Only a real entry into the climax look lifts outward: never a cut inside it.
        let entry_out = !first && climax && !self.was_climax;
        let exit_in = !first && !climax && self.was_climax && look_changed;
        let section_out = !first && ctx.music.cues > 0 && ctx.music.cue >= CUE_LIFT_MIN;
        let section_in = !first
            && ctx.music.cues > 0
            && ctx.music.cue >= CUE_SECTION_MIN
            && ctx.music.cue < CUE_LIFT_MIN;
        self.look_changes = ctx.look.changes;
        self.was_climax = climax;
        let mut want: Option<(f32, bool)> = if entry_out {
            Some((RING_ENTRY_OUT, true))
        } else if exit_in {
            Some((RING_EXIT_IN, false))
        } else if section_out {
            Some((RING_SECTION_OUT, true))
        } else if section_in {
            Some((RING_SECTION_IN, false))
        } else {
            None
        };
        if !heard {
            want = None;
        }
        if self.hero_on > 0.5
            && let Some((w_amp, w_out)) = want
        {
            if t - self.ring_pending_t > RING_LATCH || w_amp >= self.ring_pending {
                self.ring_pending = w_amp;
                self.ring_pending_outward = w_out;
                self.ring_pending_t = t;
            }
            want = None;
        }
        if self.hero_on < 0.5 && self.ring_pending > 0.0 {
            if heard
                && t - self.ring_pending_t <= RING_LATCH
                && want.is_none_or(|(a, _)| self.ring_pending > a)
            {
                want = Some((self.ring_pending, self.ring_pending_outward));
            }
            self.ring_pending = 0.0;
        }
        if let Some((w_amp, w_out)) = want {
            let dir = if self.cam_fwd.2 >= 0.0 { 1.0 } else { -1.0 };
            if t - self.ring.t >= RING_COOLDOWN {
                self.ring = Ring {
                    t,
                    amp: w_amp,
                    dir,
                    outward: w_out,
                };
            } else if t - self.ring.t <= 0.25
                && self.ring.amp > 0.0
                && self.ring.outward == w_out
                && w_amp > self.ring.amp
            {
                // Only a stronger pulse of the same direction lifts the running one: it never
                // restarts it or turns it round, so the cooldown keeps its meaning.
                self.ring.amp = w_amp;
            }
        }
        if audible <= 0.001 {
            // Silence ends the pulse for good while keeping `ring.t` so the cooldown still holds.
            self.ring.amp = 0.0;
        }
        let dur = if self.ring.outward {
            RING_OUT_DUR
        } else {
            RING_IN_DUR
        };
        let age = t - self.ring.t;
        let mut e = if (0.0..=dur).contains(&age) {
            let u = age / dur;
            let fade_out = 1.0 - smoothstep(0.72, 1.0, u);
            self.ring.amp * smoothstep(0.0, RING_ATTACK, age) * fade_out * audible.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if e < 0.004 {
            e = 0.0;
        }
        self.ring_e = if e > 0.0 {
            if self.ring.outward { e } else { -e }
        } else {
            0.0
        };
        self.ring_z = if e > 0.0 {
            let u = (age / dur).clamp(0.0, 1.0);
            let dist = if self.ring.outward {
                RING_OUT_FAR * (RING_OUT_NEAR / RING_OUT_FAR).powf(u)
            } else {
                RING_IN_NEAR * (RING_IN_FAR / RING_IN_NEAR).powf(u)
            };
            self.s + self.ring.dir * dist
        } else {
            0.0
        };
    }

    fn to_state_vec(&self) -> Vec<f32> {
        let csr_len: usize = self.tile_n.iter().map(|&n| n as usize).sum();
        let mut out = Vec::with_capacity(4280 + csr_len);
        // 0..4: phase, turn, colour, focal
        out.extend_from_slice(&[self.phase, self.turn_val, self.colour, self.focal]);
        // 4..20: cam_pos, cam_fwd, cam_right, cam_up (vec4 each)
        // The spare .w lanes carry: cam_pos.w = wall wave z, cam_fwd.w = hero focus depth,
        // cam_right.w = signed wall wave strength
        // (+ outward, - inward, 0 off); cam_up.w stays 0.
        out.extend_from_slice(&[self.cam_pos.0, self.cam_pos.1, self.cam_pos.2, self.ring_z]);
        out.extend_from_slice(&[
            self.cam_fwd.0,
            self.cam_fwd.1,
            self.cam_fwd.2,
            self.focus_zc,
        ]);
        out.extend_from_slice(&[
            self.cam_right.0,
            self.cam_right.1,
            self.cam_right.2,
            self.ring_e,
        ]);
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
    use super::*;
    use crate::builtin;
    use crate::rhythm::Rhythm;
    use crate::scene::inputs::MusicValues;
    use crate::scene::rv::{FrameInfo, LookInfo, ShotInfo};
    use crate::scene::{DeviceTier, FrameInput, Scene, SongChart};
    use std::time::Instant;

    const PARAMS: [f32; 29] = [
        6.0, 1.0, 0.6, 0.0, 0.8, 0.35, 0.3, 0.15, 0.6, 0.75, 1.0, 1.4, 0.25, 0.4, 0.5, 1.6, 8.0,
        1.0, 0.2, 0.25, 0.25, 1.0, 1.0, 0.15, 0.2, 0.86, 0.65, 4.0, 1.0,
    ];
    const ASPECT: f32 = 16.0 / 9.0;

    /// One scripted frame: the inputs `[hit, note, bar, audible, energy, flight, crowd, tempo, meter]`.
    /// `hit`, `note`, `bar` and the music events are cleared before every frame; the rest stays.
    #[derive(Clone)]
    struct Fr {
        inputs: [f32; 9],
        shot: ShotInfo,
        look: LookInfo,
        music: MusicValues,
        quality: f32,
        content: f32,
    }

    impl Fr {
        fn hit(&mut self) {
            self.inputs[IN_HIT] = 1.0;
            self.music.beats = 1;
            self.music.hit = 1.0;
        }
    }

    struct Rig {
        st: EmojiTunnelState,
        fr: Fr,
        i: u32,
        out: Vec<f32>,
        reseek: bool,
        fps: f32,
        /// Song time of the frame; the song stays at 0 unless a test moves it.
        song: f32,
        /// Parameter overrides, `(index, value)`.
        set: Vec<(usize, f32)>,
    }

    impl Rig {
        fn new() -> Self {
            Self {
                st: EmojiTunnelState::default(),
                fr: Fr {
                    inputs: [0.0, 0.0, 0.0, 1.0, 0.5, 1.0, 0.6, 120.0, 4.0],
                    shot: ShotInfo::default(),
                    look: LookInfo::default(),
                    music: MusicValues::default(),
                    quality: 1.0,
                    content: 0.0,
                },
                i: 0,
                out: Vec::new(),
                reseek: false,
                fps: 60.0,
                song: 0.0,
                set: Vec::new(),
            }
        }

        fn step(&mut self, script: &mut impl FnMut(u32, &mut Fr)) {
            self.fr.music = MusicValues::default();
            self.fr.inputs[IN_HIT] = 0.0;
            self.fr.inputs[IN_NOTE] = 0.0;
            self.fr.inputs[IN_BAR_LINE] = 0.0;
            script(self.i, &mut self.fr);
            let mut params = PARAMS;
            params[PM_CONTENT] = self.fr.content;
            for &(k, v) in &self.set {
                params[k] = v;
            }
            let mut post = Vec::new();
            let mut ctx = UpdateContext {
                frame: FrameInfo {
                    time: self.i as f32 / self.fps,
                    dt: 1.0 / self.fps,
                    index: self.i + 1,
                    first: self.i == 0 || self.reseek,
                    resolution: v2(1280.0, 720.0),
                    aspect: ASPECT,
                    seed: self.i * 31 + 7,
                    accent: v4(0.3, 0.6, 0.9, 1.0),
                    covers: 0,
                    quality: self.fr.quality,
                    tier: DeviceTier::T3,
                    song: self.song,
                    song_seed: 42,
                },
                music: &self.fr.music,
                inputs: &self.fr.inputs,
                params: &params,
                shot: self.fr.shot,
                look: self.fr.look,
                spectrum: &[],
                waveform: &[],
                post: &mut post,
                chart: None,
                surface: None,
                cover_bytes: None,
                lyrics: None,
            };
            self.out = self.st.update(&mut ctx);
            self.i += 1;
        }

        fn run(&mut self, frames: u32, mut script: impl FnMut(u32, &mut Fr)) {
            for _ in 0..frames {
                self.step(&mut script);
            }
        }
    }

    fn lane(s: &[f32], base: usize, i: usize, k: usize) -> f32 {
        s[base + 4 * i + k]
    }
    const POS: usize = 132;
    const RX: usize = 904;
    const RY: usize = 1676;
    const RZ: usize = 2448;
    const SCR: usize = 3220;

    /// Emoji items of a state: (item index, slot, picture).
    fn emoji_items(s: &[f32]) -> Vec<(usize, f32, f32)> {
        (0..HERO)
            .filter(|&i| (lane(s, RX, i, 3) / 10.0).floor() == EMOJI)
            .map(|i| {
                (
                    i,
                    (lane(s, POS, i, 2) / SLOT_LEN).floor(),
                    lane(s, RZ, i, 3),
                )
            })
            .collect()
    }

    fn in_pool(pic: f32, mood: Mood) -> bool {
        match mood {
            Mood::Quiet => pic < 24.0,
            Mood::Normal => (24.0..48.0).contains(&pic) || pic < 8.0,
            Mood::High => (48.0..64.0).contains(&pic) || (24.0..30.0).contains(&pic),
        }
    }

    /// Invariant 3: every tile is nearest first, within its cap, and keeps the nearest items.
    fn assert_tiles_nearest_first(s: &[f32], quality: f32, what: &str) {
        let cap = if quality < 0.30 {
            8
        } else if quality < 0.60 {
            16
        } else {
            LIST
        };
        let mut lists: Vec<Vec<usize>> = Vec::new();
        for k in 0..TILES {
            let off = s[3992 + 2 * k] as usize;
            // meta.y packs `solid + fx * 64`; the list is [solids by zc | SPARK/LIGHT].
            let packed = s[3992 + 2 * k + 1].round() as usize;
            let (solid, fx) = (packed % 64, packed / 64);
            let n = solid + fx;
            assert!(n <= cap, "{what}: tile {k} holds {n} > cap {cap}");
            let list: Vec<usize> = (0..n).map(|j| s[4280 + off + j] as usize).collect();
            let kind = |i: usize| (lane(s, RX, i, 3) / 10.0).floor();
            let zs: Vec<f32> = list[..solid].iter().map(|&i| lane(s, SCR, i, 3)).collect();
            assert!(
                zs.windows(2).all(|w| w[0] <= w[1]),
                "{what}: tile {k} is not nearest first: {zs:?}"
            );
            assert!(
                list[..solid]
                    .iter()
                    .all(|&i| kind(i) != SPARK && kind(i) != LIGHT),
                "{what}: tile {k} has a SPARK/LIGHT in its solid partition"
            );
            assert!(
                list[solid..]
                    .iter()
                    .all(|&i| kind(i) == SPARK || kind(i) == LIGHT),
                "{what}: tile {k} has a solid in its fx partition"
            );
            // A non-close-up emoji nearer than EMOJI_NEAR_FADE is invisible: never listed.
            for &i in &list {
                if (lane(s, RX, i, 3) / 10.0).floor() == EMOJI && i != HERO {
                    assert!(
                        lane(s, SCR, i, 3) > EMOJI_NEAR_FADE,
                        "{what}: item {i} listed"
                    );
                }
            }
            lists.push(list);
        }
        for i in 0..ITEMS {
            let (cx, cy, rad, zc) = (
                lane(s, SCR, i, 0),
                lane(s, SCR, i, 1),
                lane(s, SCR, i, 2),
                lane(s, SCR, i, 3),
            );
            if rad <= 0.0 || cx.abs() - rad > ASPECT * 0.5 || cy.abs() - rad > 0.5 {
                continue;
            }
            let lo = screen_uv(v2(cx - rad, cy + rad), ASPECT);
            let hi = screen_uv(v2(cx + rad, cy - rad), ASPECT);
            let x0 = (lo.0 * TX as f32).floor().clamp(0.0, (TX - 1) as f32) as usize;
            let x1 = (hi.0 * TX as f32).floor().clamp(0.0, (TX - 1) as f32) as usize;
            let y0 = (lo.1 * TY as f32).floor().clamp(0.0, (TY - 1) as f32) as usize;
            let y1 = (hi.1 * TY as f32).floor().clamp(0.0, (TY - 1) as f32) as usize;
            for ty in y0..=y1 {
                for tx in x0..=x1 {
                    let list = &lists[ty * TX + tx];
                    if list.contains(&i) {
                        continue;
                    }
                    assert_eq!(
                        list.len(),
                        cap,
                        "{what}: item {i} missing from a tile with room"
                    );
                    let farthest = list
                        .iter()
                        .map(|&j| lane(s, SCR, j, 3))
                        .fold(f32::MIN, f32::max);
                    assert!(
                        zc >= farthest,
                        "{what}: dropped item {i} (zc {zc}) is nearer than a kept one ({farthest})"
                    );
                }
            }
        }
    }

    #[test]
    fn tiles_are_nearest_first_and_keep_the_nearest() {
        for quality in [1.0, 0.5, 0.2] {
            for view in [0u32, 5, 6, 7, 8, 9] {
                let mut rig = Rig::new();
                rig.fr.quality = quality;
                rig.fr.shot.index = view;
                rig.run(90, |i, fr| {
                    if i % 20 == 0 {
                        fr.hit();
                    }
                });
                assert_tiles_nearest_first(&rig.out, quality, &format!("q {quality} view {view}"));
            }
        }
        // Looking back (view 5 turns the camera about 160 degrees), with a crowd.
        let mut rig = Rig::new();
        rig.fr.shot.index = 5;
        rig.fr.inputs[IN_CROWD_BY_ENERGY] = 1.0;
        rig.run(60, |_, _| {});
        assert!(rig.st.cam_fwd.2 < 0.0, "view 5 looks back");
        assert_tiles_nearest_first(&rig.out, 1.0, "looking back");
    }

    #[test]
    fn mood_is_stamped_once_at_the_far_end() {
        let mut rig = Rig::new();
        rig.fr.inputs[IN_CROWD_BY_ENERGY] = 0.3;
        rig.fr.inputs[IN_ENERGY] = 0.0;
        rig.run(180, |_, _| {});
        assert_eq!(rig.st.mood, Mood::Quiet);
        let quiet = emoji_items(&rig.out);
        assert!(!quiet.is_empty(), "the quiet tunnel has emoji");
        assert!(quiet.iter().all(|&(_, _, pic)| pic < 24.0));

        let before = rig.st.last_slot;
        rig.fr.inputs[IN_CROWD_BY_ENERGY] = 1.0;
        rig.fr.inputs[IN_ENERGY] = 1.0;
        rig.run(2, |_, _| {});
        assert_eq!(rig.st.mood, Mood::High, "two frames climb two tiers");
        let after = rig.st.last_slot;
        rig.run(300, |_, _| {});
        let mut old = 0;
        let mut new = 0;
        for (_, slot, pic) in emoji_items(&rig.out) {
            if slot <= before {
                old += 1;
                assert!(pic < 24.0, "slot {slot} was given before the change");
            } else if slot > after {
                new += 1;
                assert!(in_pool(pic, Mood::High), "slot {slot} came after: {pic}");
            }
        }
        assert!(old > 0 && new > 0, "old {old}, new {new}");
    }

    #[test]
    fn mood_step_hysteresis() {
        for (edge, from, to) in [
            (0.40, Mood::Quiet, Mood::Normal),
            (0.74, Mood::Normal, Mood::High),
        ] {
            let mut m = from;
            let mut changes = 0;
            for k in 0..200 {
                let score = edge + if k % 2 == 0 { 0.03 } else { -0.03 };
                let next = mood_step(m, score);
                changes += (next != m) as u32;
                m = next;
            }
            assert_eq!(m, to);
            assert_eq!(changes, 1, "around {edge}");
        }
        for (edge, from, to) in [
            (0.32, Mood::Normal, Mood::Quiet),
            (0.66, Mood::High, Mood::Normal),
        ] {
            let mut m = from;
            let mut changes = 0;
            for k in 0..200 {
                let score = edge + if k % 2 == 0 { 0.03 } else { -0.03 };
                let next = mood_step(m, score);
                changes += (next != m) as u32;
                m = next;
            }
            assert_eq!(m, to);
            assert_eq!(changes, 1, "around {edge}");
        }
        // One tier a frame at most.
        assert_eq!(mood_step(Mood::Quiet, 1.0), Mood::Normal);
        assert_eq!(mood_step(Mood::High, 0.0), Mood::Normal);
    }

    #[test]
    fn emoji_pictures_follow_their_pool() {
        for mood in [Mood::Quiet, Mood::Normal, Mood::High] {
            let mut seen = [false; 64];
            for n in 0..10_000 {
                let id = v2((n / 3) as f32 - 100.0, (n % 3) as f32 * 17.0);
                let pic = emoji_picture(id, mood);
                assert!(pic.fract() == 0.0 && (0.0..64.0).contains(&pic));
                assert!(in_pool(pic, mood), "{mood:?} drew {pic}");
                seen[pic as usize] = true;
            }
            let expected = (0..64).filter(|&p| in_pool(p as f32, mood)).count();
            assert_eq!(seen.iter().filter(|&&b| b).count(), expected, "{mood:?}");
        }
        // Badges keep their crest formula.
        let id = v2(7.0, 17.0);
        assert_eq!(
            picture_of(id, BADGE, Mood::High),
            (hash2(id + V2::splat(13.1)) * CRESTS).floor()
        );
    }

    #[test]
    fn beat_waves_are_at_most_three_a_second() {
        let mut rig = Rig::new();
        rig.fr.inputs[IN_TEMPO] = 1000.0;
        let mut starts = Vec::new();
        let mut last = rig.st.waves[0].t;
        for _ in 0..600 {
            rig.step(&mut |_, fr| fr.hit());
            if rig.st.waves[0].t != last {
                last = rig.st.waves[0].t;
                starts.push(last);
            }
        }
        assert!(starts.len() >= 20 && starts.len() <= 30, "{}", starts.len());
        assert!(
            starts
                .windows(2)
                .all(|w| w[1] - w[0] >= WAVE_MIN_GAP - 1e-4),
            "{starts:?}"
        );
    }

    #[test]
    fn a_fast_beat_never_cuts_a_running_wave_short() {
        let mut rig = Rig::new();
        rig.fr.inputs[IN_TEMPO] = 1000.0;
        rig.fr.inputs[IN_ENERGY] = 1.0;
        let mut first: Option<Wave> = None;
        let mut starts = 0;
        let mut last = rig.st.waves[0].t;
        let mut open_frames = 0;
        // A beat every 0.35 s, just over WAVE_MIN_GAP.
        for _ in 0..240 {
            rig.step(&mut |n, fr| {
                if n % 21 == 5 {
                    fr.hit();
                }
            });
            if rig.st.waves[0].t != last {
                last = rig.st.waves[0].t;
                starts += 1;
                first.get_or_insert(rig.st.waves[0]);
            }
            let Some(w) = first else { continue };
            // 19.4 m on, the window of the first wave opens 0.4 s after its beat and lasts to
            // 0.85 s: past the third beat (0.70 s), which took its slot when there were two.
            let z = w.s0 + w.dir * 19.4;
            let t = rig.i as f32 / 60.0 - 1.0 / 60.0;
            if expression_window(&w, z, t) {
                open_frames += 1;
                assert!(
                    rig.st.waves.iter().any(|s| s.t == w.t),
                    "the first wave was evicted at {t}"
                );
            }
        }
        assert!(starts >= 4, "{starts}");
        assert!(open_frames >= 25, "the window ran {open_frames} frames");
    }

    #[test]
    fn wave_pop_is_smooth_and_bounded() {
        for dir in [1.0, -1.0] {
            let w = Wave {
                t: 1.0,
                amp: 1.0,
                s0: 10.0,
                dir,
            };
            let mut peak = 0.0f32;
            for zi in -40..160 {
                let z = 10.0 + zi as f32 * 0.5 * dir;
                let mut prev = wave_pop(&w, z, 0.5);
                for ti in 0..=240 {
                    let t = 0.5 + ti as f32 / 60.0;
                    let pop = wave_pop(&w, z, t);
                    assert!((0.0..=1.0).contains(&pop), "{pop}");
                    assert!(
                        (pop - prev).abs() <= 0.35,
                        "jump {prev} -> {pop} at z {z} t {t}"
                    );
                    peak = peak.max(pop);
                    prev = pop;
                }
            }
            assert!(peak > 0.5, "the wave does lift something: {peak}");
        }
    }

    #[test]
    fn expression_pop_table_and_hold() {
        for pic in 0..64u32 {
            let quiet = pop_target(pic, Mood::Quiet);
            assert_eq!(quiet, (pic == 22).then_some(23), "quiet {pic}");
            for mood in [Mood::Normal, Mood::High] {
                let want = match pic {
                    22 | 23 | 30 => Some(48),
                    31 => Some(49),
                    32 => Some(50),
                    33 => Some(61),
                    _ => None,
                };
                assert_eq!(pop_target(pic, mood), want, "{mood:?} {pic}");
            }
        }
        assert_eq!(shown_picture(22.0, Mood::Quiet, true), 23.0);
        assert_eq!(shown_picture(22.0, Mood::Quiet, false), 22.0);
        assert_eq!(shown_picture(5.0, Mood::High, true), 5.0);

        // One on-off window per wave, as long as EXPR_HOLD, at any depth it passes.
        for z in [8.0, 20.0, 31.0] {
            let w = Wave {
                t: 2.0,
                amp: 1.0,
                s0: 5.0,
                dir: 1.0,
            };
            let mut rises = 0;
            let mut on_frames = 0;
            let mut prev = false;
            for k in 0..600 {
                let on = expression_window(&w, z, 1.9 + k as f32 / 60.0);
                rises += (on && !prev) as u32;
                on_frames += on as u32;
                prev = on;
            }
            assert_eq!(rises, 1, "z {z}");
            let seconds = on_frames as f32 / 60.0;
            assert!(
                (EXPR_HOLD - 0.03..=EXPR_HOLD + 0.03).contains(&seconds),
                "{seconds}"
            );
        }
        // Too far and the wave has faded: no pop at all.
        let w = Wave {
            t: 0.0,
            amp: 0.6,
            s0: 0.0,
            dir: 1.0,
        };
        assert!(!(0..600).any(|k| expression_window(&w, 40.0, k as f32 / 60.0)));
        // The close-up pops after its first half beat.
        assert!(!hero_pops(1.0, 0.49));
        assert!(hero_pops(1.0, 0.5));
        assert!(!hero_pops(0.0, 1.0));

        // The live close-up: a calm face for the first half beat, then the pop.
        let mut found = false;
        for n in 0..400 {
            let mut rig = Rig::new();
            rig.fr.shot.index = 6;
            rig.fr.shot.seed = n as f32 / 400.0;
            rig.step(&mut |_, _| {});
            let base = emoji_picture(rig.st.hero_id, rig.st.hero_mood);
            if pop_target(base as u32, rig.st.hero_mood.max(Mood::Normal)).is_none() {
                continue;
            }
            found = true;
            let mut calm = 0;
            let mut popped = 0;
            for _ in 0..90 {
                rig.step(&mut |_, _| {});
                let shown = lane(&rig.out, RZ, HERO, 3);
                if rig.st.hero_push < 0.5 {
                    calm += 1;
                    assert_eq!(shown, base);
                } else {
                    popped += 1;
                    assert_eq!(
                        shown,
                        shown_picture(base, rig.st.hero_mood.max(Mood::Normal), true)
                    );
                    assert_ne!(shown, base);
                }
            }
            assert!(calm > 3 && popped > 3, "calm {calm}, popped {popped}");
            break;
        }
        assert!(found, "no shot seed gave a close-up that can pop");
    }

    #[test]
    fn silence_freezes_everything() {
        let mut rig = Rig::new();
        rig.fr.inputs[IN_AUDIBLE] = 0.0;
        rig.fr.inputs[IN_FLIGHT] = 0.0;
        rig.fr.inputs[IN_CROWD_BY_ENERGY] = 1.0;
        rig.run(180, |i, fr| {
            if i % 10 == 0 {
                fr.hit();
            }
        });
        let before = rig.out.clone();
        rig.run(1, |_, _| {});
        assert_eq!(&rig.out[POS..4280], &before[POS..4280]);
        assert_eq!(&rig.out[0..20], &before[0..20]);
        for k in [7, 11, 15, 19] {
            assert_eq!(rig.out[k], 0.0, "state {k}");
        }
        assert!(
            emoji_items(&rig.out)
                .iter()
                .all(|&(i, _, _)| lane(&rig.out, RY, i, 3) == 0.0)
        );
        assert!(!emoji_items(&rig.out).is_empty());
    }

    #[test]
    fn hero_focus_lane() {
        for view in [6u32, 7, 8, 9] {
            let mut rig = Rig::new();
            rig.fr.shot.index = view;
            rig.run(30, |_, _| {});
            let zc = lane(&rig.out, SCR, HERO, 3);
            assert!(zc > 0.0, "view {view}");
            assert_eq!(rig.out[11], zc, "view {view}");
        }
        for view in [0u32, 3, 5] {
            let mut rig = Rig::new();
            rig.fr.shot.index = view;
            rig.run(30, |_, _| {});
            assert_eq!(rig.out[11], 0.0, "view {view}");
        }
    }

    fn look(to: u32, changes: u32) -> LookInfo {
        LookInfo {
            prev: 1 - to.min(1),
            to,
            mix: 0.0,
            changes,
        }
    }

    fn cue_frame(cue: f32) -> impl FnMut(u32, &mut Fr) {
        move |_, fr| {
            fr.music.cues = 1;
            fr.music.cue = cue;
        }
    }

    /// Distance of the pulse front from the camera, for each frame the pulse is visible.
    fn track(rig: &mut Rig, frames: u32) -> Vec<f32> {
        let mut d = Vec::new();
        for _ in 0..frames {
            rig.step(&mut |_, _| {});
            if rig.out[15] != 0.0 {
                d.push((rig.out[7] - rig.st.cam_pos.2).abs());
            }
        }
        d
    }

    fn strictly(d: &[f32], increasing: bool) -> bool {
        d.len() > 5
            && d.windows(2)
                .all(|w| if increasing { w[1] > w[0] } else { w[1] < w[0] })
    }

    /// After `setup` and 30 quiet frames, runs `trigger`; returns what fired, `(amp, outward)`.
    fn fired(setup: impl FnOnce(&mut Rig), trigger: impl FnOnce(&mut Rig)) -> Option<(f32, bool)> {
        let mut rig = Rig::new();
        setup(&mut rig);
        rig.run(30, |_, _| {});
        trigger(&mut rig);
        (rig.st.ring.t > -100.0).then_some((rig.st.ring.amp, rig.st.ring.outward))
    }

    fn cut(rig: &mut Rig, hard: u32) {
        rig.fr.shot = ShotInfo {
            index: 2,
            cuts: rig.fr.shot.cuts + 1,
            hard,
            length: 4.0,
            ..ShotInfo::default()
        };
    }

    #[test]
    fn wall_wave_direction_truth_table() {
        let out = |a: f32| Some((a, true));
        let inward = |a: f32| Some((a, false));

        // T1 entry into the climax look.
        let r = fired(
            |g| g.fr.look = look(0, 1),
            |g| {
                g.fr.look = look(1, 2);
                g.step(&mut |_, _| {});
            },
        );
        assert_eq!(r, out(1.0), "T1");
        // T2 a hard cut inside the climax look fires nothing.
        let r = fired(
            |g| g.fr.look = look(1, 5),
            |g| {
                cut(g, 1);
                g.step(&mut |_, _| {});
            },
        );
        assert_eq!(r, None, "T2");
        // T3 / T4 / T5: a cue in the same frame as a cut inside the climax is the cue's.
        let with_cue = |c: f32, hard: u32| {
            let mut rig = Rig::new();
            rig.fr.look = look(1, 5);
            rig.run(30, |_, _| {});
            cut(&mut rig, hard);
            rig.step(&mut cue_frame(c));
            (rig.st.ring.t > -100.0).then_some((rig.st.ring.amp, rig.st.ring.outward))
        };
        assert_eq!(with_cue(0.5, 1), inward(0.50), "T3");
        assert_eq!(with_cue(1.0, 1), out(0.62), "T4");
        assert_eq!(with_cue(0.5, 0), inward(0.50), "T5");
        // T6 Scene Lab holds the climax look again: not an entry.
        let r = fired(
            |g| g.fr.look = look(1, 5),
            |g| {
                g.fr.look = look(1, 6);
                g.step(&mut |_, _| {});
            },
        );
        assert_eq!(r, None, "T6");
        // T7 leaving the climax look.
        let r = fired(
            |g| g.fr.look = look(1, 5),
            |g| {
                g.fr.look = look(0, 6);
                g.step(&mut |_, _| {});
            },
        );
        assert_eq!(r, inward(0.72), "T7");
        // T8 grey to grey.
        let r = fired(
            |g| g.fr.look = look(0, 1),
            |g| {
                g.fr.look = look(0, 2);
                g.step(&mut |_, _| {});
            },
        );
        assert_eq!(r, None, "T8");
        // T9 / T10 priorities: entry beats a cue, exit beats a cue.
        let mut rig = Rig::new();
        rig.fr.look = look(0, 1);
        rig.run(30, |_, _| {});
        rig.fr.look = look(1, 2);
        rig.step(&mut cue_frame(0.5));
        assert_eq!((rig.st.ring.amp, rig.st.ring.outward), (1.0, true), "T9");
        let mut rig = Rig::new();
        rig.fr.look = look(1, 5);
        rig.run(30, |_, _| {});
        rig.fr.look = look(0, 6);
        rig.step(&mut cue_frame(1.0));
        assert_eq!((rig.st.ring.amp, rig.st.ring.outward), (0.72, false), "T10");
        // T11..T14 cue boundaries.
        for (cue_v, want, id) in [
            (0.85, out(0.62), "T11"),
            (0.8499, inward(0.50), "T12"),
            (0.45, inward(0.50), "T13"),
            (0.4499, None, "T14"),
        ] {
            let mut rig = Rig::new();
            rig.run(30, |_, _| {});
            rig.step(&mut cue_frame(cue_v));
            let got = (rig.st.ring.t > -100.0).then_some((rig.st.ring.amp, rig.st.ring.outward));
            assert_eq!(got, want, "{id}");
        }
        // T15 an envelope with no cue event.
        let mut rig = Rig::new();
        rig.run(30, |_, _| {});
        rig.step(&mut |_, fr| {
            fr.music.cues = 0;
            fr.music.cue = 1.0;
        });
        assert!(rig.st.ring.t < -100.0, "T15");
        // T16 the first frame never fires, whatever the triggers.
        for (to, cue_v) in [(0, 0.0), (1, 0.0), (1, 1.0), (0, 0.5)] {
            let mut rig = Rig::new();
            rig.fr.look = look(to, 5);
            cut(&mut rig, 1);
            rig.step(&mut cue_frame(cue_v));
            assert!(rig.st.ring.t < -100.0, "T16 look {to} cue {cue_v}");
        }
        // T17 not heard: nothing fires and nothing is latched.
        let mut rig = Rig::new();
        rig.fr.inputs[IN_AUDIBLE] = 0.1;
        rig.fr.look = look(0, 1);
        rig.run(30, |_, _| {});
        rig.fr.look = look(1, 2);
        rig.run(3, |_, _| {});
        assert!(rig.st.ring.t < -100.0, "T17");
        assert_eq!(rig.st.ring_pending, 0.0, "T17 latch");
        // T18 entering the climax look during a burst fires at its end, outward and full.
        let mut rig = Rig::new();
        rig.fr.shot.index = 7;
        rig.run(10, |_, _| {});
        rig.fr.look = look(1, 1);
        rig.run(60, |_, _| {});
        assert!(rig.st.ring.t < -100.0, "T18 waits");
        rig.fr.shot = ShotInfo {
            index: 0,
            cuts: 1,
            hard: 1,
            length: 4.0,
            ..rig.fr.shot
        };
        rig.run(3, |_, _| {});
        assert_eq!((rig.st.ring.amp, rig.st.ring.outward), (1.0, true), "T18");
        // T19 a burst inside the climax look ends with a hard cut: nothing fires.
        let mut rig = Rig::new();
        rig.fr.look = look(1, 5);
        rig.fr.shot.index = 7;
        rig.run(60, |_, _| {});
        rig.fr.shot = ShotInfo {
            index: 0,
            cuts: 1,
            hard: 1,
            length: 4.0,
            ..rig.fr.shot
        };
        rig.run(60, |_, _| {});
        assert!(rig.st.ring.t < -100.0, "T19");
    }

    #[test]
    fn wall_wave_fires_only_on_structural_boundaries() {
        // (a) The first frame never fires, whatever the look.
        for to in [0, 1] {
            let mut rig = Rig::new();
            rig.fr.look = look(to, 5);
            rig.run(1, |_, _| {});
            assert_eq!(rig.out[15], 0.0);
            assert!(rig.st.ring.t < -100.0);
        }

        // (b) A look change into the climax look fires outward: the front comes from far to near.
        let mut rig = Rig::new();
        rig.run(60, |_, _| {});
        rig.fr.look = look(1, 1);
        rig.step(&mut |_, _| {});
        assert_eq!(rig.st.ring.amp, RING_ENTRY_OUT);
        assert!(rig.st.ring.outward);
        let d = track(&mut rig, 60);
        assert!(strictly(&d, false), "outward front closes in: {d:?}");

        // (b2) Leaving the climax look fires inward: the front goes from the rim to the core.
        let mut rig = Rig::new();
        rig.fr.look = look(1, 5);
        rig.run(200, |_, _| {});
        rig.fr.look = look(0, 6);
        rig.step(&mut |_, _| {});
        assert_eq!(rig.st.ring.amp, RING_EXIT_IN);
        assert!(!rig.st.ring.outward);
        let d = track(&mut rig, 60);
        assert!(strictly(&d, true), "inward front draws away: {d:?}");
        // A change between two non-climax looks is not an exit.
        let mut rig = Rig::new();
        rig.run(60, |_, _| {});
        rig.fr.look = look(0, 1);
        rig.run(30, |_, _| {});
        assert!(rig.st.ring.t < -100.0);

        // (c) Twenty seconds of hits and bar lines in the climax never fire.
        let mut rig = Rig::new();
        rig.fr.look = look(1, 5);
        let mut peak_abs = 0.0f32;
        for _ in 0..1200 {
            rig.step(&mut |i, fr| {
                if i % 30 == 0 {
                    fr.hit();
                }
                if i % 120 == 0 {
                    fr.inputs[IN_BAR_LINE] = 1.0;
                }
            });
            peak_abs = peak_abs.max(rig.out[15].abs());
        }
        assert_eq!(peak_abs, 0.0);

        // (d) A section cue picks the direction: a rise (1.0) goes out, a chart section start
        // (0.5) goes in, a fallback cue (0.3) does nothing.
        for (cue, want) in [
            (1.0, Some((RING_SECTION_OUT, true))),
            (0.5, Some((RING_SECTION_IN, false))),
            (0.3, None),
        ] {
            let mut rig = Rig::new();
            rig.run(30, |_, _| {});
            rig.step(&mut cue_frame(cue));
            match want {
                Some((a, out)) => {
                    assert_eq!(rig.st.ring.amp, a, "cue {cue}");
                    assert_eq!(rig.st.ring.outward, out, "cue {cue}");
                    rig.run(6, |_, _| {});
                    assert!(rig.out[15] != 0.0, "cue {cue}");
                    assert_eq!(rig.out[15] > 0.0, out, "cue {cue}");
                }
                None => assert!(rig.st.ring.t < -100.0, "cue {cue}"),
            }
        }

        // (e) A burst cut (index 7, hard) in the climax look does not fire.
        let mut rig = Rig::new();
        rig.fr.look = look(1, 5);
        rig.run(30, |_, _| {});
        rig.fr.shot = ShotInfo {
            index: 7,
            cuts: 1,
            hard: 1,
            length: 2.0,
            ..ShotInfo::default()
        };
        rig.run(60, |_, _| {});
        assert!(rig.st.ring.t < -100.0);

        // (e2) A hard cut to an ordinary view inside the climax look fires nothing: only a real
        // entry into the look lifts outward.
        let mut rig = Rig::new();
        rig.fr.look = look(1, 5);
        rig.run(30, |_, _| {});
        rig.fr.shot = ShotInfo {
            index: 2,
            cuts: 1,
            hard: 1,
            length: 4.0,
            ..ShotInfo::default()
        };
        rig.run(2, |_, _| {});
        assert!(rig.st.ring.t < -100.0);

        // (f) Not heard: nothing. Going quiet while it runs clears it at once.
        let mut rig = Rig::new();
        rig.fr.inputs[IN_AUDIBLE] = 0.1;
        rig.run(30, |_, _| {});
        rig.step(&mut cue_frame(1.0));
        assert!(rig.st.ring.t < -100.0);
        let mut rig = Rig::new();
        rig.run(30, |_, _| {});
        rig.step(&mut cue_frame(1.0));
        rig.run(12, |_, _| {});
        assert!(rig.out[15] != 0.0);
        rig.fr.inputs[IN_AUDIBLE] = 0.0;
        rig.run(1, |_, _| {});
        assert_eq!(rig.out[15], 0.0);
        assert_eq!(rig.out[7], 0.0);

        // (f2) Silence ends a running pulse; it does not come back when the sound does.
        let mut rig = Rig::new();
        rig.run(30, |_, _| {});
        rig.step(&mut cue_frame(1.0));
        rig.run(12, |_, _| {});
        rig.fr.inputs[IN_AUDIBLE] = 0.0;
        rig.run(1, |_, _| {});
        rig.fr.inputs[IN_AUDIBLE] = 1.0;
        rig.run(6, |_, _| {});
        assert_eq!(rig.out[15], 0.0);
        // A new trigger still inside the cooldown does not light it again either.
        rig.step(&mut cue_frame(1.0));
        rig.run(6, |_, _| {});
        assert_eq!(rig.out[15], 0.0);

        // (g) The cooldown holds for both directions; a stronger trigger within 0.25 s only lifts
        // a pulse of the same direction.
        let mut rig = Rig::new();
        rig.run(30, |_, _| {});
        rig.step(&mut cue_frame(0.5));
        let first = rig.st.ring.t;
        rig.run(59, |_, _| {});
        rig.step(&mut cue_frame(1.0));
        assert_eq!(rig.st.ring.t, first);
        assert!(!rig.st.ring.outward);
        rig.run(60, |_, _| {});
        rig.step(&mut cue_frame(1.0));
        assert!(rig.st.ring.t > first, "after the cooldown it fires again");
        assert!(rig.st.ring.outward);
        let mut rig = Rig::new();
        rig.run(30, |_, _| {});
        rig.step(&mut cue_frame(1.0));
        rig.run(59, |_, _| {});
        rig.step(&mut cue_frame(0.5));
        assert!(rig.st.ring.outward);
        assert_eq!(rig.st.ring.amp, RING_SECTION_OUT);
        let mut rig = Rig::new();
        rig.run(30, |_, _| {});
        rig.step(&mut cue_frame(0.5));
        let t0 = rig.st.ring.t;
        rig.run(5, |_, _| {});
        rig.fr.look = look(1, 1);
        rig.step(&mut |_, _| {});
        assert_eq!(
            rig.st.ring.t, t0,
            "the opposite way is held by the cooldown"
        );
        assert!(!rig.st.ring.outward);
        assert_eq!(rig.st.ring.amp, RING_SECTION_IN);
        // The same way, within 0.25 s, only lifts the strength: the start time stays.
        let mut rig = Rig::new();
        rig.run(30, |_, _| {});
        rig.step(&mut cue_frame(1.0));
        let t0 = rig.st.ring.t;
        rig.run(5, |_, _| {});
        rig.fr.look = look(1, 1);
        rig.step(&mut |_, _| {});
        assert_eq!(rig.st.ring.amp, RING_ENTRY_OUT);
        assert!(rig.st.ring.outward);
        assert_eq!(rig.st.ring.t, t0);

        // A dense run of alternating triggers never starts two pulses closer than the cooldown.
        let mut rig = Rig::new();
        rig.fr.look = look(1, 100);
        let mut n = 100;
        let mut prev = 0.0f32;
        let mut starts: Vec<f32> = Vec::new();
        for _ in 0..900 {
            rig.step(&mut |i, fr| {
                if i > 0 && i % 6 == 0 {
                    match (i / 6) % 3 {
                        0 => cue_frame(0.5)(i, fr),
                        1 => {
                            n += 1;
                            fr.look = look(0, n);
                        }
                        _ => {
                            n += 1;
                            fr.look = look(1, n);
                        }
                    }
                }
            });
            if prev == 0.0 && rig.out[15] != 0.0 {
                starts.push(rig.i as f32 / 60.0);
            }
            prev = rig.out[15];
        }
        assert!(starts.len() > 3);
        for w in starts.windows(2) {
            assert!(w[1] - w[0] >= RING_COOLDOWN - 1e-4, "starts {starts:?}");
        }

        // (h) A change during a burst waits for it to end, with its direction and strength; it
        // is dropped after RING_LATCH.
        for (outward, burst_frames, fires) in [
            (true, 60u32, true),
            (true, 200, false),
            (false, 60, true),
            (false, 200, false),
        ] {
            let mut rig = Rig::new();
            if !outward {
                rig.fr.look = look(1, 5);
            }
            rig.fr.shot.index = 7;
            rig.run(10, |_, _| {});
            rig.fr.look = if outward { look(1, 1) } else { look(0, 6) };
            rig.run(burst_frames, |_, _| {});
            assert!(rig.st.ring.t < -100.0, "nothing during the burst");
            rig.fr.shot = ShotInfo {
                index: 0,
                cuts: 1,
                hard: 1, // leaving a burst is a hard cut; the pending change still fires
                length: 4.0,
                ..rig.fr.shot
            };
            rig.run(3, |_, _| {});
            assert_eq!(
                rig.st.ring.t > -100.0,
                fires,
                "burst of {burst_frames} frames, outward {outward}"
            );
            if fires {
                assert_eq!(rig.st.ring.outward, outward);
                let amp = if outward {
                    RING_ENTRY_OUT
                } else {
                    RING_EXIT_IN
                };
                assert_eq!(rig.st.ring.amp, amp);
            }
        }

        // (h3) A latch older than RING_LATCH does not hide a new, weaker trigger from the end of a
        // long burst.
        let mut rig = Rig::new();
        rig.fr.shot.index = 7;
        rig.run(10, |_, _| {});
        rig.fr.look = look(1, 1);
        rig.run(150, |_, _| {});
        rig.step(&mut cue_frame(0.5));
        rig.run(10, |_, _| {});
        assert!(rig.st.ring.t < -100.0);
        rig.fr.shot = ShotInfo {
            index: 0,
            cuts: 1,
            hard: 1,
            length: 4.0,
            ..rig.fr.shot
        };
        rig.run(3, |_, _| {});
        assert!(rig.st.ring.t > -100.0);
        assert_eq!(rig.st.ring.amp, RING_SECTION_IN);
        assert!(!rig.st.ring.outward);

        // (h4) A seek (first frame) in mid-pulse and mid-latch forgets both and fires nothing.
        let mut rig = Rig::new();
        rig.run(30, |_, _| {});
        rig.step(&mut cue_frame(1.0));
        rig.fr.shot.index = 7;
        rig.fr.shot.cuts += 1;
        rig.run(10, |_, _| {});
        rig.fr.look = look(1, 1);
        rig.run(5, |_, _| {});
        assert!(
            rig.out[15] != 0.0 && rig.st.ring_pending > 0.0,
            "active pulse and pending latch before seek"
        );
        rig.reseek = true;
        rig.step(&mut |_, _| {});
        rig.reseek = false;
        assert!(rig.st.ring.t < -100.0);
        assert_eq!(rig.st.ring_pending, 0.0);
        assert_eq!(rig.out[15], 0.0);
        rig.fr.shot.index = 0;
        rig.fr.shot.cuts += 1;
        rig.run(20, |_, _| {});
        assert_eq!(rig.st.hero_on, 0.0);
        assert!(rig.st.ring.t < -100.0, "the old latch is gone");

        // (h2) In the climax, leaving a burst by a hard cut with no look change is not an entry.
        let mut rig = Rig::new();
        rig.fr.look = look(1, 5);
        rig.fr.shot.index = 7;
        rig.run(60, |_, _| {});
        rig.fr.shot = ShotInfo {
            index: 0,
            cuts: 1,
            hard: 1,
            length: 4.0,
            ..rig.fr.shot
        };
        rig.run(30, |_, _| {});
        assert!(
            rig.st.ring.t < -100.0,
            "leaving a burst is not a climax entry"
        );

        // (i) Both pulses are gone after their life, and run the way the camera looked.
        for cue in [1.0, 0.5] {
            let mut rig = Rig::new();
            rig.run(30, |_, _| {});
            rig.step(&mut cue_frame(cue));
            rig.run(240, |_, _| {});
            assert_eq!(rig.out[15], 0.0);
            assert_eq!(rig.out[7], 0.0);

            let mut back = Rig::new();
            back.fr.shot.index = 5;
            back.run(30, |_, _| {});
            assert!(back.st.cam_fwd.2 < 0.0);
            back.step(&mut cue_frame(cue));
            back.run(6, |_, _| {});
            assert!(back.out[15] != 0.0);
            assert!(
                back.out[7] < back.st.cam_pos.2,
                "looking back, the pulse runs back"
            );
            let d = track(&mut back, 60);
            assert!(strictly(&d, cue < 0.85), "cue {cue}: {d:?}");
        }
    }

    #[test]
    fn beat_waves_run_the_way_the_camera_looks_this_frame() {
        // Frame 0 looking back: the wave already runs back.
        let mut rig = Rig::new();
        rig.fr.shot.index = 5;
        rig.step(&mut |_, fr| fr.hit());
        assert!(rig.st.cam_fwd.2 < 0.0);
        assert_eq!(rig.st.waves[0].dir, -1.0);
        assert_eq!(rig.st.waves[0].s0, rig.st.s);

        // From looking back (view 9) cut to view 0: later waves follow the new facing.
        let cut = |rig: &mut Rig| {
            rig.fr.shot.index = 9;
            rig.run(30, |_, _| {});
            assert!(rig.st.cam_fwd.2 < 0.0);
            rig.fr.shot = ShotInfo {
                index: 0,
                cuts: 1,
                hard: 1,
                length: 4.0,
                ..rig.fr.shot
            };
        };
        let mut rig = Rig::new();
        cut(&mut rig);
        rig.run(40, |_, _| {});
        assert!(rig.st.cam_fwd.2 > 0.0);
        rig.step(&mut |_, fr| fr.hit());
        assert_eq!(rig.st.waves[0].dir, 1.0);

        // On the frame of the cut itself the wave takes that frame's camera, whichever way it is.
        let mut rig = Rig::new();
        cut(&mut rig);
        rig.step(&mut |_, fr| fr.hit());
        let facing = if rig.st.cam_fwd.2 >= 0.0 { 1.0 } else { -1.0 };
        assert_eq!(rig.st.waves[0].dir, facing);
    }

    #[test]
    fn badge_content_keeps_its_crests_and_has_no_emoji() {
        for view in [0u32, 3, 7] {
            let mut rig = Rig::new();
            rig.fr.content = 1.0;
            rig.fr.shot.index = view;
            rig.fr.inputs[IN_CROWD_BY_ENERGY] = 1.0;
            rig.run(90, |i, fr| {
                if i % 20 == 0 {
                    fr.hit();
                }
            });
            let s = &rig.out;
            assert!(
                emoji_items(s).is_empty(),
                "view {view}: no emoji in badge mode"
            );
            let mut badges = 0;
            for i in 0..ITEMS {
                if (lane(s, RX, i, 3) / 10.0).floor() != BADGE || lane(s, POS, i, 3) <= 0.0 {
                    continue;
                }
                badges += 1;
                let crest = lane(s, RZ, i, 3);
                assert!(
                    (0.0..12.0).contains(&crest) || (16.0..28.0).contains(&crest),
                    "crest {crest}"
                );
                let id = if i == HERO {
                    rig.st.hero_id
                } else {
                    let z = lane(s, POS, i, 2) / SLOT_LEN;
                    if (z - z.floor()).abs() < 1e-3 || (z - z.floor()) > 0.999 {
                        continue;
                    }
                    v2(z.floor(), (i % PER) as f32 * 17.0)
                };
                assert_eq!(lane(s, RY, i, 3), look_of(id), "badge {i}");
            }
            assert!(badges > 0, "view {view}: badges are drawn");
            assert_tiles_nearest_first(s, 1.0, &format!("badges view {view}"));
            let total: usize = rig.st.tile_n.iter().map(|&n| n as usize).sum();
            assert_eq!(s.len(), 4280 + total);
        }
    }

    #[test]
    fn state_layout_is_unchanged() {
        let mut rig = Rig::new();
        rig.fr.shot.index = 6;
        rig.run(40, |i, fr| {
            if i % 20 == 0 {
                fr.hit();
            }
        });
        let s = &rig.out;
        let total: usize = rig.st.tile_n.iter().map(|&n| n as usize).sum();
        assert_eq!(s.len(), 4280 + total);
        let mut cursor = 0.0;
        for k in 0..TILES {
            assert_eq!(s[3992 + 2 * k], cursor, "tile {k} offset");
            let packed = s[3992 + 2 * k + 1].round();
            cursor += (packed % 64.0) + (packed / 64.0).floor();
        }
        assert_eq!(s[19], 0.0);
        assert!(s[7].is_finite() && s[11].is_finite() && s[15].is_finite());
        assert_eq!(s[15], 0.0, "no wall pulse without a boundary");
        let dark = colour_made(0);
        assert_eq!(&s[20..23], &[dark.0, dark.1, dark.2]);
        assert_eq!(s[19], 0.0);
        for k in 0..24 {
            assert_eq!(s[20 + 4 * k + 3], 0.0, "colour {k}");
        }
    }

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
                    lyrics: None,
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

    fn lifted_scene() -> (Scene, SongChart) {
        use crate::scene::{fixtures, song_seed};
        use std::sync::Arc;
        let b = builtin::find("Emoji Tunnel").expect("Emoji Tunnel scene");
        let song = SongChart {
            chart: Arc::new(fixtures::chart(&[(0.0, 30.0, 0.2), (30.0, 70.0, 0.9)])),
            seed: song_seed("/music/a.flac"),
        };
        (Scene::load_from(b.source, 48000).unwrap(), song)
    }

    fn scene_frame(
        scene: &mut Scene,
        song: &SongChart,
        wall: f64,
        song_time: f64,
        playing: bool,
    ) -> crate::scene::SceneStep {
        let state = song.chart.at(song_time);
        let rhythm = crate::chart::trusted_rhythm(Rhythm::default(), Some(&state));
        scene.step(
            &FrameInput {
                time: wall,
                rhythm: &rhythm,
                chart: Some(&state),
                song: (song_time, playing),
                song_chart: Some(song),
                song_seed: Some(song.seed),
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
        )
    }

    /// Plays from 20 s into the lift at 30 s until the wall pulse runs; returns (wall, song) time.
    fn play_into_pulse(scene: &mut Scene, song: &SongChart) -> (f64, f64) {
        let mut wall = 0.0;
        while wall < 14.0 {
            let song_time = 20.0 + wall;
            if scene_frame(scene, song, wall, song_time, true).state[15] != 0.0 {
                return (wall, song_time);
            }
            wall += 1.0 / 60.0;
        }
        panic!("the lift starts a wall pulse");
    }

    /// A seek in place (`Scene::step` does not mark the frame `first`) forgets the wall pulse.
    #[test]
    fn a_seek_back_clears_the_wall_pulse_through_scene_step() {
        let (mut scene, song) = lifted_scene();
        let (wall, _) = play_into_pulse(&mut scene, &song);
        let back = scene_frame(&mut scene, &song, wall + 1.0 / 60.0, 5.0, true);
        assert!(!back.first_frame);
        assert_eq!(back.state[15], 0.0, "the old pulse is gone");
        assert_eq!(back.state[7], 0.0, "and nothing new fired");
    }

    /// Playing to paused is not a seek; dragging while paused is.
    #[test]
    fn pausing_keeps_the_pulse_and_dragging_while_paused_clears_it() {
        let (mut scene, song) = lifted_scene();
        let (mut wall, mut song_time) = play_into_pulse(&mut scene, &song);
        wall += 1.0 / 60.0;
        song_time += 1.0 / 60.0;
        let paused = scene_frame(&mut scene, &song, wall, song_time, false);
        assert_ne!(paused.state[15], 0.0, "the first paused frame is no seek");
        wall += 1.0 / 60.0;
        let dragged = scene_frame(&mut scene, &song, wall, song_time + 0.1, false);
        assert_eq!(dragged.state[15], 0.0);
        assert_eq!(dragged.state[7], 0.0);
    }

    // ---- Motion continuity: no emoji, and not the camera, may snap between two frames. ----

    type Basis = [[f32; 3]; 3];

    fn basis_of(s: &[f32], i: usize) -> Basis {
        let row = |base: usize| {
            [
                lane(s, base, i, 0),
                lane(s, base, i, 1),
                lane(s, base, i, 2),
            ]
        };
        [row(RX), row(RY), row(RZ)]
    }

    /// Angle of the 3D turn that takes frame `a` to frame `b`.
    fn turn_angle(a: &Basis, b: &Basis) -> f32 {
        let tr: f32 = (0..3)
            .map(|k| (0..3).map(|c| a[k][c] * b[k][c]).sum::<f32>())
            .sum();
        ((tr - 1.0) / 2.0).clamp(-1.0, 1.0).acos()
    }

    fn vec_angle(a: V3, b: V3) -> f32 {
        a.dot(b).clamp(-1.0, 1.0).acos()
    }

    type WorldId = (i64, usize);

    /// The emoji cards of the last frame by stable world id `(slot, lane)`.
    fn emoji_bases(rig: &Rig) -> std::collections::HashMap<WorldId, Basis> {
        let base = window_base(rig.st.s, rig.st.cam_fwd.2) as i64;
        let mut m = std::collections::HashMap::new();
        for i in 0..HERO {
            if (lane(&rig.out, RX, i, 3) / 10.0).floor() == EMOJI && lane(&rig.out, POS, i, 3) > 0.0
            {
                m.insert((base + (i / PER) as i64, i % PER), basis_of(&rig.out, i));
            }
        }
        m
    }

    /// Shot script: every `every` seconds cut to the next `(view, hard)` of `views`.
    /// The seed alternates, also across the visits of view 0; views 1 to 4 roll to alternate sides.
    fn shot_cuts(
        fps: f32,
        every: f32,
        length: f32,
        views: Vec<(u32, u32)>,
    ) -> impl FnMut(u32, &mut Fr) {
        let gap = (every * fps).round() as u32;
        move |i, fr| {
            if i > 0 && i % gap == 0 {
                let n = (i / gap - 1) as usize;
                let (index, hard) = views[n % views.len()];
                fr.shot = ShotInfo {
                    index,
                    cuts: fr.shot.cuts + 1,
                    hard,
                    length,
                    seed: if (n + n / 6).is_multiple_of(2) {
                        0.2
                    } else {
                        0.7
                    },
                    roll: if (1..=4).contains(&index) {
                        if n.is_multiple_of(2) { 0.3 } else { -0.3 }
                    } else {
                        0.0
                    },
                    ..ShotInfo::default()
                };
            }
        }
    }

    /// Music script: beats at `bpm`, and with `notes` a melody note every 7/60 s.
    fn music_script(fps: f32, bpm: f32, notes: bool) -> impl FnMut(u32, &mut Fr) {
        move |i, fr| {
            fr.inputs[IN_TEMPO] = bpm;
            let t = i as f32 / fps;
            let beat = |t: f32| (t * bpm / 60.0).floor();
            if i > 0 && beat(t) > beat((i - 1) as f32 / fps) {
                fr.hit();
            }
            let every = 7.0 / 60.0;
            if notes && i > 0 && (t / every).floor() > ((i - 1) as f32 / fps / every).floor() {
                fr.inputs[IN_NOTE] = 0.8;
            }
        }
    }

    #[test]
    fn soft_cuts_never_jump_the_camera() {
        let mut rig = Rig::new();
        rig.fr.inputs[IN_TEMPO] = 128.0;
        // A long shot length leaves the glide at its four bars.
        let views: Vec<(u32, u32)> = (0..6).map(|n| ((n + 1) % 6, 0)).collect();
        let mut cuts = shot_cuts(60.0, 4.0, -1.0, views);
        let mut music = music_script(60.0, 128.0, false);
        let mut worst = 0.0f32;
        let mut prev: Option<(V3, V3)> = None;
        let mut visited = std::collections::BTreeSet::new();
        let mut first_fwd: Option<V3> = None;
        let mut max_spread = 0.0f32;
        for _ in 0..(60 * 4 * 14) {
            rig.step(&mut |i, fr| {
                music(i, fr);
                cuts(i, fr);
            });
            let now = (rig.st.cam_fwd, rig.st.cam_right);
            visited.insert(rig.st.view.round() as u32);
            let f0 = *first_fwd.get_or_insert(now.0);
            max_spread = max_spread.max(vec_angle(f0, now.0));
            if let Some(p) = prev {
                worst = worst.max(vec_angle(p.0, now.0)).max(vec_angle(p.1, now.1));
            }
            prev = Some(now);
        }
        eprintln!("soft cuts: worst camera turn {worst:.4} rad in a frame");
        assert!(worst <= 0.03, "the camera jumped {worst} rad in one frame");
        assert_eq!(
            visited.len(),
            6,
            "every scripted view should take effect: {visited:?}"
        );
        assert!(
            max_spread > 0.5,
            "the camera barely moved: {max_spread} rad"
        );
    }

    #[test]
    fn a_move_runs_to_its_end() {
        let mt = PARAMS[PM_MOVE_TIME];
        let dt = 1.0 / 60.0;
        let bound = 2.0 * 1.5 * TAU / mt * dt + 0.15;
        let mut rig = Rig::new();
        // A close-up view, so the hero card runs its own moves too.
        rig.fr.shot.index = 6;
        let mut script = music_script(60.0, 150.0, true);
        let mut last_start = vec![-1e9f32; CELLS * PER];
        let mut last_hero = -1e9f32;
        let mut prev = std::collections::HashMap::new();
        let mut worst = 0.0f32;
        let mut moves_seen = 0;
        let mut hero_moves_seen = 0;
        for f in 0..1800 {
            rig.step(&mut script);
            for (k, m) in rig.st.moves.iter().enumerate() {
                if m.start > -1e8 && last_start[k] > -1e8 && m.start != last_start[k] {
                    moves_seen += 1;
                    assert!(
                        m.start >= last_start[k] + mt - 1e-4,
                        "frame {f}: cell {k} began a move at {} inside the one from {}",
                        m.start,
                        last_start[k]
                    );
                }
                last_start[k] = m.start;
            }
            let hs = rig.st.hero_move.start;
            if hs > -1e8 && last_hero > -1e8 && hs != last_hero {
                hero_moves_seen += 1;
                assert!(
                    hs >= last_hero + mt - 1e-4,
                    "frame {f}: the hero began a move at {hs} inside the one from {last_hero}"
                );
            }
            last_hero = hs;
            let now = emoji_bases(&rig);
            if f > 0 {
                for (id, b) in &now {
                    if let Some(a) = prev.get(id) {
                        let ang = turn_angle(a, b);
                        if ang > worst {
                            worst = ang;
                        }
                        assert!(ang <= bound, "frame {f} {id:?}: {ang} rad > {bound}");
                    }
                }
            }
            prev = now;
        }
        eprintln!(
            "moves: worst card turn {worst:.4} rad (bound {bound:.4}), {moves_seen} restarts"
        );
        assert!(rig.st.hero_on > 0.5, "the close-up should stay on");
        assert!(moves_seen > 20, "the scene should run many moves");
        assert!(
            hero_moves_seen > 5,
            "the hero should run moves: {hero_moves_seen}"
        );
    }

    #[test]
    fn emoji_never_snap_per_world_id() {
        let mt = PARAMS[PM_MOVE_TIME];
        // Direct view, soft cuts, a look back (5), and bursts (6 to 9, which cut hard).
        let views: Vec<(u32, u32)> = vec![
            (1, 0),
            (2, 0),
            (0, 0),
            (5, 0),
            (3, 0),
            (6, 1),
            (0, 0),
            (4, 0),
            (7, 1),
            (0, 0),
            (8, 1),
            (2, 0),
            (9, 1),
            (0, 0),
            (5, 0),
            (1, 0),
        ];
        let mut violations = Vec::new();
        for bpm in [120.0f32, 150.0] {
            for fps in [60.0f32, 30.0, 120.0] {
                for notes in [false, true] {
                    let dt = 1.0 / fps;
                    let bound = 2.0 * 1.5 * TAU / mt * dt
                        + 0.15
                        + PARAMS[PM_ROCK] * (1.0 - (-dt / 0.035f32).exp());
                    let mut rig = Rig::new();
                    rig.fps = fps;
                    let mut music = music_script(fps, bpm, notes);
                    let mut cuts = shot_cuts(fps, 3.0, 4.0, views.clone());
                    let mut skip_until = 0u32;
                    let mut prev = std::collections::HashMap::new();
                    let (mut worst, mut checked) = (0.0f32, 0u64);
                    for f in 0..(24.0 * fps) as u32 {
                        let (old_cuts, old_view) = (rig.fr.shot.cuts, rig.fr.shot.index);
                        rig.step(&mut |i, fr| {
                            music(i, fr);
                            cuts(i, fr);
                        });
                        let shot = rig.fr.shot;
                        if shot.cuts != old_cuts
                            && (shot.hard == 1 || shot.index > 5 || old_view > 5)
                        {
                            skip_until = f + 1;
                        }
                        let now = emoji_bases(&rig);
                        if f > 0 && f > skip_until {
                            for (id, b) in &now {
                                if let Some(a) = prev.get(id) {
                                    checked += 1;
                                    let ang = turn_angle(a, b);
                                    worst = worst.max(ang);
                                    if ang > bound {
                                        violations.push(format!(
                                            "{bpm} bpm {fps} fps notes {notes} frame {f} {id:?}: {ang:.3} rad > {bound:.3}"
                                        ));
                                    }
                                }
                            }
                        }
                        prev = now;
                    }
                    eprintln!(
                        "{bpm} bpm {fps} fps notes {notes}: worst {worst:.4} (bound {bound:.4}), {checked} checks"
                    );
                    assert!(checked > 10_000);
                }
            }
        }
        assert!(
            violations.is_empty(),
            "{} snaps, first: {:?}",
            violations.len(),
            &violations[..violations.len().min(5)]
        );
    }

    #[test]
    fn the_beat_kick_turns_the_crowd_gradually() {
        for (fps, limit) in [(60.0f32, 0.16f32), (30.0, 0.26)] {
            let mut rig = Rig::new();
            rig.fps = fps;
            rig.set = vec![(PM_SPIN, 0.0), (PM_DANCE, 0.0), (PM_MELODY, 0.0)];
            let mut music = music_script(fps, 120.0, false);
            let mut prev = std::collections::HashMap::new();
            let mut worst = 0.0f32;
            let mut peak_kick = 0.0f32;
            for f in 0..(10.0 * fps) as u32 {
                rig.step(&mut music);
                let now = emoji_bases(&rig);
                if f as f32 / fps > 1.0 {
                    peak_kick = peak_kick.max(rig.st.kick);
                }
                if f > 0 && f as f32 / fps > 1.0 {
                    for (id, b) in &now {
                        if let Some(a) = prev.get(id) {
                            worst = worst.max(turn_angle(a, b));
                        }
                    }
                }
                prev = now;
            }
            eprintln!(
                "kick at {fps} fps: worst crowd turn {worst:.4} rad, peak kick {peak_kick:.3}"
            );
            assert!(
                peak_kick > 0.3,
                "{fps} fps: the beat kick never ran ({peak_kick})"
            );
            assert!(
                worst > 0.05,
                "{fps} fps: the crowd never turned ({worst} rad)"
            );
            assert!(worst <= limit, "{fps} fps: {worst} rad > {limit}");
        }
        // The first frame and a seek start from the beat itself, not from a ramp.
        let mut rig = Rig::new();
        rig.run(30, |_, _| {});
        rig.reseek = true;
        rig.step(&mut |_, fr| fr.hit());
        assert_eq!(rig.st.kick, (-rig.st.step_age / 0.25).exp());
        assert_eq!(rig.st.kick, 1.0);
        rig.reseek = false;
    }

    #[test]
    fn an_in_place_seek_resets_the_beat_clocks() {
        // Right after a beat the kick is high and `step_age` small; seek in place, no hit.
        let mut rig = Rig::new();
        rig.song = 100.0;
        rig.run(30, |_, _| {});
        rig.step(&mut |_, fr| {
            fr.hit();
            fr.inputs[IN_BAR_LINE] = 1.0;
        });
        rig.step(&mut |_, _| {});
        assert!(rig.st.kick > 0.3 && rig.st.step_age < 0.1);
        assert!(rig.st.bar_age < 0.12, "bar_age {}", rig.st.bar_age);
        rig.song = 10.0;
        assert!(!rig.reseek);
        rig.step(&mut |_, _| {});
        assert!(rig.st.step_age >= 1000.0, "step_age {}", rig.st.step_age);
        assert_eq!(rig.st.kick, 0.0);
        assert!(rig.st.bar_age >= 1000.0);

        // The same seek with a hit: the hit is not blocked by the old clock.
        let mut rig = Rig::new();
        rig.song = 100.0;
        rig.run(30, |_, _| {});
        rig.step(&mut |_, fr| fr.hit());
        rig.song = 10.0;
        rig.step(&mut |_, fr| {
            fr.inputs[IN_TEMPO] = 60.0;
            fr.hit();
            fr.music.beats = 0;
        });
        assert_eq!(rig.st.step_age, 0.0);
        assert_eq!(rig.st.kick, 1.0);
    }

    /// Moves of the crowd with no beat and no note: the largest turn of one card in a frame.
    fn quiet_worst_turn(rig: &mut Rig, frames: u32) -> f32 {
        let mut prev = emoji_bases(rig);
        let mut worst = 0.0f32;
        for _ in 0..frames {
            rig.step(&mut |_, _| {});
            let now = emoji_bases(rig);
            for (id, b) in &now {
                if let Some(a) = prev.get(id) {
                    worst = worst.max(turn_angle(a, b));
                }
            }
            prev = now;
        }
        worst
    }

    #[test]
    fn completed_moves_do_not_resume_when_move_time_grows() {
        let quiet = [(PM_SPIN, 0.0), (PM_ROCK, 0.0)];
        let mut rig = Rig::new();
        rig.set = [&quiet[..], &[(PM_MOVE_TIME, 0.25)]].concat();
        let mut music = music_script(60.0, 150.0, true);
        rig.run(180, &mut music);
        assert!(
            rig.st.moves.iter().any(|m| m.start > 0.0),
            "moves should have run"
        );
        // Beats and notes stop; the moves finish and the crowd stands still.
        quiet_worst_turn(&mut rig, 90);
        // A longer move time must not bring a finished move back.
        rig.set = [&quiet[..], &[(PM_MOVE_TIME, 2.0)]].concat();
        let worst = quiet_worst_turn(&mut rig, 240);
        assert!(
            worst < 0.05,
            "a finished move resumed: {worst} rad in a frame"
        );
    }

    #[test]
    fn changing_move_time_mid_move_does_not_snap() {
        let quiet = [(PM_SPIN, 0.0), (PM_ROCK, 0.0)];
        let mut rig = Rig::new();
        rig.set = [&quiet[..], &[(PM_MOVE_TIME, 0.4)]].concat();
        let mut music = music_script(60.0, 150.0, true);
        rig.run(180, &mut music);
        let last = rig.st.moments[(rig.st.moment_count as usize) % MOMENTS].0;
        // Run silent until the newest moment is 0.2 s old, then change the move time.
        while (rig.i as f32) / 60.0 < last + 0.2 {
            rig.step(&mut |_, _| {});
        }
        let now = rig.i as f32 / 60.0;
        let active: Vec<(usize, f32, f32)> = rig
            .st
            .moves
            .iter()
            .enumerate()
            .filter(|(_, m)| m.len > 0.0 && (0.0..m.len).contains(&(now - m.start)))
            .map(|(k, m)| (k, m.start, m.len))
            .collect();
        assert!(!active.is_empty(), "a move should be running");
        rig.set = [&quiet[..], &[(PM_MOVE_TIME, 1.6)]].concat();
        let mut prev = emoji_bases(&rig);
        let mut worst = 0.0f32;
        for f in 0..240 {
            rig.step(&mut |_, _| {});
            if f == 0 {
                for &(k, start, len) in &active {
                    let m = rig.st.moves[k];
                    assert_eq!((m.start, m.len), (start, len), "cell {k} changed its move");
                }
            }
            let cur = emoji_bases(&rig);
            for (id, b) in &cur {
                if let Some(a) = prev.get(id) {
                    worst = worst.max(turn_angle(a, b));
                }
            }
            prev = cur;
        }
        let bound = 1.5 * TAU / 0.4 / 60.0 + 0.1;
        assert!(worst <= bound, "the move snapped: {worst} rad > {bound}");
    }

    #[test]
    fn a_shortened_moment_stays_shortened_when_move_time_grows_again() {
        let mut rig = Rig::new();
        rig.set = vec![
            (PM_SPIN, 0.0),
            (PM_ROCK, 0.0),
            (PM_DANCE, 4.0),
            (PM_BADGES, 1.0),
            (PM_MOVE_TIME, 2.0),
        ];
        rig.fr.content = 1.0;
        rig.run(30, |_, _| {});
        rig.step(&mut |_, fr| fr.hit());
        let hit_at = rig.st.moments[(rig.st.moment_count as usize) % MOMENTS].0;
        // Half a second of badges, then emoji and a short move time: the moment is too old.
        rig.run(30, |_, _| {});
        rig.fr.content = 0.0;
        rig.set = vec![
            (PM_SPIN, 0.0),
            (PM_ROCK, 0.0),
            (PM_BADGES, 1.0),
            (PM_MOVE_TIME, 0.25),
        ];
        rig.run(6, |_, _| {});
        assert!(!emoji_bases(&rig).is_empty(), "emoji should show");
        assert!(
            rig.st.moves.iter().all(|m| m.start != hit_at),
            "a card took the moment while it was shortened"
        );
        // The move time grows again with no hit: the old moment must not come back.
        rig.set = vec![
            (PM_SPIN, 0.0),
            (PM_ROCK, 0.0),
            (PM_BADGES, 1.0),
            (PM_MOVE_TIME, 2.0),
        ];
        let worst = quiet_worst_turn(&mut rig, 1);
        assert!(worst < 0.05, "an idle card jumped: {worst} rad in a frame");
        // Cut to a close-up so the hero path is live too.
        rig.fr.shot.index = 6;
        rig.fr.shot.cuts += 1;
        rig.fr.shot.hard = 1;
        rig.step(&mut |_, _| {});
        assert!(rig.st.hero_on > 0.5, "the close-up should be on");
        assert!(rig.st.hero_move.start != hit_at);
        // The cut itself turns the cards; let the camera settle before measuring.
        rig.run(60, |_, _| {});
        let worst = quiet_worst_turn(&mut rig, 120);
        assert!(worst < 0.05, "an idle card jumped: {worst} rad in a frame");
        assert!(
            rig.st.moves.iter().all(|m| m.start != hit_at),
            "a card began a move from the old moment"
        );
        assert!(rig.st.hero_move.start != hit_at);
    }

    #[test]
    fn sparks_keep_their_place_bit_exactly() {
        let mut rig = Rig::new();
        let views = vec![(1, 0), (5, 0), (0, 0), (5, 0), (2, 0)];
        let mut music = music_script(60.0, 128.0, true);
        let mut cuts = shot_cuts(60.0, 1.2, 4.0, views);
        let mut prev: std::collections::HashMap<WorldId, [u32; 4]> = Default::default();
        let mut compared = 0;
        for f in 0..300 {
            rig.step(&mut |i, fr| {
                music(i, fr);
                cuts(i, fr);
            });
            let base = window_base(rig.st.s, rig.st.cam_fwd.2) as i64;
            let mut now = std::collections::HashMap::new();
            for i in 0..HERO {
                if (lane(&rig.out, RX, i, 3) / 10.0).floor() == SPARK
                    && lane(&rig.out, POS, i, 3) > 0.0
                {
                    let bits = [0, 1, 2, 3].map(|k| lane(&rig.out, POS, i, k).to_bits());
                    now.insert((base + (i / PER) as i64, i % PER), bits);
                }
            }
            for (id, bits) in &now {
                if let Some(old) = prev.get(id) {
                    compared += 1;
                    assert_eq!(old, bits, "frame {f}: spark {id:?} moved");
                }
            }
            prev = now;
        }
        assert!(compared > 1000, "{compared}");
    }

    #[test]
    fn seek_and_silence_reset_moves() {
        let mut rig = Rig::new();
        rig.song = 100.0;
        let mut music = music_script(60.0, 150.0, true);
        rig.run(240, |i, fr| {
            music(i, fr);
            fr.inputs[IN_NOTE] = 0.8;
        });
        assert!(rig.st.moment_count > 5.0);
        let had_moves = rig.st.moves.iter().any(|m| m.start > 1.0);
        // Seek back in place: not a first frame, no new beat or note on this frame.
        rig.song = 10.0;
        rig.step(&mut |_, _| {});
        assert_eq!(
            rig.st.moment_count, 0.0,
            "the old time line's moments are gone"
        );
        assert!(had_moves, "a move should be running before the seek");
        assert!(
            rig.st.moves.iter().all(|m| m.start < -1e8),
            "moves forgotten"
        );
        assert!(rig.st.hero_move.start < -1e8);
        rig.run(3, |_, _| {});
        assert!(
            rig.st.moves.iter().all(|m| m.start < -1e8),
            "nothing restarts from the old moments"
        );

        // Silence after music: the moves finish, then everything stands still bit for bit.
        let mut rig = Rig::new();
        let mut music = music_script(60.0, 150.0, true);
        rig.run(180, &mut music);
        rig.fr.inputs[IN_AUDIBLE] = 0.0;
        rig.fr.inputs[IN_FLIGHT] = 0.0;
        // The beat kick dies away on its own (under 1e-6 after about four seconds).
        rig.run(60 * 8, |_, _| {});
        let before = rig.out.clone();
        rig.run(1, |_, _| {});
        assert_eq!(&rig.out[POS..4280], &before[POS..4280]);
    }
}

#[cfg(test)]
mod build_lean {
    use super::*;
    use crate::scene::builtin_states::testkit::{Parts, run};

    /// While the next section is announced, the camera leans in: `focal` grows.
    #[test]
    fn a_full_build_leans_the_camera_in() {
        let parts = Parts::of("Emoji Tunnel");
        let at = |b: f32| {
            let (state, _) = run(
                &parts,
                EmojiTunnelState::default(),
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
