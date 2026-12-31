//! Bellamy's state runs the choreography of an old sheep visualizer on the original's clock of 20
//! ticks a second. The names in backticks (`stepPose`, `drawSheep`, ...) are the original's.
//!
//! The logic follows the original line for line where it can. Three changes fit it to the
//! runtime:
//!
//! - The music comes from the scene's inputs. The original read it from bytes of a spectrum
//!   buffer. The energy and the kick stand for the band sums that chose the dance. Cues, melody
//!   notes and impacts stand for the "voice" bytes that brought props, clouds and the tongue. The
//!   hat and the snare stand for the bins that made the background sheep hop. A dance move starts
//!   on a hit, so the moves keep the music's time.
//! - The sky follows the time of day on the device's clock (the input `local_time`). The scene maps
//!   that time onto the original's clock of the day: 0 is sunrise, 18000 is sunset, and the night
//!   lasts from 18156 to 23844. The stars, the moon, the clouds' colour and the meteors go by it.
//!   Everything else keeps the original's own clock, and that clock runs from the scene's start.
//! - The canvas measures the original's pixels at a height of about 110 and grows wider or taller
//!   with the screen. The shader draws everything at the positions that this file works out, and
//!   it interpolates them between ticks.

use std::f32::consts::{PI, TAU};

use super::{BUILD_LEAN, build_at};
use crate::scene::rv::{UpdateContext, rv_hash2, rv_unit};

/// Seconds a tick of the original's clock lasts.
pub(crate) const TICK: f32 = 0.05;
/// The most ticks that one frame takes after a slow frame.
const MAX_TICKS: u32 = 4;
/// The original's clock goes round after this many ticks.
pub(crate) const CLOCK: i32 = 24001;

/// Length of the canvas's shorter side in the original's pixels. At 16:9 the canvas is about 391
/// by 220; narrowing a wide window keeps the height at 220 (so the sheep keeps its size) until the
/// width becomes the shorter side.
const STAGE_SHORT: f32 = 220.0;

// scene.toml declares the inputs in this order.
const IN_HIT: usize = 0;
const IN_ENERGY: usize = 1;
const IN_KICK: usize = 2;
const IN_MOMENT: usize = 3;
const IN_NOTE: usize = 4;
const IN_IMPACT: usize = 5;
const IN_TREBLE: usize = 6;
const IN_SNARE: usize = 7;
const IN_LOCAL_TIME: usize = 8;
const IN_BUILD: usize = 9;

/// The stage row of the feet of a standing sheep, and the offset of its hips under its pose `y`.
/// The crouch of the wind-up is a share (`BUILD_LEAN`) of the leg these two make.
const STAND_FOOT_Y: f32 = 35.0;
const HIP_OFFSET_Y: f32 = 15.0;

// scene.toml declares the parameters in this order.
const PM_BUSY_AT: usize = 0;
const PM_GROOVE_AT: usize = 1;
const PM_KICK_AT: usize = 2;
const PM_HOP_AT: usize = 3;
const PM_SKIN: usize = 5;
const PM_HOUR: usize = 6;
const PM_SUNRISE: usize = 7;
const PM_SUNSET: usize = 8;
const PM_TWILIGHT: usize = 9;

/// The shaders read the state's vec4 blocks from `uHead` at these indices
/// (`lib/shaders/visualizer/bellamy_blocks.glsl` says the same, and a test holds them equal).
/// Every frame sets the first two. Every tick sets the others, and frames interpolate them.
pub mod blocks {
    /// The canvas's width and height, how much it is night, how much dusk.
    pub const CANVAS: usize = 0;
    /// The original's clock (interpolated), the wool's colour (`0xRRGGBB`).
    pub const CLOCK: usize = 1;
    /// The sheep's body (x, y) and its head's offset from where it sits (hx, hy).
    pub const SHEEP: usize = 2;
    /// Whether the tongue is out, whether the sheep grins, the boots' colour (`0xRRGGBB`), whether
    /// the boots have spurs.
    pub const FACE: usize = 3;
    /// The ears' turns: cos and sin of the right one's, then the left one's.
    pub const EARS: usize = 4;
    /// One per leg: the hip's x, the knee, the foot's x.
    pub const LEGS: usize = 5;
    /// The four feet's heights.
    pub const FEET: usize = 9;
    /// The 21 puffs of wool: centre, radii.
    pub const WOOL: usize = 10;
    /// The box round the sheep's marks: from x and y, to x and y.
    pub const MARKS_BOX: usize = 31;
    /// The sheep's marks (eyes, glasses, crest, earring, outfit). Each mark takes two blocks (see
    /// [`super::Mark`]).
    pub const MARKS: usize = 32;
    /// The spot on the grass, the microphone's height, whether the walk is on.
    pub const WALK: usize = 64;
    /// The two background sheep: x and hop, x and hop.
    pub const WALKERS: usize = 65;
    /// Whether the moon is up and its height, whether the satellite flies and its x.
    pub const MOON_SAT: usize = 66;
    /// The satellite's height and light, whether a meteor falls.
    pub const SAT_METEOR: usize = 67;
    /// The meteor's two ends.
    pub const METEOR: usize = 68;
    /// Three clouds: on, centre.
    pub const CLOUDS: usize = 69;
    /// The airship: on, its tail's x, its height.
    pub const AIRSHIP: usize = 72;
    /// The levels (0 to 255) of the airship's four equaliser bars.
    pub const EQ: usize = 73;
    /// The mole's tunnel: on, from, to, whether the hole is open.
    pub const TUNNEL: usize = 74;
    /// The mole: on, how far out, its mouth, whether its eyes are shut.
    pub const MOLE: usize = 75;
    /// The butterfly: on, where, how far its wings are spread (0.64 to 1.04).
    pub const BUTTERFLY: usize = 76;
    /// The butterfly's tilt (cos, sin) and its far wings' turns (sin, cos of the fore wing's).
    pub const BUTTERFLY_TILT: usize = 77;
    /// The sines and cosines of its wings' turns: far hind, near fore.
    pub const BUTTERFLY_WINGS: usize = 78;
    /// The near hind wing's turn (sin, cos).
    pub const BUTTERFLY_HIND: usize = 79;
    /// Three gulls: on, where, the phase of their wings.
    pub const GULLS: usize = 80;
    /// The UFO: on, its x, whether its beam shines, whether its light is lit.
    pub const UFO: usize = 83;
    /// The mirror ball: on, its height, its cord.
    pub const DISCO: usize = 84;
    /// How much the floor lights show.
    pub const LIGHTS: usize = 85;
    /// The twenty floor lights. Each block holds two.
    pub const LIGHT_SPOTS: usize = 86;
    /// The two colour balls: on, centre, their turn.
    pub const BALLS: usize = 96;
    /// The red bird: on, where, whether its wings are up.
    pub const BIRD: usize = 98;
    /// The bird's wings: the sine and cosine of their turn, their height.
    pub const BIRD_WINGS: usize = 99;
    /// The sixteen stars: where, on, a phase for their breath.
    pub const STARS: usize = 100;
    /// The number of blocks.
    pub const COUNT: usize = 116;
}

/// How many marks the sheep has at most.
const MARKS: usize = 16;

/// A shape of the sheep's face or outfit. This file lays the shapes out so that the shader draws
/// them all with one loop (`bellamy_sheep.glsl`). Its two blocks are `(a.x, a.y, b.x, b.y)` and
/// `(r, cut, code, colour)`. The code is `kind + 8 * join + 32 * paint`, and the colour is
/// `0xRRGGBB`.
#[derive(Clone, Copy)]
struct Mark {
    kind: MarkKind,
    a: (f32, f32),
    b: (f32, f32),
    r: f32,
    /// The line the shape is cut at (`EllipseAbove`, `EllipseBelow`).
    cut: f32,
    join: Join,
    paint: Paint,
    colour: u32,
}

#[derive(Clone, Copy)]
enum MarkKind {
    /// A circle at `a` of radius `r`.
    Circle = 1,
    /// A segment from `a` to `b` whose thickness is `r`.
    Segment = 2,
    /// A box at `a` of half size `b` whose corners `r` rounds.
    Box = 3,
    /// An ellipse at `a` of radii `b` without its part below `y = cut`.
    EllipseAbove = 4,
    /// An ellipse at `a` of radii `b` without its part above `y = cut`.
    EllipseBelow = 5,
    /// A triangle with its apex at `a` and the middle of its base at `b`. Its base is `2 r` wide.
    Triangle = 6,
}

/// How a mark joins the shape made so far.
#[derive(Clone, Copy)]
enum Join {
    /// It begins a shape.
    Start = 0,
    /// The shape and it.
    Union = 1,
    /// The shape without it.
    Cut = 2,
    /// The shape where it is.
    Within = 3,
}

/// Whether the shape is drawn after this mark, and how.
#[derive(Clone, Copy)]
enum Paint {
    /// Not yet: the next mark joins it.
    Later = 0,
    /// A flat colour.
    Flat = 1,
    /// A flat colour with the style's grain at its rim.
    Grain = 2,
}

const WHITE: u32 = 0xffffff;
const WOOL: u32 = 0xfffaeb;
const INK: u32 = 0x3b3047;
const YELLOW: u32 = 0xffff00;

impl Mark {
    fn new(kind: MarkKind, a: (f32, f32), b: (f32, f32), r: f32) -> Self {
        Self {
            kind,
            a,
            b,
            r,
            cut: 0.0,
            join: Join::Start,
            paint: Paint::Flat,
            colour: WHITE,
        }
    }

    fn circle(a: (f32, f32), r: f32) -> Self {
        Self::new(MarkKind::Circle, a, a, r)
    }

    fn segment(a: (f32, f32), b: (f32, f32), r: f32) -> Self {
        Self::new(MarkKind::Segment, a, b, r)
    }

    fn colour(self, colour: u32) -> Self {
        Self { colour, ..self }
    }

    fn joined(self, join: Join, paint: Paint) -> Self {
        Self {
            join,
            paint,
            ..self
        }
    }

    /// The mark keeps its place and is not drawn (an eye that is shut keeps its place).
    fn off(self) -> Self {
        Self { r: -1.0, ..self }
    }

    fn code_on(self) -> bool {
        self.r >= 0.0
    }

    fn code(self) -> f32 {
        (self.kind as u32 + 8 * self.join as u32 + 32 * self.paint as u32) as f32
    }
}

const WOOL_ANGLE: [i32; 21] = [
    268, 293, 317, 341, 366, 414, 439, 463, 488, 0, 24, 49, 73, 98, 121, 171, 195, 219, 244, 390,
    146,
];
const WOOL_RX: [f32; 21] = [
    5.0, 5.0, 5.0, 6.0, 7.0, 6.0, 5.0, 5.0, 5.0, 5.0, 5.0, 5.0, 6.0, 6.0, 7.0, 6.0, 5.0, 5.0, 5.0,
    6.0, 6.0,
];

/// The stars: from and to on the clock of the day, where (in 256ths of the height, then the
/// width).
const STARS: [(f32, f32, f32, f32); 16] = [
    (18063.0, 23863.0, 123.0, 135.0),
    (18091.0, 23873.0, 86.0, 96.0),
    (18053.0, 23883.0, 98.0, 5.0),
    (18087.0, 23863.0, 25.0, 91.0),
    (18136.0, 23963.0, 80.0, 218.0),
    (18113.0, 23913.0, 16.0, 64.0),
    (18121.0, 23901.0, 45.0, 165.0),
    (18143.0, 23840.0, 106.0, 245.0),
    (18073.0, 23853.0, 35.0, 246.0),
    (18101.0, 23863.0, 64.0, 105.0),
    (18063.0, 23873.0, 74.0, 28.0),
    (18097.0, 23853.0, 12.0, 168.0),
    (18146.0, 23953.0, 100.0, 165.0),
    (18123.0, 23903.0, 43.0, 116.0),
    (18131.0, 23891.0, 35.0, 195.0),
    (18153.0, 23830.0, 87.0, 55.0),
];

const MOON_Y: [i32; 25] = [
    -18, -14, -10, -5, -1, 3, 7, 11, 15, 18, 21, 24, 27, 30, 32, 33, 32, 30, 28, 27, 28, 29, 30,
    31, 30,
];
const METEOR_X: [i32; 20] = [
    263, 183, -43, 160, 201, 45, 284, 26, -86, 164, 48, 32, -38, 121, 217, 295, 68, 10, 220, -20,
];
const LEAF_Y: [f32; 3] = [0.0, -10.0, 6.0];
const EQ_BINS: [usize; 4] = [48, 64, 128, 150];
const GULL_X: [i32; 3] = [0, -20, -37];
const GULL_Y: [i32; 3] = [0, -8, -3];
const LIGHT_XT: [i32; 10] = [10, 126, 36, 0, 105, 64, 31, 61, 122, 9];
const PROP_COUNT: usize = 11;

/// At each tick the UFO is this many 512ths of the width across.
const WORM_X: [i32; 180] = [
    510, 490, 470, 450, 430, 410, 391, 373, 356, 340, 325, 311, 298, 286, 275, 265, 256, 248, 241,
    235, 230, 226, 223, 221, 220, 221, 223, 225, 227, 229, 231, 232, 233, 234, 235, 236, 237, 238,
    239, 240, 241, 242, 243, 244, 245, 246, 247, 248, 249, 250, 251, 252, 253, 254, 255, 256, 257,
    258, 259, 260, 261, 261, 260, 259, 258, 257, 256, 254, 253, 252, 251, 250, 249, 248, 247, 246,
    245, 244, 243, 242, 241, 242, 243, 244, 245, 246, 247, 248, 249, 250, 251, 252, 253, 254, 255,
    256, 257, 258, 259, 260, 261, 261, 260, 259, 258, 257, 256, 254, 253, 252, 251, 250, 249, 248,
    247, 246, 245, 244, 243, 242, 241, 242, 243, 244, 245, 246, 247, 248, 249, 250, 251, 252, 253,
    254, 255, 256, 257, 258, 259, 260, 261, 261, 260, 259, 258, 257, 256, 254, 253, 252, 251, 250,
    249, 248, 247, 246, 245, 244, 243, 242, 241, 240, 239, 238, 237, 236, 235, 234, 222, 208, 188,
    168, 148, 128, 108, 88, 68, 48, 28, 8,
];

/// The original's fixed-point product rounds `a` (a 16.16 sine or cosine) times `b`.
fn fixed(a: f32, b: i32) -> i32 {
    let a = (a * 65536.0).round() as i32;
    (a.wrapping_mul(b) + 32768) >> 16
}

/// What the original's cosine and sine tables hold for `k` 512ths of a turn.
fn cos512(k: i32) -> f32 {
    (TAU * (k & 511) as f32 / 512.0).cos()
}

fn sin512(k: i32) -> f32 {
    (TAU * (k & 511) as f32 / 512.0).sin()
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The time of day `hours` on the original's clock of the day: 0 at sunrise, 18000 at sunset,
/// 18156 when dusk is over, 23844 when dawn begins and 24000 at the next sunrise. The day and the
/// night stretch to the hours between sunrise and sunset; dusk and dawn last `twilight` hours.
pub fn day_clock(hours: f32, sunrise: f32, sunset: f32, twilight: f32) -> f32 {
    let day = (sunset - sunrise).rem_euclid(24.0).clamp(1.0, 23.0);
    let night = 24.0 - day;
    let twilight = twilight.clamp(0.01, night / 3.0);
    let since = (hours - sunrise).rem_euclid(24.0);
    if since < day {
        18000.0 * since / day
    } else if since < day + twilight {
        18000.0 + 156.0 * (since - day) / twilight
    } else if since < 24.0 - twilight {
        18156.0 + 5688.0 * (since - day - twilight) / (night - 2.0 * twilight)
    } else {
        23844.0 + 156.0 * (since - (24.0 - twilight)) / twilight
    }
}

/// How far the right ear and the left ear turn about their roots. An ear turns up on its flag
/// (`flags & 32` for the right ear, `flags & 64` for the left). The original raised its ears the
/// same way.
pub(crate) fn ears(flags: i32) -> [f32; 2] {
    let up = |bit: i32| if flags & bit != 0 { 1.0 } else { 0.0 };
    [-1.15 * up(32), 1.05 * up(64)]
}

/// The spin's turn left after a tick: it spends 5 of its 512ths of a turn each tick.
pub(crate) fn step_spin(spin: i32) -> i32 {
    if spin < 1 { 0 } else { spin - 5 }
}

/// The point that the shader's turn about `pivot` by `angle` (`bTurn`) takes to `p`.
fn unturn(p: (f32, f32), pivot: (f32, f32), angle: f32) -> (f32, f32) {
    let (c, s) = (angle.cos(), angle.sin());
    let d = (p.0 - pivot.0, p.1 - pivot.1);
    (pivot.0 + d.0 * c - d.1 * s, pivot.1 + d.0 * s + d.1 * c)
}

/// What the music said since the last tick.
#[derive(Clone, Copy, Default)]
struct Heard {
    hit: bool,
    moment: bool,
    note: bool,
    impact: bool,
    kick: f32,
    treble: f32,
    snare: f32,
}

/// The original's `PoseState`.
#[derive(Clone, Copy)]
pub(crate) struct PoseState {
    pub(crate) pose: i32,
    pub(crate) prev: i32,
    pub(crate) timer: i32,
    pub(crate) lock: i32,
    cycle: i32,
    step: i32,
    turn: i32,
    moves: u32,
    pub(crate) t200: i32,
    pub(crate) t200b: i32,
    pub(crate) t60: i32,
    accum: i32,
    pub(crate) spin: i32,
    pub(crate) c4: i32,
    pub(crate) c8: i32,
    /// Cooldown (ticks) between special dance poses (head circle, wink, ear twist, big hop).
    special_cd: i32,
    /// Cooldown (ticks) between overlay flourishes (hat flip, leg kicks).
    overlay_cd: i32,
    /// Cooldown (ticks) before another tongue or grin expression may start.
    face_cd: i32,
    /// Cooldown (ticks) after a wool spin before accum can build toward the next one.
    spin_cd: i32,
    /// Where the gesture pose (12) reaches: the head's offset at the far end of the reach.
    pub(crate) point: (i32, i32),
}

impl Default for PoseState {
    fn default() -> Self {
        Self {
            pose: 0,
            prev: 0,
            timer: 0,
            lock: 0,
            cycle: 0,
            step: 0,
            turn: 3,
            moves: 0,
            t200: 0,
            t200b: 0,
            t60: 0,
            accum: 0,
            spin: 0,
            c4: 0,
            c8: 0,
            special_cd: 0,
            overlay_cd: 0,
            face_cd: 0,
            spin_cd: 0,
            point: (0, 0),
        }
    }
}

/// How the music asks the sheep to dance at a tick (the original's band sums).
#[derive(Clone, Copy, Default)]
pub(crate) struct Dance {
    /// The original's bright, busy spectrum (`s1 > 1024`).
    pub(crate) busy: bool,
    /// Some highs (`s2 >= 513`).
    pub(crate) groove: bool,
    /// The bass (`s3 > 512`).
    pub(crate) kick: bool,
    /// A hit: a move may start.
    pub(crate) hit: bool,
    /// The voice value 176.
    pub(crate) impact: bool,
    /// A section or phrase cue.
    pub(crate) moment: bool,
    /// Deterministic seed for varied choreography.
    pub(crate) seed: u32,
}

fn dance_roll(seed: u32, moves: u32, salt: u32) -> f32 {
    rv_unit(rv_hash2(seed ^ salt, moves.wrapping_mul(0x9e37_79b9)))
}

/// The pose of a tick: the body's and the head's offsets and the expression flags.
#[derive(Clone, Copy, Default)]
pub(crate) struct PoseArgs {
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) hx: i32,
    pub(crate) hy: i32,
    pub(crate) flags: i32,
}

/// The original's `stepPose`: pick the pose and expand it into drawing arguments. The arguments are
/// offsets from the sheep's place in the middle of the canvas.
pub(crate) fn step_pose(ps: &mut PoseState, time: i32, dance: Dance) -> PoseArgs {
    let mut e4 = [0i32; 64];
    let (mut x, mut y, mut hx, mut hy, mut flags) = (0, 0, 0, 0, 0);
    let mut pose = ps.pose;
    let selecting = !(ps.timer > -1 && ps.lock == 0);

    if selecting {
        if dance.busy {
            if dance.hit {
                ps.moves = ps.moves.wrapping_add(1);
                // Keep the very first unseeded move as a classic bounce, then vary with restraint.
                let r = if dance.seed == 0 && ps.moves == 1 {
                    0.95
                } else {
                    dance_roll(dance.seed, ps.moves, 0xa511_e9b3)
                };
                if ps.pose != 0 {
                    ps.prev = ps.pose;
                }
                if ps.special_cd == 0 && r < 0.015 && ps.prev != 6 {
                    pose = 6;
                    ps.timer = 63;
                    ps.special_cd = 140;
                } else if ps.special_cd == 0 && r < 0.045 && ps.prev != 11 {
                    pose = 11;
                    ps.timer = 21;
                    ps.c4 = 27;
                    ps.special_cd = 100;
                } else if ps.special_cd == 0 && r < 0.075 && ps.prev != 7 {
                    pose = 7;
                    ps.timer = 21;
                    ps.special_cd = 100;
                } else if ps.special_cd == 0 && r < 0.105 && ps.prev != 8 {
                    pose = 8;
                    ps.timer = 21;
                    ps.special_cd = 100;
                } else if r < 0.22 {
                    pose = if ps.turn == 3 { 4 } else { 3 };
                    ps.turn = pose;
                    ps.timer = 7;
                } else if r < 0.36 {
                    pose = match (ps.moves + ps.cycle as u32) % 3 {
                        0 => 9,
                        1 => 10,
                        _ => 2,
                    };
                    ps.timer = 6;
                } else {
                    pose = 1;
                    ps.timer = 6;
                }
                ps.pose = pose;
                ps.lock = 0;

                if ps.overlay_cd == 0 {
                    if ps.t60 == 0 && dance_roll(dance.seed, ps.moves, 0x2f60_11c7) < 0.03 {
                        ps.t60 = 60;
                        ps.overlay_cd = 120;
                    } else if ps.c4 == 0 && ps.c8 == 0 {
                        let rk = dance_roll(dance.seed, ps.moves, 0x7c48_9d01);
                        if rk < 0.03 {
                            ps.c4 = 21;
                            ps.overlay_cd = 120;
                        } else if rk < 0.06 {
                            ps.c8 = 21;
                            ps.overlay_cd = 120;
                        }
                    }
                }
                if ps.spin == 0 && ps.spin_cd == 0 {
                    ps.accum += ps.timer * 2;
                }
            }
        } else {
            if !dance.groove {
                if dance.kick {
                    let hold = (-5..=-2).contains(&ps.timer) && ps.prev != 3 && ps.prev != 4;
                    if dance.hit && !hold {
                        ps.moves = ps.moves.wrapping_add(1);
                        if ps.pose != 0 {
                            ps.prev = ps.pose;
                        }
                        let r = dance_roll(dance.seed, ps.moves, 0x51de_57ef);
                        if ps.special_cd == 0 && r < 0.04 && ps.prev != 8 {
                            pose = 8;
                            ps.timer = 21;
                            ps.special_cd = 100;
                        } else if r < 0.14 {
                            pose = 2;
                            ps.timer = 6;
                        } else {
                            pose = if ps.turn == 3 { 4 } else { 3 };
                            ps.turn = pose;
                            ps.timer = 7;
                        }
                        ps.pose = pose;
                        ps.lock = 0;
                    }
                } else if ps.timer < -1000 && ps.pose != 4 {
                    if ps.pose != 0 {
                        ps.prev = ps.pose;
                    }
                    ps.timer = 80;
                    ps.pose = 5;
                    ps.lock = 0;
                    pose = 5;
                }
            }
            if dance.groove && dance.hit {
                ps.moves = ps.moves.wrapping_add(1);
                if ps.moves.is_multiple_of(8) {
                    ps.cycle = (ps.cycle + 1) % 4;
                }
                let r = dance_roll(dance.seed, ps.moves, 0x6b00_7e33);
                if ps.pose != 0 {
                    ps.prev = ps.pose;
                }
                if ps.special_cd == 0 && r < 0.02 && ps.prev != 11 {
                    pose = 11;
                    ps.timer = 21;
                    ps.c4 = 27;
                    ps.special_cd = 100;
                } else if ps.special_cd == 0 && r < 0.045 && ps.prev != 7 {
                    pose = 7;
                    ps.timer = 21;
                    ps.special_cd = 100;
                } else if ps.special_cd == 0 && r < 0.07 && ps.prev != 8 {
                    pose = 8;
                    ps.timer = 21;
                    ps.special_cd = 100;
                } else if r < 0.15 {
                    pose = 1;
                    ps.timer = 6;
                } else if r < 0.25 {
                    pose = if ps.turn == 3 { 4 } else { 3 };
                    ps.turn = pose;
                    ps.timer = 7;
                } else {
                    match ps.cycle {
                        0 => {
                            pose = match ps.step & 3 {
                                1 => 9,
                                3 => 10,
                                _ => 2,
                            };
                            ps.step = (ps.step + 1) & 3;
                        }
                        1 => {
                            pose = if ps.step == 0 {
                                9
                            } else if ps.step != 2 {
                                2
                            } else {
                                10
                            };
                            ps.step = (ps.step + 1) % 4;
                        }
                        2 => {
                            pose = if ps.step != 0 { 10 } else { 9 };
                            ps.step = (ps.step + 1) % 3;
                        }
                        _ => {
                            pose = match ps.step % 3 {
                                0 => 10,
                                1 => 2,
                                _ => 9,
                            };
                            ps.step = (ps.step + 1) % 3;
                        }
                    }
                    ps.timer = 6;
                }
                ps.pose = pose;
                ps.lock = 0;

                if ps.overlay_cd == 0 {
                    if ps.t60 == 0 && dance_roll(dance.seed, ps.moves, 0x3b60_8841) < 0.02 {
                        ps.t60 = 60;
                        ps.overlay_cd = 120;
                    } else if ps.c4 == 0
                        && ps.c8 == 0
                        && dance_roll(dance.seed, ps.moves, 0x9c88_4210) < 0.03
                    {
                        ps.c8 = 21;
                        ps.overlay_cd = 120;
                    }
                }
                if ps.spin == 0 && ps.spin_cd == 0 {
                    ps.accum += 2;
                }
            }
        }
    }
    if dance.moment && ps.spin == 0 && ps.spin_cd == 0 {
        ps.accum += 12;
    }

    let t = ps.timer;
    let i = |k: i32| (k & 63) as usize;
    match pose {
        1 => {
            e4[1..=6].copy_from_slice(&[-4, -8, -6, 2, 6, 2]);
            y += e4[i(t)];
        }
        2 => {
            e4[1..=6].copy_from_slice(&[1, 2, 3, 5, 6, 2]);
            hy = e4[i(t)];
        }
        3 | 4 => {
            let s = if pose == 3 { 1 } else { -1 };
            e4[7..=13].copy_from_slice(&[s, 2 * s, 3 * s, 4 * s, 3 * s, 2 * s, s]);
            x += e4[i(i(t) as i32 + 6)];
            if ps.timer < 3 {
                ps.lock = 1;
            }
        }
        5 => {
            for k in 0..20 {
                e4[15 + k] = 20 - k as i32;
            }
            if t > 61 {
                y += e4[i(t - 46)];
            } else {
                y += if t >= 10 { 20 } else { 19 };
            }
            if t < 51 {
                flags = 3;
            }
            if t < 2 {
                ps.timer = 50;
                ps.lock = 1;
            }
        }
        6 => {
            hx = 35 - fixed(cos512(t * 8), 35);
            hy = fixed(sin512(t * 8), 17);
        }
        7 | 8 => {
            let (a, b) = if pose == 7 { (1, 8) } else { (32, 64) };
            if matches!(t, 21 | 20 | 19 | 15 | 14 | 13) || t < 1 {
                flags = a;
            }
            if matches!(t, 18 | 17 | 16 | 12 | 11 | 10) || t < 1 {
                flags |= b;
            }
        }
        9 => {
            e4[1..=12].copy_from_slice(&[-2, -4, -6, -4, -3, -2, 0, 2, 4, 2, 1, 0]);
            hx = e4[i(t)];
            hy = e4[i(i(t) as i32 + 6)];
        }
        10 => {
            e4[1..=12].copy_from_slice(&[0, 2, 4, 2, 1, 0, 2, 4, 6, 4, 3, 2]);
            hx = e4[i(i(t) as i32 + 6)];
            hy = e4[i(t)];
        }
        11 => {
            const BOB: [i32; 21] = [
                -9, -6, -9, -11, -12, -12, -12, -11, -9, -6, -3, 3, 6, 9, 11, 12, 12, 12, 11, 9, 6,
            ];
            const SWAY: [i32; 21] = [
                0, 0, 0, 1, 2, 4, 5, 7, 8, 8, 8, 8, 7, 5, 4, 2, 1, 0, 0, 0, 0,
            ];
            e4[15..36].copy_from_slice(&BOB);
            e4[36..57].copy_from_slice(&SWAY);
            y += e4[i(36 - t)];
            x += e4[i(57 - t)];
        }
        12 => {
            // The gesture: the head reaches toward the point, holds a beat, and comes back.
            let k = if t > 14 {
                21 - t
            } else if t > 6 {
                7
            } else {
                t
            };
            hx = ps.point.0 * k / 7;
            hy = ps.point.1 * k / 7;
        }
        _ => {}
    }

    ps.timer -= 1;
    if ps.accum > 0 {
        ps.accum -= 1;
    }
    if ps.special_cd > 0 {
        ps.special_cd -= 1;
    }
    if ps.overlay_cd > 0 {
        ps.overlay_cd -= 1;
    }
    if ps.face_cd > 0 {
        ps.face_cd -= 1;
    }
    if ps.spin_cd > 0 {
        ps.spin_cd -= 1;
    }

    // Tongue (t200) and grin (t200b) are mutually exclusive, with a breather between expressions.
    if ps.t200 < 1 && ps.t200b < 1 && ps.face_cd == 0 {
        let want_tongue = (dance.impact
            && dance_roll(dance.seed, ps.moves.wrapping_add(time as u32), 0x1616_55aa) < 0.45)
            || (dance.hit && dance_roll(dance.seed, ps.moves, 0x1616_7200) < 0.01)
            || (((time & 4352) == 4352) && ps.timer == -20);
        let want_grin = (dance.moment
            && dance_roll(dance.seed, ps.moves.wrapping_add(time as u32), 0x2560_720b) < 0.20)
            || (dance.hit && dance_roll(dance.seed, ps.moves, 0x2560_9911) < 0.01)
            || ((time & 4353) == 4096 && ps.timer == -20);
        if want_grin && !dance.impact {
            ps.t200b = 110;
            ps.face_cd = 320;
        } else if want_tongue {
            ps.t200 = 100;
            ps.face_cd = 320;
        }
    }
    if ps.spin > 0 || ps.spin_cd > 0 {
        ps.accum = 0;
    } else if ps.accum > 120 {
        ps.spin = 512;
        ps.accum = 0;
        ps.spin_cd = 900;
    }
    if ps.timer < 1 {
        if pose != 0 {
            ps.prev = pose;
        }
        ps.pose = 0;
        if ps.timer < -32768 {
            ps.timer = -32768;
        }
    }

    // The expressions over the pose.
    let blink = time & 4095;
    if matches!(blink, 46..=48 | 365..=367 | 381..=383 | 1623..=1625) {
        flags |= 3;
    }
    if ps.t200b > 0 {
        ps.t200 = 0;
        flags |= 256;
        ps.t200b -= 1;
    } else if ps.t200 > 0 {
        flags |= 16;
        ps.t200 -= 1;
    }
    if ps.t60 > 0 {
        flags |= 128;
        ps.t60 -= 1;
    }
    if ps.c4 > 0 {
        let c = ps.c4;
        if c < 4 || (13..=15).contains(&c) || (19..=21).contains(&c) || c == 26 || c == 27 {
            flags |= 0x600;
        }
        if c < 4 || (10..=12).contains(&c) || (16..=18).contains(&c) || (22..=24).contains(&c) {
            flags |= 0x1800;
        }
        ps.c4 -= 1;
    }
    if ps.c8 > 0 {
        let c = ps.c8;
        if (19..=21).contains(&c) || (1..=3).contains(&c) {
            flags |= 0x200;
        }
        if (16..=18).contains(&c) || (4..=6).contains(&c) {
            flags |= 0x800;
        }
        if (13..=15).contains(&c) || (7..=9).contains(&c) {
            flags |= 0x1000;
        }
        if (10..=12).contains(&c) {
            flags |= 0x400;
        }
        ps.c8 -= 1;
    }
    PoseArgs {
        x,
        y,
        hx,
        hy,
        flags,
    }
}

/// Number of `vec4` blocks the sheep occupies at the front of `uHead` (`bellamy_sheep.glsl`).
pub(crate) const SHEEP_BLOCKS: usize = blocks::MARKS + 2 * MARKS;
/// Number of `f32` lanes the sheep occupies at the front of `uHead`.
pub(crate) const SHEEP_FLOATS: usize = SHEEP_BLOCKS * 4;

/// All six non-repeating orders in which the pink/punk crest's 3 spikes can flash.
pub(crate) const CREST_PERMS: [[u8; 3]; 6] = [
    [0, 1, 2],
    [0, 2, 1],
    [1, 0, 2],
    [1, 2, 0],
    [2, 0, 1],
    [2, 1, 0],
];

/// Maps an outfit name (from `scene.toml` / assistant settings) to its numeric skin id (`0..=7`).
pub(crate) fn skin_id_named(name: &str) -> i32 {
    match name {
        "Pink bow" => 1,
        "Top hat" => 2,
        "Pink with sunglasses" => 3,
        "Red cap" => 4,
        "Peace badge" => 5,
        "Punk" => 6,
        "Cowboy" => 7,
        _ => 0,
    }
}

/// The sheep's wool colour for `skin` (`0..=7`).
pub(crate) fn wool_colour(skin: i32) -> u32 {
    match skin {
        3 => 0xff70ed,
        6 => 0xff80ff,
        _ => WOOL,
    }
}

/// Everything needed to lay out Bellamy's sheep into the leading [`SHEEP_BLOCKS`] of `uHead`.
/// Shared between the main visualizer scene and the desktop assistant character driver so both
/// render the exact same sheep geometry, outfits, and crest flashes.
#[derive(Clone, Copy)]
pub(crate) struct SheepFrameInput {
    pub pose: PoseArgs,
    pub spin: i32,
    pub tick: i32,
    pub skin: i32,
    pub crest_lit: [bool; 3],
}

/// Packs Bellamy's sheep (clock/wool, body, face, ears, legs, feet, 21 wool puffs, and up to
/// [`MARKS`] outfit/face marks) into the leading [`SHEEP_FLOATS`] lanes of `values` and `jumps`.
pub(crate) fn pack_sheep_into(
    input: &SheepFrameInput,
    values: &mut [f32],
    jumps: &mut [f32],
    mut written: Option<&mut [bool]>,
) {
    debug_assert!(values.len() >= SHEEP_FLOATS);
    debug_assert!(jumps.len() >= SHEEP_FLOATS);

    let mut set_lanes = |block: usize, v: [f32; 4], j: [f32; 4]| {
        let base = block * 4;
        values[base..base + 4].copy_from_slice(&v);
        jumps[base..base + 4].copy_from_slice(&j);
        if let Some(w) = written.as_deref_mut() {
            w[base..base + 4].fill(true);
        }
    };
    macro_rules! set {
        ($block:expr, $v:expr, $jump:expr) => {
            set_lanes($block, $v, [$jump; 4])
        };
    }

    let pose = input.pose;
    let skin = input.skin;
    let (x, y) = (pose.x as f32, pose.y as f32);
    let flag = |bit: i32| if pose.flags & bit != 0 { 1.0 } else { 0.0 };

    set!(
        blocks::CLOCK,
        [input.tick as f32, wool_colour(skin) as f32, 0.0, 0.0],
        0.0
    );
    set!(blocks::SHEEP, [x, y, pose.hx as f32, pose.hy as f32], SLIDE);
    // Tongue and grin never show at the same time.
    let grin = flag(256);
    let tongue = if grin > 0.5 { 0.0 } else { flag(16) };
    let boots = skin == 6 || skin == 7;
    let boot = match skin {
        6 => 0xff0080,
        7 => 0x804000,
        _ => INK,
    };
    set!(
        blocks::FACE,
        [tongue, grin, boot as f32, if boots { 1.0 } else { 0.0 }],
        0.0
    );
    let ear_turns = ears(pose.flags);
    set!(
        blocks::EARS,
        [
            ear_turns[0].cos(),
            ear_turns[0].sin(),
            ear_turns[1].cos(),
            ear_turns[1].sin(),
        ],
        ANY
    );

    // The legs: hip, knee, foot. A leg kicks out on its flag. Otherwise it hangs straight down
    // while the sheep is in the air and stays planted where it stands while the sheep is on the
    // ground.
    const HIP: [f32; 4] = [-15.0, -10.0, 15.0, 10.0];
    const STAND: [f32; 4] = [-17.0, -10.0, 15.0, 8.0];
    const KICK: [(i32, f32); 4] = [(512, -8.0), (2048, -8.0), (1024, 8.0), (4096, 8.0)];
    let mut feet = [0.0; 4];
    for leg in 0..4 {
        let top_x = x + HIP[leg];
        let (knee_x, foot_x, foot_y);
        if pose.flags & KICK[leg].0 != 0 {
            knee_x = top_x + KICK[leg].1;
            foot_x = knee_x;
            foot_y = y + 30.0;
        } else if y < 0.0 {
            knee_x = top_x;
            foot_x = top_x;
            foot_y = y + 35.0;
        } else {
            foot_x = STAND[leg];
            foot_y = STAND_FOOT_Y;
            knee_x = ((foot_x + top_x) * 0.5).floor() - (y * 0.5).floor();
        }
        let top_y = y + HIP_OFFSET_Y;
        let knee_y = ((foot_y + top_y) * 0.5).floor();
        set!(blocks::LEGS + leg, [top_x, knee_x, knee_y, foot_x], SLIDE);
        feet[leg] = foot_y;
    }
    set!(blocks::FEET, feet, SLIDE);

    // The wool: the spin turns 21 puffs smoothly round the body's ellipse.
    for (i, (&angle, &rx)) in WOOL_ANGLE.iter().zip(&WOOL_RX).enumerate() {
        let a = (angle + input.spin) & 511;
        let px = 30.0 * cos512(a) + x;
        let py = 15.0 * sin512(a) + y;
        set!(blocks::WOOL + i, [px, py, rx, 5.0], SLIDE);
    }

    // The marks of the sheep's face and outfit (see `Mark`). The shader draws them in this
    // order: the eyes (or the outfit's glasses), the crest and the earring, the hat, bow or badge.
    let (hx, hy) = (pose.hx as f32, pose.hy as f32);
    let head = (x - 35.0 + hx, y + hy);
    let on = |bit: i32| pose.flags & bit != 0;
    let accent = match skin {
        3 => 0xff70ed,
        6 => 0xff0080,
        7 => 0x804000,
        _ => INK,
    };
    let at = |dx: f32, dy: f32| (x + dx + hx, head.1 + dy);
    let mut marks: Vec<Mark> = Vec::with_capacity(MARKS);
    let none = Mark::circle((0.0, 0.0), 0.0);

    // The eyes always take six marks, so that a mark moves between ticks as the same mark.
    match skin {
        3 => {
            // Sunglasses: two flat-topped lenses and their bar.
            let lens = |dx: f32| Mark {
                cut: head.1 - 6.2,
                ..Mark::new(MarkKind::EllipseBelow, at(dx, -4.0), (5.8, 5.8), 0.0)
            };
            let grey = 0x858a94;
            marks.push(lens(-30.0).joined(Join::Start, Paint::Later));
            marks.push(lens(-40.0).joined(Join::Union, Paint::Flat).colour(grey));
            marks.push(Mark::segment(at(-46.0, -6.2), at(-22.0, -6.2), 0.65).colour(grey));
            marks.extend([none; 3].map(Mark::off));
        }
        5 => {
            let grey = 0xcccccc;
            marks.push(Mark::circle(at(-30.0, -4.0), 4.8).joined(Join::Start, Paint::Later));
            marks.push(
                Mark::circle(at(-40.0, -4.0), 4.8)
                    .joined(Join::Union, Paint::Flat)
                    .colour(grey),
            );
            marks.push(Mark::segment(at(-46.0, -6.0), at(-22.0, -6.0), 0.55).colour(grey));
            marks.extend([none; 3].map(Mark::off));
        }
        _ => {
            // Each eye: its white, its lid (while half shut), its pupil. A shut eye shows none.
            for (shut, wide, (half, open), (lid_from, lid_to)) in [
                (on(1), on(4), (-30.0, -27.0), (-35.0, -24.0)),
                (on(2), on(8), (-40.0, -43.0), (-45.5, -34.5)),
            ] {
                let ex = if wide { open } else { half };
                let white = Mark::circle(at(ex, -4.0), if wide { 8.5 } else { 5.6 });
                let lid = Mark::segment(at(lid_from, -6.5), at(lid_to, -6.5), 0.65).colour(INK);
                let pupil = Mark::circle(at(ex + 0.3, -3.6), 1.1).colour(INK);
                if shut {
                    marks.extend([white.off(), lid.off(), pupil.off()]);
                } else {
                    marks.extend([white, if wide { lid.off() } else { lid }, pupil]);
                }
            }
        }
    }

    // The crest and earring of the pink and the punk outfits.
    if skin == 3 || skin == 6 {
        let base = (head.0 + 1.0, head.1 - 12.0);
        let plus = |dx: f32, dy: f32| (base.0 + dx, base.1 + dy);
        let right = if input.crest_lit[0] { YELLOW } else { accent };
        let left = if input.crest_lit[1] { YELLOW } else { accent };
        let middle = if input.crest_lit[2] { YELLOW } else { accent };
        marks.push(Mark::segment(base, plus(4.0, -10.0), 0.75).colour(right));
        marks.push(Mark::segment(base, plus(-3.0, -12.0), 0.75).colour(left));
        marks.push(Mark::segment(base, plus(1.0, -16.0), 0.75).colour(middle));
        if skin == 6 {
            marks.push(Mark::segment(plus(4.0, -10.0), plus(8.0, -6.0), 0.75).colour(right));
            marks.push(Mark::segment(plus(-3.0, -12.0), plus(-6.0, -7.0), 0.75).colour(left));
        }
        // The earring hangs from the left ear and swings back by a third of its turn. Its two
        // bars are turned back into the canvas through the ear's turn and its own.
        let ear = ear_turns[1];
        let ear_pivot = (head.0 - 3.5, head.1 - 11.2);
        let attach = (head.0 - 18.8, head.1 - 7.5);
        let swing = -ear / 1.05 * 0.35;
        let place = |p: (f32, f32)| unturn(unturn(p, attach, swing), ear_pivot, ear);
        let gold = 0xffeb0d;
        let rel = |dx: f32, dy: f32| place((attach.0 + dx, attach.1 + dy));
        marks.push(
            Mark::segment(rel(0.0, 0.0), rel(0.0, 5.8), 0.85).joined(Join::Start, Paint::Later),
        );
        marks.push(
            Mark::segment(rel(-1.2, 5.5), rel(1.5, 5.5), 0.85)
                .joined(Join::Union, Paint::Flat)
                .colour(gold),
        );
    }

    // The hat, the bow or the badge.
    let crown = x - 34.0 + hx;
    let flip = on(128);
    match skin {
        1 => {
            // The bow turns on the flip flag every other two ticks.
            let c = (crown, head.1 - 16.0);
            let turned = flip && (input.tick & 2) == 0;
            let wings = if turned {
                [(c.0, c.1 - 9.0), (c.0, c.1 + 9.0)]
            } else {
                [(c.0 - 9.0, c.1), (c.0 + 9.0, c.1)]
            };
            let bow = |b: (f32, f32)| Mark::new(MarkKind::Triangle, c, b, 3.0);
            marks.push(bow(wings[0]).joined(Join::Start, Paint::Later));
            marks.push(bow(wings[1]).joined(Join::Union, Paint::Later));
            marks.push(
                Mark::circle(c, 2.2)
                    .joined(Join::Union, Paint::Grain)
                    .colour(0xff99a8),
            );
        }
        2 => {
            let hat = |cy: f32, half: (f32, f32)| {
                Mark::new(MarkKind::Box, (crown, head.1 + cy), half, 0.0)
            };
            marks.push(hat(-23.0, (8.5, 9.0)).joined(Join::Start, Paint::Later));
            marks.push(
                hat(-13.5, (17.0, 1.2))
                    .joined(Join::Union, Paint::Flat)
                    .colour(INK),
            );
            marks.push(hat(-15.8, (8.5, 1.25)).colour(0xe03d33));
        }
        4 => {
            let dome = Mark {
                cut: head.1 - 12.2,
                ..Mark::new(MarkKind::EllipseAbove, at(-33.5, -13.0), (11.2, 7.5), 0.0)
            };
            let visor = if flip {
                Mark::segment(at(-30.0, -13.2), at(-13.5, -11.0), 1.4)
            } else {
                Mark::segment(at(-37.0, -13.2), at(-53.5, -11.0), 1.4)
            };
            marks.push(dome.joined(Join::Start, Paint::Later));
            marks.push(visor.joined(Join::Union, Paint::Grain).colour(0xf02929));
        }
        5 => {
            let c = (x + 20.0, y - 3.0);
            let plus = |dx: f32, dy: f32| (c.0 + dx, c.1 + dy);
            marks.push(Mark::circle(c, 5.6));
            marks.push(
                Mark::segment(plus(0.0, -5.2), plus(0.0, 5.2), 0.65)
                    .joined(Join::Start, Paint::Later),
            );
            marks.push(
                Mark::segment(plus(0.0, -1.0), plus(3.8, 3.5), 0.65)
                    .joined(Join::Union, Paint::Later),
            );
            marks.push(
                Mark::segment(plus(0.0, -1.0), plus(-3.8, 3.5), 0.65)
                    .joined(Join::Union, Paint::Flat)
                    .colour(INK),
            );
        }
        7 => {
            let c = (crown, head.1 - 13.0);
            let dome = Mark {
                cut: head.1 - 12.5,
                ..Mark::new(MarkKind::EllipseAbove, c, (11.2, 14.5), 0.0)
            };
            let dent = Mark::circle((crown, head.1 - 28.0), 2.8);
            let tip = if flip { 3.0 } else { -3.0 };
            let brim = |from: f32, to: f32, rise: f32| {
                Mark::segment(
                    (crown + from, c.1 - 0.5),
                    (crown + to, c.1 - 0.5 + rise),
                    1.3,
                )
            };
            let brown = 0x8c470a;
            marks.push(dome.joined(Join::Start, Paint::Later));
            marks.push(dent.joined(Join::Cut, Paint::Later));
            marks.push(brim(-10.0, -25.0, tip).joined(Join::Union, Paint::Later));
            marks.push(brim(10.0, 25.0, tip).joined(Join::Union, Paint::Later));
            marks.push(
                brim(-10.5, 10.5, 0.0)
                    .joined(Join::Union, Paint::Grain)
                    .colour(brown),
            );
            // The band stays within the dome.
            marks.push(
                Mark::segment(
                    (crown - 10.5, head.1 - 14.8),
                    (crown + 10.5, head.1 - 14.8),
                    0.8,
                )
                .joined(Join::Start, Paint::Later),
            );
            marks.push(
                Mark::segment(
                    (crown - 4.5, head.1 - 24.0),
                    (crown - 6.5, head.1 - 20.0),
                    0.75,
                )
                .joined(Join::Union, Paint::Later),
            );
            marks.push(dome.joined(Join::Within, Paint::Later));
            marks.push(dent.joined(Join::Cut, Paint::Flat).colour(0x522400));
        }
        _ => {}
    }
    assert!(marks.len() <= MARKS, "{} marks", marks.len());

    // The box they are all in.
    let (mut lo, mut hi) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
    for (i, mark) in marks.iter().take(MARKS).enumerate() {
        let reach = match mark.kind {
            MarkKind::Box | MarkKind::EllipseAbove | MarkKind::EllipseBelow => {
                mark.b.0.max(mark.b.1) + mark.r
            }
            MarkKind::Triangle => (mark.b.0 - mark.a.0).hypot(mark.b.1 - mark.a.1) + mark.r,
            _ => mark.r,
        } + 1.0;
        if mark.code_on() {
            for p in [mark.a, mark.b] {
                lo = (lo.0.min(p.0 - reach), lo.1.min(p.1 - reach));
                hi = (hi.0.max(p.0 + reach), hi.1.max(p.1 + reach));
            }
            let block = blocks::MARKS + 2 * i;
            set!(block, [mark.a.0, mark.a.1, mark.b.0, mark.b.1], SLIDE);
            // The code and the colour are words. They are never drawn between two ticks.
            set_lanes(
                block + 1,
                [mark.r, mark.cut, mark.code(), mark.colour as f32],
                [SLIDE, SLIDE, 0.0, 0.0],
            );
        }
    }
    if lo.0 > hi.0 {
        (lo, hi) = ((0.0, 0.0), (0.0, 0.0));
    }
    set!(blocks::MARKS_BOX, [lo.0, lo.1, hi.0, hi.1], ANY);
}

/// Allocates and packs the [`SHEEP_FLOATS`] uniform blocks and jump thresholds for a standalone
/// sheep pass (used by the desktop assistant's `BellamyDriver`).
pub(crate) fn pack_sheep_blocks(input: &SheepFrameInput) -> (Vec<f32>, Vec<f32>) {
    let mut values = vec![0.0; SHEEP_FLOATS];
    let mut jumps = vec![0.0; SHEEP_FLOATS];
    pack_sheep_into(input, &mut values, &mut jumps, None);
    (values, jumps)
}

/// The values of one tick and how far each may move from one tick to the next and still be drawn
/// between them. A value that moves further jumps. Lanes that were not written in both ticks never
/// interpolate, so props never flash back toward the origin when turning on or off.
struct Out {
    values: Vec<f32>,
    jumps: Vec<f32>,
    written: Vec<bool>,
}

/// A position: it slides between ticks unless it jumps further than this.
const SLIDE: f32 = 24.0;
/// A value that counts continuously: frames draw it between ticks while active.
const ANY: f32 = f32::INFINITY;

impl Out {
    fn new() -> Self {
        Self {
            values: vec![0.0; blocks::COUNT * 4],
            jumps: vec![ANY; blocks::COUNT * 4],
            written: vec![false; blocks::COUNT * 4],
        }
    }

    fn set(&mut self, block: usize, values: [f32; 4], jump: f32) {
        let base = block * 4;
        self.values[base..base + 4].copy_from_slice(&values);
        self.jumps[base..base + 4].fill(jump);
        self.written[base..base + 4].fill(true);
    }

    fn set_lane(&mut self, block: usize, lane: usize, value: f32, jump: f32) {
        let idx = block * 4 + lane;
        self.values[idx] = value;
        self.jumps[idx] = jump;
        self.written[idx] = true;
    }
}

/// Bellamy's state.
pub struct BellamyState {
    /// Seconds of a tick that have passed since the last tick.
    acc: f32,
    /// The original's clock.
    time: i32,
    ps: PoseState,
    heard: Heard,
    /// The canvas: width and height.
    w: f32,
    h: f32,
    /// The time of day on the original's clock of the day, and how much it is night.
    day: f32,
    night: f32,
    /// Shuffle-bag director so stage props rotate through the full cast instead of repeating one.
    prop_bag: [u8; PROP_COUNT],
    prop_cursor: usize,
    prop_round: u32,
    prop_cooldown: i32,
    last_prop: u8,
    /// Cooldown (ticks) between night meteor showers.
    meteor_cooldown: i32,
    /// Cooldown (ticks) between background cloud spawns.
    cloud_cooldown: i32,
    // The original's `SceneState`.
    walk: i32,
    walk_start: bool,
    deco: i32,
    snow: i32,
    fly: i32,
    fly_start: bool,
    apple: i32,
    apple_start: bool,
    petal: i32,
    petal_k: i32,
    leaf_idx: usize,
    leaf_start: [bool; 3],
    leaf_t: [i32; 3],
    eq: [i32; 4],
    cloud: i32,
    cloud_start: bool,
    tree: i32,
    tree_start: bool,
    mouth: i32,
    rain: i32,
    rain_start: bool,
    fountain: i32,
    fountain_total: i32,
    fountain_seed: u32,
    fountain_start: bool,
    confetti: i32,
    confetti_start: bool,
    worm: i32,
    worm_start: bool,
    ring: i32,
    ring_turn: f32,
    ring_start: bool,
    ring2: i32,
    ring2_turn: f32,
    ring2_last_x: f32,
    ring2_start: bool,
    /// Random non-repeating order in which the punk/pink crest's 3 spikes flash on 3 consecutive
    /// beats when the wink/crest action (`pose == 7`) starts.
    crest_order: [u8; 3],
    /// Which of the 3 crest flashes is active (`0..3`; `3` means inactive).
    crest_step: usize,
    /// Ticks remaining that the current crest spike stays lit.
    crest_lit: i32,
    /// Ticks elapsed since the last beat during a crest sequence.
    crest_wait: i32,
    /// The last tick's values and this tick's.
    prev: Out,
    curr: Out,
}

impl Default for BellamyState {
    fn default() -> Self {
        Self {
            acc: 0.0,
            time: 0,
            ps: PoseState::default(),
            heard: Heard::default(),
            w: STAGE_SHORT * (16.0 / 9.0),
            h: STAGE_SHORT,
            day: 9000.0,
            night: 0.0,
            prop_bag: [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
            prop_cursor: PROP_COUNT,
            prop_round: 0,
            prop_cooldown: 360,
            last_prop: u8::MAX,
            meteor_cooldown: 600,
            cloud_cooldown: 120,
            walk: 0,
            walk_start: false,
            deco: 0,
            snow: 0,
            fly: 0,
            fly_start: false,
            apple: 0,
            apple_start: false,
            petal: 0,
            petal_k: 0,
            leaf_idx: 0,
            leaf_start: [false; 3],
            leaf_t: [0; 3],
            eq: [0; 4],
            cloud: 0,
            cloud_start: false,
            tree: 0,
            tree_start: false,
            mouth: 0,
            rain: 0,
            rain_start: false,
            fountain: 0,
            fountain_total: 1,
            fountain_seed: 0,
            fountain_start: false,
            confetti: 0,
            confetti_start: false,
            worm: 0,
            worm_start: false,
            ring: 0,
            ring_turn: 0.0,
            ring_start: false,
            ring2: 0,
            ring2_turn: 0.0,
            ring2_last_x: 0.0,
            ring2_start: false,
            crest_order: [0, 1, 2],
            crest_step: 3,
            crest_lit: 0,
            crest_wait: 0,
            prev: Out::new(),
            curr: Out::new(),
        }
    }
}

fn inp(ctx: &UpdateContext, idx: usize) -> f32 {
    ctx.inputs.get(idx).copied().unwrap_or(0.0)
}

fn prm(ctx: &UpdateContext, idx: usize) -> f32 {
    ctx.params.get(idx).copied().unwrap_or(0.0)
}

impl BellamyState {
    /// Advance one frame: take the ticks of the original's clock that are due, and hand the
    /// shader this frame's values (see [`blocks`]).
    pub fn update(&mut self, ctx: &mut UpdateContext) -> Vec<f32> {
        // Scale by the shorter side of the viewport so narrowing a wide window keeps the sheep the
        // same size until width becomes the shorter side.
        let aspect = ctx.frame.aspect.max(0.1);
        if aspect >= 1.0 {
            (self.w, self.h) = (STAGE_SHORT * aspect, STAGE_SHORT);
        } else {
            (self.w, self.h) = (STAGE_SHORT, STAGE_SHORT / aspect);
        }

        self.sky(ctx);

        // What the music said since the last tick is heard at the next one.
        self.heard.hit |= inp(ctx, IN_HIT) > 0.5;
        self.heard.moment |= inp(ctx, IN_MOMENT) > 0.5;
        self.heard.note |= inp(ctx, IN_NOTE) > 0.5;
        self.heard.impact |= inp(ctx, IN_IMPACT) > 0.5;
        self.heard.kick = self.heard.kick.max(inp(ctx, IN_KICK));
        self.heard.treble = self.heard.treble.max(inp(ctx, IN_TREBLE));
        self.heard.snare = self.heard.snare.max(inp(ctx, IN_SNARE));

        if ctx.frame.first {
            self.moon_on_first();
            self.tick(ctx);
            self.prev.values.clone_from(&self.curr.values);
            self.prev.written.clone_from(&self.curr.written);
        }
        self.acc += ctx.dt();
        let mut ticks = 0;
        while self.acc >= TICK && ticks < MAX_TICKS {
            self.acc -= TICK;
            ticks += 1;
            std::mem::swap(&mut self.prev, &mut self.curr);
            self.tick(ctx);
        }
        if ticks == MAX_TICKS {
            self.acc = self.acc.min(TICK);
        }
        let alpha = (self.acc / TICK).clamp(0.0, 1.0);

        let mut out: Vec<f32> = (0..blocks::COUNT * 4)
            .map(|idx| {
                if !self.curr.written[idx] {
                    0.0
                } else if !self.prev.written[idx] {
                    self.curr.values[idx]
                } else {
                    let a = self.prev.values[idx];
                    let b = self.curr.values[idx];
                    let jump = self.curr.jumps[idx];
                    if (b - a).abs() > jump {
                        b
                    } else {
                        a + (b - a) * alpha
                    }
                }
            })
            .collect();
        let dusk =
            smoothstep(17850.0, 18080.0, self.day) * (1.0 - smoothstep(18080.0, 18250.0, self.day));
        out[blocks::CANVAS * 4..blocks::CANVAS * 4 + 4]
            .copy_from_slice(&[self.w, self.h, self.night, dusk]);
        out[blocks::CLOCK * 4] = self.time as f32 + alpha;
        out[blocks::CLOCK * 4 + 1] = wool_colour(prm(ctx, PM_SKIN).round() as i32) as f32;
        out
    }

    /// The time of day: the parameter's held hour, else the device's, else noon.
    fn sky(&mut self, ctx: &UpdateContext) {
        let (sunrise, sunset) = (prm(ctx, PM_SUNRISE), prm(ctx, PM_SUNSET));
        let held = prm(ctx, PM_HOUR);
        let device = inp(ctx, IN_LOCAL_TIME);
        let hours = if held >= 0.0 {
            held
        } else if device >= 0.0 {
            device
        } else {
            0.5 * (sunrise + sunset)
        };
        self.day = day_clock(hours, sunrise, sunset, prm(ctx, PM_TWILIGHT));
        self.night =
            smoothstep(17980.0, 18160.0, self.day) * (1.0 - smoothstep(23840.0, 24000.0, self.day));
    }

    /// Whether the moon is up at this time of day. In the original it rose at 18200 and fell before
    /// dawn 5485 ticks later.
    fn moon_up(&self) -> bool {
        (18200.0..23685.0).contains(&self.day)
    }

    /// A scene that opens at night finds the moon up.
    fn moon_on_first(&mut self) {
        if self.moon_up() {
            self.deco = 5475;
        }
    }

    fn any_prop_active(&self) -> bool {
        self.confetti > 0
            || self.confetti_start
            || self.fountain > 0
            || self.fountain_start
            || self.walk > 0
            || self.walk_start
            || self.ring > 0
            || self.ring_start
            || self.ring2 > 0
            || self.ring2_start
            || self.tree > 0
            || self.tree_start
            || self.apple > 0
            || self.apple_start
            || self.fly > 0
            || self.fly_start
            || !self.sky_free()
    }

    fn sky_free(&self) -> bool {
        self.cloud == 0
            && !self.cloud_start
            && self.worm == 0
            && !self.worm_start
            && self.rain == 0
            && !self.rain_start
    }

    fn prop_available(&self, prop: u8) -> bool {
        match prop {
            0 => self.confetti == 0 && !self.confetti_start,
            1 => self.fountain == 0 && !self.fountain_start,
            2 => self.walk == 0 && !self.walk_start,
            3 => self.ring == 0 && !self.ring_start,
            4 => self.ring2 == 0 && !self.ring2_start,
            5 => self.tree == 0 && !self.tree_start,
            6 => self.apple == 0 && !self.apple_start,
            7 => self.fly == 0 && !self.fly_start,
            8..=10 => self.sky_free(),
            _ => false,
        }
    }

    fn refill_prop_bag(&mut self, song_seed: u32) {
        self.prop_bag = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
        let base = rv_hash2(song_seed ^ 0x51a9_e701, self.prop_round);
        self.prop_round = self.prop_round.wrapping_add(1);
        for i in (1..PROP_COUNT).rev() {
            let h = rv_hash2(base, i as u32);
            let j = (h as usize) % (i + 1);
            self.prop_bag.swap(i, j);
        }
        if self.prop_bag[0] == self.last_prop {
            self.prop_bag.swap(0, PROP_COUNT - 1);
        }
        self.prop_cursor = 0;
    }

    fn start_next_prop(&mut self, song_seed: u32, frame_seed: u32) -> bool {
        if self.prop_cursor >= PROP_COUNT {
            self.refill_prop_bag(song_seed);
        }
        let found =
            (self.prop_cursor..PROP_COUNT).find(|&idx| self.prop_available(self.prop_bag[idx]));
        let idx = if let Some(idx) = found {
            idx
        } else {
            self.refill_prop_bag(song_seed);
            let Some(idx) = (0..PROP_COUNT).find(|&idx| self.prop_available(self.prop_bag[idx]))
            else {
                return false;
            };
            idx
        };
        self.prop_bag.swap(self.prop_cursor, idx);
        let prop = self.prop_bag[self.prop_cursor];
        self.prop_cursor += 1;
        self.last_prop = prop;
        match prop {
            0 => self.confetti_start = true,
            1 => {
                self.fountain_start = true;
                self.fountain_seed = frame_seed ^ song_seed.wrapping_mul(0x9e37_79b9);
            }
            2 => self.walk_start = true,
            3 => self.ring_start = true,
            4 => self.ring2_start = true,
            5 => self.tree_start = true,
            6 => self.apple_start = true,
            7 => self.fly_start = true,
            8 => self.worm_start = true,
            9 => self.cloud_start = true,
            10 => self.rain_start = true,
            _ => return false,
        }
        true
    }

    /// One tick of the original's `frame`.
    fn tick(&mut self, ctx: &UpdateContext) {
        let heard = std::mem::take(&mut self.heard);
        self.time = (self.time + 1) % CLOCK;
        let t = self.time;

        // Rotate through the full cast of stage props one at a time, leaving a calm breather
        // between props so the stage stays clean while still showing variety across a song.
        if !self.any_prop_active() {
            if self.prop_cooldown > 0 {
                self.prop_cooldown -= 1;
            }
            if (heard.moment && self.prop_cooldown <= 260) || self.prop_cooldown <= 0 {
                if self.start_next_prop(ctx.frame.song_seed, ctx.frame.seed) {
                    self.prop_cooldown = 500;
                } else {
                    self.prop_cooldown = 80;
                }
            }
        }
        if self.meteor_cooldown > 0 {
            self.meteor_cooldown -= 1;
        }
        if self.night >= 0.5
            && self.snow == 0
            && self.meteor_cooldown == 0
            && (heard.impact || (t % 1800 == 900 && (ctx.frame.seed & 1) == 0))
        {
            self.snow = 80;
            self.meteor_cooldown = 1800;
        }

        // Float occasional calm clouds with spacing so the sky never fills up all at once.
        if self.cloud_cooldown > 0 {
            self.cloud_cooldown -= 1;
        }
        if self.cloud_cooldown == 0
            && (heard.note || t % 500 == 200)
            && self.leaf_t[self.leaf_idx] == 0
        {
            self.leaf_start[self.leaf_idx] = true;
            self.leaf_idx = (self.leaf_idx + 1) % 3;
            self.cloud_cooldown = 260;
        }

        let energy = inp(ctx, IN_ENERGY);
        let dance_seed = rv_hash2(ctx.frame.song_seed ^ ctx.frame.seed, t as u32);
        let dance = Dance {
            busy: energy >= prm(ctx, PM_BUSY_AT),
            groove: energy >= prm(ctx, PM_GROOVE_AT),
            kick: heard.kick.max(inp(ctx, IN_KICK)) >= prm(ctx, PM_KICK_AT),
            hit: heard.hit,
            impact: heard.impact,
            moment: heard.moment,
            seed: dance_seed,
        };
        let was_pose = self.ps.pose;
        let mut pose = step_pose(&mut self.ps, t, dance);
        // When the wink/crest action (pose 7) starts, flash the three crest spikes once each in a
        // random non-repeating order across three consecutive beats.
        let started_pose7 = self.ps.pose == 7 && (was_pose != 7 || self.ps.timer == 20);
        if started_pose7 && self.crest_step >= 3 {
            let perm = (rv_hash2(dance_seed, 0x0c7e_5703) as usize) % CREST_PERMS.len();
            self.crest_order = CREST_PERMS[perm];
            self.crest_step = 0;
            self.crest_lit = 5;
            self.crest_wait = 0;
        } else if self.crest_step < 3 {
            if self.crest_lit > 0 {
                self.crest_lit -= 1;
            }
            if heard.hit && self.crest_wait > 0 {
                self.crest_step += 1;
                if self.crest_step < 3 {
                    self.crest_lit = 5;
                    self.crest_wait = 0;
                } else {
                    self.crest_lit = 0;
                }
            } else if self.crest_step == 2 && self.crest_lit == 0 {
                self.crest_step = 3;
            } else {
                self.crest_wait += 1;
                if self.crest_wait > 36 {
                    self.crest_step = 3;
                    self.crest_lit = 0;
                }
            }
        }
        // The first colour ball bounces right off the sheep's head at c == 45: give a quick nod.
        if self.ring == 45 && self.ps.pose == 0 {
            self.ps.pose = 2;
            self.ps.timer = 6;
            pose.hy = 3;
        }
        if self.worm > 33 && self.worm < 133 {
            self.ps.pose = 2;
            self.ps.timer = (t % 6) + 1;
            self.ps.t200b = 0;
            pose.flags = (pose.flags & !256) | 0xfc;
        }
        // Kick the right hind leg to wave the disco ball off or boot the resting second colour ball.
        if (9..=11).contains(&self.rain) || (13..=15).contains(&self.ring2) {
            pose.flags |= 1024;
        }

        let mut out = Out::new();
        let spin = self.ps.spin;
        // The wind-up: a sheep that stands on the ground sinks as the next section is announced.
        // This tick's drawing only (`ps` and the pose the other parts read stay as they were).
        let crouch = if pose.y >= 0 {
            ((STAND_FOOT_Y - HIP_OFFSET_Y) * BUILD_LEAN * build_at(ctx.inputs, IN_BUILD)).round()
                as i32
        } else {
            0
        };
        self.sheep(
            &mut out,
            PoseArgs {
                y: pose.y + crouch,
                ..pose
            },
            spin,
            prm(ctx, PM_SKIN).round().clamp(0.0, 7.0) as i32,
        );
        self.walk_spot(ctx, heard, &mut out);
        self.floor_lights(&mut out);
        self.moon(&mut out);
        self.satellite(ctx, heard, &mut out);
        self.meteors(&mut out);
        self.clouds(&mut out);
        self.airship(ctx, &mut out);
        self.walkers(&mut out);
        self.butterfly(&mut out);
        self.gulls(&mut out);
        self.ufo(&mut out);
        self.disco(&mut out);
        self.balls(&mut out);
        self.mole(heard, &mut out);
        self.bird(&mut out, pose);
        self.stars(&mut out);
        self.ps.spin = step_spin(self.ps.spin);
        self.curr = out;
    }

    /// Turns x in the original's pixels from the left into the shader's x from the middle.
    fn cx(&self, x: f32) -> f32 {
        x - 0.5 * self.w
    }

    /// Turns y in the original's pixels from the top into the shader's y from the middle (y grows
    /// downwards).
    fn cy(&self, y: f32) -> f32 {
        y - 0.5 * self.h
    }

    /// `drawSheep`: the legs, the wool, the head's offsets and the expression.
    fn sheep(&self, out: &mut Out, pose: PoseArgs, spin: i32, skin: i32) {
        let on = |bit: i32| pose.flags & bit != 0;
        let crest_lit = if on(4) && on(8) {
            [true, true, true]
        } else if self.crest_step < 3 {
            let active = if self.crest_lit > 0 {
                Some(self.crest_order[self.crest_step])
            } else {
                None
            };
            [active == Some(0), active == Some(1), active == Some(2)]
        } else if self.ps.pose == 7 {
            [false, false, false]
        } else {
            [on(8), on(4), false]
        };
        let input = SheepFrameInput {
            pose,
            spin,
            tick: self.time,
            skin,
            crest_lit,
        };
        pack_sheep_into(
            &input,
            &mut out.values[..SHEEP_FLOATS],
            &mut out.jumps[..SHEEP_FLOATS],
            Some(&mut out.written[..SHEEP_FLOATS]),
        );
    }

    /// `drawWalkSpot`: the walk starts, the spot on the grass, and the background sheep's hops on
    /// the hat and the snare while they wait.
    fn walk_spot(&mut self, ctx: &UpdateContext, heard: Heard, out: &mut Out) {
        if self.walk_start {
            self.walk_start = false;
            self.walk = 1000;
        }
        let c = self.walk;
        if c < 1 {
            return;
        }
        if (70..931).contains(&c) {
            let hop_at = prm(ctx, PM_HOP_AT);
            if self.petal_k < 1 {
                if heard.treble.max(inp(ctx, IN_TREBLE)) >= hop_at {
                    self.petal_k = 6;
                }
            } else {
                self.petal_k -= 1;
            }
            if self.petal < 1 {
                if heard.snare.max(inp(ctx, IN_SNARE)) >= hop_at {
                    self.petal = 6;
                }
            } else {
                self.petal -= 1;
            }
        }
        let spot = if c < 941 { c.min(60) } else { 1000 - c };
        let mic = self.walk_place().3;
        out.set(blocks::WALK, [spot as f32, mic as f32, 1.0, 0.0], SLIDE);
        out.jumps[blocks::WALK * 4 + 2] = 0.0;
    }

    /// `walkState`: the background sheep's x, their two hops and the microphone's height.
    fn walk_place(&self) -> (f32, i32, i32, i32) {
        let c = self.walk;
        let w = self.w;
        let t = self.time;
        if c >= 931 {
            let mic = if c < 950 { 950 - c } else { 0 };
            (w - 980.0 + c as f32, t & 1, (t - 1) & 1, mic)
        } else if c >= 70 {
            (w - 50.0, self.petal_k, self.petal, 20)
        } else {
            (w - c as f32 + 20.0, t & 1, (t - 1) & 1, c.min(20))
        }
    }

    /// `drawWalkSheep` and `drawWalkMic`: the background sheep and the walk's count.
    fn walkers(&mut self, out: &mut Out) {
        if self.walk < 1 {
            return;
        }
        let (x, a, b, _) = self.walk_place();
        out.set(
            blocks::WALKERS,
            [self.cx(x), a as f32, self.cx(x + 30.0), b as f32],
            SLIDE,
        );
        self.walk -= 1;
    }

    /// `drawFloorLights`: the lights on the floor while the mirror ball hangs.
    fn floor_lights(&self, out: &mut Out) {
        let c = self.rain;
        if !(c > 60 && c < 940) {
            return;
        }
        let fade = smoothstep(60.0, 95.0, c as f32) * (1.0 - smoothstep(905.0, 940.0, c as f32));
        out.set(blocks::LIGHTS, [fade, 0.0, 0.0, 0.0], ANY);
        let (w, h) = (self.w.round() as i32, self.h.round() as i32);
        let q2 = (h >> 2).max(1);
        let time = self.time;
        let (mut soff, mut yoff, mut xadd) = (0, 0, 0);
        for (idx, &xt) in LIGHT_XT.iter().enumerate() {
            let iv9 = (xt + yoff) % q2;
            let x1 = (w - ((((iv9 * 20) / q2 + 20) * time) >> 2) + xt + soff).rem_euclid(w);
            let y1 = iv9 - 10 + ((h * 3) >> 2);
            let x2 = (((((iv9 * 12) / q2 + 12) * time) >> 2) + w + xt + xadd).rem_euclid(w);
            let y2 = iv9 + (h >> 1) + 10;
            let block = blocks::LIGHT_SPOTS + idx;
            out.set(
                block,
                [
                    self.cx(x1 as f32),
                    self.cy(y1 as f32),
                    self.cx(x2 as f32),
                    self.cy(y2 as f32),
                ],
                SLIDE,
            );
            soff += 107;
            yoff += 89;
            xadd += 69;
        }
    }

    /// `drawMoon`: it rises when the night has begun, stays, and falls away before dawn.
    fn moon(&mut self, out: &mut Out) {
        if self.moon_up() {
            if self.deco == 0 {
                self.deco = 5500;
            } else if self.deco <= 5476 {
                self.deco = 5476;
            }
        } else if self.deco > 17 {
            self.deco = 17;
        }
        let d = self.deco;
        if d <= 0 {
            return;
        }
        let y = if d < 5476 {
            if d < 17 { (d - 7) * 3 } else { 30 }
        } else {
            MOON_Y[(5500 - d) as usize]
        };
        out.set_lane(blocks::MOON_SAT, 0, 1.0, 0.0);
        out.set_lane(blocks::MOON_SAT, 1, self.cy(y as f32), SLIDE);
        self.deco -= 1;
    }

    /// `drawSatellite`: it crosses the sky from completely off-screen left to completely off-screen
    /// right, and its light blinks with the hat.
    fn satellite(&mut self, ctx: &UpdateContext, heard: Heard, out: &mut Out) {
        if self.cloud_start {
            self.cloud_start = false;
            self.cloud = self.w.round() as i32 + 34;
        }
        if self.cloud <= 0 {
            return;
        }
        let x = self.w - self.cloud as f32 + 17.0;
        out.set_lane(blocks::MOON_SAT, 2, 1.0, 0.0);
        out.set_lane(blocks::MOON_SAT, 3, self.cx(x), SLIDE);
        let q3 = (self.h.round() as i32 >> 3) as f32;
        let beacon = heard.treble.max(inp(ctx, IN_TREBLE)).clamp(0.0, 1.0);
        out.set_lane(blocks::SAT_METEOR, 0, self.cy(q3), SLIDE);
        out.set_lane(blocks::SAT_METEOR, 1, beacon, ANY);
        self.cloud -= 1;
    }

    /// `drawMeteors`: a shower of meteors draws one line a tick.
    fn meteors(&mut self, out: &mut Out) {
        if self.snow <= 0 {
            return;
        }
        let (w, h) = (self.w.round() as i32, self.h.round() as i32);
        let v = (METEOR_X[((self.snow - 1) >> 2) as usize] * w) >> 8;
        let k = self.snow & 3;
        let (q2, q3, q4) = (h >> 2, h >> 3, h >> 4);
        let i = (128 - v) * w;
        let (x0, y0, dx, dy) = match k {
            0 => (v, 0, i >> 10, q2),
            3 => ((i >> 10) + v, q2, i >> 11, q3),
            2 => ((i >> 10) + (v + (i >> 11)), q3 + q2, i >> 12, q4),
            _ => (
                (i >> 10) + v + (i >> 11) + (i >> 12),
                q4 + q3 + q2,
                i >> 12,
                q4,
            ),
        };
        out.set_lane(blocks::SAT_METEOR, 2, 1.0, 0.0);
        out.set(
            blocks::METEOR,
            [
                self.cx(x0 as f32),
                self.cy(y0 as f32),
                self.cx((x0 + dx) as f32),
                self.cy((y0 + dy) as f32),
            ],
            0.0,
        );
        self.snow -= 1;
    }

    /// `drawClouds`: three clouds that float across completely from outside the right edge to
    /// outside the left edge.
    fn clouds(&mut self, out: &mut Out) {
        let q3 = (self.h.round() as i32 >> 3) as f32;
        for (fc, &leaf_y) in LEAF_Y.iter().enumerate() {
            if self.leaf_start[fc] {
                self.leaf_start[fc] = false;
                self.leaf_t[fc] = self.w.round() as i32 * 2 + 132;
            }
            if self.leaf_t[fc] > 0 {
                let x = self.leaf_t[fc] as f32 * 0.5 - 38.0;
                let y = leaf_y + q3 + 4.5;
                out.set(
                    blocks::CLOUDS + fc,
                    [1.0, self.cx(x), self.cy(y), 0.0],
                    SLIDE,
                );
                out.jumps[(blocks::CLOUDS + fc) * 4] = 0.0;
                self.leaf_t[fc] -= 1;
            }
        }
    }

    /// `drawAirship`: it flies across from off-screen left to off-screen right with an equaliser
    /// of the spectrum on its side.
    fn airship(&mut self, ctx: &UpdateContext, out: &mut Out) {
        if self.fly_start {
            self.fly_start = false;
            self.fly = self.w.round() as i32 * 2 + 96;
        }
        if self.fly <= 0 {
            return;
        }
        let q2 = (self.h.round() as i32 >> 2) as f32;
        let x = (self.w + 8.0) - self.fly as f32 * 0.5;
        out.set(
            blocks::AIRSHIP,
            [1.0, self.cx(x), self.cy(q2 - 6.0), 0.0],
            SLIDE,
        );
        out.jumps[blocks::AIRSHIP * 4] = 0.0;
        let row = &ctx.spectrum[..ctx.spectrum.len().min(256)];
        for (i, &bin) in EQ_BINS.iter().enumerate() {
            if self.eq[i] > 10 {
                self.eq[i] -= 10;
            }
            let hz = (bin as f32 + 0.5) * 11025.0 / 256.0;
            let column = 256.0 * (hz / 30.0).ln() / (16000.0f32 / 30.0).ln();
            let level = row
                .get(column.clamp(0.0, 255.0) as usize)
                .copied()
                .unwrap_or(0.0);
            let level = (level.clamp(0.0, 1.0) * 255.0) as i32;
            if self.eq[i] < level {
                self.eq[i] = level;
            }
        }
        out.set(
            blocks::EQ,
            [
                self.eq[0] as f32,
                self.eq[1] as f32,
                self.eq[2] as f32,
                self.eq[3] as f32,
            ],
            ANY,
        );
        self.fly -= 1;
    }

    /// `drawButterfly`: smooth multi-harmonic gliding arc coupled with asymmetric wingbeats and
    /// tangent pitch (ported from the refined HTML reference).
    fn butterfly(&mut self, out: &mut Out) {
        if self.fountain_start {
            self.fountain_start = false;
            self.fountain_total = (self.w.round() as i32 + 36).max(2);
            self.fountain = self.fountain_total;
        }
        if self.fountain <= 0 {
            return;
        }
        let total = (self.fountain_total - 1).max(1) as f32;
        let prog = (self.fountain_total - self.fountain) as f32 / total;
        let p0 = rv_unit(self.fountain_seed) * TAU;
        let p1 = rv_unit(self.fountain_seed ^ 0x77b1_3c55) * TAU;
        let w_phase = self.time as f32 * 0.44;
        let s_flap = w_phase.sin() + 0.22 * (2.0 * w_phase).sin();

        let total_dx = self.w + 36.0;
        let bx = (0.5 * self.w + 18.0) - prog * total_dx + 2.2 * w_phase.sin();
        let wave = 11.0 * (prog * PI * 3.2 + p0).sin() + 4.2 * (prog * PI * 7.0 + p1).cos();
        let by = -30.0 + wave - 1.1 * w_phase.cos();

        let dy_dprog = 11.0 * 3.2 * PI * (prog * PI * 3.2 + p0).cos()
            - 4.2 * 7.0 * PI * (prog * PI * 7.0 + p1).sin();
        let pitch = ((-dy_dprog).atan2(total_dx) * 0.75).clamp(-0.35, 0.35);
        let tilt = -0.30 + pitch;

        let span = 0.84 + 0.20 * s_flap;
        let sweep = 13.0 * s_flap;
        let turn = |a512: f32| {
            let a = a512 * TAU / 512.0;
            (a.sin(), a.cos())
        };
        let (far_fore, far_hind) = (turn(-32.0 - sweep), turn(28.0 + sweep));
        let (near_fore, near_hind) = (turn(32.0 + sweep), turn(-28.0 - sweep));
        out.set(blocks::BUTTERFLY, [1.0, bx, by, span], SLIDE);
        out.jumps[blocks::BUTTERFLY * 4] = 0.0;
        out.set(
            blocks::BUTTERFLY_TILT,
            [tilt.cos(), tilt.sin(), far_fore.0, far_fore.1],
            ANY,
        );
        out.set(
            blocks::BUTTERFLY_WINGS,
            [far_hind.0, far_hind.1, near_fore.0, near_fore.1],
            ANY,
        );
        out.set(
            blocks::BUTTERFLY_HIND,
            [near_hind.0, near_hind.1, 0.0, 0.0],
            ANY,
        );
        self.fountain -= 1;
    }

    /// `drawSeagull`: three gulls fly right to left from completely off-screen right to completely
    /// off-screen left, with unwrapped wing phase so sub-frame interpolation never reverses.
    fn gulls(&mut self, out: &mut Out) {
        if self.confetti_start {
            self.confetti_start = false;
            self.confetti = self.w.round() as i32 + 64;
        }
        if self.confetti <= 0 {
            return;
        }
        let dc = self.confetti;
        let q = (self.h.round() as i32 >> 2) as f32;
        for i in 0..3 {
            let x0 = (GULL_X[i] + dc - 14) as f32;
            let phase = x0 / 16.0;
            // In the original sprite table, downstroke lifted the body by ~1px relative to glide/upstroke.
            let body_bob = 0.5 - 0.5 * (phase * TAU).cos();
            let row0 = q + GULL_Y[i] as f32 + body_bob;
            out.set(
                blocks::GULLS + i,
                [1.0, self.cx(x0), self.cy(row0), phase],
                SLIDE,
            );
            out.jumps[(blocks::GULLS + i) * 4] = 0.0;
        }
        self.confetti -= 1;
    }

    /// `drawUfoBeam`: the UFO enters from off-screen right, hovers with its tractor beam, and exits
    /// completely off-screen left.
    fn ufo(&mut self, out: &mut Out) {
        const TOTAL: i32 = 186;
        if self.worm_start {
            self.worm_start = false;
            self.worm = TOTAL;
        }
        if self.worm <= 0 {
            return;
        }
        let c = self.worm;
        let step = (TOTAL - c) as usize;
        let w512 = match step {
            0 => 560,
            1 => 540,
            2 => 525,
            3..=182 => WORM_X[step - 3],
            183 => -12,
            184 => -32,
            _ => -52,
        };
        let x = (w512 as f32 * self.w) / 512.0;
        let beam = if c > 33 && c < 133 { 1.0 } else { 0.0 };
        let light = if (self.time & 32) == 0 { 1.0 } else { 0.0 };
        out.set(blocks::UFO, [1.0, self.cx(x), beam, light], SLIDE);
        out.jumps[blocks::UFO * 4] = 0.0;
        out.jumps[blocks::UFO * 4 + 2] = 0.0;
        out.jumps[blocks::UFO * 4 + 3] = 0.0;
        self.worm -= 1;
    }

    /// `drawDiscoBall`: the mirror ball comes down on its cord, hangs, and goes up.
    fn disco(&mut self, out: &mut Out) {
        if self.rain_start {
            self.rain_start = false;
            self.rain = 1000;
        }
        if self.rain <= 0 {
            return;
        }
        let cy = if self.rain < 951 {
            if self.rain > 49 { 30 } else { self.rain - 20 }
        } else {
            980 - self.rain
        };
        let cord = if cy > 14 { 1.0 } else { 0.0 };
        out.set(blocks::DISCO, [1.0, self.cy(cy as f32), cord, 0.0], SLIDE);
        out.jumps[blocks::DISCO * 4] = 0.0;
        out.jumps[blocks::DISCO * 4 + 2] = 0.0;
        self.rain -= 1;
    }

    /// `drawColorBall` and `drawColorBall2`: Ball 1 arcs in from the left sky, bounces right off
    /// the sheep's head, and arcs out to the right; Ball 2 bounces onto the grass behind the
    /// sheep's heels, rolls to a stop, and gets kicked away to the right.
    fn balls(&mut self, out: &mut Out) {
        const RING1_TICKS: i32 = 72;
        if self.ring_start {
            self.ring_start = false;
            self.ring = RING1_TICKS;
            self.ring_turn = 0.0;
        }
        if self.ring > 0 {
            let u = (RING1_TICKS - self.ring) as f32 / (RING1_TICKS - 1) as f32;
            let x_start = -0.5 * self.w - 18.0;
            let x_hit = -35.0;
            let x_end = 0.5 * self.w + 18.0;
            let y_hit = -30.0;
            let u_hit = 27.0 / 71.0;
            let (bx, by) = if u <= u_hit {
                let s = u / u_hit;
                let y_apex = (-0.34 * self.h).min(-58.0);
                let k = (s - 0.15) / 0.85;
                (
                    x_start + (x_hit - x_start) * s,
                    y_apex + (y_hit - y_apex) * k * k,
                )
            } else {
                let s = (u - u_hit) / (1.0 - u_hit);
                let y_apex = (-0.36 * self.h).min(-62.0);
                let k = (s - 0.52) / 0.52;
                (
                    x_hit + (x_end - x_hit) * s,
                    y_apex + (y_hit - y_apex) * k * k,
                )
            };
            self.ring_turn += 22.0 / 512.0;
            out.set(blocks::BALLS, [1.0, bx, by, self.ring_turn], SLIDE);
            out.jumps[blocks::BALLS * 4] = 0.0;
            self.ring -= 1;
        }

        const RING2_TICKS: i32 = 76;
        if self.ring2_start {
            self.ring2_start = false;
            self.ring2 = RING2_TICKS;
            self.ring2_turn = 0.0;
            self.ring2_last_x = 0.5 * self.w + 18.0;
        }
        if self.ring2 > 0 {
            let elapsed = RING2_TICKS - self.ring2;
            let x_right = 0.5 * self.w + 18.0;
            let x_rest = 37.0;
            let ground_y = 21.0;
            let (bx, by);
            if elapsed <= 36 {
                let s = elapsed as f32 / 36.0;
                bx = if s < 0.85 {
                    let u = s / 0.85;
                    x_right + (x_rest + 5.0 - x_right) * u
                } else {
                    let u = (s - 0.85) / 0.15;
                    let ease = 1.0 - (1.0 - u) * (1.0 - u);
                    (x_rest + 5.0) - 5.0 * ease
                };
                by = if s < 0.45 {
                    let u = s / 0.45;
                    -32.0 + (ground_y + 32.0) * u * u
                } else if s < 0.74 {
                    let u = (s - 0.45) / 0.29;
                    ground_y - 22.0 * 4.0 * u * (1.0 - u)
                } else if s < 0.90 {
                    let u = (s - 0.74) / 0.16;
                    ground_y - 7.0 * 4.0 * u * (1.0 - u)
                } else {
                    ground_y
                };
                let dx = bx - self.ring2_last_x;
                self.ring2_turn += dx / (TAU * 14.0);
            } else if elapsed <= 61 {
                bx = x_rest;
                by = ground_y;
            } else {
                let s = (elapsed - 61) as f32 / 14.0;
                bx = x_rest + (x_right - x_rest) * s;
                by = ground_y - 42.0 * s + 16.0 * s * s;
                self.ring2_turn += 0.085;
            }
            self.ring2_last_x = bx;
            out.set(blocks::BALLS + 1, [1.0, bx, by, self.ring2_turn], SLIDE);
            out.jumps[(blocks::BALLS + 1) * 4] = 0.0;
            self.ring2 -= 1;
        }
    }

    /// `drawMoleTracks`: a mole tunnels in from the right, comes up out of a hole and nods in time
    /// with the music's hits, then sinks back into the hole before the tunnel settles.
    fn mole(&mut self, heard: Heard, out: &mut Out) {
        if self.tree_start {
            self.tree_start = false;
            self.tree = 1000;
            self.mouth = 0;
        }
        if self.tree <= 0 {
            return;
        }
        let w = self.w.round() as i32;
        let tex = (w - 4000) + self.tree * 4;
        let q4 = w >> 2;
        let t4 = self.tree * 4;
        let mut tunnel = (1.0, q4 as f32, w as f32, 0.0);
        let mut mole = false;
        if q4 < tex {
            tunnel.1 = tex as f32;
        } else if q4 - 50 < tex {
        } else if q4 - 100 < tex {
            tunnel.3 = ((q4 - 50 - tex) as f32 / 40.0).clamp(0.0, 1.0);
        } else if t4 <= q4 * 5 {
            if t4 <= w {
                tunnel = (1.0, -1.0, t4 as f32 - 0.5, 0.0);
            } else {
                tunnel.1 = (t4 - w) as f32;
            }
        } else if t4 <= q4 * 5 + 48 {
            tunnel.3 = ((t4 - q4 * 5) as f32 / 48.0).clamp(0.0, 1.0);
        } else {
            tunnel.3 = 1.0;
            mole = true;
        }
        out.set(
            blocks::TUNNEL,
            [tunnel.0, self.cx(tunnel.1), self.cx(tunnel.2), tunnel.3],
            ANY,
        );
        out.jumps[blocks::TUNNEL * 4] = 0.0;
        if mole {
            const MOLE_NOD: [f32; 6] = [0.0, 1.2, 2.8, 4.8, 3.8, 1.8];
            if heard.hit && self.mouth <= 1 {
                self.mouth = 5;
            } else if self.mouth > 0 {
                self.mouth -= 1;
            }
            let nod = MOLE_NOD[(self.mouth as usize).min(5)];
            let up = ((q4 - 100 - tex) as f32 / 64.0).clamp(0.0, 1.0);
            let down = ((t4 - (q4 * 5 + 48)) as f32 / 208.0).clamp(0.0, 1.0);
            let pop = up.min(down);
            let shut = matches!(self.time & 255, 1..=3 | 11..=13 | 91..=93);
            out.set(
                blocks::MOLE,
                [
                    1.0,
                    pop * pop * (3.0 - 2.0 * pop),
                    nod,
                    if shut { 1.0 } else { 0.0 },
                ],
                ANY,
            );
            out.jumps[blocks::MOLE * 4] = 0.0;
            out.jumps[blocks::MOLE * 4 + 3] = 0.0;
        }
        self.tree -= 1;
    }

    /// `drawSheep` calls it the apple, but it is a red bird: it flies down from completely above
    /// the top edge, perches smoothly on the sheep's back and flies off above the top edge.
    fn bird(&mut self, out: &mut Out, pose: PoseArgs) {
        if self.apple_start {
            self.apple_start = false;
            self.apple = self.h.round() as i32 + 900;
        }
        if self.apple <= 0 {
            return;
        }
        let h = self.h.round() as i32;
        let mid_y = h >> 1;
        let perch_x = pose.x as f32;
        let perch_y = pose.y as f32 - 48.0;
        let (ax, fy);
        if mid_y + 900 < self.apple {
            let rem = (self.apple - (mid_y + 900)) as f32;
            let blend = (1.0 - rem / 16.0).clamp(0.0, 1.0);
            let sky_y = self.cy(((h - self.apple) + 852) as f32);
            ax = perch_x * blend;
            fy = sky_y + (perch_y - sky_y) * blend;
        } else if self.apple < mid_y {
            let gone = (mid_y - self.apple) as f32;
            let blend = (1.0 - gone / 16.0).clamp(0.0, 1.0);
            let sky_y = self.cy((self.apple - 48) as f32);
            ax = perch_x * blend;
            fy = sky_y + (perch_y - sky_y) * blend;
        } else {
            ax = perch_x;
            fy = perch_y;
        }
        let sitting = self.apple <= mid_y + 900 && mid_y <= self.apple;
        let wings_up: f32 = if sitting {
            0.0
        } else {
            0.5 - 0.5 * (self.time as f32 * 0.85).cos()
        };
        let wing = (100.0 - 200.0 * wings_up) * TAU / 512.0;
        out.set(blocks::BIRD, [1.0, ax, fy, wings_up], SLIDE);
        out.jumps[blocks::BIRD * 4] = 0.0;
        out.set(blocks::BIRD_WINGS, [wing.sin(), wing.cos(), 0.0, 0.0], ANY);
        self.apple -= 1;
    }

    /// The stars of `drawSkyGround`: each shines between its own times of the night.
    fn stars(&self, out: &mut Out) {
        for (i, &(from, to, fy, fx)) in STARS.iter().enumerate() {
            if self.day > from && self.day < to {
                out.set(
                    blocks::STARS + i,
                    [
                        self.cx(self.w * fx / 256.0),
                        self.cy(self.h * fy / 256.0),
                        1.0,
                        i as f32 * 1.9,
                    ],
                    SLIDE,
                );
                out.jumps[(blocks::STARS + i) * 4 + 2] = 0.0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin;
    use crate::rhythm::Rhythm;
    use crate::scene::rv::{FrameInfo, v2};
    use crate::scene::{DeviceTier, FrameInput, Scene};
    use std::time::Instant;

    /// The shaders read the blocks by the indices of `bellamy_blocks.glsl`: they must be these.
    #[test]
    fn the_shaders_read_the_blocks_where_they_are() {
        let glsl = include_str!("../../../../lib/shaders/visualizer/bellamy_blocks.glsl");
        let defined = |name: &str| -> usize {
            let line = glsl
                .lines()
                .find(|line| line.split_whitespace().nth(1) == Some(name))
                .unwrap_or_else(|| panic!("{name} is not in bellamy_blocks.glsl"));
            line.split_whitespace().nth(2).unwrap().parse().unwrap()
        };
        for (name, index) in [
            ("BLK_CANVAS", blocks::CANVAS),
            ("BLK_CLOCK", blocks::CLOCK),
            ("BLK_SHEEP", blocks::SHEEP),
            ("BLK_FACE", blocks::FACE),
            ("BLK_EARS", blocks::EARS),
            ("BLK_LEGS", blocks::LEGS),
            ("BLK_FEET", blocks::FEET),
            ("BLK_WOOL", blocks::WOOL),
            ("BLK_MARKS_BOX", blocks::MARKS_BOX),
            ("BLK_MARKS", blocks::MARKS),
            ("BLK_WALK", blocks::WALK),
            ("BLK_WALKERS", blocks::WALKERS),
            ("BLK_MOON_SAT", blocks::MOON_SAT),
            ("BLK_SAT_METEOR", blocks::SAT_METEOR),
            ("BLK_METEOR", blocks::METEOR),
            ("BLK_CLOUDS", blocks::CLOUDS),
            ("BLK_AIRSHIP", blocks::AIRSHIP),
            ("BLK_EQ", blocks::EQ),
            ("BLK_TUNNEL", blocks::TUNNEL),
            ("BLK_MOLE", blocks::MOLE),
            ("BLK_BUTTERFLY", blocks::BUTTERFLY),
            ("BLK_BUTTERFLY_TILT", blocks::BUTTERFLY_TILT),
            ("BLK_BUTTERFLY_WINGS", blocks::BUTTERFLY_WINGS),
            ("BLK_BUTTERFLY_HIND", blocks::BUTTERFLY_HIND),
            ("BLK_GULLS", blocks::GULLS),
            ("BLK_UFO", blocks::UFO),
            ("BLK_DISCO", blocks::DISCO),
            ("BLK_LIGHTS", blocks::LIGHTS),
            ("BLK_LIGHT_SPOTS", blocks::LIGHT_SPOTS),
            ("BLK_BALLS", blocks::BALLS),
            ("BLK_BIRD", blocks::BIRD),
            ("BLK_BIRD_WINGS", blocks::BIRD_WINGS),
            ("BLK_STARS", blocks::STARS),
            ("BLK_COUNT", blocks::COUNT),
        ] {
            assert_eq!(defined(name), index, "{name}");
        }
        // Every float fits in `uHead` (544 floats), so the shaders read none from a texture.
        const { assert!(blocks::COUNT * 4 <= 544) };
        const { assert!(blocks::MARKS + 2 * MARKS == blocks::WALK) };
    }

    #[test]
    fn every_outfit_fits_its_marks() {
        let state = BellamyState::default();
        for skin in 0..8 {
            for flags in [0, 3, 0xfc, 0x1fff] {
                let mut out = Out::new();
                let pose = PoseArgs {
                    flags,
                    ..PoseArgs::default()
                };
                state.sheep(&mut out, pose, 0, skin);
                let box_ = &out.values[blocks::MARKS_BOX * 4..blocks::MARKS_BOX * 4 + 4];
                assert!(box_[0] <= box_[2] && box_[1] <= box_[3], "skin {skin}");
            }
        }
    }

    #[test]
    fn the_day_clock_puts_dusk_after_sunset_and_dawn_before_sunrise() {
        let at = |h| day_clock(h, 6.0, 18.0, 0.5);
        assert_eq!(at(6.0), 0.0);
        assert_eq!(at(12.0), 9000.0);
        assert_eq!(at(18.0), 18000.0);
        assert!((at(18.25) - 18078.0).abs() < 0.01);
        assert!((at(18.5) - 18156.0).abs() < 0.01);
        assert!((at(5.5) - 23844.0).abs() < 0.01);
        assert!(at(0.0) > 18156.0 && at(0.0) < 23844.0);
        assert!((at(5.75) - 23922.0).abs() < 0.01);
    }

    fn bellamy() -> Scene {
        let source = builtin::find("Bellamy").unwrap().source;
        Scene::load_from(source, 48_000).unwrap()
    }

    fn step_res(scene: &mut Scene, time: f64, local_time: Option<f32>, res: [f32; 2]) -> Vec<f32> {
        scene
            .step(
                &FrameInput {
                    time,
                    rhythm: &Rhythm::default(),
                    chart: None,
                    song: (time, true),
                    song_chart: None,
                    song_seed: Some(7),
                    accent: None,
                    resolution: res,
                    covers_count: 0,
                    wall: Instant::now(),
                    local_time,
                    cover_bytes: None,
                    lyrics: None,
                    tier: DeviceTier::T3,
                },
                1.0,
            )
            .state
    }

    fn step(scene: &mut Scene, time: f64, local_time: Option<f32>) -> Vec<f32> {
        step_res(scene, time, local_time, [1920.0, 1080.0])
    }

    #[test]
    fn the_state_has_every_block_and_scales_by_the_shorter_side() {
        let mut scene = bellamy();
        let wide = step_res(&mut scene, 0.0, Some(12.0), [1920.0, 1080.0]);
        assert_eq!(wide.len(), blocks::COUNT * 4);
        let (w16_9, h16_9) = (wide[0], wide[1]);
        assert!((h16_9 - STAGE_SHORT).abs() < 1e-3, "{w16_9} x {h16_9}");
        assert!((w16_9 - STAGE_SHORT * 16.0 / 9.0).abs() < 1e-2);

        // Narrowing a wide window keeps the canvas height constant so the sheep does not shrink.
        let narrower = step_res(&mut scene, 0.05, Some(12.0), [1280.0, 1080.0]);
        assert!((narrower[1] - STAGE_SHORT).abs() < 1e-3);

        // Once width becomes the shorter side, width locks to STAGE_SHORT.
        let portrait = step_res(&mut scene, 0.10, Some(12.0), [800.0, 1200.0]);
        assert!((portrait[0] - STAGE_SHORT).abs() < 1e-3);
        assert!((portrait[1] - STAGE_SHORT * 1.5).abs() < 1e-2);
    }

    #[test]
    fn the_sky_follows_the_device_clock_not_the_song() {
        let night_at = |hours: f32| {
            let mut scene = bellamy();
            let mut state = Vec::new();
            for frame in 0..30 {
                state = step(&mut scene, f64::from(frame) / 60.0, Some(hours));
            }
            state[2]
        };
        assert_eq!(night_at(12.0), 0.0);
        assert_eq!(night_at(23.0), 1.0);
        assert_eq!(night_at(3.0), 1.0);
        // Unknown: daylight.
        assert_eq!(night_at(-1.0), 0.0);
        // A minute of song at noon stays day.
        let mut scene = bellamy();
        let mut state = Vec::new();
        for frame in 0..3600 {
            state = step(&mut scene, f64::from(frame) / 60.0, Some(12.0));
        }
        assert_eq!(state[2], 0.0);
    }

    #[test]
    fn the_moon_is_up_when_the_scene_opens_at_night() {
        let mut scene = bellamy();
        let state = step(&mut scene, 0.0, Some(23.0));
        assert_eq!(state[blocks::MOON_SAT * 4], 1.0);
        let mut scene = bellamy();
        let state = step(&mut scene, 0.0, Some(12.0));
        assert_eq!(state[blocks::MOON_SAT * 4], 0.0);
    }

    #[test]
    fn the_original_clock_runs_twenty_ticks_a_second() {
        let mut scene = bellamy();
        let mut state = Vec::new();
        for frame in 0..=120 {
            state = step(&mut scene, f64::from(frame) / 60.0, Some(12.0));
        }
        let tick = state[blocks::CLOCK * 4];
        assert!((tick - 41.0).abs() <= 1.0, "{tick}");
    }

    #[test]
    fn a_pose_moves_on_a_hit_and_not_without_one() {
        let mut ps = PoseState::default();
        let busy = Dance {
            busy: true,
            groove: true,
            ..Dance::default()
        };
        // The original's bounce comes only on a hit.
        let none = step_pose(&mut ps, 100, busy);
        assert_eq!(ps.pose, 0);
        assert_eq!(none.y, 0);
        step_pose(&mut ps, 101, Dance { hit: true, ..busy });
        assert_eq!(ps.pose, 1);
        let mut ys = Vec::new();
        for t in 102..108 {
            ys.push(step_pose(&mut ps, t, busy).y);
        }
        assert_eq!(ys, [6, 2, -6, -8, -4, 0]);
    }

    #[test]
    fn a_long_quiet_puts_the_sheep_to_sleep() {
        let mut ps = PoseState::default();
        let quiet = Dance::default();
        for t in 0..1003 {
            step_pose(&mut ps, t, quiet);
        }
        assert_eq!(ps.pose, 5);
        let mut last = PoseArgs::default();
        for t in 1003..1100 {
            last = step_pose(&mut ps, t, quiet);
        }
        assert_eq!(last.flags & 3, 3, "asleep, the eyes are shut");
        assert!(last.y >= 19, "and it lies down: {}", last.y);
    }

    #[test]
    fn cues_rotate_through_diverse_props_and_never_flash_back_on_exit() {
        let mut state = BellamyState::default();
        let params = [0.65, 0.3, 0.5, 0.5, 0.2, 0.0, -1.0, 6.0, 18.0, 0.5];
        let music = Default::default();
        let mut seen = std::collections::BTreeSet::new();
        for i in 0..8 {
            state.prop_cooldown = 0;
            // Clear active props between rounds so the next shuffle-bag entry is eligible.
            state.confetti = 0;
            state.fountain = 0;
            state.walk = 0;
            state.ring = 0;
            state.ring2 = 0;
            state.tree = 0;
            state.apple = 0;
            state.fly = 0;
            state.cloud = 0;
            state.worm = 0;
            state.rain = 0;
            let inputs = [0.0, 0.5, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 12.0];
            let mut post = Vec::new();
            let mut ctx = UpdateContext {
                frame: FrameInfo {
                    time: i as f32 * TICK,
                    dt: TICK,
                    index: i + 1,
                    first: i == 0,
                    resolution: v2(1920.0, 1080.0),
                    aspect: 16.0 / 9.0,
                    seed: i * 97 + 13,
                    accent: Default::default(),
                    covers: 0,
                    quality: 1.0,
                    tier: DeviceTier::T3,
                    song: 0.0,
                    song_seed: 42,
                },
                music: &music,
                inputs: &inputs,
                params: &params,
                shot: Default::default(),
                look: Default::default(),
                spectrum: &[],
                waveform: &[],
                post: &mut post,
                chart: None,
                surface: None,
                cover_bytes: None,
                lyrics: None,
            };
            state.update(&mut ctx);
            seen.insert(state.last_prop);
        }
        assert_eq!(seen.len(), 8, "8 cues should launch 8 distinct props");
    }

    #[test]
    fn dance_variety_and_wool_spin_and_mutual_exclusive_face() {
        let mut ps = PoseState::default();
        let mut poses = std::collections::BTreeSet::new();
        let mut spun = false;
        for step_idx in 0..1600u32 {
            let hit = step_idx % 8 == 0;
            let args = step_pose(
                &mut ps,
                step_idx as i32,
                Dance {
                    busy: true,
                    groove: true,
                    kick: true,
                    hit,
                    impact: step_idx == 80,
                    moment: step_idx == 80,
                    seed: rv_hash2(0x1234_5678, step_idx),
                },
            );
            if ps.pose != 0 {
                poses.insert(ps.pose);
            }
            if ps.spin > 0 {
                spun = true;
                ps.spin = step_spin(ps.spin);
            }
            assert!(
                !(args.flags & 16 != 0 && args.flags & 256 != 0),
                "tongue and grin must never be active simultaneously"
            );
        }
        assert!(
            poses.len() >= 5,
            "expected varied dance poses, got {poses:?}"
        );
        assert!(spun, "energetic dancing should trigger wool spin");
    }

    #[test]
    fn exiting_props_never_flash_back_between_ticks() {
        let mut state = BellamyState {
            fly: 2,
            confetti: 2,
            worm: 2,
            ring: 2,
            ring2: 2,
            prop_cooldown: 9999,
            ..BellamyState::default()
        };
        let inputs = [0.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 12.0];
        let params = [0.65, 0.3, 0.5, 0.5, 0.2, 0.0, -1.0, 6.0, 18.0, 0.5];
        let music = Default::default();
        for frame in 0..16u32 {
            let mut post = Vec::new();
            let mut ctx = UpdateContext {
                frame: FrameInfo {
                    time: frame as f32 * 0.016,
                    dt: 0.016,
                    index: frame + 1,
                    first: frame == 0,
                    resolution: v2(1920.0, 1080.0),
                    aspect: 16.0 / 9.0,
                    seed: frame,
                    accent: Default::default(),
                    covers: 0,
                    quality: 1.0,
                    tier: DeviceTier::T3,
                    song: 0.0,
                    song_seed: 7,
                },
                music: &music,
                inputs: &inputs,
                params: &params,
                shot: Default::default(),
                look: Default::default(),
                spectrum: &[],
                waveform: &[],
                post: &mut post,
                chart: None,
                surface: None,
                cover_bytes: None,
                lyrics: None,
            };
            let out = state.update(&mut ctx);
            let half_w = 0.5 * out[0];
            // Whenever any of these props is still marked on, its position must remain outside
            // the screen edge rather than interpolating toward 0.
            if out[blocks::AIRSHIP * 4] > 0.5 {
                assert!(out[blocks::AIRSHIP * 4 + 1] > half_w);
            }
            if out[blocks::GULLS * 4] > 0.5 {
                assert!(out[blocks::GULLS * 4 + 1] < -half_w);
            }
            if out[blocks::UFO * 4] > 0.5 {
                assert!(out[blocks::UFO * 4 + 1] < -half_w);
            }
            if out[blocks::BALLS * 4] > 0.5 {
                assert!(out[blocks::BALLS * 4 + 1] > half_w);
            }
            if out[(blocks::BALLS + 1) * 4] > 0.5 {
                assert!(out[(blocks::BALLS + 1) * 4 + 1] > half_w);
            }
        }
    }

    #[test]
    fn punk_crest_flashes_all_three_spikes_in_random_order_on_beats() {
        let mut state = BellamyState {
            prop_cooldown: 9999,
            ..BellamyState::default()
        };
        let params = [0.65, 0.3, 0.5, 0.5, 0.2, 6.0, -1.0, 6.0, 18.0, 0.5];
        let music = Default::default();
        // Force pose 7 to start on the first beat by seeding a sequence that enters pose 7, or
        // advance ticks with beats until pose 7 triggers, then verify the 3-beat flash sequence.
        let mut flashes: Vec<usize> = Vec::new();
        let mut was_lit = false;
        let mut started = false;
        for step_idx in 0..1600u32 {
            let hit = if step_idx % 8 == 0 { 1.0 } else { 0.0 };
            let inputs = [hit, 0.85, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 12.0];
            let mut post = Vec::new();
            let mut ctx = UpdateContext {
                frame: FrameInfo {
                    time: step_idx as f32 * TICK,
                    dt: TICK,
                    index: step_idx + 1,
                    first: step_idx == 0,
                    resolution: v2(1920.0, 1080.0),
                    aspect: 16.0 / 9.0,
                    seed: step_idx * 31 + 7,
                    accent: Default::default(),
                    covers: 0,
                    quality: 1.0,
                    tier: DeviceTier::T3,
                    song: 0.0,
                    song_seed: 99,
                },
                music: &music,
                inputs: &inputs,
                params: &params,
                shot: Default::default(),
                look: Default::default(),
                spectrum: &[],
                waveform: &[],
                post: &mut post,
                chart: None,
                surface: None,
                cover_bytes: None,
                lyrics: None,
            };
            let out = state.update(&mut ctx);
            if !started && state.crest_step < 3 {
                started = true;
            }
            if started {
                // Crest marks for skin 6 sit at mark indices 6 (right), 7 (left), 8 (middle).
                let lit: Vec<usize> = (0..3)
                    .filter(|&k| {
                        let colour = out[(blocks::MARKS + 2 * (6 + k) + 1) * 4 + 3] as u32;
                        colour == YELLOW
                    })
                    .collect();
                assert!(lit.len() <= 1, "at most one spike lights per beat: {lit:?}");
                if let Some(&idx) = lit.first() {
                    if !was_lit {
                        flashes.push(idx);
                    }
                    was_lit = true;
                } else {
                    was_lit = false;
                }
                if flashes.len() == 3 {
                    break;
                }
            }
        }
        assert_eq!(flashes.len(), 3, "expected 3 beat-synced crest flashes");
        let unique: std::collections::BTreeSet<_> = flashes.iter().copied().collect();
        assert_eq!(
            unique.len(),
            3,
            "all 3 spikes must light once without repeating: {flashes:?}"
        );
    }

    #[test]
    fn stage_props_never_overlap_under_frequent_cues() {
        let mut state = BellamyState::default();
        let params = [0.65, 0.3, 0.5, 0.5, 0.4, 0.0, -1.0, 6.0, 18.0, 0.5];
        let music = Default::default();
        let mut saw_prop = false;
        for step_idx in 0..1200u32 {
            let inputs = [1.0, 0.85, 0.0, 1.0, 1.0, 1.0, 0.0, 0.0, 12.0];
            let mut post = Vec::new();
            let mut ctx = UpdateContext {
                frame: FrameInfo {
                    time: step_idx as f32 * TICK,
                    dt: TICK,
                    index: step_idx + 1,
                    first: step_idx == 0,
                    resolution: v2(1920.0, 1080.0),
                    aspect: 16.0 / 9.0,
                    seed: step_idx * 17 + 3,
                    accent: Default::default(),
                    covers: 0,
                    quality: 1.0,
                    tier: DeviceTier::T3,
                    song: 0.0,
                    song_seed: 123,
                },
                music: &music,
                inputs: &inputs,
                params: &params,
                shot: Default::default(),
                look: Default::default(),
                spectrum: &[],
                waveform: &[],
                post: &mut post,
                chart: None,
                surface: None,
                cover_bytes: None,
                lyrics: None,
            };
            state.update(&mut ctx);
            let active = [
                state.confetti > 0,
                state.fountain > 0,
                state.walk > 0,
                state.ring > 0,
                state.ring2 > 0,
                state.tree > 0,
                state.apple > 0,
                state.fly > 0,
                state.worm > 0,
                state.cloud > 0,
                state.rain > 0,
            ]
            .into_iter()
            .filter(|&on| on)
            .count();
            assert!(
                active <= 1,
                "at most 1 stage prop active at a time: {active}"
            );
            if active == 1 {
                saw_prop = true;
            }
        }
        assert!(saw_prop, "expected at least one stage prop to appear");
    }
}
