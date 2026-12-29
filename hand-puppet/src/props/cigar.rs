//! A cigar between two fingers, its ash and the ribbon of smoke that rises from it.

use std::collections::VecDeque;
use std::f32::consts::TAU;

use super::crumbs::{Crumb, Crumbs};
use super::easel::{Easel, Tone, Turn, Turned, pen, rough, smooth, turn};
use super::grow;
use super::sizes::CigarSize;
use crate::hand::{Hand, MIDDLE};
use crate::ink::PropInk;
use crate::math::{Vec3, smoothstep, vec3};
use crate::raster::Body;
use crate::touch::along;

/// The distance from its end to where the fingers hold it, in millimetres.
const HELD: f32 = 48.0;
/// Half the width of the smoke where it is widest, in metres, and how long it lasts, in seconds.
const LIFE: f32 = 1.55;
/// Puffs a second.
const PUFFS: f64 = 45.0;

fn shape(ash: f32) -> [Turn; 12] {
    const fn ragged(mut t: Turn, by: f32) -> Turn {
        t.ragged = by;
        t
    }
    [
        ragged(
            turn(9.0 - 9.0 * ash, 6.2 + 0.6 * (1.0 - ash), Tone::Paper),
            1.1,
        ),
        ragged(turn(9.0, 7.0, Tone::Ink), 0.8),
        turn(11.0, 7.5, Tone::Ink),
        turn(62.0, 7.7, Tone::Paper),
        turn(73.0, 7.7, Tone::Ink),
        turn(86.0, 7.4, Tone::Ink),
        turn(95.0, 6.6, Tone::Ink),
        turn(102.0, 5.5, Tone::Ink),
        turn(107.0, 4.3, Tone::Ink),
        turn(110.0, 3.1, Tone::Ink),
        turn(111.6, 1.7, Tone::Ink),
        turn(112.0, 0.2, Tone::Ink),
    ]
}

#[derive(Clone, Copy, Debug)]
struct Puff {
    born: f64,
    at: Vec3,
}

/// Where the cigar is: its end without ash, the way it goes and the end of the ash.
#[derive(Clone, Copy, Debug)]
struct Lying {
    end: Vec3,
    way: Vec3,
    ash: Vec3,
    scale: f32,
}

#[derive(Debug)]
pub struct Cigar {
    size: &'static CigarSize,
    pub shown: bool,
    pub lit: bool,
    hand: usize,
    grown: f32,
    /// How much ash there is, up to 1.
    ash: f32,
    nod: f32,
    nodding: f32,
    lying: Option<Lying>,
    crumbs: Crumbs,
    time: f64,
    due: f64,
    /// Where the smoke comes from. It follows the end a little late, or a tap would fold it.
    source: Option<Vec3>,
    smoke: VecDeque<Puff>,
}

impl Cigar {
    pub(super) fn new(size: &'static CigarSize) -> Self {
        Self {
            size,
            shown: false,
            lit: false,
            hand: 0,
            grown: 0.0,
            ash: 0.0,
            nod: 0.0,
            nodding: 0.0,
            lying: None,
            crumbs: Crumbs::default(),
            time: 0.0,
            due: 0.0,
            source: None,
            smoke: VecDeque::new(),
        }
    }

    pub fn take(&mut self, hand: usize) {
        self.hand = hand;
        self.shown = true;
        self.ash = 1.0;
    }

    /// A tap of the finger: the ash falls in `count` crumbs.
    pub fn tap(&mut self, count: usize) {
        self.nodding += 5.2;
        let Some(Lying { ash, scale, .. }) = self.lying else {
            return;
        };
        for i in 0..count {
            let chance = |k: f64| rough((i + count * 3) as f64, k);
            let radius = if i == 0 {
                0.0040
            } else {
                0.0008 + 0.0009 * (chance(4.4) + 1.0)
            };
            self.crumbs.fall(Crumb {
                at: ash + vec3(chance(1.3) * 0.005, chance(2.7) * 0.005, 0.004),
                speed: vec3(chance(5.1) * 0.13, 0.02 + 0.13 * chance(8.9).abs(), 0.0),
                radius: radius * scale * 1000.0,
                turn: i as f32 * 1.7,
            });
        }
        self.ash = 0.24;
    }

    pub(super) fn put_down(&mut self) {
        self.shown = false;
        self.lit = false;
    }

    pub(super) fn step(&mut self, hands: &[Hand; 2], dt: f32) {
        grow(&mut self.grown, self.shown, dt, 22.0, 28.0);
        self.time += f64::from(dt);
        self.nodding += (-self.nod * 1500.0 - self.nodding * 26.0) * dt;
        self.nod += self.nodding * dt;
        if self.shown {
            self.ash = (self.ash + dt * 0.10).min(1.0);
        }
        self.crumbs.step(1.5, dt);
        if self.grown < 0.01 {
            self.lying = None;
        } else {
            self.lie(&hands[self.hand]);
            self.smoke(dt);
        }
        while self.smoke.front().is_some_and(|p| self.age(p) > LIFE) {
            self.smoke.pop_front();
        }
    }

    fn age(&self, puff: &Puff) -> f32 {
        (self.time - puff.born) as f32
    }

    fn lie(&mut self, hand: &Hand) {
        let side = hand.mirror();
        let finger = along(&hand.bones, MIDDLE, self.size.along);
        let scale = self.size.scale * self.grown;
        let held = finger.at + finger.up * self.size.gap;
        let out = (finger.ahead * (self.size.tilt + self.nod) - hand.bones[0].x).unit();
        let way = (-out).sided(side);
        let end = (held + out * (HELD * scale)).sided(side);
        self.lying = Some(Lying {
            end,
            way,
            ash: end + way * ((9.0 - 9.0 * self.ash) * scale),
            scale,
        });
    }

    fn smoke(&mut self, dt: f32) {
        let Some(Lying { ash, .. }) = self.lying else {
            return;
        };
        let source = match self.source {
            Some(from) if self.lit => from.lerp(ash, 1.0 - (-dt / 0.17).exp()),
            _ => ash,
        };
        self.source = Some(source);
        if self.lit {
            self.due += f64::from(dt);
            while self.due > 1.0 / PUFFS {
                self.due -= 1.0 / PUFFS;
                self.smoke.push_back(Puff {
                    born: self.time - self.due,
                    at: source,
                });
            }
        }
    }

    pub(super) fn draw(&self, easel: &mut Easel) {
        if self.smoke.len() > 2 {
            self.draw_smoke(easel);
        }
        easel.body = Body::Cigar;
        self.crumbs.draw(easel, 0.6);
        if let Some(lying) = self.lying.filter(|_| self.grown >= 0.02) {
            self.draw_cigar(easel, &lying);
        }
    }

    fn draw_smoke(&self, easel: &mut Easel) {
        // Young smoke still goes with the cigar and is left in the air only after a while.
        let source = self
            .lying
            .map(|l| l.ash)
            .or(self.source)
            .unwrap_or_default();
        let mut ribbon: Vec<(f32, f64)> = Vec::with_capacity(self.smoke.len() + 1);
        let mut line: Vec<Vec3> = Vec::with_capacity(self.smoke.len() + 1);
        for p in &self.smoke {
            let t = self.age(p);
            let aside = 0.017 * (1.0 - (-1.25 * t).exp());
            let turn = (6.1 * p.born + 0.9 * f64::from(t)).sin() as f32;
            let rise = vec3(aside * turn, 0.072 * t - 0.006 * t * t, 0.0);
            ribbon.push((t, p.born));
            line.push(p.at.lerp(source, (-t / 0.46).exp()) + rise);
        }
        if self.lit {
            ribbon.push((0.0, self.time));
            line.push(source);
        }
        smooth(&mut line, 18);
        let last = line.len() - 1;
        let fade = ((last + 1) as f32 * 0.5).min(18.0);
        let half = easel.half_line();
        let wide = self.size.puff * easel.camera.px_per_metre / half;
        let shape: Vec<(f32, f32)> = ribbon
            .iter()
            .enumerate()
            .map(|(i, &(t, born))| {
                let twist = (2.35 * born + 0.8 * f64::from(t)).sin().abs() as f32;
                let w = smoothstep(0.10, 0.55, t)
                    * (1.0 - smoothstep(LIFE * 0.62, LIFE * 0.98, t))
                    * (0.10 + 0.90 * twist.powf(1.2));
                let from_fire = if self.lit {
                    1.0
                } else {
                    smoothstep(0.0, 1.0, (last - i) as f32 / fade)
                };
                let thin = ((LIFE - t) / (LIFE * 0.3)).min(1.0)
                    * (0.45 + t * 2.0).min(1.0)
                    * smoothstep(0.0, 1.0, i as f32 / fade)
                    * from_fire;
                (w * wide, thin)
            })
            .collect();
        let outer: Vec<(Vec3, f32)> = line
            .iter()
            .zip(&shape)
            .map(|(&p, &(w, thin))| (p, half * (w + 0.62) * thin.max(0.02)))
            .collect();
        easel.stroke(&outer, PropInk::Ink);
        let inner: Vec<(Vec3, f32)> = line
            .iter()
            .zip(&shape)
            .map(|(&p, &(w, thin))| (p, w * thin))
            .collect();
        for part in inner.chunk_by(|a, b| (a.1 >= 0.75) == (b.1 >= 0.75)) {
            if part[0].1 >= 0.75 && part.len() > 3 {
                let part: Vec<_> = part
                    .iter()
                    .map(|&(p, w)| (p, half * (w - 0.52).max(0.02)))
                    .collect();
                easel.stroke(&part, PropInk::Paper);
            }
        }
    }

    fn draw_cigar(&self, easel: &mut Easel, lying: &Lying) {
        const RAISED: f32 = 0.001;
        let Lying {
            end,
            way,
            ash,
            scale,
        } = *lying;
        let body = Turned::new(easel, end, way, scale, &shape(self.ash));
        body.fill(easel);
        easel.fan(ash, &body.ring(0), Tone::Paper);
        // The seal on the band.
        let at = body.between(3, 4.0, 0.5);
        let front = easel.towards(at);
        let up = front.cross(way).unit();
        let radius = 2.5 * scale;
        let seal: Vec<Vec3> = (0..12)
            .map(|i| {
                let (sin, cos) = (i as f32 / 12.0 * TAU).sin_cos();
                at + front * RAISED + way * (cos * radius) + up * (sin * radius)
            })
            .collect();
        easel.fan(at + front * RAISED, &seal, Tone::Ink);

        easel.line(&easel.all_raised(&body.outline(), 0.0008), pen(0.95));
        if body.faces(easel, 0) {
            easel.outline(&easel.all_raised(&body.ring(0), RAISED), pen(0.85));
        } else {
            easel.line(&easel.all_raised(&body.arc(0), RAISED), pen(0.9));
        }
        for (i, width) in [(1, 0.65), (3, 0.7), (4, 0.7)] {
            easel.line(&easel.all_raised(&body.arc(i), RAISED), pen(width));
        }
        easel.outline(&easel.all_raised(&seal, 0.0004), pen(0.4));
        let shine = [0.08, 0.3, 0.5, 0.7, 0.92].map(|u| body.between(2, 5.0, u));
        easel.line(&easel.all_raised(&shine, RAISED), pen(0.5).grey().tapers());
        let shine = [0.15, 0.5, 0.85].map(|u| body.between(4, 5.0, u));
        easel.line(&easel.all_raised(&shine, RAISED), pen(0.5).grey().tapers());
        if self.ash > 0.4 {
            for (u, from, to) in [(0.34, 1.6, 4.4), (0.66, 3.8, 6.6)] {
                let crack =
                    [0.0, 0.33, 0.66, 1.0].map(|v| body.between(0, from + (to - from) * v, u));
                easel.line(&easel.all_raised(&crack, RAISED), pen(0.42).tapers());
            }
        }
    }
}
