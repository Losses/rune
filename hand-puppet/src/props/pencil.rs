//! A pencil between three fingers that leaves a line in the air.

use std::f32::consts::TAU;

use super::easel::{Easel, smooth};
use super::grow;
use super::sizes::PencilSize;
use crate::hand::{Hand, INDEX, MIDDLE, THUMB};
use crate::ink::PropInk;
use crate::math::{Vec3, vec3};
use crate::rig::PALM;
use crate::touch::pad;

/// The shortest way the lead goes before the line gets another point.
const STEP: f32 = 0.0012;

#[derive(Clone, Copy, Debug)]
struct Dot {
    at: Vec3,
    /// A new line begins here.
    begins: bool,
}

#[derive(Debug)]
pub struct Pencil {
    size: &'static PencilSize,
    /// Where its end lies in the palm.
    web: Vec3,
    pub shown: bool,
    /// The lead is on the paper.
    pub writes: bool,
    /// How many times it has gone round the thumb.
    pub turn: f32,
    /// How far it has left the fingers for the thumb, from 0 to 1.
    pub on_thumb: f32,
    hand: usize,
    grown: f32,
    lead: Vec3,
    way: Vec3,
    dots: Vec<Dot>,
    lifted: bool,
    /// The line is taken away from its beginning; this many points are gone.
    wiping: bool,
    wiped: f32,
}

impl Pencil {
    pub(super) fn new(size: &'static PencilSize, web: Vec3) -> Self {
        Self {
            size,
            web,
            shown: false,
            writes: false,
            turn: 0.0,
            on_thumb: 0.0,
            hand: 0,
            grown: 0.0,
            lead: Vec3::ZERO,
            way: Vec3::ZERO,
            dots: Vec::new(),
            lifted: false,
            wiping: false,
            wiped: 0.0,
        }
    }

    pub fn take(&mut self, hand: usize) {
        self.hand = hand;
        self.shown = true;
        self.wiping = false;
        self.wiped = 0.0;
        self.dots.clear();
    }

    pub fn wipe(&mut self) {
        self.wiping = true;
    }

    pub(super) fn put_down(&mut self) {
        self.shown = false;
        self.writes = false;
        self.turn = 0.0;
        self.on_thumb = 0.0;
        self.wiping = true;
    }

    /// The point it writes with.
    pub(crate) fn point(&self) -> Option<Vec3> {
        self.shown.then_some(self.lead)
    }

    pub(super) fn step(&mut self, hands: &[Hand; 2], dt: f32) {
        grow(&mut self.grown, self.shown, dt, 22.0, 22.0);
        let count = self.dots.len() as f32;
        if self.wiping && count > 0.0 {
            self.wiped += (count * 1.8).max(6.0) * dt;
            if self.wiped >= count {
                self.dots.clear();
                self.wiped = 0.0;
                self.wiping = false;
            }
        }
        if self.grown < 0.01 {
            return;
        }
        let hand = &hands[self.hand];
        let bones = &hand.bones;
        let [thumb, index, middle] = [THUMB, INDEX, MIDDLE].map(|f| pad(bones, f));
        let held = thumb.inside * 0.5 + index.inside * 0.3 + middle.inside * 0.2;
        let mut way = (bones[PALM].place(self.web) - held).unit();
        let mut at = held;
        if self.on_thumb > 0.001 || self.turn != 0.0 {
            // It lies on the back of the thumb and goes round the line to the eye.
            let up = (thumb.back - thumb.inside).unit();
            at = held.lerp(thumb.back + up * self.size.radius, self.on_thumb);
            let front = (vec3(0.0, 0.0, 1.0) - way * way.z).unit();
            let (sin, cos) = (self.turn * TAU).sin_cos();
            way = (way * cos + front.cross(way) * sin).unit();
        }
        let back = self.size.lead * (1.0 - self.on_thumb) + self.size.length * 0.5 * self.on_thumb;
        let side = hand.mirror();
        self.way = way.sided(side);
        self.lead = (at - way * back).sided(side);
        if self.writes {
            let far = self
                .dots
                .last()
                .is_none_or(|d| (d.at - self.lead).len() > STEP);
            if far || self.lifted {
                self.dots.push(Dot {
                    at: self.lead,
                    begins: self.lifted || self.dots.is_empty(),
                });
                self.lifted = false;
            }
        } else {
            self.lifted = !self.dots.is_empty();
        }
    }

    pub(super) fn draw(&self, easel: &mut Easel) {
        self.draw_line(easel);
        if self.grown >= 0.02 {
            self.draw_pencil(easel);
        }
    }

    fn draw_line(&self, easel: &mut Easel) {
        let half = easel.half_line() * 1.05;
        let mut first = 0;
        for line in self.dots.chunk_by(|_, next| !next.begins) {
            let gone = (self.wiped.ceil() as usize).saturating_sub(first);
            first += line.len();
            let mut points: Vec<Vec3> = line.iter().skip(gone).map(|d| d.at).collect();
            if points.len() < 3 {
                continue;
            }
            smooth(&mut points, 5);
            let last = (points.len() - 1) as f32;
            let stroke: Vec<_> = points
                .into_iter()
                .enumerate()
                .map(|(i, p)| {
                    let end = (i as f32 / 5.0).min((last - i as f32) / 5.0).min(1.0);
                    (p, half * (0.35 + 0.65 * end.sqrt()))
                })
                .collect();
            easel.stroke(&stroke, PropInk::Ink);
        }
    }

    fn draw_pencil(&self, easel: &mut Easel) {
        let grown = self.grown;
        let half = easel.half_line();
        let px = easel.camera.px_per_metre;
        let at =
            |t: f32| self.lead + self.way * (self.size.length * (0.5 - grown * 0.5) + t * grown);
        let wide = |r: f32| r * px * grown;
        let end = self.size.length - self.size.radius * 1.7;
        let rubber = self.size.radius * 1.25;
        // The round end of the rubber, `out` farther out than the rubber is.
        let cap = |r: f32, out: f32| {
            [0.0_f32, 0.35, 0.65, 0.87, 1.0].map(|u| {
                let along = end + rubber + (self.size.radius * 0.45 + out) * u;
                (at(along), r * (1.0 - u * u * 0.98).max(0.0).sqrt())
            })
        };
        // The whole pencil in ink first; wood and rubber go over it and leave an outline.
        let full = wide(self.size.radius) + half * 0.9;
        let mut body = vec![
            (at(-half / px * 1.6), half * 0.6),
            (
                at(self.size.nose * 0.3),
                wide(self.size.radius * 0.30) + half,
            ),
            (at(self.size.nose), full),
            (at(self.size.nose * 1.02), full),
            (at(end), full),
            (at(end + rubber), full),
        ];
        body.extend(cap(full, half / px));
        easel.stroke(&body, PropInk::Ink);
        let wood = [
            (
                at(self.size.nose * 0.34),
                wide(self.size.radius * 0.33) - half * 0.7,
            ),
            (
                at(self.size.nose * 0.62),
                wide(self.size.radius * 0.62) - half * 0.75,
            ),
            (
                at(self.size.nose * 0.90),
                wide(self.size.radius * 0.92) - half * 0.8,
            ),
        ];
        easel.stroke(&wood, PropInk::Paper);
        let inner = wide(self.size.radius) - half * 0.7;
        let mut tip = vec![(at(end), inner), (at(end + rubber), inner)];
        tip.extend(cap(inner, -half / px * 0.8));
        easel.stroke(&tip, PropInk::Paper);
        if grown > 0.6 {
            // An edge of the wood along it.
            let (a, b) = (at(self.size.nose * 1.25), at(end - self.size.radius * 0.8));
            let front = easel.towards(a.lerp(b, 0.5));
            let off = self.way.cross(front).unit() * (-self.size.radius * grown * 0.36);
            let edge = [0.0, 0.04, 0.5, 0.96, 1.0].map(|t| {
                let end = t == 0.0 || t == 1.0;
                let half = if end { 0.1 } else { (half * 0.36).max(0.5) };
                (a.lerp(b, t) + off, half)
            });
            easel.stroke(&edge, PropInk::Grey);
        }
    }
}
