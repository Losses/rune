//! A magic wand in the fist, and the stars that jump out of it.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use super::easel::{Easel, Tone, pen, round, trace};
use super::grow;
use super::sizes::WandSize;
use crate::hand::{Hand, INDEX};
use crate::math::{Vec3, vec3};
use crate::raster::Body;
use crate::touch::{last_finger, ring};

#[derive(Clone, Copy, Debug)]
struct Star {
    at: Vec3,
    speed: Vec3,
    /// Under 0 it has not jumped yet.
    age: f32,
    life: f32,
    size: f32,
    turn: f32,
}

#[derive(Debug)]
pub struct Wand {
    size: &'static WandSize,
    pub shown: bool,
    hand: usize,
    grown: f32,
    bottom: Vec3,
    top: Vec3,
    stars: Vec<Star>,
}

impl Wand {
    pub(super) fn new(size: &'static WandSize) -> Self {
        Self {
            size,
            shown: false,
            hand: 0,
            grown: 0.0,
            bottom: Vec3::ZERO,
            top: Vec3::ZERO,
            stars: Vec::new(),
        }
    }

    pub fn take(&mut self, hand: usize) {
        self.hand = hand;
        self.shown = true;
    }

    /// `count` stars jump out of the end of the wand.
    pub fn throw_stars(&mut self, count: usize) {
        let way = (self.top - self.bottom).unit();
        for i in 0..count {
            let a = ((i as f32 + 0.5) / count as f32 - 0.5) * PI * 1.45;
            let (sin, cos) = a.sin_cos();
            let out = vec3(way.x * cos - way.y * sin, way.x * sin + way.y * cos, 0.0);
            let vary = |k: usize| ((i * k) % 3) as f32;
            self.stars.push(Star {
                at: self.top + out * 0.010,
                speed: out * (0.19 + 0.10 * vary(7)),
                age: -(i as f32) * 0.012,
                life: 0.52 + 0.1 * vary(5),
                size: 0.0088 + 0.0036 * ((i * 4 + 1) % 3) as f32,
                turn: if i % 2 == 1 { 0.7 } else { -0.7 },
            });
        }
    }

    pub(super) fn step(&mut self, hands: &[Hand; 2], dt: f32) {
        grow(&mut self.grown, self.shown, dt, 20.0, 26.0);
        for s in &mut self.stars {
            s.age += dt;
            if s.age > 0.0 {
                s.at += s.speed * dt;
                s.speed = s.speed * (-dt * 4.6).exp();
                s.speed.y -= dt * 0.05;
            }
        }
        self.stars.retain(|s| s.age < s.life);
        if self.grown < 0.01 {
            return;
        }
        let hand = &hands[self.hand];
        let (first, last) = (
            ring(&hand.bones, INDEX),
            ring(&hand.bones, last_finger(hand.bones.style)),
        );
        let way = (first - last).unit();
        let middle = first.lerp(last, 0.5);
        let side = hand.mirror();
        self.bottom = (middle - way * (self.size.below * self.grown)).sided(side);
        self.top = (middle + way * (self.size.above * self.grown)).sided(side);
    }

    pub(super) fn draw(&self, easel: &mut Easel) {
        for s in self.stars.iter().filter(|s| s.age > 0.0) {
            let outline = s.outline(easel);
            easel.body = Body::Leaf;
            easel.fan(s.at, &outline, Tone::Paper);
            easel.outline(&outline, pen(0.8));
        }
        if self.grown >= 0.02 {
            self.draw_rod(easel);
        }
    }

    fn draw_rod(&self, easel: &mut Easel) {
        let (length, way) = (
            (self.top - self.bottom).len(),
            (self.top - self.bottom).unit(),
        );
        let front = easel.towards(self.top);
        let side = way.cross(front).unit();
        let near = side.cross(way);
        let (bottom, radius) = (self.bottom, self.size.radius);
        // `along` the rod and `a` round it from the side that faces the eye.
        let at = |along: f32, a: f32| {
            let (sin, cos) = a.sin_cos();
            bottom + way * along + side * (sin * radius) + near * (cos * radius)
        };
        let cap = (self.size.cap * self.grown).min(length * 0.3);
        for end in [0.0, length] {
            easel.body = Body::Wand;
            easel.fan(bottom + way * end, &round(14, |a| at(end, a)), Tone::Paper);
        }
        let parts = [
            (0.0, cap, Tone::Paper),
            (cap, length - cap, Tone::Ink),
            (length - cap, length, Tone::Paper),
        ];
        let around = [-FRAC_PI_2, -0.9, -0.3, 0.3, 0.9, FRAC_PI_2];
        for (from, to, tone) in parts {
            for a in around.windows(2) {
                let corners = [at(from, a[0]), at(from, a[1]), at(to, a[1]), at(to, a[0])];
                easel.quad(corners, tone);
            }
        }
        let arc = |along: f32, from: f32, to: f32| trace(7, |t| at(along, from + (to - from) * t));
        // The end that points at the eye shows its whole round, the other one only an arc.
        let q = FRAC_PI_2;
        let (top, low) = if way.dot(front) > 0.0 {
            (arc(length, -q, -3.0 * q), arc(0.0, q, -q))
        } else {
            (arc(length, -q, q), arc(0.0, q, 3.0 * q))
        };
        let mut outline = top;
        outline.extend([0.75, 0.5, 0.25].map(|t| at(length * t, q)));
        outline.extend(low);
        outline.extend([0.25, 0.5, 0.75].map(|t| at(length * t, -q)));
        easel.outline(&outline, pen(0.95));
        let end = if way.dot(front) > 0.0 { length } else { 0.0 };
        easel.line(&arc(end, -1.45, 1.45), pen(0.6));
        for along in [cap, length - cap] {
            easel.line(&arc(along, -1.45, 1.45), pen(0.8));
        }
        let shine =
            [0.04, 0.2, 0.5, 0.8, 0.96].map(|t| at(cap * 1.25 + (length - cap * 2.5) * t, -0.5));
        easel.line(&shine, pen(0.42).grey().tapers());
    }
}

impl Star {
    /// Four long points with hollow sides.
    fn outline(&self, easel: &Easel) -> Vec<Vec3> {
        const PER_SIDE: usize = 4;
        let part = (self.age / self.life).clamp(0.0, 1.0);
        let size = self.size * (PI * part.powf(0.55)).sin();
        let (across, up) = easel.facing(self.at);
        let corner = |i: usize| {
            let far = if i.is_multiple_of(2) { 1.3 } else { 0.42 };
            let (sin, cos) = (i as f32 / 8.0 * TAU + self.turn * part).sin_cos();
            [cos * size * far, sin * size * far]
        };
        (0..8)
            .flat_map(|i| {
                let (a, b) = (corner(i), corner(i + 1));
                (0..PER_SIDE).map(move |j| {
                    let t = j as f32 / PER_SIDE as f32;
                    let hollow = 1.0 - 0.55 * t * (1.0 - t);
                    [0, 1].map(|k| (a[k] + (b[k] - a[k]) * t) * hollow)
                })
            })
            .map(|[x, y]| self.at + across * x + up * y)
            .collect()
    }
}
