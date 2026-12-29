//! Makes the thumb of the toon glove get out of the way. The fingers are thick and short, and when
//! a fist closes or opens they would sweep through the thumb. In every frame the fingers and the
//! thumb are measured as pieces of pipe: when they would go into each other, the thumb gives way
//! first and comes back when the fingers are past it.
//!
//! There are two ways out: straight to the side, or forward first and round the index finger. It
//! takes the one that is nearer to where the thumb is, so that it leaves a fist round the outside.
//! A shape that has its thumb close to the fingers is allowed to be as close as it is by itself.

use super::hose::{
    BONE_COUNT, FINGER_RINGS, FINGERS, MM, THUMB_RINGS, grow_fingers, grow_thumb, longness, section,
};
use super::{Bones, Finger, Posture, Thumb};
use crate::math::{Frame, Quat};
use crate::shapes::Digit;
use crate::style::Style;

/// The channels of the digits, six each. Those of the thumb are the attitude of its base and its
/// two bends; the others are the angles of a finger in the order of [`Digit`].
pub const CHANNELS: usize = 30;

/// Where the channels of the digits are told to go and how fast they go now.
pub struct Channels<'a> {
    pub goal: &'a [f32],
    pub speed: &'a [f32],
}

/// In front of the palm, where the thumb goes round the index finger.
const FRONT: Digit = [24.7, 93.7, 125.4, 14.1, 19.5, 0.0];
/// How far ahead the fingers are looked for, in seconds.
const AHEAD: f32 = 0.04;
/// Nothing overlaps by less, in millimetres.
const APART: f32 = -1e3;

/// Whether the thumb goes straight to the side or round the front.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    Side,
    Front,
}

impl Route {
    const fn share(self) -> f32 {
        match self {
            Self::Side => 0.0,
            Self::Front => 1.0,
        }
    }

    const fn other(self) -> Self {
        match self {
            Self::Side => Self::Front,
            Self::Front => Self::Side,
        }
    }
}

/// What the thumb of one hand is doing about the fingers.
#[derive(Clone, Debug)]
pub struct Way {
    /// How much of the way out it has gone, and how much of it round the front.
    out: f32,
    front: f32,
    /// The goal that [`Self::allowed`] was measured for.
    measured: Option<[f32; CHANNELS]>,
    /// How far each finger may go into the thumb, in millimetres.
    allowed: [f32; FINGERS],
    /// The thumb of the frame before.
    last: Option<Thumb>,
}

impl Default for Way {
    fn default() -> Self {
        Self {
            out: 0.0,
            front: 0.0,
            measured: None,
            allowed: [0.0; FINGERS],
            last: None,
        }
    }
}

fn dot(a: Quat, b: Quat) -> f32 {
    a.x * b.x + a.y * b.y + a.z * b.z + a.w * b.w
}

fn thumb(d: Digit) -> Thumb {
    Thumb {
        base: Quat::euler(-d[0], -d[1], -d[2]),
        mcp: d[3],
        ip: d[4],
        bow: 0.0,
    }
}

/// `t` after it has gone `out` of the way to the side, `front` of it round the front.
fn moved(t: &Thumb, out: f32, front: f32) -> Thumb {
    let (ahead, side) = (thumb(FRONT), thumb(Style::Toon.shapes().open[0]));
    let own = (1.0 - out) * (1.0 - front * out);
    let b = 2.0 * out * (1.0 - out) * front;
    let c = out * (1.0 - front + front * out);
    let near = |q: Quat, k: f32| if dot(t.base, q) < 0.0 { -k } else { k };
    let (u, v) = (near(ahead.base, b), near(side.base, c));
    let mix = |f: fn(&Quat) -> f32| f(&t.base) * own + f(&ahead.base) * u + f(&side.base) * v;
    let base = Quat {
        x: mix(|q| q.x),
        y: mix(|q| q.y),
        z: mix(|q| q.z),
        w: mix(|q| q.w),
    };
    Thumb {
        base: base.unit(),
        mcp: t.mcp * own + ahead.mcp * b + side.mcp * c,
        ip: t.ip * own + ahead.ip * b + side.ip * c,
        bow: t.bow,
    }
}

/// How far finger `f` goes into the thumb, in millimetres.
fn overlap(thumb: &Bones, fingers: &Bones, f: usize) -> f32 {
    let mean = |ring: &[f32; 3]| (ring[1] + ring[2]) / 2.0;
    let mut most = APART;
    for i in 4..7 {
        let at = thumb[section(0, i)].at;
        for j in 1..6 {
            let from = fingers[section(f, j)].at;
            let way = fingers[section(f, j + 1)].at - from;
            let away = at - from;
            let t = (away.dot(way) / way.dot(way)).clamp(0.0, 1.0);
            let far = (away - way * t).len() / MM;
            let [a, b] = [&FINGER_RINGS[j], &FINGER_RINGS[j + 1]].map(mean);
            let thick = (a * (1.0 - t) + b * t) * longness(f);
            most = most.max(mean(&THUMB_RINGS[i]) + thick - far);
        }
    }
    most
}

/// The posture that goals are.
fn told(goal: &[f32]) -> (Thumb, [Finger; 4]) {
    let base = Quat {
        x: goal[0],
        y: goal[1],
        z: goal[2],
        w: goal[3],
    };
    let thumb = Thumb {
        base: base.unit(),
        mcp: goal[4],
        ip: goal[5],
        bow: 0.0,
    };
    let fingers = std::array::from_fn(|n| {
        let d = &goal[(n + 1) * 6..];
        Finger {
            mcp: d[0],
            pip: d[1],
            dip: d[2],
            yaw: d[3],
            lean: d[4],
            roll: d[5],
            bow: 0.0,
        }
    });
    (thumb, fingers)
}

fn share(rate: f32, dt: f32) -> f32 {
    1.0 - (-dt * rate).exp()
}

/// The fingers of a frame, a moment later, and the thumb that is tried out between them.
struct Trial<'a> {
    allowed: &'a [f32; FINGERS],
    thumb: Thumb,
    now: Bones,
    soon: Bones,
    tried: Bones,
}

impl Trial<'_> {
    /// How much too far the fingers go into the thumb when it is `out` of the way.
    fn over(&mut self, out: f32, front: f32) -> f32 {
        grow_thumb(&moved(&self.thumb, out, front), &mut self.tried);
        let mut most = APART;
        for f in 1..=FINGERS {
            for fingers in [&self.now, &self.soon] {
                most = most.max(overlap(&self.tried, fingers, f) - self.allowed[f - 1]);
            }
        }
        most
    }

    /// The least it has to go out of the way on `route`.
    fn find(&mut self, route: Route) -> f32 {
        let front = route.share();
        let (mut best, mut to, mut low) = (1e3, 1.0, 0.0);
        for out in [0.12, 0.24, 0.36, 0.5, 0.65, 0.82, 1.0] {
            let over = self.over(out, front);
            if over <= 0.0 {
                let (mut a, mut b) = (low, out);
                for _ in 0..3 {
                    let middle = (a + b) / 2.0;
                    if self.over(middle, front) > 0.0 {
                        a = middle;
                    } else {
                        b = middle;
                    }
                }
                return b;
            }
            if over < best {
                (best, to) = (over, out);
            }
            low = out;
        }
        to
    }
}

impl Way {
    /// Moves the thumb of `posture` out of the way of the fingers.
    pub(super) fn clear(&mut self, channels: &Channels, posture: &mut Posture, dt: f32) {
        let hand = || Bones::all(Style::Toon, Frame::IDENTITY);
        debug_assert_eq!(hand().iter().len(), BONE_COUNT);
        self.measure(&channels.goal[..CHANNELS]);
        let (mut now, mut soon) = (hand(), hand());
        grow_fingers(&posture.fingers, posture.stretch, &mut now);
        let ahead = std::array::from_fn(|n| {
            let speed = &channels.speed[(n + 1) * 6..];
            let f = posture.fingers[n];
            Finger {
                mcp: f.mcp + speed[0] * AHEAD,
                pip: f.pip + speed[1] * AHEAD,
                dip: f.dip + speed[2] * AHEAD,
                yaw: f.yaw + speed[3] * AHEAD,
                bow: 0.0,
                ..f
            }
        });
        grow_fingers(&ahead, 1.0, &mut soon);
        let allowed = self.allowed;
        let mut trial = Trial {
            allowed: &allowed,
            thumb: posture.thumb,
            now,
            soon,
            tried: hand(),
        };
        let (to, front) = self.choose(&mut trial);
        if self.out < 0.02 {
            self.front = front;
        } else {
            let pace = if self.out > 0.85 { 90.0 } else { 25.0 };
            self.front += (front - self.front) * share(pace, dt);
        }
        let pace = if to > self.out { 60.0 } else { 13.0 };
        self.out += (to - self.out) * share(pace, dt);
        if self.out >= 0.002 {
            posture.thumb = moved(&posture.thumb, self.out, self.front);
        }
        self.last = Some(posture.thumb);
    }

    /// How close the shape that is the goal has its thumb and its fingers.
    fn measure(&mut self, goal: &[f32]) {
        if self.measured.is_some_and(|m| m[..] == *goal) {
            return;
        }
        let mut kept = [0.0; CHANNELS];
        kept.copy_from_slice(goal);
        self.measured = Some(kept);
        let (thumb, fingers) = told(goal);
        let mut bones = Bones::all(Style::Toon, Frame::IDENTITY);
        grow_fingers(&fingers, 1.0, &mut bones);
        grow_thumb(&thumb, &mut bones);
        for f in 1..=FINGERS {
            self.allowed[f - 1] = (overlap(&bones, &bones, f) + 1.5).clamp(2.5, 7.0);
        }
    }

    /// How far out the thumb has to be and how much of it round the front.
    fn choose(&self, trial: &mut Trial) -> (f32, f32) {
        let (mut to, mut front) = (0.0, self.front);
        if trial.over(0.0, 0.0) > 0.0 {
            let [side, ahead] = [Route::Side, Route::Front].map(|r| (trial.find(r), r));
            let far = |(out, route): (f32, Route)| {
                let Some(last) = &self.last else {
                    return out;
                };
                let m = moved(&trial.thumb, out, route.share());
                let bends = (m.mcp - last.mcp).powi(2) + (m.ip - last.ip).powi(2);
                1.0 - dot(m.base, last.base).abs() + 1e-5 * bends
            };
            let (out, route) = if far(side) < far(ahead) { side } else { ahead };
            (to, front) = (out, route.share());
        }
        // On its way back a finger may still be in the way. Then it comes back the other way.
        if self.out > 0.2 && to < self.out - 0.05 {
            let mut worst = |route: Route| {
                [0.8, 0.6, 0.4, 0.2]
                    .map(|k| trial.over(to + (self.out - to) * k, route.share()))
                    .into_iter()
                    .fold(APART, f32::max)
            };
            let here = if self.front > 0.5 {
                Route::Front
            } else {
                Route::Side
            };
            let over = worst(here);
            front = if over > 0.5 && worst(here.other()) < over {
                here.other().share()
            } else {
                here.share()
            };
        }
        (to, front)
    }
}
