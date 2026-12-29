//! The lids, pupils and other shapes of an eye, drawn on whatever the eye is part of.

use std::f32::consts::{PI, TAU};

use super::mesh::{Net, Tailor};
use super::mood::Drawn;
use crate::math::{Vec3, lerp};
use crate::props::{Dye, Tone, pen, spline};

/// Whether the lids are drawn as faces that cover the eye, or only as lines.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lid {
    Line,
    Cover(Tone),
}

/// An eye as it is now.
#[derive(Clone, Copy, Debug)]
pub struct Eye {
    pub drawn: Drawn,
    /// 1 when the nose is to the right, and else -1.
    pub nose: f32,
    /// How wide the lines are.
    pub width: f32,
    /// The size of the pupil, and how high a round thing looks on this eye.
    pub pupil: f32,
    pub aspect: f32,
    pub open: f32,
    pub lower: f32,
    pub slant: f32,
    /// How far a blink has gone.
    pub shut: f32,
    /// Where it looks: to the right and up, from -1 to 1.
    pub look: [f32; 2],
    /// The pupil has one bright spot, or a larger one and a small one.
    pub lit: bool,
    pub shines: bool,
    pub lid: Lid,
}

/// Draws an eye. `on` gives the point of the eye at two numbers from -1 to 1, right and up, and so
/// high above it.
pub fn draw(tailor: &mut Tailor, eye: &Eye, on: &impl Fn(f32, f32, f32) -> Vec3) {
    const ABOVE: f32 = 0.8;
    let w = eye.width;
    let arch = |from: f32, by: f32| -> Vec<Vec3> {
        const WIDE: f32 = 0.66;
        (0..13)
            .map(|i| {
                let q = i as f32 / 6.0 - 1.0;
                on(q * WIDE, from + by * (1.0 - q * q), ABOVE)
            })
            .collect()
    };
    match eye.drawn {
        Drawn::Joy => tailor.line(&arch(-0.24, 0.52), pen(1.25 * w).tapers()),
        Drawn::Rest => tailor.line(&arch(0.06, -0.38), pen(1.2 * w).tapers()),
        Drawn::Tight => {
            let corners = [
                [-0.56, 0.42],
                [-0.05, 0.20],
                [0.42, 0.0],
                [-0.05, -0.20],
                [-0.56, -0.42],
            ];
            let line: Vec<Vec3> = spline(&corners, 3)
                .into_iter()
                .map(|[a, b]| on(a * eye.nose, b, ABOVE))
                .collect();
            tailor.line(&line, pen(1.25 * w));
        }
        Drawn::Heart => draw_heart(tailor, eye, on),
        Drawn::Open | Drawn::Wink => Open::new(eye).draw(tailor, on),
    }
}

fn draw_heart(tailor: &mut Tailor, eye: &Eye, on: &impl Fn(f32, f32, f32) -> Vec3) {
    const POINTS: usize = 26;
    const ABOVE: f32 = 0.5;
    let [x, y] = eye.look.map(|v| v * 0.5);
    let rim: Vec<Vec3> = (0..POINTS)
        .map(|i| {
            let t = i as f32 / POINTS as f32 * TAU;
            let a = 16.0 * t.sin().powi(3) / 17.0;
            let waves = 13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos();
            let b = (waves - (4.0 * t).cos() + 2.5) / 17.0;
            on(x + a * eye.pupil, y + b * eye.pupil * eye.aspect, ABOVE)
        })
        .collect();
    tailor.disc(on(x, y, ABOVE), &rim, Tone::Dyed(Dye::Red));
    let mut line = rim;
    line.extend_from_within(..2);
    tailor.line(&line, pen(0.7 * eye.width));
}

/// The parts of an open eye. The upper lid comes down over it and the lower one up.
struct Open<'a> {
    eye: &'a Eye,
    upper: f32,
    lower: f32,
    /// The half axes of the pupil for a size of 1.
    round: [f32; 2],
    look: [f32; 2],
}

impl<'a> Open<'a> {
    fn new(eye: &'a Eye) -> Self {
        const FARTHEST: f32 = 0.62;
        let far = eye.look[0].hypot(eye.look[1]).max(1e-9);
        let look = eye.look.map(|v| v * (FARTHEST / far).min(1.0));
        let round = look.map(|v| (1.0 - v * v).max(0.2).sqrt());
        Self {
            eye,
            upper: lerp(2.15 * eye.open - 1.0, -0.24, eye.shut),
            lower: lerp(-1.12 + 1.12 * eye.lower, -0.34, eye.shut),
            round: [0.96 * round[0], round[1]],
            look,
        }
    }

    fn top(&self, a: f32) -> f32 {
        let slant = self.eye.slant * 0.95 * a * self.eye.nose * (1.0 - self.eye.shut);
        self.upper - slant + 0.10 * (1.0 - a * a)
    }

    fn low(&self, a: f32) -> f32 {
        self.lower + (0.10 + 0.34 * self.eye.lower) * (1.0 - a * a)
    }

    /// A round spot, cut off at the lids. What a lid covers is not drawn at all, so that it cannot
    /// come through.
    fn spot(
        &self,
        tailor: &mut Tailor,
        on: &impl Fn(f32, f32, f32) -> Vec3,
        [x, y]: [f32; 2],
        size: f32,
        above: f32,
        tone: Tone,
    ) {
        const STEPS: usize = 22;
        let net = Net::sheet(STEPS + 1, 5, |i, j| {
            let (sin, cos) = (i as f32 / STEPS as f32 * PI).sin_cos();
            let a = x - cos * size * self.round[0] * 0.9995;
            let half = (sin * size * self.round[1]).max(0.0);
            let high = (y + half).min(self.top(a));
            let low = (y - half).max(self.low(a));
            let b = if high > low {
                lerp(low, high, j as f32 / 4.0)
            } else {
                ((high + low) / 2.0).clamp(y - half, y + half)
            };
            on(a, b, above)
        });
        tailor.fill(&net, |_, _| tone);
    }

    fn draw(&self, tailor: &mut Tailor, on: &impl Fn(f32, f32, f32) -> Vec3) {
        const SEEN: f32 = 0.02;
        let eye = self.eye;
        let [x, y] = self.look;
        let size = eye.pupil;
        let open = |a: f32| self.top(a) > self.low(a) + SEEN;
        if open(x) || open(x - size * 0.7) || open(x + size * 0.7) {
            self.spot(tailor, on, [x, y], size, 0.22, Tone::Ink);
        }
        self.draw_edge(tailor, on);
        if eye.lit {
            let a = x - size * 0.34;
            let b = (y + size * 0.40).min(self.top(a) - size * 0.36);
            let spot = size * if eye.shines { 0.34 } else { 0.28 };
            self.spot(tailor, on, [a, b], spot, 0.40, Tone::Paper);
            if eye.shines {
                let at = [x + size * 0.34, y - size * 0.38];
                self.spot(tailor, on, at, size * 0.18, 0.40, Tone::Paper);
            }
        }
        if self.upper + eye.slant.abs() < 1.3 {
            self.lid(tailor, on, |a| self.top(a).max(self.low(a)), 1.0);
        }
        if self.lower > -1.08 {
            self.lid(tailor, on, |a| self.low(a).min(self.top(a)), -1.0);
        }
    }

    /// The edge of the pupil, as far as the lids leave it free.
    fn draw_edge(&self, tailor: &mut Tailor, on: &impl Fn(f32, f32, f32) -> Vec3) {
        const STEPS: usize = 48;
        const SEEN: f32 = 0.02;
        let edge = pen(0.4 * self.eye.width);
        let mut run = Vec::new();
        for i in 0..=STEPS {
            let (sin, cos) = (i as f32 / STEPS as f32 * TAU).sin_cos();
            let a = self.look[0] + cos * self.eye.pupil * self.round[0];
            let b = self.look[1] + sin * self.eye.pupil * self.round[1];
            let free = b < self.top(a) - SEEN && b > self.low(a) + SEEN;
            if free {
                run.push(on(a, b, 0.25));
            }
            if !free || i == STEPS {
                if run.len() > 2 {
                    tailor.line(&run, edge);
                }
                run.clear();
            }
        }
    }

    /// A lid whose edge is `edge`. `side` is 1 for the upper one and -1 for the lower.
    fn lid(
        &self,
        tailor: &mut Tailor,
        on: &impl Fn(f32, f32, f32) -> Vec3,
        edge: impl Fn(f32) -> f32,
        side: f32,
    ) {
        const STEPS: usize = 28;
        let rim = |a: f32| (1.0 - a * a).max(0.0).sqrt();
        let inside = |a: f32| edge(a).abs() < rim(a);
        let at = |i: usize| -(i as f32 / STEPS as f32 * PI).cos();
        let held = |a: f32| edge(a).clamp(-rim(a), rim(a));
        if let Lid::Cover(tone) = self.eye.lid {
            let net = Net::sheet(STEPS + 1, 5, |i, j| {
                let a = at(i);
                on(a, lerp(held(a), side * rim(a), j as f32 / 4.0), 0.55)
            });
            tailor.fill(&net, |_, _| tone);
        }
        let mut line = Vec::new();
        let mut was = false;
        for i in 0..=STEPS {
            let a = at(i);
            let is = inside(a);
            if is != was && i > 0 {
                // Where the edge of the lid meets the edge of the eye.
                let (mut x, mut y) = (at(i - 1), a);
                for _ in 0..12 {
                    let z = (x + y) / 2.0;
                    if inside(z) == was {
                        x = z;
                    } else {
                        y = z;
                    }
                }
                let z = (x + y) / 2.0;
                line.push(on(z, held(z), 0.5));
            }
            if is {
                line.push(on(a, held(a), 0.5));
            }
            was = is;
        }
        if line.len() > 2 {
            let width = if side > 0.0 { 1.05 } else { 0.75 };
            tailor.line(&line, pen(width * self.eye.width));
        }
    }
}
