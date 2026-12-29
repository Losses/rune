//! The words acts are written in: who does what, when, how fast and in which order of the fingers.
//! Times are seconds from now.

use crate::arms::{self, Arm};
use crate::hand::{LEFT, Pull, RIGHT, Sway, THUMB, Wave, channel, sway, wave};
use crate::math::Vec3;
use crate::puppet::Puppet;
use crate::shapes::{Digit, Shape};
use crate::touch::{along, between, pressing};

/// `a` with `by` added to it. What `by` leaves out stays as it is.
pub fn off<const N: usize, const M: usize>(mut a: [f32; N], by: [f32; M]) -> [f32; N] {
    a.iter_mut().zip(by).for_each(|(a, b)| *a += b);
    a
}

/// `u` from 0 to 1, gently at both ends.
pub fn ease(u: f32) -> f32 {
    u * u * (3.0 - 2.0 * u)
}

/// The order in which the fingers go into a shape.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Order {
    /// The little finger first and the thumb last.
    Closing,
    /// The thumb first, then the index finger.
    Opening,
}

/// How a hand goes into a shape.
#[derive(Clone, Copy, Debug)]
pub struct Grasp {
    pull: Pull,
    order: Order,
    lag: f64,
    digits: [bool; 5],
}

/// Into a shape with this speed, the little finger first and the thumb last.
pub const fn closing(speed: f32) -> Grasp {
    Grasp {
        pull: Pull {
            speed,
            damping: None,
        },
        order: Order::Closing,
        lag: 0.026,
        digits: [true; 5],
    }
}

/// Into a shape with this speed, the thumb first and the little finger last.
pub const fn opening(speed: f32) -> Grasp {
    Grasp {
        order: Order::Opening,
        ..closing(speed)
    }
}

impl Grasp {
    /// How long each finger waits for the one before it, in seconds.
    pub const fn lag(mut self, seconds: f64) -> Self {
        self.lag = seconds;
        self
    }

    pub const fn damping(mut self, damping: f32) -> Self {
        self.pull.damping = Some(damping);
        self
    }

    /// Only these digits.
    pub fn only(mut self, digits: &[usize]) -> Self {
        self.digits = std::array::from_fn(|f| digits.contains(&f));
        self
    }

    /// All digits but the thumb.
    pub const fn fingers(mut self) -> Self {
        self.digits = [false, true, true, true, true];
        self
    }

    fn turn(&self, f: usize) -> f64 {
        let place = match self.order {
            Order::Closing if f == THUMB => 4,
            Order::Closing => 4 - f,
            Order::Opening => f,
        };
        place as f64 * self.lag
    }
}

/// `f` for each of the four fingers, one after the other.
pub fn each_finger<const N: usize>(f: impl Fn(usize) -> [Sway; N]) -> Vec<Sway> {
    (1..5).flat_map(f).collect()
}

impl Puppet {
    pub(crate) fn arm(&mut self, h: usize, t: f64, arm: Arm, pull: impl Into<Pull>) {
        if self.is_away(h) {
            return;
        }
        let pull = pull.into();
        self.at(t, move |p| p.hands[h].set_arm(arm, pull));
    }

    pub(crate) fn digit(&mut self, h: usize, t: f64, f: usize, d: Digit, pull: impl Into<Pull>) {
        let pull = pull.into();
        self.at(t, move |p| p.hands[h].set_digit(f, d, pull));
    }

    pub(crate) fn shape(&mut self, h: usize, t: f64, shape: &Shape, grasp: Grasp) {
        for f in 0..5 {
            if grasp.digits[f] {
                self.digit(h, t + grasp.turn(f), f, shape[f], grasp.pull);
            }
        }
    }

    pub(crate) fn swing(&mut self, h: usize, t: f64, wave: Wave) {
        self.at(t, move |p| p.hands[h].wave(p.now, wave));
    }

    /// Fingers that have sprung out quiver for a moment.
    pub(crate) fn quiver(&mut self, h: usize, t: f64, digits: &[usize], strength: f32) {
        let (bows, bends) = self.style.pick((4.0, 2.0), (11.0, 3.0));
        let parts: Vec<Sway> = digits
            .iter()
            .enumerate()
            .flat_map(|(i, &f)| {
                let side = if i % 2 == 1 { -1.0 } else { 1.0 };
                [
                    sway(channel::bow(f), bows * strength * side),
                    sway(channel::knuckle(f), bends * strength).late(0.1),
                ]
            })
            .collect();
        self.swing(h, t, wave(5.6, 3.0, parts).decay(1.1));
    }

    /// Back to rest. The hand is free three quarters of a second later.
    pub(crate) fn back(&mut self, h: usize, t: f64, speed: f32) {
        let rest = *self.rest(h);
        self.arm(h, t, rest, (speed * 0.95, 0.9));
        let shape = *self.rest_shape(h);
        self.shape(h, t + 0.04, &shape, opening(speed).lag(0.03));
        self.at(t + 0.75, move |p| {
            p.hands[h].busy = false;
            p.hands[h].steady = false;
        });
    }

    /// Takes the short way back to rest from here on.
    pub(crate) fn unwind_to_rest(&mut self, h: usize, t: f64) {
        self.at(t, move |p| {
            let rest = *p.rest(h);
            p.hands[h].unwind(&rest);
        });
    }

    pub(crate) fn steady(&mut self, h: usize, t: f64) {
        self.at(t, move |p| p.hands[h].steady = true);
    }

    pub(crate) fn tremble(&mut self, h: usize, from: f64, to: f64, strength: f32) {
        self.at(from, move |p| p.hands[h].tremble = strength);
        self.at(to, move |p| p.hands[h].tremble = 0.0);
    }

    /// The hand touches the middle from here on, with its fingertips or with `whole` of it.
    pub(crate) fn meet(&mut self, h: usize, t: f64, whole: bool, sink: f32) {
        self.at(t, move |p| {
            let m = &mut p.hands[h].meeting;
            m.meets = true;
            m.whole = whole;
            m.sink = sink;
        });
    }

    pub(crate) fn part(&mut self, h: usize, t: f64) {
        self.at(t, move |p| p.hands[h].meeting.meets = false);
    }

    /// The hand gives way no more where it touches.
    pub(crate) fn unsink(&mut self, h: usize, t: f64) {
        self.at(t, move |p| p.hands[h].meeting.sink = 0.0);
    }

    /// The eye goes `yaw` degrees round the hands and `pitch` above them.
    pub(crate) fn look(&mut self, t: f64, yaw: f32, pitch: f32, pace: f32) {
        self.at(t, move |p| {
            p.stage.yaw.goal = yaw.to_radians();
            p.stage.pitch.goal = pitch.to_radians();
            p.stage.pace = pace;
        });
    }

    /// `deed` with 0 to 1 over `length` seconds.
    pub(crate) fn tween(
        &mut self,
        t: f64,
        length: f64,
        deed: impl Fn(&mut Self, f32) + Clone + Send + 'static,
    ) {
        let steps = (length * 90.0).round().max(1.0);
        for i in 0..=steps as usize {
            let part = i as f64 / steps;
            let deed = deed.clone();
            self.at(t + length * part, move |p| deed(p, part as f32));
        }
    }

    /// One hand acts and the other makes way: gives the hand that acts and the other one.
    pub(crate) fn solo(&mut self) -> (usize, usize) {
        self.solo_by(self.lead)
    }

    /// An act that is always done by the right hand.
    pub(crate) fn solo_right(&mut self) -> (usize, usize) {
        self.solo_by(RIGHT)
    }

    fn solo_by(&mut self, main: usize) -> (usize, usize) {
        let other = main ^ 1;
        self.actor = main;
        self.both_busy();
        self.arm(other, 0.0, arms::ASIDE_FOR_OTHER, (6.0, 0.95));
        self.shape(other, 0.08, &self.shapes.relaxed, closing(6.5).lag(0.03));
        (main, other)
    }

    pub(crate) fn both_busy(&mut self) {
        self.hands.iter_mut().for_each(|h| h.busy = true);
    }

    /// Both hands do the same, the right one a moment later.
    pub(crate) fn both(&mut self, act: impl Fn(&mut Self, usize, f64)) {
        act(self, LEFT, 0.0);
        act(self, RIGHT, 0.034);
    }

    /// Both hands do the same at once.
    pub(crate) fn together(&mut self, act: impl Fn(&mut Self, usize)) {
        act(self, LEFT);
        act(self, RIGHT);
    }

    /// Where the thumb and the index finger of `h` hold something in the picture.
    pub(crate) fn pinched(&self, h: usize) -> Vec3 {
        let hand = &self.hands[h];
        between(&hand.bones).sided(hand.mirror())
    }

    /// `arm` moved so that `point` of the posed hand is at `to` of the picture.
    pub(crate) fn moved(&self, h: usize, arm: Arm, point: Vec3, to: Vec3) -> Arm {
        let by = (to.sided(self.hands[h].mirror()) - point) * 1000.0;
        off(arm, [by.x, by.y, by.z])
    }

    /// `arm` moved so that the thumb and the index finger hold what is at `to`.
    pub(crate) fn aim(&self, h: usize, shape: &Shape, arm: Arm, to: Vec3) -> Arm {
        self.moved(h, arm, between(&self.bones(shape, &arm)), to)
    }

    /// `arm` moved so that the index finger presses what is at `to`.
    pub(crate) fn aim_finger(&self, h: usize, shape: &Shape, arm: Arm, to: Vec3) -> Arm {
        let finger = along(&self.bones(shape, &arm), 1, pressing(self.style));
        self.moved(h, arm, finger.at, to)
    }
}
