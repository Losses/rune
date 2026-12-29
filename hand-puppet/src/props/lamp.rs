//! A bulb that hangs from the ceiling and the cord that lights it. Both swing.

use std::f32::consts::PI;

use super::easel::{Easel, Tone, Turn, Turned, pen, round, spline, trace, turn};
use super::sizes::LampSize;
use crate::hand::Hand;
use crate::ink::PropInk;
use crate::math::{Vec3, vec3};
use crate::raster::Body;
use crate::touch::between;

/// How high the ceiling is and how far up everything goes when it is put away, in metres.
const CEILING: f32 = 0.50;
const AWAY: f32 = 0.46;
/// How near the bulb and the cord are, in metres.
const BULB_NEAR: f32 = -0.012;
const CORD_NEAR: f32 = 0.010;
const UP: Vec3 = vec3(0.0, 1.0, 0.0);

const HOLDER: [Turn; 7] = [
    turn(0.0, 3.2, Tone::Ink),
    turn(3.0, 6.6, Tone::Ink),
    turn(6.0, 8.2, Tone::Ink),
    turn(19.0, 9.2, Tone::Ink),
    turn(20.0, 10.4, Tone::Ink),
    turn(24.0, 10.4, Tone::Ink),
    turn(25.0, 8.6, Tone::Paper),
];

const GLASS: [[f32; 2]; 12] = [
    [24.6, 8.4],
    [29.0, 8.7],
    [36.0, 11.4],
    [45.0, 17.4],
    [55.0, 23.4],
    [65.0, 26.7],
    [74.0, 26.8],
    [83.0, 23.8],
    [90.5, 18.0],
    [95.6, 10.6],
    [97.9, 4.6],
    [98.3, 0.2],
];

const SHINE: [[f32; 2]; 4] = [[50.0, -16.0], [58.0, -19.8], [67.0, -21.5], [76.0, -20.6]];

#[derive(Clone, Copy, Debug, Default)]
struct Swing {
    now: f32,
    speed: f32,
}

impl Swing {
    fn step(&mut self, force: f32, dt: f32) {
        self.speed += force * dt;
        self.now += self.speed * dt;
    }
}

#[derive(Debug)]
pub struct Lamp {
    size: &'static LampSize,
    pub shown: bool,
    /// The hand that holds the knob.
    pub held: Option<usize>,
    /// The side the cord is on: 1 is right.
    side: f32,
    lit: bool,
    time: f32,
    /// How far everything is up and away, from 0 to 1.
    raised: Swing,
    /// How far the bulb swings, in radians, and how much it glows.
    bulb: Swing,
    glow: Swing,
    end: Vec3,
    end_speed: Vec3,
}

impl Lamp {
    pub(super) fn new(size: &'static LampSize) -> Self {
        Self {
            size,
            shown: false,
            held: None,
            side: 1.0,
            lit: false,
            time: 0.0,
            raised: Swing {
                now: 1.0,
                speed: 0.0,
            },
            bulb: Swing::default(),
            glow: Swing::default(),
            end: Vec3::ZERO,
            end_speed: Vec3::ZERO,
        }
    }

    /// The lamp is dark, and its cord is on `side`.
    pub fn prepare(&mut self, side: f32) {
        self.side = side;
        self.lit = false;
        self.time = 0.0;
    }

    /// Where the knob hangs when nobody pulls it.
    pub fn knob(&self) -> Vec3 {
        vec3(self.size.cord * self.side, self.size.knob_high, CORD_NEAR)
    }

    /// The cord clicks and the lamp is lit.
    pub fn click(&mut self) {
        self.lit = true;
        self.time = 0.0;
        self.bulb.speed += 0.22 * self.side;
    }

    pub(super) fn put_down(&mut self) {
        self.shown = false;
        self.held = None;
    }

    fn seen(&self) -> bool {
        self.shown || self.raised.now < 0.98
    }

    fn lift(&self) -> Vec3 {
        UP * (AWAY * self.raised.now)
    }

    pub(super) fn step(&mut self, hands: &[Hand; 2], dt: f32) {
        if !self.seen() {
            self.lit = false;
            self.glow.now = 0.0;
            self.bulb = Swing::default();
            self.end = self.knob() + self.lift();
            self.end_speed = Vec3::ZERO;
            return;
        }
        self.time += dt;
        let held = self
            .held
            .map(|h| between(&hands[h].bones).sided(hands[h].mirror()));
        let steps = (dt * 240.0).ceil().max(1.0);
        let h = dt / steps;
        for _ in 0..steps as usize {
            let up = if self.shown { 0.0 } else { 1.0 };
            let force = 90.0 * (up - self.raised.now) - 13.0 * self.raised.speed;
            self.raised.step(force, h);
            self.bulb
                .step(-30.0 * self.bulb.now - 1.5 * self.bulb.speed, h);
            let lit = if self.lit { 1.0 } else { 0.0 };
            self.glow
                .step(900.0 * (lit - self.glow.now) - 26.0 * self.glow.speed, h);
            if let Some(at) = held {
                let speed = (at - self.end) * (0.5 / h.max(1e-4));
                self.end_speed = vec3(
                    speed.x.clamp(-0.6, 0.6),
                    speed.y.clamp(-0.6, 0.6),
                    speed.z.clamp(-0.6, 0.6),
                );
                self.end = at;
            } else {
                // The cord is stiff along itself and swings about freely.
                let away = self.knob() + self.lift() - self.end;
                let (loose, stiff) = ((-h * 2.6).exp(), (-h * 13.0).exp());
                let speed = self.end_speed + vec3(away.x * 70.0, away.y * 700.0, away.z * 70.0) * h;
                self.end_speed = vec3(speed.x * loose, speed.y * stiff, speed.z * loose);
                self.end += self.end_speed * h;
            }
        }
    }

    pub(super) fn draw(&self, easel: &mut Easel) {
        if self.seen() {
            self.draw_bulb(easel);
            self.draw_cord(easel);
        }
    }

    fn draw_bulb(&self, easel: &mut Easel) {
        const RAISED: f32 = 0.0009;
        let from = vec3(self.size.bulb * self.side, CEILING, BULB_NEAR) + self.lift();
        let (sin, cos) = self.bulb.now.sin_cos();
        let down = vec3(sin, -cos, 0.0);
        let at = from + down * (CEILING - self.size.socket);
        let holder = Turned::new(easel, at, down, self.size.scale, &HOLDER);
        let glass: Vec<Turn> = spline(&GLASS, 4)
            .into_iter()
            .map(|[u, r]| turn(u, r.max(0.2), Tone::Paper))
            .collect();
        let glass = Turned::new(easel, at, down, self.size.scale, &glass);
        easel.body = Body::Socket;
        holder.fill(easel);
        easel.body = Body::Glass;
        glass.fill(easel);

        let mut wire = vec![from + UP * 0.9];
        wire.extend(trace(5, |u| from.lerp(at, u)));
        easel.line(&easel.in_front(&wire), pen(1.3));
        easel.line(&easel.all_raised(&glass.outline(), RAISED), pen(1.05));
        for edge in [holder.right_edge(), holder.left_edge()] {
            easel.line(&easel.all_raised(&edge, RAISED), pen(0.8));
        }
        easel.line(&easel.all_raised(&holder.arc(3), 0.0012), pen(0.55).paper());

        let middle = at + down * (68.0 * self.size.scale);
        let front = easel.towards(middle);
        let across = down.cross(front).unit();
        let inside = |u: f32, w: f32| {
            at + down * (u * self.size.scale) + across * (w * self.size.scale) + front * 0.0275
        };
        if self.glow.now < 0.5 {
            // The wire in it, which nobody sees in a lamp that is lit.
            for side in [-1.0, 1.0] {
                let leg = [[27.0, 3.6], [44.0, 4.6], [58.0, 8.6]];
                easel.line(&leg.map(|[u, w]| inside(u, w * side)), pen(0.55));
            }
            let coil: Vec<Vec3> = (0..13)
                .map(|i| {
                    let u = if i % 2 == 1 { 62.2 } else { 58.0 };
                    inside(u, -8.6 + 17.2 * i as f32 / 12.0)
                })
                .collect();
            easel.line(&coil, pen(0.6));
        }
        let shine: Vec<Vec3> = spline(&SHINE, 4)
            .into_iter()
            .map(|[u, w]| inside(u, w))
            .collect();
        easel.line(&shine, pen(0.75).tapers());
        if self.glow.now > 0.02 {
            self.draw_rays(easel, middle, down, across);
        }
    }

    fn draw_rays(&self, easel: &mut Easel, middle: Vec3, down: Vec3, across: Vec3) {
        const RAYS: usize = 11;
        let glow = self.glow.now;
        for i in 0..RAYS {
            let turn = -PI * 0.80 + PI * 1.60 * i as f32 / (RAYS - 1) as f32;
            let way = down * turn.cos() + across * turn.sin();
            let flicker = 1.0 + 0.06 * (self.time * 5.0 + i as f32 * 1.7).sin();
            let long = if i % 2 == 1 { 11.0 } else { 18.0 };
            let (from, length) = (
                37.0 * self.size.scale,
                long * self.size.scale * glow * flicker,
            );
            let ray = trace(5, |u| middle + way * (from + length * u));
            easel.line_by(&ray, PropInk::Ink, |u| (1.7 - 1.15 * u) * glow.min(1.0));
        }
    }

    fn draw_cord(&self, easel: &mut Easel) {
        let end = self.end;
        let from = vec3(self.size.cord * self.side, CEILING, CORD_NEAR) + self.lift();
        let bow = if self.held.is_some() {
            0.0
        } else {
            (self.end_speed.x * 0.03).clamp(-0.012, 0.012)
        };
        let to = end + UP * (self.size.knob * 0.9);
        let mut cord = vec![from + UP * 0.9];
        cord.extend(trace(11, |u| {
            from.lerp(to, u) - vec3(bow * (PI * u).sin(), 0.0, 0.0)
        }));
        easel.line(&easel.in_front(&cord), pen(0.85));
        let (across, up) = easel.facing(end);
        let knob = round(16, |a| {
            let (sin, cos) = a.sin_cos();
            end + across * (cos * self.size.knob) + up * (sin * self.size.knob)
        });
        easel.body = Body::Knob;
        easel.fan(easel.raised(end, self.size.knob * 0.4), &knob, Tone::Paper);
        easel.outline(&easel.all_raised(&knob, 0.0012), pen(0.95));
    }
}
