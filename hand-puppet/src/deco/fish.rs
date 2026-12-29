//! A salted fish that has swallowed the finger. Its tail is cloth.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use super::gaze::Gaze;
use super::lids::{self, Eye, Lid};
use super::mesh::{Net, Tailor, outlined};
use super::mood::Drawn;
use super::ribbon::{Hem, Ribbon, Weave};
use crate::finger::{IndexFinger, Section};
use crate::math::{Vec3, lerp, smoothstep};
use crate::props::{Dye, Tone, pen, spline};

const GREY: Tone = Tone::Dyed(Dye::Grey);
/// How it is turned on the finger, so that one of its sides always faces the eye.
const ANGLE: f32 = -0.70;
/// Slices along the body and points round it.
const SLICES: usize = 29;
const ROUND: usize = 24;
/// Where its eye is: along the body and round it.
const EYE: [f32; 2] = [0.235, 0.34];
const EYE_SIZE: f32 = 0.092;

pub struct Fish {
    /// How much it is pushed together because something is in front of the finger.
    pub soft: f32,
    pub gaze: Gaze,
    /// How the lids are turned on either side, so that they go with up and down in the picture.
    pub tilt: [f32; 2],
    pub tail: Ribbon,
}

pub fn weave(k: f32) -> Weave {
    Weave {
        nodes: 6,
        step: 0.0044 * k,
        half: 0.0105 * k,
        thick: 0.0014 * k,
        weight: 6.0,
        drag: 46.0,
        air: 8.0,
        sticky: 6.0,
        stiff: 0.12,
        wake: 0.7,
        keeps: 1300.0,
    }
}

pub fn hem(finger: &IndexFinger, soft: f32) -> Hem {
    let k = finger.fit.size;
    let end = finger.fit.end + 7.0 * k * (1.0 - 0.7 * soft);
    let section = finger.section(end).turned(ANGLE);
    Hem {
        edge: [-1.0, 0.0, 1.0].map(|x| section.point(0.0, 0.0, x * 10.5 * k)),
        down: section.ahead,
        front: section.back,
    }
}

/// A slice of the body: how far it goes to its back, its belly and its two sides.
struct Slice {
    section: Section,
    ridge: f32,
    belly: f32,
    left: f32,
    right: f32,
}

impl Slice {
    fn point(&self, sin: f32, cos: f32, lift: f32) -> Vec3 {
        let across = if cos > 0.0 { self.left } else { self.right };
        let up = if sin > 0.0 { self.ridge } else { self.belly };
        self.section
            .point(0.0, cos * (across + lift), sin * (up + lift))
    }
}

struct Body<'a> {
    finger: &'a IndexFinger,
    /// Where the mouth and the root of the tail are along the finger.
    from: f32,
    to: f32,
    slices: Vec<Slice>,
}

impl<'a> Body<'a> {
    fn new(finger: &'a IndexFinger, soft: f32) -> Self {
        let fit = finger.fit;
        let (k, end) = (fit.size, fit.end);
        let from = if k > 1.0 { 25.0 } else { 43.0 };
        let to = end + 9.0 * k * (1.0 - 0.6 * soft);
        let slice = |i: usize| {
            let t = i as f32 / (SLICES - 1) as f32;
            let d = lerp(from, to, t);
            let on = d.min(end - 3.0);
            let tip = smoothstep(end - 6.0 * k, to, d);
            let bulge = (PI * (t * 1.02).min(1.0).powf(0.62)).sin();
            let side = |by: f32, more: f32, last: f32| {
                lerp(fit.thickness(on, ANGLE + by) + more * k, last * k, tip)
            };
            Slice {
                section: finger.section(d).turned(ANGLE),
                ridge: side(FRAC_PI_2, 1.6 + 3.8 * bulge, 2.9),
                belly: side(-FRAC_PI_2, 1.4 + 2.8 * bulge, 2.9),
                left: side(0.0, 1.4, 1.4),
                right: side(PI, 1.4, 1.4),
            }
        };
        Self {
            finger,
            from,
            to,
            slices: (0..SLICES).map(slice).collect(),
        }
    }

    fn section(&self, t: f32) -> Section {
        self.finger
            .section(lerp(self.from, self.to, t))
            .turned(ANGLE)
    }

    /// The point `t` of the way from the mouth to the tail and at the angle `a` round the body.
    fn point(&self, t: f32, a: f32, lift: f32) -> Vec3 {
        let y = t.clamp(0.0, 1.0) * (SLICES - 1) as f32;
        let i = (y as usize).min(SLICES - 2);
        let (sin, cos) = a.sin_cos();
        let [p, q] = [i, i + 1].map(|i| self.slices[i].point(sin, cos, lift));
        p.lerp(q, y - i as f32)
    }
}

/// One side of the body with what is on it.
struct Face<'a> {
    body: &'a Body<'a>,
    /// 1 or -1.
    side: f32,
    k: f32,
}

impl Face<'_> {
    fn on(&self, t: f32, x: f32, lift: f32) -> Vec3 {
        let from = if self.side < 0.0 { PI } else { 0.0 };
        self.body.point(t, from + self.side * x, lift * self.k)
    }

    /// How long the eye is round the body.
    fn eye_high(&self) -> f32 {
        EYE_SIZE * if self.k > 1.0 { 4.1 } else { 5.0 }
    }

    fn eye_ring(&self, lift: f32) -> Vec<Vec3> {
        (0..26)
            .map(|i| {
                let (sin, cos) = (i as f32 / 26.0 * TAU).sin_cos();
                let (t, x) = (EYE[0] + cos * EYE_SIZE, EYE[1] + sin * self.eye_high());
                self.on(t, x, lift)
            })
            .collect()
    }

    /// The ways to the tail, up from the belly to the back and out of this side at the eye.
    fn axes(&self) -> [Vec3; 3] {
        let at = self.body.section(EYE[0]);
        let (sin, cos) = EYE[1].sin_cos();
        let up = at.aside * cos - at.back * (self.side * sin);
        let out = self.body.section(0.45).back * self.side;
        [at.ahead, up, out]
    }

    /// 1 when the tail is to the right on this side, and else -1.
    fn hand(&self) -> f32 {
        let [ahead, up, out] = self.axes();
        if ahead.cross(up).dot(out) < 0.0 {
            -1.0
        } else {
            1.0
        }
    }

    fn draw(&self, tailor: &mut Tailor, gaze: &Gaze, tilt: f32) {
        let [_, _, out] = self.axes();
        if !tailor.sees(self.on(EYE[0], EYE[1], 0.72), out) {
            return;
        }
        let white = self.eye_ring(0.6);
        tailor.disc(self.on(EYE[0], EYE[1], 0.72), &white, Tone::Paper);
        self.draw_eye(tailor, gaze, tilt);
        let mut rim = self.eye_ring(0.75);
        rim.extend_from_within(..2);
        tailor.line(&rim, pen(0.85));
        let gill: Vec<Vec3> = (0..9)
            .map(|i| {
                let q = i as f32 / 4.0 - 1.0;
                self.on(0.435 - 0.085 * q * q, q * 1.05, 0.25)
            })
            .collect();
        tailor.line(&gill, pen(0.9).tapers());
        let scales = [
            [0.56, 0.52],
            [0.63, 0.20],
            [0.64, 0.72],
            [0.71, 0.42],
            [0.72, -0.12],
            [0.79, 0.12],
        ];
        for [t, x] in scales {
            let scale = [-1.0, -0.5, 0.0, 0.5, 1.0]
                .map(|q: f32| self.on(t + 0.026 * (1.0 - q * q), x + q * 0.19, 0.25));
            tailor.line(&scale, pen(0.6).tapers());
        }
        self.draw_fin(tailor);
    }

    fn draw_fin(&self, tailor: &mut Tailor) {
        // Along the body, round it, and how far it stands off.
        let corners = [
            [0.475, 0.02],
            [0.555, -0.06],
            [0.635, -0.26],
            [0.672, -0.50],
            [0.600, -0.50],
            [0.520, -0.38],
            [0.470, -0.20],
            [0.475, 0.02],
        ];
        let farthest = corners[3];
        let mut rim: Vec<Vec3> = spline(&corners, 4)
            .into_iter()
            .map(|[t, x]| {
                let near = (t - farthest[0]).hypot((x - farthest[1]) * 0.3) / 0.075;
                self.on(t, x, 1.1 + 1.1 * (1.0 - near).max(0.0))
            })
            .collect();
        rim.pop();
        tailor.disc(self.on(0.56, -0.26, 1.5), &rim, GREY);
        tailor.rim(&rim, 0.85);
        for [t0, x0, t1, x1] in [[0.51, -0.12, 0.60, -0.30], [0.505, -0.22, 0.585, -0.40]] {
            let line = [self.on(t0, x0, 1.7), self.on(t1, x1, 2.0)];
            tailor.line(&line, pen(0.45).tapers());
        }
    }

    /// Only one eye is to be seen, however the fish is turned. That is why its lids go with up and
    /// down in the picture and not with the body.
    fn draw_eye(&self, tailor: &mut Tailor, gaze: &Gaze, tilt: f32) {
        let hand = self.hand();
        let (sin, cos) = tilt.sin_cos();
        let on = |a: f32, b: f32, lift: f32| {
            self.on(
                EYE[0] + (a * cos + b * sin) * hand * EYE_SIZE,
                EYE[1] + (b * cos - a * sin) * self.eye_high(),
                0.7 + lift * 0.62,
            )
        };
        let [ahead, up, _] = self.axes();
        let right = ahead * (cos * hand) - up * sin;
        let above = ahead * (sin * hand) + up * cos;
        let mouth = up * 0.6 - ahead;
        let eye = Eye {
            drawn: if gaze.drawn == Drawn::Wink {
                Drawn::Joy
            } else {
                gaze.drawn
            },
            nose: if mouth.dot(right) < 0.0 { -1.0 } else { 1.0 },
            width: 0.9,
            pupil: if gaze.drawn == Drawn::Heart {
                gaze.heart
            } else {
                0.31 * gaze.pupil
            },
            aspect: 0.8,
            open: gaze.open[0],
            lower: gaze.lower,
            slant: gaze.slant,
            shut: gaze.shut,
            look: [
                0.55 * gaze.look.dot(right),
                (0.45 * gaze.look.dot(above) - 0.06).max(-0.42),
            ],
            lit: gaze.pupil > 1.2,
            shines: false,
            lid: Lid::Cover(GREY),
        };
        lids::draw(tailor, &eye, &on);
    }
}

impl Fish {
    /// Turns the lids with the picture.
    pub fn level(&mut self, finger: &IndexFinger) {
        const FLAT: f32 = 0.25;
        let body = Body::new(finger, self.soft);
        for (tilt, side) in self.tilt.iter_mut().zip([1.0, -1.0]) {
            let face = Face {
                body: &body,
                side,
                k: finger.fit.size,
            };
            let [ahead, up, _] = face.axes();
            if ahead.y.hypot(up.y) > FLAT {
                *tilt = (ahead.y * face.hand()).atan2(up.y);
            }
        }
    }

    pub fn draw(&self, tailor: &mut Tailor, finger: &IndexFinger) {
        let k = finger.fit.size;
        let body = Body::new(finger, self.soft);
        let skin = Net::round(SLICES, ROUND, |i, j| {
            let (sin, cos) = (j as f32 / ROUND as f32 * TAU).sin_cos();
            body.slices[i].point(sin, cos, 0.0)
        });
        tailor.net(&skin, |_, _| GREY, &outlined(1.05));
        let mouth = finger.section(body.from).ahead;
        let lip = Net::round(9, ROUND, |i, j| {
            let (sin, cos) = (i as f32 / 8.0 * PI * 1.25 - 0.4).sin_cos();
            let a = j as f32 / ROUND as f32 * TAU;
            body.point(0.0, a, 1.7 * k * sin) + mouth * ((0.4 - 1.8 * k * cos) * 0.001)
        });
        tailor.net(&lip, |_, _| Tone::Paper, &outlined(0.95).rows(&[0]));
        for (side, tilt) in [1.0, -1.0].into_iter().zip(self.tilt) {
            let face = Face {
                body: &body,
                side,
                k,
            };
            face.draw(tailor, &self.gaze, tilt);
        }
        draw_ridge(tailor, &body, k);
        if self.tail.is_shown() {
            self.draw_tail(tailor, k);
        }
    }

    fn draw_tail(&self, tailor: &mut Tailor, k: f32) {
        let half = |s: f32| 0.26 + 0.74 * s.max(0.0).powf(0.85);
        // Its end is hollow.
        let along = |s: f32, x: f32| s * (0.72 + 0.28 * x.abs().powf(1.2));
        let thick = 0.8 * k;
        let slab = self.tail.slab(16, thick, half, along, |_, _| 0.0);
        tailor.closed_net(&slab, |_, _| GREY, 1.05);
        for x in [-0.70, -0.36, 0.0, 0.36, 0.70] {
            for side in [1.0, -1.0] {
                let ray = [0.34, 0.48, 0.62, 0.76, 0.86].map(|s| {
                    let spot = self.tail.spot(along(s, x), x * half(s));
                    spot.at + spot.front * (side * (thick + 0.3) * 0.001)
                });
                let way = self.tail.spot(0.6, x * 0.7).front * side;
                tailor.line_on(&ray, way, pen(0.45).tapers());
            }
        }
    }
}

/// The fin on its back.
fn draw_ridge(tailor: &mut Tailor, body: &Body, k: f32) {
    let on = |i: f32, q: f32| {
        let t = 0.38 + 0.44 * q;
        let high = i * 6.6 * k * (PI * q.powf(0.62)).sin().max(0.0).powf(0.75);
        let back = i * 4.6 * k * (PI * q).sin();
        let section = body.section(t);
        body.point(t, FRAC_PI_2, -0.8 * k) + (section.aside * high + section.ahead * back) * 0.001
    };
    let net = Net::sheet(4, 17, |i, j| on(i as f32 / 3.0, j as f32 / 16.0));
    tailor.net(&net, |_, _| GREY, &outlined(0.95).rows(&[3]));
    for q in [3.0, 6.0, 9.0, 12.0] {
        let (low, high) = (on(0.0, q / 16.0), on(1.0, q / 16.0));
        let ray = [0.35, 0.65, 0.92].map(|x| low.lerp(high, x));
        tailor.line(&ray, pen(0.45).tapers());
    }
}
