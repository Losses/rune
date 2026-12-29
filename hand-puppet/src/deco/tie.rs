//! A red tie with white stripes on a white collar.

use std::f32::consts::TAU;

use super::mesh::{Net, Tailor, bent, outlined};
use super::ribbon::{Hem, Ribbon, Weave};
use super::seat::{Mount, Turning, collar};
use crate::finger::IndexFinger;
use crate::math::smoothstep;
use crate::props::{Dye, Tone, pen};

const RED: Tone = Tone::Dyed(Dye::Red);

pub struct Tie {
    pub turning: Turning,
    pub strip: Ribbon,
}

/// Half the width of the strip at every place along it: it ends in a point.
fn half(s: f32) -> f32 {
    if s < 0.80 {
        0.44 + 0.56 * smoothstep(0.0, 0.80, s)
    } else {
        (1.0 - ((s - 0.80) / 0.20).powf(1.15)).max(0.02)
    }
}

pub fn weave(k: f32) -> Weave {
    Weave {
        nodes: 13,
        step: 0.0039 * k,
        half: 0.0060 * k,
        thick: 0.0014 * k,
        weight: 9.8,
        drag: 20.0,
        air: 10.0,
        sticky: 160.0,
        stiff: 0.05,
        wake: 0.6,
        keeps: 0.0,
    }
}

/// Where the strip comes out of the knot.
pub fn hem(finger: &IndexFinger, angle: f32) -> Hem {
    let k = finger.fit.size;
    let mount = Mount::new(finger, finger.fit.neck, angle);
    Hem {
        edge: [-1.0, 0.0, 1.0].map(|x| mount.point(-3.0 * k, x * 5.6 * 0.55 * k, 2.6 * k)),
        down: -mount.section.ahead,
        front: mount.section.back,
    }
}

impl Tie {
    pub fn draw(&self, tailor: &mut Tailor, finger: &IndexFinger) {
        let k = finger.fit.size;
        let angle = self.turning.angle;
        collar(tailor, finger, angle, 1.0);
        let mut mount = Mount::new(finger, finger.fit.neck, angle);
        mount.high += 2.2 * k;
        let knot = Net::round(9, 14, |i, j| {
            let t = i as f32 / 8.0;
            let end = i == 0 || i == 8;
            let wide = (4.3 - 1.7 * t) * k * if end { 0.62 } else { 1.0 };
            let thick = 2.3 * k * if end { 0.5 } else { 1.0 };
            let (sin, cos) = (j as f32 / 14.0 * TAU).sin_cos();
            mount.point(
                (3.6 - 7.6 * t) * k,
                bent(cos, 0.6) * wide,
                sin * thick + 0.4 * k,
            )
        });
        tailor.closed_net(&knot, |_, _| RED, 1.0);
        if !self.strip.is_shown() {
            return;
        }
        let thick = 0.75 * k;
        let slab = self
            .strip
            .slab(26, thick, half, |along, _| along, |_, _| 0.0);
        tailor.net(&slab, |_, _| RED, &outlined(1.0));
        for i in 0..6 {
            let from = 0.07 + i as f32 * 0.135;
            for side in [1.0, -1.0] {
                let stripe = [-0.80, -0.4, 0.0, 0.4, 0.80].map(|x: f32| {
                    let s = from + (x + 1.0) * 0.052;
                    let spot = self.strip.spot(s, x * half(s));
                    spot.at + spot.front * (side * (thick + 0.35) * 0.001)
                });
                let way = self.strip.spot(from + 0.05, 0.0).front * side;
                tailor.line_on(&stripe, way, pen(1.1).paper());
            }
        }
    }
}
