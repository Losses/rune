//! A long scarf with red and white stripes. It goes round the finger twice, and its two ends hang
//! out of the knot.

use std::f32::consts::TAU;

use super::mesh::{Net, Tailor, bent, outlined};
use super::ribbon::{Hem, Ribbon, Weave};
use super::seat::{Mount, Turning, wrap};
use crate::finger::{IndexFinger, Section};
use crate::math::{Vec3, smoothstep, vec3};
use crate::props::{Dye, Tone, pen};

const RED: Tone = Tone::Dyed(Dye::Red);
/// Points round the finger.
const AROUND: usize = 48;

pub struct Scarf {
    pub turning: Turning,
    pub ends: [Ribbon; 2],
}

/// Both ends. The second one lies on the first.
pub fn weaves(k: f32) -> [Weave; 2] {
    let first = Weave {
        nodes: 15,
        step: 0.0034 * k,
        half: 0.0049 * k,
        thick: 0.0017 * k,
        weight: 9.8,
        drag: 23.0,
        air: 12.0,
        sticky: 160.0,
        stiff: 0.05,
        wake: 0.6,
        keeps: 0.0,
    };
    let second = Weave {
        nodes: 13,
        drag: 26.0,
        ..first
    };
    [first, second]
}

/// How far the second end lies above the first, in metres.
pub fn lap(k: f32) -> f32 {
    0.0029 * k
}

pub fn hems(finger: &IndexFinger, angle: f32) -> [Hem; 2] {
    let k = finger.fit.size;
    let mount = Mount::new(finger, finger.fit.neck, angle);
    let (ahead, aside) = (mount.section.ahead, mount.section.aside);
    [-1.0, 1.0].map(|q| {
        let from = mount.point(-1.2 * k, q * 1.6 * k, (4.6 + q * 1.1) * k);
        let across = (aside + ahead * (q * 0.35)).unit();
        Hem {
            edge: [-1.0, 0.0, 1.0].map(|x| from + across * (x * 0.0042 * k)),
            down: (aside * (q * 0.35) - ahead).unit(),
            front: mount.section.back,
        }
    })
}

/// Red and white by turns, six points each.
fn band(i: usize, from: usize) -> Tone {
    if (i + from) / 6 % 2 == 1 {
        Tone::Paper
    } else {
        RED
    }
}

/// The sections of the finger where the scarf is, every half millimetre.
struct Neck<'a> {
    finger: &'a IndexFinger,
    first: f32,
    sections: Vec<Section>,
}

impl<'a> Neck<'a> {
    fn new(finger: &'a IndexFinger) -> Self {
        let reach = (6.0 * finger.fit.size).ceil();
        let first = (finger.fit.neck - reach).round();
        Self {
            finger,
            first,
            sections: (0..=(reach * 4.0) as usize)
                .map(|i| finger.section(first + i as f32 * 0.5))
                .collect(),
        }
    }

    /// The point `d` millimetres along the finger at `angle`, `off` from the cloth and `aside`
    /// along the finger.
    fn point(&self, d: f32, angle: f32, off: f32, aside: f32) -> Vec3 {
        let i = ((d - self.first) * 2.0).round();
        let i = (i.max(0.0) as usize).min(self.sections.len() - 1);
        let rest = d - (self.first + i as f32 * 0.5);
        self.finger
            .round(&self.sections[i], d, angle, off, rest + aside)
    }
}

/// One of the two turns round the finger: 1 is the upper one and -1 the lower.
struct Loop<'a> {
    neck: &'a Neck<'a>,
    turn: f32,
    angle: f32,
}

impl Loop<'_> {
    /// The cloth is loose: it is thick here and thin there, pulled together at the knot, and its
    /// folds go out from there.
    fn point(&self, a: f32, b: f32, lift: f32) -> Vec3 {
        let (q, fit) = (self.turn, self.neck.finger.fit);
        let k = fit.size;
        let from = wrap(a - self.angle).abs();
        let thin = 0.50 + 0.50 * smoothstep(-0.9, 0.3, a.sin() + 0.35);
        let pinch = 0.60 + 0.40 * smoothstep(0.15, 1.0, from);
        let rough = 1.0 + 0.09 * (5.0 * a + q * 1.7).sin() + 0.06 * (9.0 * a + q * 0.6).sin();
        let along =
            q * 2.7 + q * 1.3 * (a - self.angle + 0.6 * q).cos() + 0.5 * (3.0 * a + q).sin();
        let r = 2.7 * k * thin * rough;
        let wide = 4.1 * k * pinch * (1.0 + 0.07 * (4.0 * a - q).sin());
        let (sin, cos) = b.sin_cos();
        let pleat = 0.34 * k * thin * (3.0 * b + 4.0 * a * q).sin();
        let pleat = pleat * (1.0 - 0.5 * smoothstep(0.5, 2.2, from)) * cos.max(0.0);
        let over = if q < 0.0 { 0.3 * k } else { 0.8 * k * thin };
        let off = 0.3 + r * (0.75 + 0.85 * bent(cos, 0.8)) + pleat + over + lift;
        self.neck.point(fit.neck + along * k, a, off, wide * sin)
    }

    fn draw(&self, tailor: &mut Tailor) {
        let shift = if self.turn > 0.0 { 3 } else { 0 };
        let net = Net::round(AROUND + 1, 12, |i, j| {
            let a = self.angle + i as f32 / AROUND as f32 * TAU;
            self.point(a, j as f32 / 12.0 * TAU, 0.0)
        });
        let bands = (1..=8).map(|i| i * 6 - shift);
        tailor.banded_net(&net, |i, _| band(i, shift), 0.95, bands);
        let large = self.neck.finger.fit.size > 1.0;
        let folds: &[[f32; 4]] = &[[0.15, 0.55, 0.42, 1.25], [-0.45, -0.25, 0.50, 1.0]];
        for side in [1.0, -1.0] {
            for &[b0, b1, a0, a1] in &folds[..if large { 2 } else { 1 }] {
                let fold: Vec<Vec3> = (0..8)
                    .map(|i| {
                        let t = i as f32 / 7.0;
                        let a = self.angle + side * (a0 + (a1 - a0) * t);
                        self.point(a, b0 + (b1 - b0) * t, 0.25)
                    })
                    .collect();
                tailor.line(&fold, pen(if large { 0.6 } else { 0.5 }).tapers());
            }
        }
    }
}

impl Scarf {
    pub fn draw(&self, tailor: &mut Tailor, finger: &IndexFinger) {
        let neck = Neck::new(finger);
        for turn in [1.0, -1.0] {
            let angle = self.turning.angle;
            Loop {
                neck: &neck,
                turn,
                angle,
            }
            .draw(tailor);
        }
        self.draw_knot(tailor, finger);
        for (q, end) in self.ends.iter().enumerate() {
            if end.is_shown() {
                End {
                    strip: end,
                    number: q,
                    k: finger.fit.size,
                }
                .draw(tailor);
            }
        }
    }

    /// A piece of cloth that comes over the top and holds everything together, wide above and
    /// narrow below, with a few folds where it is pulled tight.
    fn draw_knot(&self, tailor: &mut Tailor, finger: &IndexFinger) {
        let k = finger.fit.size;
        let mount = Mount::new(finger, finger.fit.neck, self.turning.angle);
        let at = |t: f32, a: f32, lift: f32| {
            let end = |by: i32| (1.0 - t.abs().powi(by)).max(0.0004).sqrt();
            let wide = (4.7 + 0.5 * t - 0.9 * t * t) * k * end(5);
            let wide = wide * (1.0 + 0.05 * (3.0 * a + 1.0).sin());
            let deep = 3.3 * k * end(4);
            let (sin, cos) = a.sin_cos();
            let crease = 0.35 * k * (4.0 * a + 0.6).sin() * sin.max(0.0);
            mount.point(
                (t * 5.2 - 0.6 + 0.5 * cos) * k,
                bent(cos, 0.8) * (wide + lift),
                5.0 * k + sin * (deep + lift) + crease,
            )
        };
        let net = Net::round(13, 20, |i, j| {
            at(i as f32 / 6.0 - 1.0, j as f32 / 20.0 * TAU, 0.0)
        });
        tailor.net(&net, |_, _| RED, &outlined(1.0).least(0.005 * k));
        let folds = [
            [2.25, 1.95, 0.70, -0.25],
            [1.62, 1.55, 0.35, -0.80],
            [0.95, 1.22, 0.60, -0.40],
        ];
        for (i, [a0, a1, t0, t1]) in folds.into_iter().enumerate() {
            if k > 1.0 || i != 1 {
                let fold: Vec<Vec3> = (0..7)
                    .map(|i| {
                        let t = i as f32 / 6.0;
                        at(t0 + (t1 - t0) * t, a0 + (a1 - a0) * t, 0.3)
                    })
                    .collect();
                tailor.line(&fold, pen(0.6).tapers());
            }
        }
    }
}

/// An end of the scarf with its fringe.
struct End<'a> {
    strip: &'a Ribbon,
    number: usize,
    k: f32,
}

impl End<'_> {
    fn half(&self, s: f32) -> f32 {
        let wavy = 1.0 + 0.035 * (s * 17.0 + self.number as f32 * 2.0).sin();
        (0.40 + 0.60 * smoothstep(0.0, 0.30, s)) * wavy
    }

    fn fold(&self, s: f32, x: f32) -> f32 {
        let flat = 1.0 - 0.72 * smoothstep(0.05, 0.75, s);
        0.95 * self.k * (x * 5.2 + self.number as f32).cos() * flat
    }

    /// Half its thickness, in millimetres.
    fn thick(&self) -> f32 {
        0.62 * self.k
    }

    /// A point on the front or, with a `side` of -1, on the back.
    fn on(&self, s: f32, x: f32, side: f32) -> Vec3 {
        let spot = self.strip.spot(s, x * self.half(s));
        let round = (1.0 - x.abs().powf(2.8)).max(0.0).sqrt();
        let off = side * (self.thick() * round + 0.3) + self.fold(s, x);
        spot.at + spot.front * (off * 0.001)
    }

    fn draw(&self, tailor: &mut Tailor) {
        let (q, k) = (self.number, self.k);
        let rows = self.strip.weave.nodes * 2 - 1;
        let slab = self.strip.slab(
            rows,
            self.thick(),
            |s| self.half(s),
            |along, _| along,
            |s, x| self.fold(s, x),
        );
        let stripe = |i: usize| {
            if (i + q * 3) / 4 % 2 == 1 {
                Tone::Paper
            } else {
                RED
            }
        };
        tailor.closed_net(&slab, |i, _| stripe(i), 0.9);
        let last = (rows - 1) as f32;
        for i in (4 - q * 3..rows - 1).step_by(4) {
            let s = i as f32 / last;
            for side in [1.0, -1.0] {
                let line = [-0.97, -0.6, -0.3, 0.0, 0.3, 0.6, 0.97].map(|x| self.on(s, x, side));
                tailor.line_on(&line, self.strip.spot(s, 0.0).front * side, pen(0.45));
            }
        }
        let folds: &[[f32; 4]] = &[[-0.34, -0.42, 0.05, 0.50], [0.30, 0.38, 0.04, 0.68]];
        for &[x0, x1, s0, s1] in &folds[if k > 1.0 { 0 } else { 1 }..] {
            for side in [1.0, -1.0] {
                let line: Vec<Vec3> = (0..8)
                    .map(|i| {
                        let t = i as f32 / 7.0;
                        self.on(s0 + (s1 - s0) * t, x0 + (x1 - x0) * t, side)
                    })
                    .collect();
                let way = self.strip.spot(0.3, 0.0).front * side;
                tailor.line_on(&line, way, pen(0.55).tapers());
            }
        }
        self.draw_fringe(tailor);
    }

    /// Every thread hangs for itself.
    fn draw_fringe(&self, tailor: &mut Tailor) {
        let q = self.number as f32;
        for i in 0..7 {
            let i = i as f32;
            let x = i / 6.0 * 1.84 - 0.92;
            let (end, before) = (self.strip.spot(1.0, x).at, self.strip.spot(0.93, x).at);
            let on = (end - before).unit();
            let aside = vec3((i * 2.4 + q).sin() * 0.16, -0.75, (i * 1.7).cos() * 0.16);
            let hangs = (on + aside).unit();
            let long = (4.2 + 0.7 * (i * 3.1 + q).sin()) * self.k * 0.001;
            let thread = [0.0, 0.35, 0.7, 1.0]
                .map(|y: f32| end + (on * (y * (1.0 - 0.5 * y)) + hangs * (0.5 * y * y)) * long);
            tailor.line(&thread, pen(0.75));
        }
    }
}
