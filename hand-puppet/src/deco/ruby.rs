//! A gold ring with a large ruby. Its faces are bright or dark by the way they are turned, and it
//! flashes when one of them throws the light right into the eye.

use std::f32::consts::{PI, TAU};

use super::mesh::{Edges, Net, Tailor, outlined};
use super::seat::Mount;
use crate::finger::IndexFinger;
use crate::ink::PropInk;
use crate::math::{Vec3, smoothstep, vec3};
use crate::props::{Dye, Tone, pen, spline};

/// How far round the finger the stone is.
const ANGLE: f32 = 0.62;
/// Where the light comes from.
const LIGHT: Vec3 = vec3(-0.45, 0.80, 0.55);
/// How high the parts of the stone are: its flat top, the ring of small faces under that, its
/// widest part and its lowest point.
const TOP: f32 = 5.3;
const STAR: f32 = 4.5;
const WAIST: f32 = 2.5;
const TIP: f32 = -1.4;
/// The stone has so many corners.
const N: usize = 8;
const GOLD: Tone = Tone::Dyed(Dye::Gold);

/// The points of the stone.
struct Stone {
    mount: Mount,
    k: f32,
    top: [Vec3; N],
    star: [Vec3; N],
    waist: [Vec3; N],
    /// Between the corners of the waist.
    between: [Vec3; N],
    under: [Vec3; N * 2],
}

/// Which part of the stone a face is on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Above,
    Under,
}

struct Light {
    eye: Vec3,
    key: Vec3,
    /// The face that shines most: how much, and its middle.
    best: (f32, Vec3),
}

fn shade(v: f32, darkest: f32, middle: f32) -> Dye {
    if v > 0.92 {
        Dye::Rose
    } else if v > middle {
        Dye::Red
    } else if v > darkest {
        Dye::Crimson
    } else {
        Dye::Wine
    }
}

impl Stone {
    fn new(finger: &IndexFinger, metal: f32) -> Self {
        let k = finger.fit.size;
        let mut mount = Mount::new(finger, finger.fit.ring, ANGLE);
        mount.high += metal * 0.55;
        let on = |i: f32, wide: f32, high: f32| at(&mount, k, i / N as f32 * TAU + 0.2, wide, high);
        let ring = |shift: f32, wide: f32, high: f32| -> [Vec3; N] {
            std::array::from_fn(|i| on(i as f32 + shift, wide, high))
        };
        Self {
            top: ring(0.0, 0.58, TOP),
            star: ring(0.5, 0.79, STAR),
            waist: ring(0.0, 1.0, WAIST),
            between: ring(0.5, 1.0, WAIST),
            under: std::array::from_fn(|i| on(i as f32 / 2.0, 0.56, 0.35)),
            mount,
            k,
        }
    }

    fn draw(&self, tailor: &mut Tailor, light: &mut Light) {
        use Side::{Above, Under};
        let (t, s, g, h, l) = (
            &self.top,
            &self.star,
            &self.waist,
            &self.between,
            &self.under,
        );
        for i in 0..N {
            let (j, p) = ((i + 1) % N, (i + N - 1) % N);
            self.face(tailor, light, &[t[i], t[j], s[i]], i, Above);
            self.face(tailor, light, &[t[i], s[p], g[i], s[i]], i + 3, Above);
            self.face(tailor, light, &[s[i], g[i], h[i]], i * 2, Above);
            self.face(tailor, light, &[s[i], h[i], g[j]], i * 2 + 1, Above);
            let (a, b, c) = (i * 2, i * 2 + 1, (i * 2 + 2) % (N * 2));
            self.face(tailor, light, &[g[i], h[i], l[b], l[a]], a, Under);
            self.face(tailor, light, &[h[i], g[j], l[c], l[b]], b, Under);
        }
        self.draw_inside(tailor, light);
        let all = [&g[..], h, t, l].into_iter().flatten().copied();
        tailor.hull(all, 1.0);
        self.draw_bright_edge(tailor, light);
    }

    /// The light goes in from the front and turns round on the faces below: when a face is turned
    /// a little, its brightness changes a lot.
    fn face(
        &self,
        tailor: &mut Tailor,
        light: &mut Light,
        corners: &[Vec3],
        id: usize,
        side: Side,
    ) {
        let middle = corners.iter().fold(Vec3::ZERO, |a, &p| a + p) * (1.0 / corners.len() as f32);
        let way = (corners[1] - corners[0])
            .cross(corners[2] - corners[0])
            .unit();
        let inside = self.mount.point(0.0, 0.0, 2.0 * self.k);
        let way = if way.dot(middle - inside) < 0.0 {
            -way
        } else {
            way
        };
        if way.dot(light.eye) < 0.0 {
            return;
        }
        let shine = way.dot((light.eye + light.key).unit());
        let (to_eye, to_light) = (way.dot(light.eye), way.dot(light.key));
        let odd = if id % 2 == 1 { 0.10 } else { -0.10 };
        let glow = 0.5
            + 0.34 * (9.0 * to_eye + 6.0 * to_light + id as f32 * 2.4).sin()
            + 0.30 * to_light
            + odd;
        if side == Side::Above && shine > light.best.0 {
            light.best = (shine, middle);
        }
        let dye = if side == Side::Above && shine > 0.985 {
            Dye::Blush
        } else {
            shade(glow, 0.20, 0.50)
        };
        for pair in corners[1..].windows(2) {
            tailor.triangle([corners[0], pair[0], pair[1]], Tone::Dyed(dye));
        }
    }

    /// Through the flat top the point below and the edges that go to it are seen. The stone bends
    /// the way there, so that the point moves about in it when the hand turns.
    fn draw_inside(&self, tailor: &mut Tailor, light: &Light) {
        const BENDS: f32 = 1.76;
        let out = self.mount.section.back;
        let eye = light.eye;
        if out.dot(eye) <= 0.05 {
            return;
        }
        let k = self.k;
        let aside = eye - out * eye.dot(out);
        let into = aside * (1.0 / BENDS) + out * (1.0 - aside.dot(aside) / 3.1).sqrt();
        let deep = (TOP - TIP) * k * 0.001 / into.dot(out);
        let top = self.mount.point(0.0, 0.0, TOP * k);
        let off = self.mount.point(0.0, 0.0, TIP * k) + into * deep - top;
        let most = 0.34 * 7.7 * k * 0.001;
        let point = top + off * (most / off.len().max(1e-9)).min(1.0);
        let lit = (light.key - out * light.key.dot(out)).unit();
        let sway =
            5.0 * eye.dot(self.mount.section.aside) + 4.0 * eye.dot(self.mount.section.ahead);
        for i in 0..N {
            let (a, b) = (self.top[i], self.top[(i + 1) % N]);
            let middle = a.lerp(b, 0.5);
            let faces = (middle - point).unit().dot(lit);
            for (from, to, q) in [(a, middle, 0.0), (middle, b, 1.0)] {
                let turn = i as f32;
                let inner = 0.5 - 0.42 * faces + 0.36 * (sway + turn * 2.36 + q * 2.9).sin();
                let outer = 0.5 + 0.34 * faces + 0.36 * (1.7 - sway + turn * 1.57 + q * 3.1).sin();
                let (c, d) = (point.lerp(from, 0.56), point.lerp(to, 0.56));
                let [inner, outer] = [inner, outer].map(|v| Tone::Dyed(shade(v, 0.22, 0.52)));
                tailor.triangle([point, c, d], inner);
                tailor.triangle([c, from, to], outer);
                tailor.triangle([c, to, d], outer);
            }
        }
    }

    /// The edges of the top that face the light have a bright line.
    fn draw_bright_edge(&self, tailor: &mut Tailor, light: &Light) {
        let out = self.mount.section.back;
        if out.dot(light.eye) <= 0.1 {
            return;
        }
        let top = self.mount.point(0.0, 0.0, TOP * self.k);
        let lit = (light.key - out * light.key.dot(out)).unit();
        let faces = |i: usize| (self.top[i] - top).unit().dot(lit);
        let m = (1..N).fold(0, |m, i| if faces(i) > faces(m) { i } else { m });
        let t = |by: usize| self.top[(m + by) % N];
        let line = [
            t(N - 2).lerp(t(N - 1), 0.5),
            t(N - 1),
            t(0),
            t(1),
            t(1).lerp(t(2), 0.5),
        ];
        tailor.line(&line, pen(0.5).dyed(Dye::Blush).tapers());
    }
}

/// A point at `angle` round the stone, `wide` of its size from the middle.
fn at(mount: &Mount, k: f32, angle: f32, wide: f32, high: f32) -> Vec3 {
    let (sin, cos) = angle.sin_cos();
    mount.point(cos * 7.7 * k * wide, sin * 7.0 * k * wide, high * k)
}

pub fn draw(tailor: &mut Tailor, finger: &IndexFinger) {
    let k = finger.fit.size;
    let metal = 1.45 * k;
    draw_band(tailor, finger, metal);
    let stone = Stone::new(finger, metal);
    let mut light = Light {
        eye: tailor.easel.towards(stone.mount.point(0.0, 0.0, TOP * k)),
        key: LIGHT.unit(),
        best: (-1.0, Vec3::ZERO),
    };
    stone.draw(tailor, &mut light);
    draw_setting(tailor, &stone);
    draw_flash(tailor, &light, k);
}

/// The ring itself, with a bright line and a dark one round it.
fn draw_band(tailor: &mut Tailor, finger: &IndexFinger, metal: f32) {
    const AROUND: usize = 40;
    let d = finger.fit.ring;
    let section = finger.section(d);
    let on = |i: usize, b: f32, lift: f32| {
        let a = (i % AROUND) as f32 / AROUND as f32 * TAU;
        let off = 0.3 + metal * (0.75 + 0.75 * b.cos()) * 0.8 + lift;
        finger.round(&section, d, a, off, metal * 1.15 * b.sin())
    };
    let net = Net::round(AROUND + 1, 10, |i, j| on(i, j as f32 / 10.0 * TAU, 0.0));
    tailor.net(&net, |_, _| GOLD, &outlined(0.9));
    let lift = 0.12 * finger.fit.size;
    for (b, dye, width) in [(0.62, Dye::BrightGold, 0.75), (-0.80, Dye::DarkGold, 0.70)] {
        let line: Vec<Vec3> = (0..=AROUND).map(|i| on(i, b, lift)).collect();
        tailor.line(&line, pen(width).dyed(dye));
    }
}

/// What holds the stone: a rim round its foot and four claws over its waist.
fn draw_setting(tailor: &mut Tailor, stone: &Stone) {
    const RIM: [[f32; 2]; 4] = [[0.50, -2.6], [0.55, -1.2], [0.66, 0.2], [0.70, 0.9]];
    const CLAW: [[f32; 2]; 5] = [
        [0.60, -1.0],
        [0.86, 1.2],
        [1.05, 2.6],
        [1.01, 3.6],
        [0.86, 4.25],
    ];
    let (mount, k) = (&stone.mount, stone.k);
    let rim = Net::round(RIM.len(), 18, |i, j| {
        let [wide, high] = RIM[i];
        at(mount, k, j as f32 / 18.0 * TAU, wide, high)
    });
    let edges: Edges = outlined(0.8).rows(&[3]);
    tailor.net(&rim, |_, _| GOLD, &edges);
    let way = spline(&CLAW, 3);
    let last = way.len() - 1;
    for i in 0..4 {
        let a = i as f32 / 4.0 * TAU + 0.2 + PI / 4.0;
        let (sin, cos) = a.sin_cos();
        let on = |q: usize| at(mount, k, a, way[q][0], way[q][1]);
        let across = (mount.section.aside * cos - mount.section.ahead * sin).unit();
        let claw = Net::round(way.len(), 8, |q, j| {
            let t = q as f32 / last as f32;
            let round = (1.0 - ((t - 0.8).max(0.0) / 0.2).powi(2)).max(0.05).sqrt();
            let along = on((q + 1).min(last)) - on(q.saturating_sub(1));
            let other = across.cross(along).unit();
            let (sin, cos) = (j as f32 / 8.0 * TAU).sin_cos();
            on(q) + (across * cos + other * sin) * (0.82 * k * round * 0.001)
        });
        tailor.net(&claw, |_, _| GOLD, &outlined(0.6));
    }
}

/// A small star for the moment in which the light goes right into the eye.
fn draw_flash(tailor: &mut Tailor, light: &Light, k: f32) {
    let (shine, spot) = light.best;
    let bright = smoothstep(0.990, 0.9985, shine);
    if bright <= 0.05 {
        return;
    }
    let x = vec3(0.0, 1.0, 0.0).cross(light.eye).unit();
    let y = light.eye.cross(x);
    let middle = spot + light.eye * (1.2 * k * 0.001);
    for (way, long) in [(y, 4.4), (x, 3.2)] {
        let ray: Vec<Vec3> = [-1.0, -0.5, 0.0, 0.5, 1.0]
            .iter()
            .map(|q| middle + way * (q * long * k * bright * 0.001))
            .collect();
        tailor.line_by(&ray, PropInk::Paper, |q| {
            0.95 * (1.0 - (q * 2.0 - 1.0).abs()).powf(1.4)
        });
    }
}
