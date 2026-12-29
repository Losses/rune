//! Where on the finger something sits, and which way it faces.

use std::f32::consts::{PI, TAU};

use super::mesh::Net;
use super::mesh::{Tailor, outlined};
use super::surroundings::{Own, Surroundings};
use crate::finger::{IndexFinger, Section};
use crate::math::{Vec3, smoothstep};
use crate::props::Tone;

/// The same angle between -PI and PI.
pub fn wrap(angle: f32) -> f32 {
    angle - TAU * (angle / TAU).round()
}

/// A place on the cloth of the finger, turned about it.
#[derive(Clone, Copy, Debug)]
pub struct Mount {
    pub section: Section,
    /// How far the cloth is from the middle of the finger there, in millimetres.
    pub high: f32,
}

impl Mount {
    /// `angle` goes from the back of the finger to the thumb.
    pub fn new(finger: &IndexFinger, d: f32, angle: f32) -> Self {
        Self {
            section: finger.section(d).turned(angle),
            high: finger.fit.thickness(d, angle),
        }
    }

    /// The point so many millimetres towards the tip, aside and above the cloth.
    pub fn point(&self, ahead: f32, aside: f32, above: f32) -> Vec3 {
        self.section.point(ahead, self.high + above, aside)
    }
}

/// How something loose goes round the finger.
#[derive(Clone, Copy, Debug)]
pub struct Loose {
    /// How strongly it is pulled, how much that is slowed and how far off it may be.
    pub pull: f32,
    pub slows: f32,
    pub slack: f32,
}

/// The way that something faces which is loose on the finger.
#[derive(Clone, Copy, Debug)]
pub struct Turning {
    pub angle: f32,
    speed: f32,
}

impl Turning {
    pub const fn new(angle: f32) -> Self {
        Self { angle, speed: 0.0 }
    }

    pub fn step(&mut self, to: f32, loose: &Loose, dt: f32) {
        let dt = dt.min(0.03);
        let off = wrap(to - self.angle);
        let pull = (off.abs() - loose.slack).max(0.0).copysign(off);
        self.speed += (loose.pull * pull - loose.slows * self.speed) * dt;
        self.angle = wrap(self.angle + self.speed * dt);
    }
}

pub const NECK: Loose = Loose {
    pull: 90.0,
    slows: 17.0,
    slack: 0.16,
};

/// The angle at which something tied round the finger faces the eye and has room. `now` is where
/// it is.
pub fn faces_eye(
    finger: &IndexFinger,
    around: &Surroundings,
    hand: usize,
    now: Option<f32>,
) -> f32 {
    let k = finger.fit.size;
    let d = finger.fit.neck;
    let section = finger.section(d);
    let front = section.aside.z.atan2(section.back.z);
    let faces = section.back.z.hypot(section.aside.z);
    if faces <= 0.12 {
        return now.unwrap_or(front);
    }
    let worth = |i: i32| {
        let off = i as f32 * 0.3;
        let angle = front + off;
        let far = finger.fit.thickness(d, angle) + 5.0 * k;
        let (sin, cos) = angle.sin_cos();
        let near = around.above(
            section.point(-2.0 * k, cos * far, sin * far),
            hand,
            Own::All,
        );
        let stays = now.map_or(0.0, |now| 0.10 * (1.0 - (angle - now).cos()));
        let free = 0.9 * smoothstep(-0.002, 0.004 * k, near);
        (off.cos() * faces + free - stays, angle)
    };
    (-6..=6)
        .map(worth)
        .fold((-9.0, front), |best, w| if w.0 > best.0 { w } else { best })
        .1
}

/// The collar of a shirt: a white band with two points where the tie is. `points` of 0 leaves
/// them out.
pub fn collar(tailor: &mut Tailor, finger: &IndexFinger, angle: f32, points: f32) {
    const AROUND: usize = 40;
    let k = finger.fit.size;
    let d = finger.fit.neck;
    let section = finger.section(d);
    let lowest = |a: f32| {
        let q = ((a - angle + 3.0 * PI).rem_euclid(TAU) - PI).abs();
        let point = 3.4 * k * (-((q - 0.42) / 0.26).powi(2)).exp();
        let gap = 1.2 * k * (-q * q / 0.02).exp();
        -3.2 * k - points * (point - gap)
    };
    let net = Net::round(3, AROUND, |i, j| {
        let t = i as f32 / 2.0;
        let a = j as f32 / AROUND as f32 * TAU;
        let ahead = 3.0 * k + (lowest(a) - 3.0 * k) * t;
        finger.round(&section, d, a, 0.7 + 1.1 * t * k, ahead)
    });
    tailor.net(&net, |_, _| Tone::Paper, &outlined(0.8).rows(&[0, 2]));
}
