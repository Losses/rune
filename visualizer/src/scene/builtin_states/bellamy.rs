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

use std::f32::consts::TAU;

use crate::scene::rv::UpdateContext;

/// Seconds a tick of the original's clock lasts.
pub(crate) const TICK: f32 = 0.05;
/// The most ticks that one frame takes after a slow frame.
const MAX_TICKS: u32 = 4;
/// The original's clock goes round after this many ticks.
pub(crate) const CLOCK: i32 = 24001;

/// Every screen shows this part of the canvas (measured in the original's pixels): the hill, the
/// fence at the left and the background sheep at the right. A wider screen sees more at the sides,
/// and a taller screen sees more sky and grass.
const STAGE_W: f32 = 200.0;
const STAGE_H: f32 = 110.0;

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
    -12, -9, -3, 0, 3, 6, 9, 12, 15, 18, 21, 24, 27, 30, 32, 33, 32, 30, 28, 27, 28, 29, 30, 31, 30,
];
const METEOR_X: [i32; 20] = [
    263, 183, -43, 160, 201, 45, 284, 26, -86, 164, 48, 32, -38, 121, 217, 295, 68, 10, 220, -20,
];
const LEAF_Y: [f32; 3] = [0.0, -10.0, 6.0];
const EQ_BINS: [usize; 4] = [48, 64, 128, 150];
const GULL_X: [i32; 3] = [0, -20, -37];
const GULL_Y: [i32; 3] = [0, -8, -3];
const GULL_BOB: [i32; 16] = [0, 0, 0, 0, 1, 1, 1, 0, -2, 0, 1, 1, 1, 0, 0, 0];
const LIGHT_XT: [i32; 10] = [10, 126, 36, 0, 105, 64, 31, 61, 122, 9];

/// The original's `L[32..=96]` holds the first colour ball's heights.
const RING_Y: [i32; 65] = [
    24, 26, 30, 36, 42, 49, 56, 64, 72, 81, 90, 100, 110, 121, 132, 144, 156, 169, 182, 196, 210,
    225, 240, 256, 240, 225, 210, 196, 182, 169, 156, 144, 132, 121, 110, 100, 90, 81, 72, 64, 56,
    49, 42, 36, 30, 26, 24, 22, 21, 19, 18, 17, 16, 15, 15, 16, 17, 18, 19, 21, 22, 24, 26, 30, 36,
];

/// The second colour ball's heights (`L[32..=96]`) and places across (`L[107..=171]`).
const RING2_Y: [i32; 65] = [
    24, 26, 30, 36, 42, 49, 56, 64, 72, 81, 90, 100, 110, 121, 132, 144, 156, 169, 182, 196, 210,
    225, 240, 256, 241, 228, 218, 211, 207, 206, 207, 211, 218, 228, 241, 256, 249, 244, 241, 240,
    241, 244, 249, 256, 252, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 246, 237, 229,
    222, 216, 211, 207, 204, 202,
];
const RING2_X: [i32; 65] = [
    290, 286, 282, 278, 274, 270, 266, 262, 258, 254, 250, 246, 242, 238, 234, 230, 226, 222, 218,
    214, 210, 206, 202, 198, 194, 190, 186, 182, 178, 174, 170, 166, 162, 158, 154, 152, 153, 154,
    155, 156, 156, 156, 156, 156, 156, 156, 156, 156, 156, 156, 156, 156, 156, 156, 156, 156, 175,
    195, 215, 235, 255, 275, 295, 295, 295,
];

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
    pub(crate) t200: i32,
    pub(crate) t200b: i32,
    pub(crate) t60: i32,
    accum: i32,
    pub(crate) spin: i32,
    pub(crate) c4: i32,
    pub(crate) c8: i32,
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
            t200: 0,
            t200b: 0,
            t60: 0,
            accum: 0,
            spin: 0,
            c4: 0,
            c8: 0,
            point: (0, 0),
        }
    }
}

/// How the music asks the sheep to dance at a tick (the original's band sums).
#[derive(Clone, Copy, Default)]
pub(crate) struct Dance {
    /// The original's bright, busy spectrum (`s1 > 1024`).
    busy: bool,
    /// Some highs (`s2 >= 513`).
    groove: bool,
    /// The bass (`s3 > 512`).
    kick: bool,
    /// A hit: a move may start.
    hit: bool,
    /// The voice value 176.
    impact: bool,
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
                if (time & 4095) == 0 {
                    if ps.pose != 0 {
                        ps.prev = ps.pose;
                    }
                    pose = 6;
                    ps.timer = 63;
                    ps.pose = 6;
                } else {
                    match time & 255 {
                        1 => {
                            if ps.pose != 0 {
                                ps.prev = ps.pose;
                            }
                            pose = 7;
                            ps.timer = 21;
                            ps.pose = 7;
                        }
                        2 => {
                            if ps.pose != 0 {
                                ps.prev = ps.pose;
                            }
                            pose = 8;
                            ps.timer = 21;
                            ps.pose = 8;
                        }
                        3 => {
                            pose = 11;
                            ps.pose = 11;
                            ps.timer = 21;
                            ps.lock = 0;
                            ps.c4 = 27;
                        }
                        _ => {
                            if ps.pose != 0 {
                                ps.prev = ps.pose;
                            }
                            pose = 1;
                            ps.timer = 6;
                            ps.pose = 1;
                        }
                    }
                }
                ps.lock = 0;
                if (time & 2047) == 4 {
                    ps.t60 = 60;
                }
                if (time & 4111) == 5 {
                    ps.c4 = 21;
                }
                if (time & 527) == 6 {
                    ps.c8 = 21;
                }
                ps.accum += ps.timer * 2;
            }
        } else {
            if !dance.groove {
                if dance.kick {
                    let hold = (-5..=-2).contains(&ps.timer) && ps.prev != 3 && ps.prev != 4;
                    if dance.hit && !hold {
                        if ps.pose != 0 {
                            ps.prev = ps.pose;
                        }
                        pose = if ps.turn == 3 { 4 } else { 3 };
                        ps.turn = pose;
                        ps.pose = pose;
                        ps.timer = 7;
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
                if (time & 4415) == 4159 {
                    ps.timer = 21;
                    ps.pose = 11;
                    ps.lock = 0;
                    pose = 11;
                } else {
                    if ps.pose != 0 {
                        ps.prev = ps.pose;
                    }
                    match ps.cycle {
                        0 => {
                            pose = 2;
                            ps.step = 0;
                        }
                        1 => {
                            pose = if ps.step == 0 {
                                9
                            } else if ps.step != 2 {
                                2
                            } else {
                                10
                            };
                            ps.step += 1;
                            if ps.step > 3 {
                                ps.step = 0;
                            }
                        }
                        _ => {
                            pose = if ps.step != 0 { 10 } else { 9 };
                            ps.step += 1;
                            if ps.step > 2 {
                                ps.step = 0;
                            }
                        }
                    }
                    ps.pose = pose;
                    ps.timer = 6;
                    ps.lock = 0;
                }
            }
        }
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

    if ((((time & 4352) == 4352) && ps.timer == -20) || dance.impact) && ps.t200 < 1 {
        ps.t200 = 200;
    }
    if (time & 4353) == 4096 && ps.timer == -20 && ps.t200b < 1 {
        ps.t200b = 200;
    }
    if ps.accum > 80 && time > 13000 && time < 15000 && ps.spin == 0 {
        ps.spin = 512;
        ps.accum = 0;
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
    if ps.t200 > 0 {
        flags |= 16;
        ps.t200 -= 1;
    }
    if ps.t60 > 0 {
        flags |= 128;
        ps.t60 -= 1;
    }
    if ps.t200b > 0 {
        flags |= 256;
        ps.t200b -= 1;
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

/// The values of one tick and how far each may move from one tick to the next and still be drawn
/// between them. A value that moves further jumps. A prop that starts and a turn that goes round
/// both jump.
struct Out {
    values: Vec<f32>,
    jumps: Vec<f32>,
}

/// A position: it slides between ticks unless it jumps further than this.
const SLIDE: f32 = 24.0;
/// A value that is on or off or that counts: frames draw it between ticks however far it moves.
const ANY: f32 = f32::INFINITY;

impl Out {
    fn new() -> Self {
        Self {
            values: vec![0.0; blocks::COUNT * 4],
            jumps: vec![ANY; blocks::COUNT * 4],
        }
    }

    fn set(&mut self, block: usize, values: [f32; 4], jump: f32) {
        self.values[block * 4..block * 4 + 4].copy_from_slice(&values);
        self.jumps[block * 4..block * 4 + 4].fill(jump);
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
    hot: i32,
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
    fountain_start: bool,
    fy: i32,
    fy_last: i32,
    confetti: i32,
    confetti_start: bool,
    worm: i32,
    worm_start: bool,
    ring: i32,
    ring_start: bool,
    ring2: i32,
    ring2_start: bool,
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
            w: STAGE_W,
            h: STAGE_H,
            day: 9000.0,
            night: 0.0,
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
            hot: 0,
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
            fountain_start: false,
            fy: 0,
            fy_last: 0,
            confetti: 0,
            confetti_start: false,
            worm: 0,
            worm_start: false,
            ring: 0,
            ring_start: false,
            ring2: 0,
            ring2_start: false,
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
        // The largest scale at which the stage fits the screen, and the canvas the screen is at
        // that scale.
        let aspect = ctx.frame.aspect.max(0.1);
        if aspect >= STAGE_W / STAGE_H {
            (self.w, self.h) = (STAGE_H * aspect, STAGE_H);
        } else {
            (self.w, self.h) = (STAGE_W, STAGE_W / aspect);
        }

        self.sky(ctx);

        // What the music said since the last tick is heard at the next one.
        self.heard.hit |= inp(ctx, IN_HIT) > 0.5;
        self.heard.moment |= inp(ctx, IN_MOMENT) > 0.5;
        self.heard.note |= inp(ctx, IN_NOTE) > 0.5;
        self.heard.impact |= inp(ctx, IN_IMPACT) > 0.5;

        if ctx.frame.first {
            self.moon_on_first();
            self.tick(ctx);
            self.prev.values.clone_from(&self.curr.values);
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

        let mut out: Vec<f32> = self
            .prev
            .values
            .iter()
            .zip(&self.curr.values)
            .zip(&self.curr.jumps)
            .map(|((&a, &b), &jump)| {
                if (b - a).abs() > jump {
                    b
                } else {
                    a + (b - a) * alpha
                }
            })
            .collect();
        let dusk =
            smoothstep(17850.0, 18080.0, self.day) * (1.0 - smoothstep(18080.0, 18250.0, self.day));
        out[blocks::CANVAS * 4..blocks::CANVAS * 4 + 4]
            .copy_from_slice(&[self.w, self.h, self.night, dusk]);
        out[blocks::CLOCK * 4] = self.time as f32 + alpha;
        out[blocks::CLOCK * 4 + 1] = match prm(ctx, PM_SKIN).round() as i32 {
            3 => 0xff70ed,
            6 => 0xff80ff,
            _ => WOOL,
        } as f32;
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

    /// One tick of the original's `frame`.
    fn tick(&mut self, ctx: &UpdateContext) {
        let heard = std::mem::take(&mut self.heard);
        self.time = (self.time + 1) % CLOCK;
        let t = self.time;
        // The original's voice value as a coin: what the meteors and the butterfly's path draw on.
        self.hot = (ctx.frame.seed % 256) as i32;
        let free = |s: &Self| {
            s.cloud == 0
                && !s.cloud_start
                && s.worm == 0
                && !s.worm_start
                && s.rain == 0
                && !s.rain_start
        };

        // Triggers by the clock.
        if matches!(t, 2500 | 3000 | 5000 | 13000) && self.fountain == 0 {
            self.fountain_start = true;
        }
        if matches!(t, 500 | 1294 | 1600 | 2700 | 5300 | 9000 | 15000 | 17018) && self.confetti == 0
        {
            self.confetti_start = true;
        }
        if matches!(t, 4100 | 10275) && self.walk == 0 {
            self.walk_start = true;
        }
        if t == 9308 && self.apple == 0 {
            self.apple_start = true;
        }
        if matches!(t, 7623 | 15433) && self.fly == 0 {
            self.fly_start = true;
        }
        if t == 19000 && free(self) {
            self.worm_start = true;
        }
        if matches!(t, 6000 | 19800) && free(self) {
            self.rain_start = true;
        }
        if t == 14058 && self.ring == 0 {
            self.ring_start = true;
        }
        if t == 14358 && self.ring2 == 0 {
            self.ring2_start = true;
        }
        if matches!(t, 21000 | 23000) && free(self) {
            self.cloud_start = true;
        }
        if t == 16489 && self.tree == 0 {
            self.tree_start = true;
        }
        // The meteors fell at one time of the original's night; they fall at that time of the
        // original's clock when it is night outside.
        if t == 20000 && self.night >= 0.5 && (self.hot & 1) != 0 {
            self.snow = 80;
        }

        // Triggers by the voice: a cue inside each prop's times of the clock.
        if heard.moment {
            let between = |a: i32, b: i32| t > a && t < b;
            if between(2000, 5000) && self.confetti == 0 {
                self.confetti_start = true;
            }
            if between(4000, 7000) && self.walk == 0 {
                self.walk_start = true;
            }
            if between(5000, 8000) && self.ring == 0 {
                self.ring_start = true;
            }
            if between(6000, 9000) && self.ring2 == 0 {
                self.ring2_start = true;
            }
            if between(7000, 10000) && self.fountain == 0 {
                self.fountain_start = true;
            }
            if between(8000, 11000) && self.tree == 0 {
                self.tree_start = true;
            }
            if between(10000, 13000) && self.apple == 0 {
                self.apple_start = true;
            }
            if between(13000, 16000) && self.fly == 0 {
                self.fly_start = true;
            }
            if between(19000, 22000) && free(self) {
                self.worm_start = true;
            }
            if between(19500, 22500) && free(self) {
                self.cloud_start = true;
            }
            if between(20000, 23000) && free(self) {
                self.rain_start = true;
            }
        }

        // Clouds have two spawn points, and both may fire in one tick.
        if heard.note && self.leaf_t[self.leaf_idx] == 0 {
            self.leaf_start[self.leaf_idx] = true;
            self.leaf_idx = (self.leaf_idx + 1) % 3;
        }
        if heard.note && (t & 2048) != 0 && self.leaf_t[self.leaf_idx] == 0 {
            self.leaf_start[self.leaf_idx] = true;
            self.leaf_idx = (self.leaf_idx + 1) % 3;
        }

        let energy = inp(ctx, IN_ENERGY);
        let dance = Dance {
            busy: energy >= prm(ctx, PM_BUSY_AT),
            groove: energy >= prm(ctx, PM_GROOVE_AT),
            kick: inp(ctx, IN_KICK) >= prm(ctx, PM_KICK_AT),
            hit: heard.hit,
            impact: heard.impact,
        };
        let mut pose = step_pose(&mut self.ps, t, dance);
        if self.worm > 30 && self.worm < 130 {
            self.ps.pose = 2;
            self.ps.timer = (t % 6) + 1;
            pose.flags |= 0xfc;
        }
        if t == 19000 {
            self.worm = 180;
        }
        if (t & 1023) == 1023 {
            self.ps.cycle = (self.ps.cycle + 1) % 3;
        }
        if (9..=11).contains(&self.rain) {
            pose.flags |= 1024;
        }

        let mut out = Out::new();
        let spin = self.ps.spin;
        self.sheep(
            &mut out,
            pose,
            spin,
            prm(ctx, PM_SKIN).round().clamp(0.0, 7.0) as i32,
        );
        self.walk_spot(ctx, &mut out);
        self.floor_lights(&mut out);
        self.moon(&mut out);
        self.satellite(ctx, &mut out);
        self.meteors(&mut out);
        self.clouds(&mut out);
        self.airship(ctx, &mut out);
        self.walkers(&mut out);
        self.butterfly(&mut out);
        self.gulls(&mut out);
        self.ufo(&mut out);
        self.disco(&mut out);
        self.balls(&mut out);
        self.mole(ctx, &mut out);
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
        let (x, y) = (pose.x as f32, pose.y as f32);
        let flag = |bit: i32| if pose.flags & bit != 0 { 1.0 } else { 0.0 };
        out.set(blocks::SHEEP, [x, y, pose.hx as f32, pose.hy as f32], SLIDE);
        // The punk and the cowboy wear spurred boots in their colour.
        let boots = skin == 6 || skin == 7;
        let boot = match skin {
            6 => 0xff0080,
            7 => 0x804000,
            _ => INK,
        };
        out.set(
            blocks::FACE,
            [
                flag(16),
                flag(256),
                boot as f32,
                if boots { 1.0 } else { 0.0 },
            ],
            ANY,
        );
        out.jumps[blocks::FACE * 4 + 2] = 0.0;
        let ears = ears(pose.flags);
        out.set(
            blocks::EARS,
            [ears[0].cos(), ears[0].sin(), ears[1].cos(), ears[1].sin()],
            ANY,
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
                foot_y = 35.0;
                knee_x = ((foot_x + top_x) * 0.5).floor() - (y * 0.5).floor();
            }
            let top_y = y + 15.0;
            let knee_y = ((foot_y + top_y) * 0.5).floor();
            out.set(blocks::LEGS + leg, [top_x, knee_x, knee_y, foot_x], SLIDE);
            feet[leg] = foot_y;
        }
        out.set(blocks::FEET, feet, SLIDE);

        // The wool: the spin turns 21 puffs round the body.
        for (i, (&angle, &rx)) in WOOL_ANGLE.iter().zip(&WOOL_RX).enumerate() {
            let a = (angle + spin) & 511;
            let px = fixed(cos512(a), 30) as f32 + x;
            let py = fixed(sin512(a), 15) as f32 + y;
            out.set(blocks::WOOL + i, [px, py, rx, 5.0], SLIDE);
        }

        self.marks(out, pose, skin);
    }

    /// The marks of the sheep's face and outfit (see [`Mark`]). The shader draws them in this
    /// order: the eyes (or the outfit's glasses), the crest and the earring, the hat, bow or badge.
    fn marks(&self, out: &mut Out, pose: PoseArgs, skin: i32) {
        let (x, y) = (pose.x as f32, pose.y as f32);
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

        // The crest of the pink and the punk outfits turns yellow where an eye is wide.
        if skin == 3 || skin == 6 {
            let base = (head.0 + 1.0, head.1 - 12.0);
            let plus = |dx: f32, dy: f32| (base.0 + dx, base.1 + dy);
            let right = if on(8) { YELLOW } else { accent };
            let left = if on(4) { YELLOW } else { accent };
            let middle = if on(4) && on(8) { YELLOW } else { accent };
            marks.push(Mark::segment(base, plus(4.0, -10.0), 0.75).colour(right));
            marks.push(Mark::segment(base, plus(-3.0, -12.0), 0.75).colour(left));
            marks.push(Mark::segment(base, plus(1.0, -16.0), 0.75).colour(middle));
            if skin == 6 {
                marks.push(Mark::segment(plus(4.0, -10.0), plus(8.0, -6.0), 0.75).colour(right));
                marks.push(Mark::segment(plus(-3.0, -12.0), plus(-6.0, -7.0), 0.75).colour(left));
            }
            // The earring hangs from the left ear and swings back by a third of its turn. Its two
            // bars are turned back into the canvas through the ear's turn and its own.
            let ear = ears(pose.flags)[1];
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
                let turned = flip && (self.time & 2) == 0;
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
            }
            let block = blocks::MARKS + 2 * i;
            out.set(block, [mark.a.0, mark.a.1, mark.b.0, mark.b.1], SLIDE);
            out.set(
                block + 1,
                [
                    mark.r,
                    mark.cut,
                    if mark.code_on() { mark.code() } else { 0.0 },
                    mark.colour as f32,
                ],
                SLIDE,
            );
            // The code and the colour are words. They are never drawn between two ticks.
            out.jumps[(block + 1) * 4 + 2] = 0.0;
            out.jumps[(block + 1) * 4 + 3] = 0.0;
        }
        if lo.0 > hi.0 {
            (lo, hi) = ((0.0, 0.0), (0.0, 0.0));
        }
        out.set(blocks::MARKS_BOX, [lo.0, lo.1, hi.0, hi.1], ANY);
    }

    /// `drawWalkSpot`: the walk starts, the spot on the grass, and the background sheep's hops on
    /// the hat and the snare while they wait.
    fn walk_spot(&mut self, ctx: &UpdateContext, out: &mut Out) {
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
                if inp(ctx, IN_TREBLE) >= hop_at {
                    self.petal_k = 6;
                }
            } else {
                self.petal_k -= 1;
            }
            if self.petal < 1 {
                if inp(ctx, IN_SNARE) >= hop_at {
                    self.petal = 6;
                }
            } else {
                self.petal -= 1;
            }
        }
        let spot = if c < 941 { c.min(60) } else { 1000 - c };
        let mic = self.walk_place().3;
        out.set(blocks::WALK, [spot as f32, mic as f32, 1.0, 0.0], ANY);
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
        } else if self.deco > 15 {
            self.deco = 15;
        }
        let d = self.deco;
        if d <= 0 {
            return;
        }
        let y = if d < 5476 {
            if d < 15 { (d - 4) * 3 } else { 30 }
        } else {
            MOON_Y[(5500 - d) as usize]
        };
        out.set(blocks::MOON_SAT, [1.0, self.cy(y as f32), 0.0, 0.0], SLIDE);
        self.deco -= 1;
    }

    /// `drawSatellite`: it crosses the sky, and its light blinks with the hat.
    fn satellite(&mut self, ctx: &UpdateContext, out: &mut Out) {
        if self.cloud_start {
            self.cloud_start = false;
            self.cloud = self.w.round() as i32 + 20;
        }
        if self.cloud <= 0 {
            return;
        }
        let x = self.w - self.cloud as f32 + 10.0;
        let block = &mut out.values[blocks::MOON_SAT * 4..blocks::MOON_SAT * 4 + 4];
        block[2] = 1.0;
        block[3] = x - 0.5 * self.w;
        out.jumps[blocks::MOON_SAT * 4 + 3] = SLIDE;
        let q3 = (self.h.round() as i32 >> 3) as f32;
        out.set(
            blocks::SAT_METEOR,
            [self.cy(q3), inp(ctx, IN_TREBLE).clamp(0.0, 1.0), 0.0, 0.0],
            SLIDE,
        );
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
        out.values[blocks::SAT_METEOR * 4 + 2] = 1.0;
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

    /// `drawClouds`: three clouds that float across.
    fn clouds(&mut self, out: &mut Out) {
        let q3 = (self.h.round() as i32 >> 3) as f32;
        for (fc, &leaf_y) in LEAF_Y.iter().enumerate() {
            if self.leaf_start[fc] {
                self.leaf_start[fc] = false;
                self.leaf_t[fc] = self.w.round() as i32 * 2 + 120;
            }
            if self.leaf_t[fc] > 0 {
                // The cloud's lines run from x - 60 to x - 15 and down 10 rows. This is their
                // middle.
                let x = (self.leaf_t[fc] >> 1) as f32 - 37.5;
                let y = leaf_y + q3 + 4.5;
                out.set(
                    blocks::CLOUDS + fc,
                    [1.0, self.cx(x), self.cy(y), 0.0],
                    SLIDE,
                );
                self.leaf_t[fc] -= 1;
            }
        }
    }

    /// `drawAirship`: it flies across with an equaliser of the spectrum on its side.
    fn airship(&mut self, ctx: &UpdateContext, out: &mut Out) {
        if self.fly_start {
            // The original flew it only on a canvas taller than 128 pixels; the canvas here is
            // always about 110 high, and the airship fits.
            self.fly_start = false;
            self.fly = self.w.round() as i32 * 2 + 80;
        }
        if self.fly <= 0 {
            return;
        }
        let q2 = (self.h.round() as i32 >> 2) as f32;
        let x = self.w - (self.fly >> 1) as f32;
        out.set(
            blocks::AIRSHIP,
            [1.0, self.cx(x), self.cy(q2 - 6.0), 0.0],
            SLIDE,
        );
        // The bars fall by 10 a tick and jump to the spectrum's level. The original read these
        // bins of a 256-bin spectrum that reached 11 kHz. The runtime's spectrum spans 30 Hz to
        // 16 kHz on a log scale, and its levels go from 0 to 1 over the last 70 dB.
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

    /// `drawButterfly`: it flutters right to left, up and down at random.
    fn butterfly(&mut self, out: &mut Out) {
        if self.fountain_start {
            self.fountain_start = false;
            self.fountain = self.w.round() as i32;
        }
        if self.fountain <= 0 {
            return;
        }
        let x = self.fountain;
        let y = self.fy;
        // The wings open and close every four pixels it flies.
        let flap: f32 = if (x & 4) == 0 { 1.0 } else { -1.0 };
        let span = 0.84 + 0.20 * flap;
        let sweep = 13.0 * flap;
        // It noses up as it climbs and down as it falls.
        let pitch = (-(y - self.fy_last) as f32 * 0.12).clamp(-0.35, 0.35);
        let tilt = -0.30 + pitch;
        let turn = |a512: f32| {
            let a = a512 * TAU / 512.0;
            (a.sin(), a.cos())
        };
        let (far_fore, far_hind) = (turn(-32.0 - sweep), turn(28.0 + sweep));
        let (near_fore, near_hind) = (turn(32.0 + sweep), turn(-28.0 - sweep));
        out.set(
            blocks::BUTTERFLY,
            [1.0, self.cx(x as f32), self.cy(y as f32), span],
            SLIDE,
        );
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
        self.fy_last = y;
        let step = self
            .hot
            .wrapping_add(x.wrapping_mul(self.time.wrapping_mul(187)))
            % 7;
        self.fy = y - 3 + step;
        let lim = (self.h.round() as i32 * 3) >> 2;
        self.fy = self.fy.clamp(0, lim.max(0));
        self.fountain -= 1;
    }

    /// `drawSeagull`: three gulls fly right to left and beat their wings through sixteen frames.
    fn gulls(&mut self, out: &mut Out) {
        if self.confetti_start {
            self.confetti_start = false;
            self.confetti = self.w.round() as i32 + 50;
        }
        if self.confetti <= 0 {
            return;
        }
        let dc = self.confetti;
        let q = self.h.round() as i32 >> 2;
        for i in 0..3 {
            let x0 = GULL_X[i] + dc;
            if x0 < -8 || x0 as f32 > self.w + 8.0 {
                continue;
            }
            let r = x0 & 15;
            let row0 = (q - 3 + GULL_BOB[r as usize]) + GULL_Y[i] + 3;
            out.set(
                blocks::GULLS + i,
                [
                    1.0,
                    self.cx(x0 as f32),
                    self.cy(row0 as f32),
                    r as f32 / 16.0,
                ],
                SLIDE,
            );
        }
        self.confetti -= 1;
    }

    /// `drawUfoBeam`: the UFO comes, beams the sheep up a little, and goes.
    fn ufo(&mut self, out: &mut Out) {
        if self.worm_start {
            self.worm_start = false;
            self.worm = 180;
        }
        if self.worm <= 0 {
            return;
        }
        let c = self.worm;
        let x = (WORM_X[(180 - c) as usize] as f32 * self.w) / 512.0;
        let beam = if c > 30 && c < 130 { 1.0 } else { 0.0 };
        let light = if (self.time & 32) == 0 { 1.0 } else { 0.0 };
        out.set(blocks::UFO, [1.0, self.cx(x), beam, light], SLIDE);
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
        let cord = if cy > 10 { 1.0 } else { 0.0 };
        out.set(blocks::DISCO, [1.0, self.cy(cy as f32), cord, 0.0], SLIDE);
        self.rain -= 1;
    }

    /// `drawColorBall` and `drawColorBall2`: one bounces across the sky off the sheep's head,
    /// the other rolls in, rests on the grass, and is kicked away.
    fn balls(&mut self, out: &mut Out) {
        let (w, h) = (self.w.round() as i32, self.h.round() as i32);
        if self.ring_start {
            self.ring_start = false;
            self.ring = 65;
        }
        if self.ring > 0 {
            let c = self.ring;
            let q2 = h >> 2;
            let x = ((65 - c) * w) >> 6;
            let y = ((RING_Y[(65 - c) as usize] * q2) >> 8) - 32 + q2;
            let turn = ((self.time * 28) & 511) as f32 / 512.0;
            out.set(
                blocks::BALLS,
                [1.0, self.cx(x as f32), self.cy(y as f32), turn],
                SLIDE,
            );
            self.ring -= 1;
        }
        if self.ring2_start {
            self.ring2_start = false;
            self.ring2 = 65;
        }
        if self.ring2 > 0 {
            let c = self.ring2;
            let x = (RING2_X[(65 - c) as usize] * w) >> 8;
            let y = ((RING2_Y[(65 - c) as usize] * h) >> 9) + 22;
            let spin = if !(11..=37).contains(&c) { 28 } else { 0 };
            let turn = ((spin * c) & 511) as f32 / 512.0;
            out.set(
                blocks::BALLS + 1,
                [1.0, self.cx(x as f32), self.cy(y as f32), turn],
                SLIDE,
            );
            self.ring2 -= 1;
        }
    }

    /// `drawMoleTracks`: a mole tunnels in from the right, comes up out of a hole and sings
    /// with the snare, then tunnels on to the left and the tunnel settles.
    fn mole(&mut self, ctx: &UpdateContext, out: &mut Out) {
        if self.tree_start {
            self.tree_start = false;
            self.tree = 1000;
        }
        if self.tree <= 0 {
            return;
        }
        let w = self.w.round() as i32;
        let tex = (w - 4000) + self.tree * 4;
        let q4 = w >> 2;
        let t4 = self.tree * 4;
        // The arches stand on the rows x = w - 10k inside (from, to]; [from, to) while the tunnel
        // settles from the right.
        let mut tunnel = (1.0, q4 as f32, w as f32, 0.0);
        let mut mole = false;
        if q4 < tex {
            tunnel.1 = tex as f32;
        } else if q4 - 50 < tex {
        } else if q4 - 100 < tex {
            tunnel.3 = 1.0;
        } else if t4 <= q4 * 5 {
            if t4 <= w {
                tunnel = (1.0, -1.0, t4 as f32 - 0.5, 0.0);
            } else {
                tunnel.1 = (t4 - w) as f32;
            }
        } else {
            tunnel.3 = 1.0;
            mole = true;
        }
        out.set(
            blocks::TUNNEL,
            [tunnel.0, self.cx(tunnel.1), self.cx(tunnel.2), tunnel.3],
            ANY,
        );
        if mole {
            if self.mouth < 1 {
                if inp(ctx, IN_SNARE) >= prm(ctx, PM_HOP_AT) {
                    self.mouth = 4;
                }
            } else {
                self.mouth -= 1;
            }
            // It comes up over its first 64 ticks out and goes down over its last.
            let up = ((q4 - 100 - tex) as f32 / 64.0).clamp(0.0, 1.0);
            let down = ((t4 - q4 * 5) as f32 / 256.0).clamp(0.0, 1.0);
            let pop = up.min(down);
            let shut = matches!(self.time & 255, 1..=3 | 11..=13 | 91..=93);
            out.set(
                blocks::MOLE,
                [
                    1.0,
                    pop * pop * (3.0 - 2.0 * pop),
                    self.mouth as f32,
                    if shut { 1.0 } else { 0.0 },
                ],
                ANY,
            );
        }
        self.tree -= 1;
    }

    /// `drawSheep` calls it the apple, but it is a red bird: it flies down, sits on the sheep's
    /// back and flies off.
    fn bird(&mut self, out: &mut Out, pose: PoseArgs) {
        if self.apple_start {
            self.apple_start = false;
            self.apple = self.h.round() as i32 + 900;
        }
        if self.apple == 0 {
            return;
        }
        let h = self.h.round() as i32;
        let (mid_y, mid_x) = (h >> 1, 0.0);
        let (mut ax, fy);
        ax = mid_x;
        if mid_y + 900 < self.apple {
            fy = self.cy(((h - self.apple) + 852) as f32);
        } else if self.apple < mid_y {
            fy = self.cy((self.apple - 48) as f32);
        } else {
            fy = pose.y as f32 - 48.0;
            ax = pose.x as f32;
        }
        let sitting = self.apple <= mid_y + 900 && mid_y <= self.apple;
        let wings_up: f32 = if (self.time & 4) == 0 || sitting {
            0.0
        } else {
            1.0
        };
        // Down, the wings lie along the body (100/512 of a turn); up, they are raised the other
        // way.
        let wing = (100.0 - 200.0 * wings_up) * TAU / 512.0;
        out.set(blocks::BIRD, [1.0, ax, fy, wings_up], SLIDE);
        out.set(blocks::BIRD_WINGS, [wing.sin(), wing.cos(), 0.0, 0.0], ANY);
        self.apple -= 1;
    }

    /// The stars of `drawSkyGround`: each shines between its own times of the night.
    fn stars(&self, out: &mut Out) {
        for (i, &(from, to, fy, fx)) in STARS.iter().enumerate() {
            let on = self.day > from && self.day < to;
            out.set(
                blocks::STARS + i,
                [
                    self.cx(self.w * fx / 256.0),
                    self.cy(self.h * fy / 256.0),
                    if on { 1.0 } else { 0.0 },
                    i as f32 * 1.9,
                ],
                SLIDE,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin;
    use crate::rhythm::Rhythm;
    use crate::scene::rv::{FrameInfo, v2};
    use crate::scene::{FrameInput, Scene};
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
                state.marks(&mut out, pose, skin);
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

    fn step(scene: &mut Scene, time: f64, local_time: Option<f32>) -> Vec<f32> {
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
                    resolution: [1920.0, 1080.0],
                    covers_count: 0,
                    wall: Instant::now(),
                    local_time,
                },
                1.0,
            )
            .state
    }

    #[test]
    fn the_state_has_every_block_and_the_canvas_keeps_the_stage() {
        let mut scene = bellamy();
        let state = step(&mut scene, 0.0, Some(12.0));
        assert_eq!(state.len(), blocks::COUNT * 4);
        let (w, h) = (state[0], state[1]);
        assert!(w >= STAGE_W && h >= STAGE_H, "{w} x {h}");
        assert!((w / h - 1920.0 / 1080.0).abs() < 1e-3);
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
    fn a_cue_brings_the_prop_whose_time_it_is() {
        let mut state = BellamyState {
            time: 4499,
            ..BellamyState::default()
        };
        let inputs = [0.0, 0.5, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 12.0];
        let params = [0.65, 0.3, 0.5, 0.5, 0.2, 0.0, -1.0, 6.0, 18.0, 0.5];
        let music = Default::default();
        let mut post = Vec::new();
        let mut ctx = UpdateContext {
            frame: FrameInfo {
                time: 0.0,
                dt: TICK,
                index: 1,
                first: false,
                resolution: v2(1920.0, 1080.0),
                aspect: 16.0 / 9.0,
                seed: 0,
                accent: Default::default(),
                covers: 0,
                quality: 1.0,
                song: 0.0,
                song_seed: 0,
            },
            music: &music,
            inputs: &inputs,
            params: &params,
            shot: Default::default(),
            look: Default::default(),
            spectrum: &[],
            waveform: &[],
            post: &mut post,
        };
        state.update(&mut ctx);
        // t = 4500: the gulls' time (2000 to 5000) and the walk's (4000 to 7000).
        assert!(state.confetti > 0 && state.walk > 0);
        assert_eq!(state.ring, 0);
    }
}
