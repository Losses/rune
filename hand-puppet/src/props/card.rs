//! A playing card between two fingers: the ace of spades.

use std::f32::consts::FRAC_PI_2;

use super::easel::{Easel, Tone, pen};
use super::grow;
use super::sizes::CardSize;
use crate::hand::{Hand, INDEX, MIDDLE};
use crate::math::Vec3;
use crate::raster::Body;
use crate::touch::core;

/// The spades in the corners: where they are and which way up.
const CORNERS: [([f32; 2], f32); 2] = [([-0.37, 0.38], 1.0), ([0.37, -0.38], -1.0)];

#[derive(Clone, Copy, Debug)]
struct Flight {
    age: f32,
    speed: Vec3,
    spin: f32,
}

#[derive(Debug)]
pub struct Card {
    size: &'static CardSize,
    pub shown: bool,
    hand: usize,
    grown: f32,
    at: Vec3,
    up: Vec3,
    across: Vec3,
    flight: Option<Flight>,
}

impl Card {
    pub(super) fn new(size: &'static CardSize) -> Self {
        Self {
            size,
            shown: false,
            hand: 0,
            grown: 0.0,
            at: Vec3::ZERO,
            up: Vec3::ZERO,
            across: Vec3::ZERO,
            flight: None,
        }
    }

    pub fn take(&mut self, hand: usize) {
        self.hand = hand;
        self.shown = true;
        self.flight = None;
    }

    /// The card flies off with `speed`, metres a second, and `spin`, radians a second.
    pub fn toss(&mut self, speed: Vec3, spin: f32) {
        self.flight = Some(Flight {
            age: 0.0,
            speed,
            spin,
        });
    }

    pub(super) fn step(&mut self, hands: &[Hand; 2], dt: f32) {
        grow(&mut self.grown, self.shown, dt, 30.0, 34.0);
        if self.grown < 0.01 {
            self.flight = None;
            return;
        }
        if let Some(f) = &mut self.flight {
            let (sin, cos) = (f.spin * dt).sin_cos();
            f.age += dt;
            self.at += f.speed * dt;
            f.speed.y -= dt * 0.35;
            let (up, across) = (self.up, self.across);
            self.up = up * cos + across * sin;
            self.across = across * cos - up * sin;
            if f.age > 0.7 {
                self.shown = false;
            }
            return;
        }
        let hand = &hands[self.hand];
        let side = hand.mirror();
        let ((a, u), (b, v)) = (core(&hand.bones, INDEX), core(&hand.bones, MIDDLE));
        let up = (u + v).unit();
        let through = b - a;
        let through = (through - up * through.dot(up)).unit();
        self.at = a.lerp(b, 0.5).sided(side);
        self.up = up.sided(side);
        self.across = through.cross(up).sided(side);
    }

    /// A point of the card: from -0.5 to 0.5 across it and up it.
    fn place(&self, [x, y]: [f32; 2]) -> Vec3 {
        let (k, size) = (self.grown, self.size);
        self.at
            + self.across * ((x + size.aside) * size.width * k)
            + self.up * ((y * size.height + size.height / 2.0 - size.grip) * k)
    }

    /// The edge of the card, or a line `inset` from it.
    fn edge(&self, inset: f32, radius: f32) -> Vec<[f32; 2]> {
        let CardSize { width, height, .. } = *self.size;
        let half = [0.5 - inset / width, 0.5 - inset / height];
        let round = [radius / width, radius / height];
        [[1.0, 1.0], [-1.0, 1.0], [-1.0, -1.0], [1.0, -1.0]]
            .into_iter()
            .enumerate()
            .flat_map(|(q, s)| {
                (0..9).map(move |i| {
                    let (sin, cos) = ((q as f32 + i as f32 / 8.0) * FRAC_PI_2).sin_cos();
                    [
                        s[0] * (half[0] - round[0]) + cos * round[0],
                        s[1] * (half[1] - round[1]) + sin * round[1],
                    ]
                })
            })
            .collect()
    }

    pub(super) fn draw(&self, easel: &mut Easel) {
        if self.grown <= 0.03 {
            return;
        }
        let on = |easel: &Easel, points: &[[f32; 2]], by: f32| -> Vec<Vec3> {
            points
                .iter()
                .map(|&p| easel.raised(self.place(p), by))
                .collect()
        };
        let edge = self.edge(0.0, 0.0055);
        let middle = self.place([0.0, 0.0]);
        let sheet: Vec<Vec3> = edge.iter().map(|&p| self.place(p)).collect();
        easel.body = Body::Card;
        easel.fan(middle, &sheet, Tone::Paper);
        let outline = on(easel, &edge, 0.0006);
        easel.outline(&outline, pen(0.95));
        if self.across.cross(self.up).dot(easel.towards(self.at)) < 0.0 {
            self.draw_spade(easel, [0.0, 0.09], 0.0150, 0.62);
            for (at, way) in CORNERS {
                self.draw_spade(easel, at, 0.0046 * way, 0.42);
            }
            return;
        }
        let field = self.edge(0.0048, 0.0030);
        let filled = on(easel, &field, 0.0004);
        easel.fan(easel.raised(middle, 0.0004), &filled, Tone::Ink);
        let line = on(easel, &field, 0.0006);
        easel.outline(&line, pen(0.35));
        for (from, to) in lattice() {
            let at = |t: f32| [0, 1].map(|k| from[k] + (to[k] - from[k]) * t);
            let line = on(easel, &[0.0, 0.25, 0.5, 0.75, 1.0].map(at), 0.0006);
            easel.line(&line, pen(0.34).paper());
        }
    }

    /// A spade in the middle of `at`. With a `size` under 0 it stands on its head.
    fn draw_spade(&self, easel: &mut Easel, at: [f32; 2], size: f32, line: f32) {
        let CardSize { width, height, .. } = *self.size;
        let place =
            |[x, y]: [f32; 2]| self.place([at[0] + x * size / width, at[1] + y * size / height]);
        let (leaf, stalk) = spade();
        let fill = |easel: &Easel, points: &[[f32; 2]]| -> Vec<Vec3> {
            points
                .iter()
                .map(|&p| easel.raised(place(p), 0.0004))
                .collect()
        };
        let body = fill(easel, &mirrored(&leaf));
        let middle = easel.raised(place([0.0, 0.0]), 0.0004);
        easel.fan(middle, &body, Tone::Ink);
        let right = fill(easel, &stalk);
        let left = fill(
            easel,
            &stalk.iter().map(|&[x, y]| [-x, y]).collect::<Vec<_>>(),
        );
        for i in 0..stalk.len() - 1 {
            easel.quad([left[i], right[i], right[i + 1], left[i + 1]], Tone::Ink);
        }
        let mut half = leaf;
        half.extend(stalk.into_iter().skip(1));
        let outline: Vec<Vec3> = mirrored(&half)
            .into_iter()
            .map(|p| easel.raised(place(p), 0.0006))
            .collect();
        easel.outline(&outline, pen(line));
    }
}

/// The right half of a spade: its leaf and its stalk.
fn spade() -> (Vec<[f32; 2]>, Vec<[f32; 2]>) {
    let curve = |p: [[f32; 2]; 4], n: usize| {
        (0..n).map(move |i| {
            let t = i as f32 / n as f32;
            let s = 1.0 - t;
            [0, 1].map(|k| {
                s * s * s * p[0][k]
                    + 3.0 * s * s * t * p[1][k]
                    + 3.0 * s * t * t * p[2][k]
                    + t * t * t * p[3][k]
            })
        })
    };
    let (tip, wide, neck, foot) = ([0.0, 1.0], [0.86, -0.18], [0.07, -0.22], [0.34, -0.92]);
    let mut leaf: Vec<_> = curve([tip, [0.16, 0.56], [0.94, 0.30], wide], 14).collect();
    leaf.extend(curve([wide, [0.80, -0.62], [0.24, -0.60], neck], 12));
    leaf.push(neck);
    let mut stalk: Vec<_> = curve([neck, [0.09, -0.60], [0.14, -0.78], foot], 7).collect();
    stalk.push(foot);
    (leaf, stalk)
}

/// The closed line of half a figure and its mirror image.
fn mirrored(half: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let mut out = half.to_vec();
    out.extend(half.iter().skip(1).rev().map(|&[x, y]| [-x, y]));
    out
}

/// The crossed lines on the back.
fn lattice() -> Vec<([f32; 2], [f32; 2])> {
    const X: f32 = 0.365;
    const Y: f32 = 0.40;
    let mut out = Vec::new();
    for i in -4..=4 {
        let middle = i as f32 * X / 2.0;
        for slope in [X / Y, -X / Y] {
            let (a, b) = ((-X - middle) / slope, (X - middle) / slope);
            let (from, to) = (a.min(b).max(-Y), a.max(b).min(Y));
            if to - from > 0.05 {
                out.push(([middle + slope * from, from], [middle + slope * to, to]));
            }
        }
    }
    out
}
