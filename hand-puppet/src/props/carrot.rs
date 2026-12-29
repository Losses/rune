//! A carrot held like a cigar. It gets shorter with every bite, and its leaves are soft.

use std::f32::consts::PI;

use super::crumbs::{Crumb, Crumbs};
use super::easel::{Easel, Tone, Turned, pen, rough, spline, trace, turn};
use super::grow;
use super::sizes::CarrotSize;
use crate::hand::{Hand, INDEX, MIDDLE};
use crate::math::{Vec3, vec3};
use crate::raster::Body;
use crate::touch::along;

/// The distance from its tip to where the fingers hold it, and to its leaves, in millimetres.
const HELD: f32 = 78.0;
const LEAVES: f32 = 118.5;
/// The point it turns about when it flies.
const BALANCE: f32 = 104.0;

/// The root from its tip to its leaves: distances and radii.
const ROOT: [[f32; 2]; 15] = [
    [0.0, 0.1],
    [0.35, 1.15],
    [1.3, 2.2],
    [3.4, 3.35],
    [9.0, 4.9],
    [24.0, 7.0],
    [50.0, 9.4],
    [76.0, 11.4],
    [96.0, 12.7],
    [107.0, 13.0],
    [112.5, 12.4],
    [116.4, 10.8],
    [118.9, 8.2],
    [120.2, 5.2],
    [120.6, 2.6],
];

#[derive(Clone, Copy, Debug)]
struct Flight {
    age: f32,
    at: Vec3,
    speed: Vec3,
    turned: f32,
    spin: f32,
    way: Vec3,
    scale: f32,
}

/// The middle of a leaf and its two edges.
struct Leaf {
    middle: Vec<Vec3>,
    left: Vec<Vec3>,
    right: Vec<Vec3>,
}

#[derive(Debug)]
pub struct Carrot {
    size: &'static CarrotSize,
    pub shown: bool,
    hand: usize,
    grown: f32,
    /// How much is eaten, in millimetres.
    eaten: f32,
    bites: usize,
    crumbs: Crumbs,
    /// Where the tip is, or was before it was eaten.
    tip: Option<Vec3>,
    way: Vec3,
    scale: f32,
    /// How far the leaves hang behind.
    droop: f32,
    drooping: f32,
    last_leaves: Option<Vec3>,
    flight: Option<Flight>,
}

fn root() -> Vec<[f32; 2]> {
    let mut line = spline(&ROOT, 3);
    line.iter_mut().for_each(|p| p[1] = p[1].max(0.1));
    line
}

/// The radius of the root at a distance from its tip.
fn thickness(root: &[[f32; 2]], u: f32) -> f32 {
    let last = root.len() - 1;
    let i = (1..last).find(|&i| root[i][0] >= u).unwrap_or(last);
    let ([a, r], [b, s]) = (root[i - 1], root[i]);
    r + (s - r) * ((u - a) / (b - a)).clamp(0.0, 1.0)
}

impl Carrot {
    pub(super) fn new(size: &'static CarrotSize) -> Self {
        Self {
            size,
            shown: false,
            hand: 0,
            grown: 0.0,
            eaten: 0.0,
            bites: 0,
            crumbs: Crumbs::default(),
            tip: None,
            way: Vec3::ZERO,
            scale: 0.0,
            droop: 0.0,
            drooping: 0.0,
            last_leaves: None,
            flight: None,
        }
    }

    pub fn take(&mut self, hand: usize) {
        self.hand = hand;
        self.shown = true;
        self.eaten = 0.0;
        self.crumbs.clear();
        self.flight = None;
    }

    /// The first `eaten` millimetres are gone. Says where the bite was and which way the rest goes.
    pub fn bite(&mut self, eaten: f32) -> Option<(Vec3, Vec3)> {
        self.eaten = eaten;
        self.bites += 1;
        let (scale, way) = (self.scale, self.way);
        let at = self.tip? + way * (eaten * scale);
        for i in 0..9 {
            let chance = |k: f64| rough((i + self.bites * 13) as f64, k);
            let speed = vec3(
                chance(5.1) * 0.20 - way.x * 0.12,
                0.10 + 0.16 * chance(8.9),
                0.0,
            );
            self.crumbs.fall(Crumb {
                at: at + vec3(chance(1.3) * 0.007, chance(2.7) * 0.008, 0.004),
                speed,
                radius: (0.0013 + 0.0012 * (chance(4.4) + 1.0)) * scale * 1000.0,
                turn: i as f32 * 1.7,
            });
        }
        Some((at, way))
    }

    pub fn toss(&mut self, speed: Vec3, spin: f32) {
        if let Some(tip) = self.tip {
            self.flight = Some(Flight {
                age: 0.0,
                at: tip + self.way * (BALANCE * self.scale),
                speed,
                turned: 0.0,
                spin,
                way: self.way,
                scale: self.scale,
            });
            self.shown = false;
            self.grown = 0.0;
        }
    }

    pub(super) fn step(&mut self, hands: &[Hand; 2], dt: f32) {
        self.crumbs.step(1.7, dt);
        grow(&mut self.grown, self.shown, dt, 22.0, 40.0);
        if let Some(f) = &mut self.flight {
            f.age += dt;
            f.speed.y -= 1.5 * dt;
            f.at += f.speed * dt;
            f.turned += f.spin * dt;
            let (sin, cos) = f.turned.sin_cos();
            let way = f.way;
            self.way = vec3(way.x * cos - way.y * sin, way.x * sin + way.y * cos, way.z);
            self.scale = f.scale;
            self.tip = Some(f.at - self.way * (BALANCE * f.scale));
            if f.age > 1.1 {
                self.flight = None;
                self.tip = None;
            }
        } else if self.grown < 0.01 {
            self.tip = None;
            self.last_leaves = None;
            return;
        } else {
            let hand = &hands[self.hand];
            let side = hand.mirror();
            let [a, b] = [INDEX, MIDDLE].map(|f| along(&hand.bones, f, self.size.along));
            self.scale = self.size.scale * self.grown;
            self.way = (a.up + b.up).unit().sided(side);
            let held = a.at.lerp(b.at, 0.5).sided(side);
            self.tip = Some(held - self.way * (HELD * self.scale));
        }
        if let Some(tip) = self.tip {
            let leaves = tip + self.way * (120.0 * self.scale);
            let speed = match self.last_leaves {
                Some(last) if dt > 0.0 => (leaves - last) * (1.0 / dt),
                _ => Vec3::ZERO,
            };
            let across = self.way.x * speed.y - self.way.y * speed.x;
            let goal = (-across * 1.5).clamp(-0.7, 0.7);
            self.last_leaves = Some(leaves);
            self.drooping += ((goal - self.droop) * 420.0 - self.drooping * 17.0) * dt;
            self.droop += self.drooping * dt;
        }
    }

    fn leaves(&self, easel: &Easel, tip: Vec3) -> [Leaf; 3] {
        const STEPS: usize = 14;
        let scale = self.scale;
        let from = tip + self.way * (LEAVES * scale);
        let front = easel.towards(from);
        let ahead = (self.way - front * self.way.dot(front)).unit();
        let up = front.cross(ahead);
        let kinds = [(-0.62, 40.0, 5.2), (0.55, 43.0, 5.4), (-0.04, 55.0, 6.2)];
        std::array::from_fn(|q| {
            let (angle, long, wide) = kinds[q];
            let lift = front * (q as f32 * 0.0006);
            let mut leaf = Leaf {
                middle: Vec::new(),
                left: Vec::new(),
                right: Vec::new(),
            };
            let mut p = from;
            let mut turn: f32 = angle * 0.55;
            for i in 0..=STEPS {
                let s = i as f32 / STEPS as f32;
                let round = (PI * (0.03 + s.powf(0.85) * 0.97).min(1.0)).sin().max(0.0);
                let notches = 0.76 + 0.30 * (s * 27.0 + q as f32).cos();
                let half = wide * round.powf(0.8) * notches * scale;
                let (sin, cos) = turn.sin_cos();
                let aside = ahead * -sin + up * cos;
                leaf.middle.push(p + lift);
                leaf.left.push(p + aside * half + lift);
                leaf.right.push(p - aside * half + lift);
                p += (ahead * cos + up * sin) * (long / STEPS as f32 * scale);
                turn = angle * 0.55 + (angle * 0.8 + self.droop) * s;
            }
            leaf
        })
    }

    pub(super) fn draw(&self, easel: &mut Easel) {
        easel.body = Body::Carrot;
        self.crumbs.draw(easel, 0.65);
        let Some(tip) = self.tip else {
            return;
        };
        let (scale, way, eaten) = (self.scale, self.way, self.eaten);
        let root = root();
        let bitten = eaten > 0.0;
        let mut turns = Vec::with_capacity(root.len() + 1);
        if bitten {
            let mut end = turn(eaten, thickness(&root, eaten) * 0.94, Tone::Paper);
            end.ragged = 1.5;
            turns.push(end);
        }
        turns.extend(
            root.iter()
                .filter(|p| !bitten || p[0] > eaten + 2.0)
                .map(|&[u, r]| turn(u, r, Tone::Paper)),
        );
        let body = Turned::new(easel, tip, way, scale, &turns);
        body.fill(easel);
        easel.fan(tip + way * (eaten * scale), &body.ring(0), Tone::Paper);
        let mut outline = body.right_edge();
        outline.extend(body.left_edge().into_iter().rev());
        let outline = easel.all_raised(&outline, 0.0009);
        if bitten {
            easel.line(&outline, pen(1.0));
            if body.faces(easel, 0) {
                easel.outline(&easel.all_raised(&body.ring(0), 0.0011), pen(0.9));
            } else {
                easel.line(&easel.all_raised(&body.arc(0), 0.0011), pen(1.0));
            }
        } else {
            easel.outline(&outline, pen(1.0));
        }
        self.draw_wrinkles(easel, tip, &root);
        for leaf in &self.leaves(easel, tip) {
            draw_leaf(easel, leaf);
        }
    }

    fn draw_wrinkles(&self, easel: &mut Easel, tip: Vec3, root: &[[f32; 2]]) {
        let (scale, way) = (self.scale, self.way);
        let across = way.cross(easel.towards(tip + way * (60.0 * scale))).unit();
        let near = across.cross(way);
        for (u, from, to) in [
            (17.0, 0.30, 1.05),
            (29.0, 2.0, 2.8),
            (41.0, 0.35, 1.25),
            (55.0, 1.9, 2.75),
            (90.0, 0.35, 1.05),
            (99.0, 1.95, 2.7),
            (108.0, 0.45, 1.2),
        ] {
            if u <= self.eaten + 4.0 {
                continue;
            }
            let wrinkle = trace(5, |v| {
                let u = u + 1.2 * (v * PI).sin();
                let (sin, cos) = (from + (to - from) * v).sin_cos();
                let r = thickness(root, u) * scale;
                let at = tip + way * (u * scale) + across * (cos * r) + near * (sin * r);
                easel.raised(at, 0.0011)
            });
            easel.line(&wrinkle, pen(0.75).tapers());
        }
    }
}

fn draw_leaf(easel: &mut Easel, leaf: &Leaf) {
    let n = leaf.middle.len();
    for edge in [&leaf.left, &leaf.right] {
        for i in 0..n - 1 {
            let corners = [leaf.middle[i], edge[i], edge[i + 1], leaf.middle[i + 1]];
            easel.body = Body::Leaves;
            easel.quad(corners, Tone::Ink);
        }
    }
    let mut outline = vec![leaf.middle[0]];
    outline.extend(&leaf.left);
    outline.extend(leaf.right.iter().rev());
    outline.push(leaf.middle[0]);
    easel.line(&easel.all_raised(&outline, 0.0009), pen(0.7));
    let vein = easel.all_raised(&leaf.middle[2..n - 2], 0.0014);
    easel.line(&vein, pen(0.55).paper().tapers());
}
