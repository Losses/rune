//! A black bow tie on a white collar. Its wings quiver when the hand moves.

use std::f32::consts::{PI, TAU};

use super::mesh::{Net, Tailor, outlined};
use super::seat::{Mount, Turning, collar};
use crate::finger::IndexFinger;
use crate::props::{Tone, pen};

/// How the wings are bent by what moves the finger along itself.
#[derive(Clone, Copy, Debug, Default)]
pub struct Wings {
    bent: f32,
    speed: f32,
}

impl Wings {
    /// `push` is how the finger is pushed towards its tip, in metres a second squared.
    pub fn step(&mut self, push: f32, dt: f32) {
        let dt = dt.min(0.03);
        let push = (push * 0.9).clamp(-40.0, 40.0);
        self.speed += (push * 2.2 - 420.0 * self.bent - 44.0 * self.speed) * dt;
        self.bent = (self.bent + self.speed * dt).clamp(-0.5, 0.5);
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Bow {
    pub turning: Turning,
    pub wings: Wings,
}

impl Bow {
    pub fn draw(&self, tailor: &mut Tailor, finger: &IndexFinger) {
        let k = finger.fit.size;
        let angle = self.turning.angle;
        collar(tailor, finger, angle, 0.0);
        let mut mount = Mount::new(finger, finger.fit.neck, angle);
        mount.high += 2.2 * k;
        for side in [1.0, -1.0] {
            self.wing(tailor, &mount, side, k);
        }
        let knot = Net::round(13, 22, |i, j| {
            let t = i as f32 / 6.0 - 1.0;
            let (sin, cos) = (j as f32 / 22.0 * TAU).sin_cos();
            let r = (1.0 - t.abs().powf(3.2) * 0.96).sqrt() * k;
            mount.point(t * 3.9 * k, cos * 3.0 * r, sin * 3.4 * r + 0.6 * k)
        });
        tailor.net(&knot, |_, _| Tone::Ink, &outlined(0.9));
        let shine = [-0.7, -0.3, 0.1, 0.5].map(|t| mount.point(t * 3.6 * k, 1.7 * k, 3.6 * k));
        tailor.line(&shine, pen(0.7).paper().tapers());
    }

    fn wing(&self, tailor: &mut Tailor, mount: &Mount, side: f32, k: f32) {
        let long = 15.5 * k;
        let bent = self.wings.bent * side * 0.9;
        let at = |out: f32, up: f32, above: f32| {
            let (sin, cos) = (bent * (out / long * 1.2).min(1.0)).sin_cos();
            mount.point(
                up * cos - out * sin * 0.9,
                side * (out * cos + up * sin * 0.5),
                above - out * out / long * 0.05,
            )
        };
        let net = Net::round(17, 26, |i, j| {
            let t = i as f32 / 16.0;
            let (sin, cos) = (j as f32 / 26.0 * TAU).sin_cos();
            let out = 1.6 * k + (long - 1.6 * k) * (t * 1.02).min(1.0);
            let notch = (t - 0.5).max(0.0) * 2.4 * k * cos.abs();
            let high = (2.7 + 4.6 * t.powf(0.8)) * k * if t > 0.94 { 0.985 } else { 1.0 };
            let thick = (1.6 + 1.6 * (PI * (t * 1.05).min(1.0)).sin()) * k;
            let thick = if i == 16 { thick * 0.35 } else { thick };
            at(out + notch, cos * high, sin * thick)
        });
        tailor.closed_net(&net, |_, _| Tone::Ink, 0.9);
        for (up, far) in [(-0.40, 0.60), (0.40, 0.52)] {
            let crease = [0.14, 0.28, 0.42, 0.56, 0.70].map(|t: f32| {
                at(
                    2.6 * k + long * t * far * 1.05,
                    up * (2.2 + 6.2 * t) * k,
                    (2.6 + (PI * t).sin()) * k,
                )
            });
            tailor.line(&crease, pen(0.75).paper().tapers());
        }
    }
}
