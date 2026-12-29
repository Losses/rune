//! A fried egg on a plate, and the salt that falls on it. Both lie flat, so that the eye can go
//! round them.

use std::f32::consts::PI;

use super::easel::{Easel, Tone, pen, round, trace};
use super::grow;
use crate::math::{Vec3, vec3};
use crate::raster::Body;

/// Where the plate stands.
const PLACE: Vec3 = vec3(0.0, -0.084, 0.010);
const PLATE: f32 = 0.080;
/// How thick the white is.
const WHITE: f32 = 0.0018;
/// The yolk is half of a flat ball: its radius, its height and where it is on the plate.
const YOLK: f32 = 0.0215;
const YOLK_HIGH: f32 = 0.0135;
const YOLK_AT: Vec3 = vec3(0.008, WHITE, -0.001);

/// How far the white reaches from the middle of the plate.
fn white(angle: f32) -> f32 {
    let waves = 0.10 * (2.0 * angle + 0.6).sin()
        + 0.075 * (3.0 * angle + 2.1).sin()
        + 0.04 * (5.0 * angle + 0.4).sin();
    0.0530 * (1.0 + waves)
}

/// How high the things on the plate are at a place, and nothing beside the plate.
fn height(x: f32, z: f32) -> Option<f32> {
    let yolk = (x - YOLK_AT.x).hypot(z - YOLK_AT.z) / YOLK;
    let r = x.hypot(z);
    if yolk < 1.0 {
        Some(WHITE + YOLK_HIGH * (1.0 - yolk * yolk).sqrt())
    } else if r < white(z.atan2(x)) {
        Some(WHITE)
    } else if r < PLATE * 0.96 {
        Some(0.0004)
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug)]
struct Grain {
    at: Vec3,
    speed: Vec3,
    turn: f32,
    spin: f32,
    size: f32,
    lies: bool,
}

#[derive(Debug)]
pub struct Egg {
    grains: f32,
    pub shown: bool,
    grown: f32,
    salt: Vec<Grain>,
    seed: u64,
}

impl Egg {
    /// Its grains of salt are `grains` times as large as usual.
    pub(super) fn new(grains: f32) -> Self {
        Self {
            grains,
            shown: false,
            grown: 0.0,
            salt: Vec::new(),
            seed: 1,
        }
    }

    pub fn serve(&mut self) {
        self.shown = true;
        self.salt.clear();
    }

    /// The next of an endless row of numbers from 0 to 1 that look random.
    fn chance(&mut self) -> f32 {
        const ROUND: u64 = 2_147_483_647;
        self.seed = self.seed * 16_807 % ROUND;
        (self.seed as f64 / ROUND as f64) as f32
    }

    /// `count` grains fall from `at` and spread with up to half of `spread` metres a second.
    pub fn sprinkle(&mut self, at: Vec3, count: usize, spread: f32) {
        for _ in 0..count {
            let from = vec3(
                (self.chance() - 0.5) * 0.010,
                -self.chance() * 0.004,
                (self.chance() - 0.5) * 0.008,
            );
            let speed = vec3(
                (self.chance() - 0.5) * spread,
                -0.12 - self.chance() * 0.10,
                (self.chance() - 0.5) * spread * 0.8,
            );
            let grain = Grain {
                at: at + from,
                speed,
                turn: self.chance() * 3.0,
                spin: (self.chance() - 0.5) * 16.0,
                size: 0.0017 + self.chance() * 0.0009,
                lies: false,
            };
            self.salt.push(grain);
        }
    }

    pub(super) fn step(&mut self, dt: f32) {
        grow(&mut self.grown, self.shown, dt, 15.0, 20.0);
        let mut salt = std::mem::take(&mut self.salt);
        if !self.shown && self.grown < 0.03 {
            salt.retain(|g| !g.lies);
        }
        salt.retain_mut(|g| {
            if g.lies {
                return true;
            }
            g.speed.y -= 2.6 * dt;
            g.at += g.speed * dt;
            g.turn += g.spin * dt;
            let on = height(g.at.x - PLACE.x, g.at.z - PLACE.z).filter(|_| self.shown);
            if let Some(on) = on.map(|h| h + PLACE.y)
                && g.at.y <= on + 0.0008
            {
                g.lies = true;
                g.size *= 0.8;
                g.at.y = on + g.size * 0.8;
                // Most of it is not seen on the white.
                return self.chance() >= 0.70;
            }
            g.at.y > -0.30
        });
        self.salt = salt;
    }

    pub(super) fn draw(&self, easel: &mut Easel) {
        if self.grown > 0.03 {
            self.draw_plate(easel);
        }
        for g in &self.salt {
            self.draw_grain(easel, g);
        }
    }

    fn draw_grain(&self, easel: &mut Easel, g: &Grain) {
        let grown = if g.lies { self.grown.min(1.0) } else { 1.0 };
        let (across, up) = easel.facing(g.at);
        let front = easel.towards(g.at);
        let at = if g.lies {
            PLACE + (g.at - PLACE) * grown + front * 0.0034
        } else {
            g.at + front * 0.0010
        };
        let size = g.size * self.grains * if g.lies { self.grown } else { 1.0 };
        let cube = round(4, |a| {
            let (sin, cos) = (a + g.turn).sin_cos();
            at + across * (cos * size) + up * (sin * size)
        });
        easel.body = Body::Grain;
        easel.fan(cube[0].lerp(cube[2], 0.5), &cube, Tone::Paper);
        let edge: Vec<Vec3> = cube.iter().map(|&p| p + front * 0.0006).collect();
        easel.outline(&edge, pen(0.5));
    }

    fn draw_plate(&self, easel: &mut Easel) {
        let grown = self.grown;
        let front = easel.towards(PLACE);
        let across = vec3(0.0, 1.0, 0.0).cross(front).unit();
        let near = across.cross(vec3(0.0, 1.0, 0.0)).unit();
        // More points where the edge turns away from the eye.
        let bent = |a: f32| a - 0.38 * (2.0 * a).sin();
        let at = |r: f32, a: f32, y: f32| {
            let (sin, cos) = a.sin_cos();
            PLACE
                + vec3(0.0, y * grown, 0.0)
                + across * (cos * r * grown)
                + near * (sin * r * grown)
        };
        let ring = |r: f32, y: f32| round(96, |a| at(r, bent(a), y));
        let near_half = |r: f32, y: f32| trace(49, |t| at(r, bent(PI * t), y));
        let from_above = front.y > 0.0;

        let (rim, foot) = (near_half(PLATE, 0.0), near_half(PLATE * 0.88, -0.0055));
        for i in 0..rim.len() - 1 {
            easel.body = Body::Rim;
            easel.quad([rim[i], rim[i + 1], foot[i + 1], foot[i]], Tone::Paper);
        }
        let plate = ring(PLATE, 0.0);
        easel.body = Body::Plate;
        easel.fan(PLACE, &plate, Tone::Paper);
        let lifted = |points: &[Vec3], by: f32| -> Vec<Vec3> {
            points.iter().map(|&p| p + front * by).collect()
        };
        easel.outline(&lifted(&plate, 0.0009), pen(1.0));
        let mut below = foot;
        if front.y < 0.10 {
            below.insert(0, at(PLATE, 0.0, 0.0));
            below.push(at(PLATE, PI, 0.0));
        }
        easel.line(&lifted(&below, 0.0009), pen(1.05));
        if !from_above {
            return;
        }
        let white = round(112, |a| {
            let (sin, cos) = a.sin_cos();
            let r = white(a);
            PLACE + vec3(cos * r, WHITE, sin * r) * grown
        });
        easel.body = Body::White;
        easel.fan(PLACE + vec3(0.0, WHITE * grown, 0.0), &white, Tone::Paper);
        easel.outline(
            &lifted(&ring(PLATE * 0.80, 0.0002), 0.0009),
            pen(0.5).grey(),
        );
        easel.outline(&lifted(&white, 0.0014), pen(0.95));

        let yolk = Yolk::new(easel, grown);
        let outline = yolk.outline(bent);
        easel.body = Body::Yolk;
        easel.fan(yolk.at + yolk.to_eye * 0.004, &outline, Tone::Paper);
        easel.outline(&lifted(&outline, 0.0022), pen(1.0));
        let shine = trace(9, |t| yolk.shine(1.9 + 0.84 * t));
        easel.line(&lifted(&shine, 0.0030), pen(0.8).tapers());
    }
}

/// The yolk as the eye sees it.
struct Yolk {
    at: Vec3,
    grown: f32,
    to_eye: Vec3,
    /// The direction to the eye if the yolk were a ball, and the two across it.
    out: Vec3,
    across: Vec3,
    up: Vec3,
}

impl Yolk {
    fn new(easel: &Easel, grown: f32) -> Self {
        let at = PLACE + YOLK_AT * grown;
        let to_eye = easel.towards(at);
        let out = vec3(to_eye.x / YOLK, to_eye.y / YOLK_HIGH, to_eye.z / YOLK).unit();
        let across = vec3(0.0, 1.0, 0.0).cross(out).unit();
        Self {
            at,
            grown,
            to_eye,
            out,
            across,
            up: out.cross(across),
        }
    }

    /// The point of the yolk that a direction of the ball is.
    fn on(&self, q: Vec3) -> Vec3 {
        self.at + vec3(q.x * YOLK, q.y * YOLK_HIGH, q.z * YOLK) * self.grown
    }

    /// Over the top where it turns away from the eye, and round in front where it lies.
    fn outline(&self, bent: impl Fn(f32) -> f32) -> Vec<Vec3> {
        let near = self.across.cross(vec3(0.0, 1.0, 0.0)).unit();
        let mut out = trace(33, |t| {
            let (sin, cos) = bent(PI * t).sin_cos();
            self.on(self.across * cos + self.up * sin)
        });
        out.extend((1..32).map(|i| {
            let (sin, cos) = (PI + bent(PI * i as f32 / 32.0)).sin_cos();
            self.at + (self.across * cos - near * sin) * (YOLK * self.grown)
        }));
        out
    }

    fn shine(&self, angle: f32) -> Vec3 {
        let (sin, cos) = angle.sin_cos();
        self.on(((self.across * cos + self.up * sin) * 0.70 + self.out * 0.72).unit())
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;

    use super::*;

    #[test]
    fn angles_of_a_whole_turn_meet() {
        assert!((white(0.0) - white(TAU)).abs() < 1e-6);
    }

    #[test]
    fn salt_lies_on_what_it_falls_on_and_goes_with_the_plate() {
        let mut egg = Egg::new(1.0);
        egg.serve();
        for _ in 0..60 {
            egg.step(1.0 / 60.0);
        }
        egg.sprinkle(vec3(0.008, 0.03, 0.009), 40, 0.05);
        egg.sprinkle(vec3(0.2, 0.03, 0.0), 40, 0.05);
        for _ in 0..90 {
            egg.step(1.0 / 60.0);
        }
        assert!(!egg.salt.is_empty());
        assert!(egg.salt.iter().all(|g| g.lies && g.at.y > PLACE.y));
        egg.shown = false;
        for _ in 0..60 {
            egg.step(1.0 / 60.0);
        }
        assert!(egg.salt.is_empty());
    }
}
