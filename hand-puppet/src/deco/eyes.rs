//! Two large eyes.

use std::f32::consts::{PI, TAU};

use super::gaze::Gaze;
use super::lids::{self, Eye, Lid};
use super::mesh::{Net, Tailor, outlined};
use super::mood::Drawn;
use super::perch::{HALF, Perch, Place, size};
use crate::finger::IndexFinger;
use crate::math::{Vec3, vec3};
use crate::props::Tone;

/// Eyes that are smaller are not drawn.
const LEAST: f32 = 0.24;

#[derive(Default)]
pub struct Eyes {
    pub gaze: Gaze,
    pub perch: Perch,
}

/// An eyeball: its middle and its half axes, in metres. The planes in its way flatten it.
struct Ball<'a> {
    middle: Vec3,
    place: &'a Place,
    half: Vec3,
    perch: &'a Perch,
    /// The first one is on the right.
    number: usize,
}

impl Ball<'_> {
    /// The point at `v` of a ball of the size 1.
    fn point(&self, v: Vec3) -> Vec3 {
        let mut p = self.middle + self.axes(v);
        for _ in 0..2 {
            for cut in &self.perch.cuts[self.number] {
                p = cut.keep(p);
            }
        }
        p
    }

    fn axes(&self, v: Vec3) -> Vec3 {
        let Place {
            right, up, front, ..
        } = self.place;
        *right * (v.x * self.half.x) + *up * (v.y * self.half.y) + *front * (v.z * self.half.z)
    }
}

impl Eyes {
    pub fn draw(&self, tailor: &mut Tailor, finger: &IndexFinger) {
        let Some(place) = &self.perch.place else {
            return;
        };
        let (gaze, k) = (&self.gaze, size(finger.fit.size));
        let [up, right] = gaze.trembles.map(|by| by * k * 0.001);
        for number in 0..2 {
            let grown = self.perch.sizes[number];
            if grown < LEAST {
                continue;
            }
            let half = vec3(
                HALF[0] * (0.5 + 0.5 * gaze.size),
                HALF[1] * gaze.size,
                HALF[2],
            );
            let ball = Ball {
                middle: place.eyes[number] + place.up * up + place.right * right,
                place,
                half: half * (k * grown * 0.001),
                perch: &self.perch,
                number,
            };
            self.draw_ball(tailor, &ball, k);
        }
    }

    fn draw_ball(&self, tailor: &mut Tailor, ball: &Ball, k: f32) {
        let gaze = &self.gaze;
        let net = Net::round(19, 34, |i, j| {
            let (wide, z) = (PI * (0.004 + 0.992 * i as f32 / 18.0)).sin_cos();
            let (sin, cos) = (j as f32 / 34.0 * TAU).sin_cos();
            ball.point(vec3(wide * cos, wide * sin, z))
        });
        tailor.net(&net, |_, _| Tone::Paper, &outlined(1.05));
        // The side of the ball that is seen is a circle in its own coordinates.
        let to_eye = tailor.easel.towards(ball.middle);
        let Place {
            right, up, front, ..
        } = *ball.place;
        let seen = vec3(
            to_eye.dot(right) / ball.half.x,
            to_eye.dot(up) / ball.half.y,
            to_eye.dot(front) / ball.half.z,
        )
        .unit();
        let high = if seen.y.abs() > 0.98 {
            vec3(0.0, 0.0, 1.0)
        } else {
            vec3(0.0, 1.0, 0.0)
        };
        let high = (high - seen * seen.dot(high)).unit();
        let across = high.cross(seen);
        let on = |a: f32, b: f32, lift: f32| {
            let deep = (1.0 - a * a - b * b).max(0.0).sqrt();
            ball.point(seen * deep + across * a + high * b) + to_eye * (lift * k * 0.001)
        };
        let (rightward, upward) = (ball.axes(across).unit(), ball.axes(high).unit());
        let inward = if ball.number == 0 { -right } else { right };
        let nose = if inward.dot(rightward) < 0.0 {
            -1.0
        } else {
            1.0
        };
        let sideways = vec3(0.0, 1.0, 0.0).cross(to_eye).unit();
        let [aside, above] = gaze.glance;
        let look = gaze.look + gaze.lag + sideways * aside + vec3(0.0, above, 0.0);
        let winks = gaze.drawn == Drawn::Wink;
        let eye = Eye {
            drawn: match (winks, ball.number) {
                (true, 0) => Drawn::Joy,
                (true, _) => Drawn::Open,
                (false, _) => gaze.drawn,
            },
            nose,
            width: 1.0,
            pupil: if gaze.drawn == Drawn::Heart {
                gaze.heart
            } else {
                0.40 * gaze.pupil
            },
            aspect: 0.72,
            open: gaze.open[ball.number],
            lower: gaze.lower,
            slant: gaze.slant,
            shut: gaze.shut,
            look: [
                nose * 0.17 + 0.60 * look.dot(rightward),
                (0.52 * look.dot(upward)).max(-0.40),
            ],
            lit: true,
            shines: gaze.shines,
            lid: Lid::Line,
        };
        lids::draw(tailor, &eye, &on);
    }
}
