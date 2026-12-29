//! What the things in the hands are drawn with: flat faces in two tones and ink lines over them.

use std::f32::consts::{PI, TAU};

use crate::camera::Camera;
use crate::ink::{Drawing, LineKind, PropInk, Sample};
use crate::math::{Vec3, vec3};
use crate::raster::{Body, Facet, Palette, Rgb, facet};
use crate::skin::CLASSIC;

/// The colours of what the finger wears.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dye {
    Red,
    Grey,
    Yellow,
    Blue,
    Green,
    Pink,
    Sky,
    /// A ruby, from its darkest red to its brightest spot.
    Wine,
    Crimson,
    Rose,
    Blush,
    Gold,
    DarkGold,
    BrightGold,
}

impl Dye {
    const fn rgb(self) -> Rgb {
        match self {
            Self::Red => [0.780, 0.125, 0.165],
            Self::Grey => [0.800, 0.800, 0.765],
            Self::Yellow => [0.960, 0.755, 0.190],
            Self::Blue => [0.170, 0.405, 0.780],
            Self::Green => [0.105, 0.530, 0.345],
            Self::Pink => [0.935, 0.690, 0.690],
            Self::Sky => [0.735, 0.850, 0.930],
            Self::Wine => [0.290, 0.022, 0.070],
            Self::Crimson => [0.560, 0.050, 0.115],
            Self::Rose => [0.925, 0.300, 0.345],
            Self::Blush => [0.995, 0.735, 0.730],
            Self::Gold => [0.905, 0.700, 0.290],
            Self::DarkGold => [0.640, 0.430, 0.140],
            Self::BrightGold => [0.995, 0.905, 0.620],
        }
    }
}

/// The tones of everything that is not a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Paper,
    Ink,
    Dyed(Dye),
}

/// A line: how wide it is, in widths of the outline of the hand, its colour, and whether it
/// gets thin at its ends.
#[derive(Clone, Copy, Debug)]
pub struct Pen {
    width: f32,
    ink: Nib,
    tapers: bool,
}

/// What a line is drawn with.
#[derive(Clone, Copy, Debug)]
enum Nib {
    Ink,
    Paper,
    Grey,
    Dyed(Dye),
}

pub const fn pen(width: f32) -> Pen {
    Pen {
        width,
        ink: Nib::Ink,
        tapers: false,
    }
}

impl Pen {
    pub const fn paper(mut self) -> Self {
        self.ink = Nib::Paper;
        self
    }

    pub const fn grey(mut self) -> Self {
        self.ink = Nib::Grey;
        self
    }

    pub const fn dyed(mut self, dye: Dye) -> Self {
        self.ink = Nib::Dyed(dye);
        self
    }

    pub const fn tapers(mut self) -> Self {
        self.tapers = true;
        self
    }
}

/// Where the faces go.
pub enum Faces<'a> {
    /// Into the picture.
    Picture(&'a mut Vec<Facet>),
    /// Into a list of their corners, for something that has to know where they are.
    Corners(&'a mut Vec<[Vec3; 3]>),
}

pub struct Easel<'a> {
    pub camera: &'a Camera,
    pub palette: &'a Palette,
    pub faces: Faces<'a>,
    /// What the faces belong to.
    pub body: Body,
    pub drawing: &'a mut Drawing,
}

const UP: Vec3 = vec3(0.0, 1.0, 0.0);

impl Easel<'_> {
    /// Half the width of the outline of the hand, in pixels.
    pub fn half_line(&self) -> f32 {
        self.camera.line * 0.5
    }

    /// The unit vector from `p` to the eye.
    pub fn towards(&self, p: Vec3) -> Vec3 {
        (self.camera.eye - p).unit()
    }

    /// `p` moved `by` metres towards the eye.
    pub fn raised(&self, p: Vec3, by: f32) -> Vec3 {
        p + self.towards(p) * by
    }

    pub fn all_raised(&self, points: &[Vec3], by: f32) -> Vec<Vec3> {
        points.iter().map(|&p| self.raised(p, by)).collect()
    }

    /// Two unit vectors across and up for something at `p` that always faces the eye.
    pub fn facing(&self, p: Vec3) -> (Vec3, Vec3) {
        let front = self.towards(p);
        let across = UP.cross(front).unit();
        (across, front.cross(across))
    }

    pub fn triangle(&mut self, a: Vec3, b: Vec3, c: Vec3, tone: Tone) {
        let color = match tone {
            Tone::Paper => self.palette.cloth,
            Tone::Ink => self.palette.ink,
            Tone::Dyed(dye) => self.lit(dye),
        };
        match &mut self.faces {
            Faces::Picture(facets) => facets.push(facet([a, b, c], color, self.body, self.camera)),
            Faces::Corners(corners) => corners.push([a, b, c]),
        }
    }

    /// A colour gets darker with the light in the room, like white cloth does.
    fn lit(&self, dye: Dye) -> Rgb {
        let (lit, white) = (self.palette.cloth, CLASSIC.palette.cloth);
        let mut color = dye.rgb();
        for (c, (lit, white)) in color.iter_mut().zip(lit.into_iter().zip(white)) {
            *c *= lit / white;
        }
        color
    }

    pub fn quad(&mut self, [a, b, c, d]: [Vec3; 4], tone: Tone) {
        self.triangle(a, b, c, tone);
        self.triangle(a, c, d, tone);
    }

    /// Everything between `middle` and the closed line round it.
    pub fn fan(&mut self, middle: Vec3, rim: &[Vec3], tone: Tone) {
        for (i, &p) in rim.iter().enumerate() {
            self.triangle(middle, p, rim[(i + 1) % rim.len()], tone);
        }
    }

    /// The faces between two closed lines with as many points.
    pub fn band(&mut self, a: &[Vec3], b: &[Vec3], tone: Tone) {
        for i in 0..a.len() {
            let j = (i + 1) % a.len();
            self.quad([a[i], a[j], b[j], b[i]], tone);
        }
    }

    /// Rings one on the other, closed at both ends.
    pub fn heap(&mut self, rings: &[Vec<Vec3>], tone: Tone) {
        for pair in rings.windows(2) {
            self.band(&pair[0], &pair[1], tone);
        }
        for ring in [rings.first(), rings.last()].into_iter().flatten() {
            self.fan(middle(ring), ring, tone);
        }
    }

    /// A line through points with half its width in pixels at each of them.
    pub fn stroke(&mut self, points: &[(Vec3, f32)], ink: PropInk) {
        if points.len() < 2 {
            return;
        }
        let seen: Vec<_> = points.iter().map(|&(p, _)| self.camera.see(p)).collect();
        for (i, (s, &(_, half))) in seen.iter().zip(points).enumerate() {
            let before = &seen[i.saturating_sub(1)];
            let after = &seen[(i + 1).min(seen.len() - 1)];
            let (dx, dy) = (after.x - before.x, after.y - before.y);
            let length = dx.hypot(dy);
            let k = if length > 0.0 { 1.0 / length } else { 1.0 };
            self.drawing.samples.push(Sample {
                x: s.x,
                y: s.y,
                depth: s.depth,
                across: [-dy * k, dx * k],
                half: half.max(0.05),
                alpha: 1.0,
                kind: LineKind::Prop(ink),
                probe: [s.x, s.y, s.depth],
                starts: i == 0,
                joined: false,
            });
        }
    }

    pub fn line(&mut self, points: &[Vec3], pen: Pen) {
        let half = self.half_line() * pen.width;
        let last = points.len().saturating_sub(1) as f32;
        let edge = points.len() as f32 * 0.22;
        let stroke: Vec<_> = points
            .iter()
            .enumerate()
            .map(|(i, &p)| {
                let i = i as f32;
                let grown = if pen.tapers {
                    0.25 + 0.75 * (i / edge).min((last - i) / edge).min(1.0).sqrt()
                } else {
                    1.0
                };
                (p, half * grown)
            })
            .collect();
        let ink = match pen.ink {
            Nib::Ink => PropInk::Ink,
            Nib::Paper => PropInk::Paper,
            Nib::Grey => PropInk::Grey,
            Nib::Dyed(dye) => PropInk::Tint(self.lit(dye)),
        };
        self.stroke(&stroke, ink);
    }

    /// A line whose width goes with how far along it is, from 0 to 1.
    pub fn line_by(&mut self, points: &[Vec3], ink: PropInk, width: impl Fn(f32) -> f32) {
        let half = self.half_line();
        let last = points.len().saturating_sub(1).max(1) as f32;
        let stroke: Vec<_> = points
            .iter()
            .enumerate()
            .map(|(i, &p)| (p, half * width(i as f32 / last)))
            .collect();
        self.stroke(&stroke, ink);
    }

    /// A closed line.
    pub fn outline(&mut self, points: &[Vec3], pen: Pen) {
        let round: Vec<Vec3> = points
            .iter()
            .chain(points.iter().take(2))
            .copied()
            .collect();
        self.line(&round, pen);
    }

    /// The part of a line that ends at its last point which is in front of the eye.
    pub fn in_front(&self, points: &[Vec3]) -> Vec<Vec3> {
        const NEAREST: f32 = 0.2;
        let depth = |p: Vec3| self.camera.see(p).depth;
        let mut out = Vec::new();
        for &p in points.iter().rev() {
            let k = depth(p);
            if k >= NEAREST {
                out.push(p);
                continue;
            }
            if let Some(&last) = out.last() {
                let n = depth(last);
                out.push(last.lerp(p, (n - NEAREST) / (n - k)));
            }
            break;
        }
        out.reverse();
        out
    }

    /// The outermost of `points` as they are seen, for things that bulge everywhere.
    pub fn hull(&self, points: impl IntoIterator<Item = Vec3>) -> Vec<Vec3> {
        let mut seen: Vec<([f32; 2], Vec3)> = points
            .into_iter()
            .map(|p| {
                let s = self.camera.see(p);
                ([s.x, s.y], p)
            })
            .collect();
        seen.sort_by(|(a, _), (b, _)| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
        let mut out = half_hull(seen.iter());
        out.extend(half_hull(seen.iter().rev()));
        out
    }
}

fn half_hull<'a>(points: impl Iterator<Item = &'a ([f32; 2], Vec3)>) -> Vec<Vec3> {
    let mut out: Vec<&([f32; 2], Vec3)> = Vec::new();
    for p in points {
        while let [.., a, b] = out[..] {
            let turn =
                (b.0[0] - a.0[0]) * (p.0[1] - a.0[1]) - (b.0[1] - a.0[1]) * (p.0[0] - a.0[0]);
            if turn > 0.0 {
                break;
            }
            out.pop();
        }
        out.push(p);
    }
    out.pop();
    out.into_iter().map(|p| p.1).collect()
}

pub fn middle(points: &[Vec3]) -> Vec3 {
    points.iter().fold(Vec3::ZERO, |a, &p| a + p) * (1.0 / points.len() as f32)
}

/// `count` points of a line that `at` gives from 0 to 1.
pub fn trace(count: usize, at: impl Fn(f32) -> Vec3) -> Vec<Vec3> {
    (0..count)
        .map(|i| at(i as f32 / (count - 1) as f32))
        .collect()
}

/// `count` points of a closed line that `at` gives for the angles of a circle.
pub fn round(count: usize, at: impl Fn(f32) -> Vec3) -> Vec<Vec3> {
    (0..count)
        .map(|i| at(i as f32 / count as f32 * TAU))
        .collect()
}

/// Takes the jitter out of a line that a hand has drawn.
pub fn smooth(points: &mut [Vec3], rounds: usize) {
    for _ in 0..rounds {
        let Some(&first) = points.first() else {
            return;
        };
        let mut before = first;
        for i in 1..points.len().saturating_sub(1) {
            let own = points[i];
            points[i] = own * 0.5 + (before + points[i + 1]) * 0.25;
            before = own;
        }
    }
}

/// A smooth line through `points` with `steps` points for each part.
pub fn spline(points: &[[f32; 2]], steps: usize) -> Vec<[f32; 2]> {
    let mut out = Vec::new();
    let last = points.len() - 1;
    for i in 0..last {
        let (a, b) = (points[i.saturating_sub(1)], points[i]);
        let (c, d) = (points[i + 1], points[(i + 2).min(last)]);
        for j in 0..steps {
            let t = j as f32 / steps as f32;
            out.push([0, 1].map(|k| {
                0.5 * (2.0 * b[k]
                    + (c[k] - a[k]) * t
                    + (2.0 * a[k] - 5.0 * b[k] + 4.0 * c[k] - d[k]) * t * t
                    + (3.0 * b[k] - a[k] - 3.0 * c[k] + d[k]) * t * t * t)
            }));
        }
    }
    out.push(points[last]);
    out
}

/// A number from -1 to 1 that looks random and is always the same for `i` and `j`.
pub fn rough(i: f64, j: f64) -> f32 {
    let v = (i * 127.1 + j * 311.7).sin() * 43_758.545_3;
    ((v - v.floor()) * 2.0 - 1.0) as f32
}

/// The outline of a sheet with round corners, half of it `w` wide and `h` high.
pub fn round_corners(w: f32, h: f32, radius: f32, steps: usize) -> Vec<[f32; 2]> {
    let corners = [
        (w - radius, h - radius),
        (radius - w, h - radius),
        (radius - w, radius - h),
        (w - radius, radius - h),
    ];
    let mut out = Vec::new();
    for (q, (x, y)) in corners.into_iter().enumerate() {
        for i in 0..=steps {
            let (sin, cos) = ((q as f32 + i as f32 / steps as f32) * TAU / 4.0).sin_cos();
            out.push([x + cos * radius, y + sin * radius]);
        }
    }
    out
}

/// One ring of something turned on a lathe: how far along it is, its radius, the tone from here to
/// the next one and how ragged its edge is, in millimetres.
#[derive(Clone, Copy, Debug)]
pub struct Turn {
    pub along: f32,
    pub radius: f32,
    pub tone: Tone,
    pub ragged: f32,
}

pub const fn turn(along: f32, radius: f32, tone: Tone) -> Turn {
    Turn {
        along,
        radius,
        tone,
        ragged: 0.0,
    }
}

struct Row {
    at: Vec3,
    across: Vec3,
    front: Vec3,
    radius: f32,
    ragged: f32,
    tone: Tone,
}

/// The half of a turned thing that faces the eye.
pub struct Turned {
    way: Vec3,
    rows: Vec<Row>,
}

/// Points of half a ring, less one.
const HALF: usize = 8;

impl Turned {
    /// Turned about the line from `from` along `way`; `scale` is the metres of a millimetre.
    pub fn new(easel: &Easel, from: Vec3, way: Vec3, scale: f32, turns: &[Turn]) -> Self {
        let rows = turns
            .iter()
            .map(|t| {
                let at = from + way * (t.along * scale);
                let across = way.cross(easel.towards(at)).unit();
                Row {
                    at,
                    across,
                    front: across.cross(way),
                    radius: t.radius * scale,
                    ragged: t.ragged * scale,
                    tone: t.tone,
                }
            })
            .collect();
        Self { way, rows }
    }

    /// Point `j` of the 16 round ring `i`.
    fn point(&self, i: usize, j: usize) -> Vec3 {
        let row = &self.rows[i];
        let ragged = if row.ragged > 0.0 {
            rough(i as f64, j as f64) * row.ragged
        } else {
            0.0
        };
        let (sin, cos) = (PI * j as f32 / HALF as f32).sin_cos();
        let round = row.across * (cos * row.radius) + row.front * (sin * row.radius);
        row.at + self.way * ragged + round
    }

    /// The half of ring `i` that is seen.
    pub fn arc(&self, i: usize) -> Vec<Vec3> {
        (0..=HALF).map(|j| self.point(i, j)).collect()
    }

    pub fn ring(&self, i: usize) -> Vec<Vec3> {
        (0..HALF * 2).map(|j| self.point(i, j)).collect()
    }

    /// One edge of what is seen, from end to end.
    fn edge(&self, j: usize) -> Vec<Vec3> {
        (0..self.rows.len()).map(|i| self.point(i, j)).collect()
    }

    pub fn right_edge(&self) -> Vec<Vec3> {
        self.edge(0)
    }

    pub fn left_edge(&self) -> Vec<Vec3> {
        self.edge(HALF)
    }

    /// The whole outline: along one edge and back along the other.
    pub fn outline(&self) -> Vec<Vec3> {
        let mut out = self.right_edge();
        out.extend(self.left_edge().into_iter().rev().skip(1));
        out
    }

    /// Whether the end at ring `i` faces the eye.
    pub fn faces(&self, easel: &Easel, i: usize) -> bool {
        self.way.dot(easel.towards(self.point(i, 0))) < 0.0
    }

    /// The point `u` of the way from ring `i` to the next, `round` sixteenths round it.
    pub fn between(&self, i: usize, round: f32, u: f32) -> Vec3 {
        let (sin, cos) = (PI * round / HALF as f32).sin_cos();
        let on = |row: &Row| row.at + (row.across * cos + row.front * sin) * row.radius;
        on(&self.rows[i]).lerp(on(&self.rows[i + 1]), u)
    }

    pub fn fill(&self, easel: &mut Easel) {
        for i in 0..self.rows.len() - 1 {
            let (a, b) = (self.arc(i), self.arc(i + 1));
            for j in 0..HALF {
                easel.quad([a[j], a[j + 1], b[j + 1], b[j]], self.rows[i].tone);
            }
        }
    }
}
