//! A big button on the table with a small lamp beside it. Pressed all the way down it stays down
//! and the lamp is lit; pressed again it comes up.

use std::f32::consts::PI;

use super::easel::{Easel, Tone, middle, pen, round, round_corners, trace};
use super::sizes::FixedSize;
use super::{Wall, grow};
use crate::finger::IndexFinger;
use crate::hand::Hand;
use crate::ink::PropInk;
use crate::math::{Vec3, vec3};
use crate::raster::Body;

/// How high the box is, and where the button and the lamp are on it, in millimetres.
const BOX: f32 = 21.0;
const BUTTON: f32 = -9.0;
const LAMP: f32 = 26.0;
/// The radius of the button and how far it is out: free, locked and pressed down.
const RADIUS: f32 = 15.5;
const FREE: f32 = 12.0;
const LOCKED: f32 = 6.0;
const LOWEST: f32 = 3.2;
const DOWN: Vec3 = vec3(0.0, -1.0, 0.0);

#[derive(Debug)]
pub struct Button {
    size: &'static FixedSize,
    pub shown: bool,
    /// A finger is about to press it.
    pub pressed: bool,
    hand: usize,
    side: f32,
    grown: f32,
    high: f32,
    speed: f32,
    locked: bool,
    /// It has come up far enough to be pressed again.
    ready: bool,
    glow: f32,
    time: f32,
}

impl Button {
    pub(super) fn new(size: &'static FixedSize) -> Self {
        Self {
            size,
            shown: false,
            pressed: false,
            hand: 0,
            side: 1.0,
            grown: 0.0,
            high: FREE,
            speed: 0.0,
            locked: false,
            ready: true,
            glow: 0.0,
            time: 0.0,
        }
    }

    /// The button is for `hand`, which is drawn with `mirror`.
    pub fn prepare(&mut self, hand: usize, mirror: f32) {
        self.hand = hand;
        self.side = mirror;
        self.pressed = false;
    }

    pub fn show(&mut self) {
        self.shown = true;
        self.locked = false;
    }

    /// The middle of the top of the button when it is free.
    pub fn top(&self) -> Vec3 {
        self.at([BUTTON, BOX + FREE, 0.0], 1.0)
    }

    /// 1 when the lamp is to the right of the button, -1 when it is to the left.
    pub const fn side(&self) -> f32 {
        self.side
    }

    /// How far down a finger goes that presses it, in millimetres.
    pub const fn travel(&self) -> f32 {
        -8600.0 * self.size.scale
    }

    fn at(&self, [x, y, z]: [f32; 3], grown: f32) -> Vec3 {
        let place = self.size.at;
        let k = self.size.scale * grown;
        vec3(place.x * self.side, place.y, place.z) + vec3(x * self.side, y, z) * k
    }

    pub(super) fn put_down(&mut self) {
        self.shown = false;
        self.pressed = false;
    }

    pub(super) fn step(&mut self, hands: &[Hand; 2], dt: f32) {
        grow(&mut self.grown, self.shown, dt, 16.0, 20.0);
        self.time += dt;
        let lit = if self.locked { 1.0 } else { 0.0 };
        self.glow += (lit - self.glow) * (1.0 - (-dt * 40.0).exp());
        if self.grown <= 0.03 && !self.shown {
            self.high = FREE;
            self.speed = 0.0;
            self.locked = false;
            self.ready = true;
            return;
        }
        let finger = if self.pressed {
            self.finger_at(&hands[self.hand])
        } else {
            f32::INFINITY
        };
        let steps = (dt * 480.0).ceil().max(1.0);
        let h = dt / steps;
        for _ in 0..steps as usize {
            let rest = if self.locked { LOCKED } else { FREE };
            self.speed += (5200.0 * (rest - self.high) - 95.0 * self.speed) * h;
            self.high += self.speed * h;
            if self.high > finger {
                self.high = finger;
                self.speed = 0.0;
            }
            if self.high < LOWEST {
                self.high = LOWEST;
                self.speed = 0.0;
            }
        }
        if self.ready && self.high < LOWEST + 0.9 {
            self.ready = false;
            self.locked = !self.locked;
            self.time = 0.0;
        } else if finger > LOCKED + 1.0 {
            self.ready = true;
        }
    }

    /// How high over the box the underside of the finger is, in millimetres.
    fn finger_at(&self, hand: &Hand) -> f32 {
        let from = self.at([BUTTON, BOX, 0.0], 1.0);
        let finger = IndexFinger::new(hand);
        finger
            .pushing()
            .filter_map(|(section, d)| {
                let q = section.at - from;
                let level = (1.0 - section.ahead.y * section.ahead.y).max(0.0).sqrt();
                let r = finger.towards(&section, d, DOWN) * level;
                (q.x.hypot(q.z) < (RADIUS + 2.0) * self.size.scale + r)
                    .then_some((q.y - r) / self.size.scale)
            })
            .fold(f32::INFINITY, f32::min)
    }

    pub(super) fn is_solid(&self) -> bool {
        self.grown > 0.5
    }

    /// The box and the button on it as something that nothing goes into.
    pub(super) fn wall(&self, at: Vec3) -> Option<Wall> {
        const UP: Vec3 = vec3(0.0, 1.0, 0.0);
        if !self.is_solid() {
            return None;
        }
        let k = self.size.scale;
        let q = (at - self.at([0.0; 3], 1.0)) * (1.0 / k);
        let x = q.x * self.side;
        let mut out = Wall::of_box([x, q.y, q.z], [41.0, BOX, 27.0], k, UP);
        if q.y > BOX && (x - BUTTON).hypot(q.z) < RADIUS {
            let top = Wall {
                above: (q.y - BOX - self.high) * k,
                out: UP,
            };
            out = Wall::nearer(out, Some(top));
        }
        out
    }

    pub(super) fn draw(&self, easel: &mut Easel) {
        if self.grown > 0.03 {
            self.draw_box(easel);
            self.draw_button(easel);
            self.draw_lamp(easel);
        }
    }

    fn disc(&self, x: f32, radius: f32, high: f32) -> Vec<Vec3> {
        round(44, |a| {
            self.at([x + a.cos() * radius, high, a.sin() * radius], self.grown)
        })
    }

    fn draw_box(&self, easel: &mut Easel) {
        let ring = |w: f32, d: f32, r: f32, high: f32| -> Vec<Vec3> {
            round_corners(w, d, r, 7)
                .into_iter()
                .map(|[x, z]| self.at([x, high, z], self.grown))
                .collect()
        };
        let sides = [
            ring(41.0, 27.0, 8.0, 0.0),
            ring(41.0, 27.0, 8.0, BOX - 3.4),
            ring(37.6, 23.6, 5.4, BOX),
        ];
        easel.body = Body::Grain;
        easel.heap(&sides, Tone::Paper);
        let hull = easel.hull(sides.iter().flatten().copied());
        easel.outline(&easel.all_raised(&hull, 0.0009), pen(1.05));
        let edge = near_side(easel, &sides[1]);
        easel.line(&easel.all_raised(&edge, 0.0006), pen(0.5).grey());
        if !self.seen_from_above(easel) {
            let edge = near_side(easel, &sides[2]);
            easel.line(&easel.all_raised(&edge, 0.0006), pen(0.7));
            return;
        }
        easel.outline(&easel.all_raised(&sides[2], 0.0006), pen(0.7));
        let rim = self.disc(BUTTON, 19.0, BOX + 0.1);
        easel.outline(&easel.all_raised(&rim, 0.0005), pen(0.5));
        // The table: a stroke on each side of the box.
        for side in [-1.0, 1.0] {
            let table = trace(9, |t| {
                self.at([side * (45.0 + t * 28.0), 0.0, 2.0], self.grown)
            });
            easel.line_by(&table, PropInk::Ink, |u| 1.15 * (1.0 - 0.92 * u));
        }
    }

    fn seen_from_above(&self, easel: &Easel) -> bool {
        easel.towards(self.at([0.0; 3], 1.0)).y > 0.0
    }

    fn draw_button(&self, easel: &mut Easel) {
        let y = self.high;
        let cap = [
            (0.0, RADIUS),
            (y - 1.8, RADIUS),
            (y - 0.6, RADIUS - 0.5),
            (y, RADIUS - 1.7),
        ]
        .map(|(high, r)| self.disc(BUTTON, r, BOX + high));
        easel.body = Body::Carrot;
        easel.heap(&cap, Tone::Ink);
        let hull = easel.hull(cap.iter().flatten().copied());
        easel.outline(&easel.all_raised(&hull, 0.0004), pen(0.45));
        if self.seen_from_above(easel) {
            // A white line parts its top from its side.
            let edge = near_side(easel, &cap[3]);
            let n = edge.len() as f32;
            let inner = &edge[(n * 0.10).round() as usize..(n * 0.90).round() as usize];
            easel.line(&easel.all_raised(inner, 0.0012), pen(0.6).paper().tapers());
        }
    }

    fn draw_lamp(&self, easel: &mut Easel) {
        const RAYS: usize = 7;
        let lens: Vec<Vec<Vec3>> = [0.0, 0.15, 0.32, 0.48, 0.62, 0.75, 0.86, 0.94, 0.985, 1.0]
            .into_iter()
            .map(|u: f32| {
                let r = (6.8 * (1.0 - u * u).sqrt()).max(0.15);
                self.disc(LAMP, r, BOX + 0.6 + 7.6 * u)
            })
            .collect();
        let tone = if self.glow > 0.5 {
            Tone::Paper
        } else {
            Tone::Ink
        };
        easel.body = Body::Leaves;
        easel.heap(&lens, tone);
        let hull = easel.hull(lens.iter().flatten().copied());
        easel.outline(&easel.all_raised(&hull, 0.0007), pen(0.85));
        let at = self.at([LAMP, BOX + 3.0, 0.0], self.grown);
        let front = easel.towards(at);
        let (across, up) = easel.facing(at);
        let k = self.size.scale * self.grown;
        let round_it =
            |angle: f32, r: f32| at + across * (angle.cos() * r) + up * (angle.sin() * r);
        if self.glow < 0.5 {
            let shine = trace(7, |t| round_it(2.0 + 0.78 * t, 4.4 * k) + front * (8.0 * k));
            easel.line(&shine, pen(0.7).paper().tapers());
        }
        if self.glow > 0.05 {
            for i in 0..RAYS {
                let angle = PI * (0.14 + 0.72 * i as f32 / (RAYS - 1) as f32);
                let flicker = 1.0 + 0.06 * (self.time * 5.0 + i as f32 * 1.7).sin();
                let long = if i % 2 == 1 { 8.0 } else { 13.0 };
                let (from, length) = (11.5 * k, long * k * self.glow * flicker);
                let ray = trace(5, |u| round_it(angle, from + length * u));
                easel.line_by(&ray, PropInk::Ink, |u| {
                    (1.35 - 0.9 * u) * self.glow.min(1.0)
                });
            }
        }
    }
}

/// The part of a flat ring that is nearer to the eye than its middle, from end to end.
fn near_side(easel: &Easel, ring: &[Vec3]) -> Vec<Vec3> {
    let from = middle(ring);
    let eye = easel.camera.eye;
    let n = ring.len();
    let near = |i: usize| {
        let p = ring[i % n];
        (p.x - from.x) * (eye.x - p.x) + (p.z - from.z) * (eye.z - p.z) > 0.0
    };
    let Some(first) = (0..n).find(|&i| near(i) && !near(i + n - 1)) else {
        return Vec::new();
    };
    (first..first + n)
        .take_while(|&i| near(i))
        .map(|i| ring[i % n])
        .collect()
}
