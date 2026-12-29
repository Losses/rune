//! A brush whose hairs drag behind and run dry one by one.

use super::easel::{Easel, Tone, Turn, Turned, pen, rough, smooth, spline, turn};
use super::grow;
use super::sizes::BrushSize;
use crate::hand::{Hand, INDEX, MIDDLE, THUMB};
use crate::ink::PropInk;
use crate::math::Vec3;
use crate::raster::Body;
use crate::rig::{Bones, PALM};
use crate::touch::pad;

/// How far the tip is from the fingers, in millimetres, and where the metal ends.
const LEAD: f32 = 72.0;
const NECK: f32 = 24.0;
const HAIR: f32 = 26.0;
/// How far the ink lasts, in metres.
const LASTS: f32 = 0.37;
/// How many hairs draw.
const HAIRS: usize = 13;
/// The shortest way the tip goes before the stroke gets another point.
const STEP: f32 = 0.0013;

/// The handle from the metal on: distances from the tip and radii.
const HANDLE: [Turn; 11] = [
    turn(24.0, 5.4, Tone::Paper),
    turn(30.0, 5.9, Tone::Paper),
    turn(42.0, 5.0, Tone::Ink),
    turn(50.0, 5.7, Tone::Ink),
    turn(62.0, 6.3, Tone::Ink),
    turn(84.0, 5.6, Tone::Ink),
    turn(120.0, 4.0, Tone::Ink),
    turn(150.0, 2.9, Tone::Paper),
    turn(157.0, 2.6, Tone::Paper),
    turn(160.0, 1.7, Tone::Paper),
    turn(161.2, 0.2, Tone::Paper),
];

/// The hair from the metal to the tip: how far along and the radius.
const TUFT: [[f32; 2]; 9] = [
    [-0.16, 4.4],
    [0.03, 5.5],
    [0.16, 6.6],
    [0.34, 7.4],
    [0.52, 7.0],
    [0.70, 5.2],
    [0.86, 2.9],
    [0.96, 1.0],
    [1.0, 0.15],
];

/// Where the brush is in the fingers, before it is mirrored: its way and the end of the metal.
fn held(bones: &Bones, web: Vec3, scale: f32) -> (Vec3, Vec3) {
    let [thumb, index, middle] = [THUMB, INDEX, MIDDLE].map(|f| pad(bones, f).inside);
    let at = thumb * 0.5 + index * 0.28 + middle * 0.22;
    let way = (bones[PALM].place(web) - at).unit();
    (way, at - way * ((LEAD - NECK) * scale))
}

#[derive(Clone, Copy, Debug)]
struct Dab {
    at: Vec3,
    /// How far the stroke has gone up to here.
    along: f32,
    /// How much ink is left, and how hard the brush is pressed.
    wet: f32,
    press: f32,
}

#[derive(Debug)]
pub struct Brush {
    size: &'static BrushSize,
    /// Where its end lies in the palm.
    web: Vec3,
    pub shown: bool,
    /// The tip is on the paper.
    pub paints: bool,
    hand: usize,
    grown: f32,
    way: Vec3,
    neck: Vec3,
    tip: Option<Vec3>,
    /// Where the tip would be if the hair were stiff.
    stiff: Option<Vec3>,
    bend: Vec3,
    bending: Vec3,
    wet: f32,
    press: f32,
    stroke: Vec<Dab>,
    wiping: bool,
    wiped: f32,
}

impl Brush {
    pub(super) fn new(size: &'static BrushSize, web: Vec3) -> Self {
        Self {
            size,
            web,
            shown: false,
            paints: false,
            hand: 0,
            grown: 0.0,
            way: Vec3::ZERO,
            neck: Vec3::ZERO,
            tip: None,
            stiff: None,
            bend: Vec3::ZERO,
            bending: Vec3::ZERO,
            wet: 0.0,
            press: 0.0,
            stroke: Vec::new(),
            wiping: false,
            wiped: 0.0,
        }
    }

    pub fn take(&mut self, hand: usize) {
        self.hand = hand;
        self.shown = true;
        self.wiping = false;
        self.wiped = 0.0;
        self.stroke.clear();
    }

    /// The tip of the brush in a hand that is posed like this, before it is mirrored.
    pub fn tip_in(&self, bones: &Bones) -> Vec3 {
        let (way, neck) = held(bones, self.web, self.size.scale);
        neck - way * (HAIR * self.size.scale)
    }

    pub fn wipe(&mut self) {
        self.wiping = true;
    }

    pub(super) fn put_down(&mut self) {
        self.shown = false;
        self.paints = false;
        self.wiping = true;
    }

    fn scale(&self) -> f32 {
        self.size.scale * self.grown
    }

    pub(super) fn step(&mut self, hands: &[Hand; 2], dt: f32) {
        grow(&mut self.grown, self.shown, dt, 22.0, 28.0);
        let count = self.stroke.len() as f32;
        if self.wiping && count > 0.0 {
            self.wiped += (count * 1.9).max(8.0) * dt;
            if self.wiped >= count {
                self.stroke.clear();
                self.wiped = 0.0;
                self.wiping = false;
            }
        }
        if self.grown < 0.01 {
            self.tip = None;
            return;
        }
        let hand = &hands[self.hand];
        let side = hand.mirror();
        let scale = self.scale();
        let (way, neck) = held(&hand.bones, self.web, scale);
        self.way = way.sided(side);
        self.neck = neck.sided(side);
        let stiff = self.neck - self.way * (HAIR * scale);
        let was = self.stiff.replace(stiff).unwrap_or(stiff);
        let speed = if dt > 0.0 {
            (stiff - was) * (1.0 / dt)
        } else {
            Vec3::ZERO
        };
        self.drag(speed, dt);
        let tip = stiff + self.bend;
        self.tip = Some(tip);
        if self.paints {
            self.paint(tip, speed.len(), dt);
        }
    }

    /// The hair trails behind the hand on the paper and springs back over it.
    fn drag(&mut self, speed: Vec3, dt: f32) {
        const SPRING: f32 = 26.0;
        let (behind, damping) = if self.paints {
            let k = (0.0105 / speed.len().max(1e-4)).min(0.030);
            (self.way * 0.0035 - speed * k, 0.8)
        } else {
            (Vec3::ZERO, 0.32)
        };
        let steps = (dt * 240.0).ceil().max(1.0);
        let h = dt / steps;
        for _ in 0..steps as usize {
            let force =
                (behind - self.bend) * (SPRING * SPRING) - self.bending * (2.0 * damping * SPRING);
            self.bending += force * h;
            self.bend += self.bending * h;
        }
    }

    fn paint(&mut self, tip: Vec3, speed: f32, dt: f32) {
        let last = self.stroke.last().copied();
        let gone = last.map(|l| (l.at - tip).len());
        if last.is_none() {
            self.wet = 1.0;
            self.press = 1.0;
        }
        if dt > 0.0 {
            let press = (1.22 - speed * 1.5).clamp(0.74, 1.14);
            self.press += (press - self.press) * (1.0 - (-dt * 9.0).exp());
        }
        if gone.is_none_or(|g| g > STEP) {
            let gone = gone.unwrap_or(0.0);
            self.wet -= gone / LASTS;
            self.stroke.push(Dab {
                at: tip,
                along: last.map_or(0.0, |l| l.along) + gone,
                wet: self.wet,
                press: self.press,
            });
        }
    }

    pub(super) fn draw(&self, easel: &mut Easel) {
        if self.stroke.len() > 3 {
            self.draw_stroke(easel);
        }
        if let Some(tip) = self.tip.filter(|_| self.grown >= 0.02) {
            self.draw_brush(easel, tip);
        }
    }

    /// Every hair draws a line of its own. It sets down and runs dry a little earlier or later than
    /// the others, which leaves the white streaks at the end.
    fn draw_stroke(&self, easel: &mut Easel) {
        let half_wide = self.size.wide * 0.5;
        let n = self.stroke.len();
        let mut line: Vec<Vec3> = self.stroke.iter().map(|d| d.at).collect();
        smooth(&mut line, 6);
        let across: Vec<Vec3> = (0..n)
            .map(|i| {
                let along = line[(i + 2).min(n - 1)] - line[i.saturating_sub(2)];
                along.unit().cross(easel.towards(line[i])).unit()
            })
            .collect();
        let end = self.stroke[n - 1].along;
        let px = easel.camera.px_per_metre;
        let (lift, lifted) = if self.paints {
            (0.0035, 0.4)
        } else {
            (0.009, 0.0)
        };
        for j in 0..HAIRS {
            let chance = |k: f64| rough(j as f64, k) * 0.5 + 0.5;
            let aside = (j as f32 + 0.5) / HAIRS as f32 * 2.0 - 1.0;
            let round = 1.0 - (1.0 - aside * aside).max(0.0).sqrt();
            let sets_down = round * half_wide * 0.9 + chance(3.0) * 0.0016;
            let dries = 0.16 + 0.44 * chance(7.0) + 0.06 * aside.abs();
            let first = if self.wiped > 0.0 {
                (self.wiped + chance(11.0) * 10.0) as usize
            } else {
                0
            };
            let mut hair: Vec<(Vec3, f32)> = Vec::new();
            for i in first..n {
                let d = &self.stroke[i];
                let since = d.along - sets_down;
                let spread = (0.35 + d.along / 0.012).min(1.0);
                let ink = ((d.wet - dries) / 0.20).clamp(0.0, 1.0);
                let before_end = end - d.along - round * half_wide * 1.1;
                let lives = (before_end / lift + lifted).clamp(0.0, 1.0);
                let half = half_wide / HAIRS as f32
                    * 1.42
                    * d.press
                    * (0.22 + 0.78 * ink)
                    * (since / 0.004).min(1.0)
                    * (lives * 1.6).min(1.0);
                if since <= 0.0 || ink <= 0.0 || half <= 0.00012 {
                    put(easel, &mut hair);
                    continue;
                }
                let waver = 0.94 + 0.06 * (d.along * 26.0 + 1.0).sin();
                let by = aside * half_wide * 0.94 * spread * d.press * waver;
                let at = easel.raised(line[i] + across[i] * by, 0.0004);
                hair.push((at, half * px));
            }
            put(easel, &mut hair);
        }
    }

    fn draw_brush(&self, easel: &mut Easel, tip: Vec3) {
        const RAISED: f32 = 0.0008;
        let scale = self.scale();
        let from = self.neck - self.way * (NECK * scale);
        let body = Turned::new(easel, from, self.way, scale, &HANDLE);
        easel.body = Body::Brush;
        body.fill(easel);
        // The hair comes out of the metal and bends to where the tip is.
        let bend = self.neck - self.way * (15.0 * scale);
        let tuft: Vec<(Vec3, Vec3)> = spline(&TUFT, 3)
            .into_iter()
            .map(|[u, r]| {
                let v = 1.0 - u;
                let at = self.neck * (v * v) + bend * (2.0 * u * v) + tip * (u * u);
                let along = ((bend - self.neck) * v + (tip - bend) * u).unit();
                let across = along.cross(easel.towards(at)).unit();
                let raised = if u < 0.1 { -0.004 } else { 0.002 };
                (easel.raised(at, raised), across * (r.max(0.0) * scale))
            })
            .collect();
        for pair in tuft.windows(2) {
            let ((a, x), (b, y)) = (pair[0], pair[1]);
            easel.quad([a + x, a - x, b - y, b + y], Tone::Ink);
        }
        for edge in [body.right_edge(), body.left_edge()] {
            easel.line(&easel.all_raised(&edge, RAISED), pen(0.95));
        }
        for (i, width) in [(0, 0.8), (1, 0.55), (2, 0.8), (7, 0.7)] {
            easel.line(&easel.all_raised(&body.arc(i), 0.001), pen(width));
        }
        let edge = |side: f32| tuft[3..].iter().map(move |&(at, x)| at + x * side);
        let outline: Vec<Vec3> = edge(1.0).chain(edge(-1.0).rev().skip(1)).collect();
        easel.line(&easel.all_raised(&outline, RAISED), pen(0.4));
        let shade = [3, 4, 5, 6].map(|i| body.arc(i)[5]);
        easel.line(&easel.all_raised(&shade, 0.001), pen(0.45).grey().tapers());
        for aside in [-0.42, 0.05, 0.46] {
            let hair: Vec<Vec3> = tuft[6..19]
                .iter()
                .enumerate()
                .map(|(i, &(at, x))| at + x * (aside * (1.0 - i as f32 * 0.02)))
                .collect();
            easel.line(&easel.all_raised(&hair, RAISED), pen(0.34).paper().tapers());
        }
    }
}

fn put(easel: &mut Easel, hair: &mut Vec<(Vec3, f32)>) {
    if hair.len() > 2 {
        easel.stroke(hair, PropInk::Ink);
    }
    hair.clear();
}
