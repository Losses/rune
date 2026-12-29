//! How a hand swings the necklace round its finger. The finger always goes against the side the
//! pearls are on, so that its force follows them round, as with a ring of keys. Most of the circle
//! comes from the wrist and the rest from the arm.

use super::necklace::Worn;
use crate::arms::Arm;
use crate::hand::{Hand, INDEX, channel, posed};
use crate::math::{Vec3, vec3};
use crate::rig::Rig;
use crate::touch::{along, pressing};

/// How much speed the hand gives when it throws the pearls over the top.
const FLING: f64 = 1.6;
/// The energy that keeps them going round, per weight.
const GOAL: f64 = 0.95;
/// The part of the way that the wrist does.
const WRIST: f32 = 0.62;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// To and fro, wider and wider.
    Swing,
    /// One throw over the top.
    Fling,
    Keep,
    /// Against them until they hang.
    Calm,
}

pub(super) struct Whirl {
    mode: Mode,
    /// How long it has been in this mode, in seconds.
    since: f64,
    way: f64,
    /// Where the finger is from its place: down and across, in metres.
    off: [f64; 2],
    /// The middle of the last circles.
    mean: [f64; 2],
    drive: f64,
}

/// Where the end of the finger is that wears the necklace.
fn tip(rig: &Rig, arm: &Arm) -> Vec3 {
    along(
        &posed(rig, &rig.style().shapes().point, arm),
        INDEX,
        pressing(rig.style()) * 0.7,
    )
    .at
}

impl Whirl {
    pub const fn new(way: f64) -> Self {
        Self {
            mode: Mode::Swing,
            since: 0.0,
            way,
            off: [0.0; 2],
            mean: [1.0, 0.0],
            drive: 0.0,
        }
    }

    fn turn_to(&mut self, mode: Mode) {
        self.mode = mode;
        self.since = 0.0;
    }

    pub fn calm(&mut self) {
        self.turn_to(Mode::Calm);
    }

    /// How hard the finger drives the pearls now.
    fn wanted(&mut self, worn: &Worn) -> f64 {
        let weight = 9.8 * (1.0 - worn.ahead[1] * worn.ahead[1]).sqrt();
        let (sin, cos) = worn.angle.sin_cos();
        let high = weight * worn.reach;
        let energy = 0.5 * (worn.speed * worn.reach).powi(2) - high * cos;
        let goes = if worn.speed == 0.0 {
            self.way
        } else {
            worn.speed.signum()
        };
        match self.mode {
            Mode::Swing => {
                let rising = worn.speed * goes > 7.6 && sin * goes > -0.45 && cos > 0.5;
                if self.since > 0.4 && rising {
                    self.way = goes;
                    self.turn_to(Mode::Fling);
                }
                0.13
            }
            Mode::Fling => {
                if energy > GOAL * 0.9 {
                    self.way = goes;
                    self.turn_to(Mode::Keep);
                } else if self.since > 0.5 {
                    self.turn_to(Mode::Swing);
                }
                FLING
            }
            Mode::Keep => {
                if energy < -0.05 && cos > 0.0 {
                    self.turn_to(Mode::Swing);
                }
                ((GOAL - energy) * 2.2).clamp(-0.8, 0.8)
            }
            Mode::Calm if energy > -high * 0.25 => -0.34,
            Mode::Calm => -0.05,
        }
    }

    /// Moves `hand` for the next frame.
    pub fn lead(&mut self, worn: &Worn, hand: &mut Hand, rig: &Rig, dt: f64) {
        self.since += dt;
        let wanted = self.wanted(worn);
        let (sin, cos) = worn.angle.sin_cos();
        self.drive += (wanted - self.drive) * (1.0 - (-dt * 40.0).exp());
        let (swings, flings) = (self.mode == Mode::Swing, self.mode == Mode::Fling);
        let settles = 1.0 - (-dt * if swings { 3.0 } else { 1.2 }).exp();
        self.mean[0] += (cos - self.mean[0]) * settles;
        self.mean[1] += (sin - self.mean[1]) * settles;
        let about = if swings || self.mode == Mode::Calm {
            1.0
        } else {
            0.4
        };
        let (soft, room) = if flings { (2.5, 0.085) } else { (6.0, 0.055) };
        let back = soft + (self.off[0].hypot(self.off[1]) / room).powi(3) * 8.0;
        let [down, across] = if swings {
            // First a push the other way, and then always against the side they swing to.
            let aside = if self.since < 0.15 {
                -self.way * 0.13
            } else {
                -0.32 * (sin / 0.30).tanh()
            };
            [0.0, aside]
        } else {
            [
                -self.drive * (cos - self.mean[0] * about),
                -self.drive * (sin - self.mean[1] * about),
            ]
        };
        let left = (-back * dt).exp();
        self.off = [
            (self.off[0] + down * dt) * left,
            (self.off[1] + across * dt) * left,
        ];
        let to: [f64; 3] =
            std::array::from_fn(|i| worn.down[i] * self.off[0] + worn.across[i] * self.off[1]);
        let to = vec3(to[0] as f32, to[1] as f32, to[2] as f32).sided(hand.mirror());
        hand.push = push(rig, hand, to);
    }
}

/// How the arm and the wrist move the fingertip by `to`, in the coordinates of the hand.
fn push(rig: &Rig, hand: &Hand, to: Vec3) -> Arm {
    const DEGREES: f32 = 4.0;
    let arm = hand.arm();
    let from = tip(rig, &arm);
    let moved = |c: usize| {
        let mut bent = arm;
        bent[c - channel::ARM] += DEGREES;
        (tip(rig, &bent) - from) * (1.0 / DEGREES)
    };
    let (back, aside) = (moved(channel::WRIST), moved(channel::WRIST_ASIDE));
    let (bb, aa, ba) = (back.dot(back), aside.dot(aside), back.dot(aside));
    let (pb, pa) = (back.dot(to) * WRIST, aside.dot(to) * WRIST);
    let whole = bb * aa - ba * ba;
    let whole = if whole == 0.0 { 1e-12 } else { whole };
    let arm = to * ((1.0 - WRIST) * 1000.0);
    [
        arm.x,
        arm.y,
        arm.z,
        0.0,
        0.0,
        0.0,
        (pb * aa - pa * ba) / whole,
        (pa * bb - pb * ba) / whole,
    ]
}
