//! The round end of an index finger that points straight at the eye. Its outline alone looks like a
//! finger that has been cut off.

use std::f32::consts::TAU;

use super::easel::{Easel, pen};
use crate::hand::{Hand, INDEX};
use crate::math::Vec3;
use crate::rig::hose;
use crate::rig::jointed::last_bend;
use crate::style::Style;

const POINTS: usize = 28;

/// The round end of a finger. All lengths are metres.
struct End {
    /// The bone it was measured from and how far from it.
    bone: usize,
    along: f32,
    /// How far the finger reaches round its axis, from the side of the bone towards its back.
    around: [f32; POINTS],
}

const DRESS: End = End {
    bone: last_bend(INDEX),
    along: -0.010589,
    around: [
        0.006576, 0.006656, 0.006587, 0.006354, 0.006010, 0.005789, 0.005671, 0.005556, 0.005539,
        0.005567, 0.005741, 0.006135, 0.006372, 0.006591, 0.006861, 0.006865, 0.006785, 0.006615,
        0.006454, 0.006343, 0.006294, 0.006203, 0.006097, 0.006026, 0.006031, 0.006129, 0.006234,
        0.006357,
    ],
};

const TOON: End = End {
    bone: hose::section(INDEX, 7),
    along: 0.009714,
    around: [
        0.014066, 0.014071, 0.014050, 0.014136, 0.014218, 0.014216, 0.014268, 0.014281, 0.014268,
        0.014216, 0.014218, 0.014136, 0.014050, 0.014071, 0.014066, 0.014124, 0.014131, 0.014252,
        0.014357, 0.014401, 0.014474, 0.014463, 0.014474, 0.014401, 0.014357, 0.014252, 0.014131,
        0.014124,
    ],
};

impl End {
    const fn of(style: Style) -> &'static Self {
        match style {
            Style::Dress => &DRESS,
            Style::Toon => &TOON,
        }
    }
}

#[derive(Debug, Default)]
pub struct Fingertip {
    shown: [bool; 2],
}

impl Fingertip {
    /// The index finger of `hand` points at the eye from now on.
    pub fn show(&mut self, hand: usize) {
        self.shown[hand] = true;
    }

    pub fn hide(&mut self) {
        self.shown = [false; 2];
    }

    /// `covered` says of each hand whether something is on the end of its finger.
    pub(super) fn draw(&self, easel: &mut Easel, hands: &[Hand; 2], covered: [bool; 2]) {
        for h in 0..2 {
            if self.shown[h] && !covered[h] {
                draw_end(easel, &hands[h]);
            }
        }
    }
}

fn draw_end(easel: &mut Easel, hand: &Hand) {
    let side = hand.mirror();
    let end = End::of(hand.bones.style);
    let bone = &hand.bones[end.bone];
    let [across, up, along, at] = [bone.x, bone.y, bone.z, bone.at].map(|v| v.sided(side));
    let middle = at + along * end.along;
    let front = easel.towards(middle);
    // Only a finger that points at the eye has a round end to see.
    let straight = ((-along.dot(front) - 0.925) / 0.03).clamp(0.0, 1.0);
    if straight <= 0.0 {
        return;
    }
    // The point at an angle and how much it faces the eye.
    let n = POINTS as i32;
    let on = |i: i32| -> (Vec3, f32) {
        let k = i.rem_euclid(n) as usize;
        let (sin, cos) = (k as f32 / POINTS as f32 * TAU).sin_cos();
        let out = across * cos + up * sin;
        (middle + out * end.around[k], out.dot(front))
    };
    let top = (1..n).fold(0, |best, i| if on(i).1 > on(best).1 { i } else { best });
    let mut line: Vec<Vec3> = Vec::new();
    for i in -n / 4 - 1..=n / 4 + 1 {
        let ((a, fa), (b, fb)) = (on(top + i), on(top + i + 1));
        if fa > 0.0 {
            line.push(a);
        } else if fb > 0.0 && line.is_empty() {
            line.push(a.lerp(b, -fa / (fb - fa)));
        }
        if fa > 0.0 && fb <= 0.0 {
            line.push(a.lerp(b, fa / (fa - fb)));
            break;
        }
    }
    if line.len() > 4 {
        let line: Vec<Vec3> = line.into_iter().map(|p| p + front * 0.0012).collect();
        easel.line(&line, pen(0.45 + 0.5 * straight));
    }
}
