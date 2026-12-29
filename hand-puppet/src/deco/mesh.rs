//! Bent surfaces as nets of points, and how they are drawn: flat faces, and an outline wherever the
//! surface turns away from the eye. The same pen draws them that draws the hand.

use crate::ink::PropInk;
use crate::math::Vec3;
use crate::props::{Easel, Pen, Tone, pen};

/// How far the outlines and the lines on something are in front of it, in metres.
const OUTLINE: f32 = 0.0008;
const DETAIL: f32 = 0.0010;

/// Rows of points. A closed net goes round: the last point of a row is beside its first.
pub struct Net {
    columns: usize,
    points: Vec<Vec3>,
    closed: bool,
}

impl Net {
    fn new(
        rows: usize,
        columns: usize,
        closed: bool,
        mut at: impl FnMut(usize, usize) -> Vec3,
    ) -> Self {
        let mut points = Vec::with_capacity(rows * columns);
        for i in 0..rows {
            for j in 0..columns {
                points.push(at(i, j));
            }
        }
        Self {
            columns,
            points,
            closed,
        }
    }

    pub fn round(rows: usize, columns: usize, at: impl FnMut(usize, usize) -> Vec3) -> Self {
        Self::new(rows, columns, true, at)
    }

    pub fn sheet(rows: usize, columns: usize, at: impl FnMut(usize, usize) -> Vec3) -> Self {
        Self::new(rows, columns, false, at)
    }

    pub fn rows(&self) -> usize {
        self.points.len() / self.columns
    }

    pub fn row(&self, i: usize) -> &[Vec3] {
        &self.points[i * self.columns..][..self.columns]
    }

    fn at(&self, i: usize, j: usize) -> Vec3 {
        self.points[i * self.columns + j]
    }

    /// The column after `j`. The last one of an open net stays where it is.
    fn after(&self, j: usize) -> usize {
        match (j + 1 < self.columns, self.closed) {
            (true, _) => j + 1,
            (false, true) => 0,
            (false, false) => j,
        }
    }

    fn before(&self, j: usize) -> usize {
        match (j, self.closed) {
            (0, true) => self.columns - 1,
            (0, false) => 0,
            _ => j - 1,
        }
    }

    /// The squares of a row.
    fn squares(&self) -> usize {
        if self.closed {
            self.columns
        } else {
            self.columns - 1
        }
    }

    /// How much each point faces the eye, from -1 to 1. Which side is the front depends on the way
    /// the net is laid.
    fn facing(&self, eye: Vec3) -> Vec<f32> {
        let last = self.rows() - 1;
        let mut out = Vec::with_capacity(self.points.len());
        for i in 0..=last {
            for j in 0..self.columns {
                let down = self.at((i + 1).min(last), j) - self.at(i.saturating_sub(1), j);
                let across = self.at(i, self.after(j)) - self.at(i, self.before(j));
                let normal = down.cross(across);
                out.push(normal.dot(eye - self.at(i, j)) / normal.len().max(1e-9));
            }
        }
        out
    }

    /// The lines where the surface turns away from the eye.
    fn outlines(&self, facing: &[f32]) -> Vec<Vec<Vec3>> {
        let (rows, columns) = (self.rows(), self.columns);
        let mut crossings = Crossings::new(rows * columns * 2);
        // Where an edge of a square goes from the front to the back. The first half of the numbers
        // is for the edges along the rows.
        let edge = |i: usize, j: usize, down: bool| {
            let from = i * columns + j;
            let to = if down {
                from + columns
            } else {
                i * columns + self.after(j)
            };
            let (a, b) = (facing[from], facing[to]);
            ((a < 0.0) != (b < 0.0)).then(|| {
                let at = self.points[from].lerp(self.points[to], a / (a - b));
                (from + if down { rows * columns } else { 0 }, at)
            })
        };
        for i in 0..rows - 1 {
            for j in 0..self.squares() {
                let round = [
                    edge(i, j, false),
                    edge(i, self.after(j), true),
                    edge(i + 1, j, false),
                    edge(i, j, true),
                ];
                let mut found = round.into_iter().flatten();
                while let (Some(a), Some(b)) = (found.next(), found.next()) {
                    crossings.join(a, b);
                }
            }
        }
        crossings.lines()
    }
}

/// A point where the surface turns away, and the points of the same line beside it.
struct Crossing {
    at: Vec3,
    beside: [Option<usize>; 2],
    used: bool,
}

/// All crossings of a net, to be joined to lines.
struct Crossings {
    place: Vec<Option<usize>>,
    all: Vec<Crossing>,
}

impl Crossings {
    fn new(edges: usize) -> Self {
        Self {
            place: vec![None; edges],
            all: Vec::new(),
        }
    }

    fn number(&mut self, (edge, at): (usize, Vec3)) -> usize {
        *self.place[edge].get_or_insert_with(|| {
            self.all.push(Crossing {
                at,
                beside: [None; 2],
                used: false,
            });
            self.all.len() - 1
        })
    }

    fn join(&mut self, a: (usize, Vec3), b: (usize, Vec3)) {
        let (a, b) = (self.number(a), self.number(b));
        for (own, other) in [(a, b), (b, a)] {
            let beside = &mut self.all[own].beside;
            beside[usize::from(beside[0].is_some())] = Some(other);
        }
    }

    fn lines(mut self) -> Vec<Vec<Vec3>> {
        let mut out = Vec::new();
        // Lines with ends first: what is left after them are rings.
        for ends in [true, false] {
            for i in 0..self.all.len() {
                let c = &self.all[i];
                if !c.used && (c.beside[1].is_none() || !ends) {
                    self.follow(i, &mut out);
                }
            }
        }
        out
    }

    fn follow(&mut self, first: usize, out: &mut Vec<Vec<Vec3>>) {
        let mut line = Vec::new();
        let mut at = first;
        let closed = loop {
            self.all[at].used = true;
            line.push(self.all[at].at);
            let beside = self.all[at].beside;
            match beside.into_iter().flatten().find(|&n| !self.all[n].used) {
                Some(next) => at = next,
                None => break line.len() > 4 && beside.contains(&Some(first)),
            }
        };
        if line.len() > 2 {
            soften(&mut line, closed);
            if closed {
                line.extend_from_within(..2);
            }
            out.push(line);
        }
    }
}

/// Takes the corners of the net out of a line.
fn soften(line: &mut [Vec3], closed: bool) {
    let n = line.len();
    for _ in 0..2 {
        let old = line.to_vec();
        for i in 0..n {
            if closed || (i > 0 && i + 1 < n) {
                line[i] = (old[(i + n - 1) % n] + old[i] * 2.0 + old[(i + 1) % n]) * 0.25;
            }
        }
    }
}

/// What is drawn on a net besides its faces.
#[derive(Clone, Copy)]
pub struct Edges<'a> {
    pub outline: Pen,
    /// Rows that are lines from end to end.
    pub rows: &'a [usize],
    pub row: Pen,
    /// Outlines that are shorter than so many metres are left out.
    pub least: f32,
}

/// Only outlines, `width` wide.
pub const fn outlined(width: f32) -> Edges<'static> {
    Edges {
        outline: pen(width),
        rows: &[],
        row: pen(width),
        least: 0.0,
    }
}

impl<'a> Edges<'a> {
    pub const fn rows(mut self, rows: &'a [usize]) -> Self {
        self.rows = rows;
        self
    }

    pub const fn outline(mut self, pen: Pen) -> Self {
        self.outline = pen;
        self
    }

    pub const fn least(mut self, metres: f32) -> Self {
        self.least = metres;
        self
    }
}

/// Draws what a finger wears. Everything is a little smaller or larger round one point while it
/// is being put on.
pub struct Tailor<'a, 'b> {
    pub easel: &'a mut Easel<'b>,
    pub middle: Vec3,
    pub scale: f32,
}

impl Tailor<'_, '_> {
    fn put(&self, p: Vec3) -> Vec3 {
        if self.scale == 1.0 {
            p
        } else {
            self.middle + (p - self.middle) * self.scale
        }
    }

    fn put_all(&self, points: &[Vec3]) -> Vec<Vec3> {
        points.iter().map(|&p| self.put(p)).collect()
    }

    /// Whether something at `p` that faces `way` is seen from the front.
    pub fn sees(&self, p: Vec3, way: Vec3) -> bool {
        way.dot(self.easel.towards(self.put(p))) > 0.0
    }

    pub fn fill(&mut self, net: &Net, tone: impl Fn(usize, usize) -> Tone) {
        for i in 0..net.rows() - 1 {
            for j in 0..net.squares() {
                let k = net.after(j);
                let corners = [
                    net.at(i, j),
                    net.at(i, k),
                    net.at(i + 1, k),
                    net.at(i + 1, j),
                ];
                self.easel.quad(corners.map(|p| self.put(p)), tone(i, j));
            }
        }
    }

    /// A net with its outline.
    pub fn net(&mut self, net: &Net, tone: impl Fn(usize, usize) -> Tone, edges: &Edges) {
        self.fill(net, tone);
        self.outline(net, edges);
    }

    fn outline(&mut self, net: &Net, edges: &Edges) -> Vec<f32> {
        let facing = net.facing(self.easel.camera.eye);
        for line in net.outlines(&facing) {
            let length: f32 = line.windows(2).map(|w| (w[1] - w[0]).len()).sum();
            if length > edges.least {
                self.raised(&line, edges.outline, OUTLINE);
            }
        }
        for &i in edges.rows {
            let mut row = net.row(i).to_vec();
            soften(&mut row, net.closed);
            if net.closed {
                row.extend_from_within(..2);
            }
            self.raised(&row, edges.row, OUTLINE);
        }
        facing
    }

    /// A round net whose two ends are closed. The last of them has a line round it.
    pub fn closed_net(&mut self, net: &Net, tone: impl Fn(usize, usize) -> Tone, width: f32) {
        self.fill(net, &tone);
        let last = net.rows() - 1;
        for (i, tone) in [(0, tone(0, 0)), (last, tone(last - 1, 0))] {
            let row = self.put_all(net.row(i));
            let m = row.len();
            for j in 0..m / 2 - 1 {
                let corners = [row[j], row[j + 1], row[m - j - 1], row[(m - j) % m]];
                self.easel.quad(corners, tone);
            }
        }
        self.outline(net, &outlined(width));
        let mut end = net.row(last).to_vec();
        end.extend_from_within(..2);
        self.raised(&end, pen(width), OUTLINE);
    }

    /// A net with thin lines across it where the colour changes, at the rows `bands`.
    pub fn banded_net(
        &mut self,
        net: &Net,
        tone: impl Fn(usize, usize) -> Tone,
        width: f32,
        bands: impl Iterator<Item = usize>,
    ) {
        self.fill(net, tone);
        let facing = self.outline(net, &outlined(width));
        for i in bands {
            let row = net.row(i);
            let facing = &facing[i * net.columns..][..net.columns];
            for side in [1.0, -1.0] {
                let line = one_side(row, facing, side);
                if line.len() > 2 {
                    self.raised(&line, pen(0.45), DETAIL);
                }
            }
        }
    }

    /// A sheet with a line all round it.
    pub fn leaf(&mut self, net: &Net, tone: Tone, width: f32) {
        self.fill(net, |_, _| tone);
        self.outline(net, &outlined(width));
        let last = net.columns - 1;
        let side = |j: usize| (0..net.rows()).map(move |i| net.at(i, j));
        let mut rim: Vec<Vec3> = side(0).collect();
        rim.extend_from_slice(&net.row(net.rows() - 1)[1..last]);
        rim.extend(side(last).rev());
        self.raised(&rim, pen(width), OUTLINE);
    }

    /// A flat shape round `middle`.
    pub fn disc(&mut self, middle: Vec3, rim: &[Vec3], tone: Tone) {
        let rim = self.put_all(rim);
        self.easel.fan(self.put(middle), &rim, tone);
    }

    /// A closed line round a flat shape.
    pub fn rim(&mut self, rim: &[Vec3], width: f32) {
        const RIM: f32 = 0.0006;
        let line = self.easel.all_raised(&self.put_all(rim), RIM);
        self.easel.outline(&line, pen(width));
    }

    pub fn triangle(&mut self, [a, b, c]: [Vec3; 3], tone: Tone) {
        let (a, b, c) = (self.put(a), self.put(b), self.put(c));
        self.easel.triangle(a, b, c, tone);
    }

    /// The line round everything that bulges between `points`.
    pub fn hull(&mut self, points: impl IntoIterator<Item = Vec3>, width: f32) {
        let points: Vec<Vec3> = points.into_iter().map(|p| self.put(p)).collect();
        let hull = self.easel.hull(points);
        let line = self.easel.all_raised(&hull, OUTLINE);
        self.easel.outline(&line, pen(width));
    }

    /// A line on something that has been drawn.
    pub fn line(&mut self, points: &[Vec3], pen: Pen) {
        self.raised(points, pen, DETAIL);
    }

    /// A line whose width goes with how far along it is, from 0 to 1.
    pub fn line_by(&mut self, points: &[Vec3], ink: PropInk, width: impl Fn(f32) -> f32) {
        let line: Vec<Vec3> = points
            .iter()
            .map(|&p| self.easel.raised(self.put(p), DETAIL))
            .collect();
        self.easel.line_by(&line, ink, width);
    }

    /// The same as [`Self::line`] when the side it is on, which faces `way`, is seen.
    pub fn line_on(&mut self, points: &[Vec3], way: Vec3, pen: Pen) {
        if self.sees(points[points.len() / 2], way) {
            self.line(points, pen);
        }
    }

    fn raised(&mut self, points: &[Vec3], pen: Pen, by: f32) {
        let line: Vec<Vec3> = points
            .iter()
            .map(|&p| self.easel.raised(self.put(p), by))
            .collect();
        self.easel.line(&line, pen);
    }
}

/// The first stretch of a ring that is on one side of what is seen.
fn one_side(row: &[Vec3], facing: &[f32], side: f32) -> Vec<Vec3> {
    let n = row.len();
    let on = |j: usize| facing[j % n] * side > 0.0;
    let first = (0..n).find(|&j| on(j) && !on(j + n - 1));
    first.map_or(Vec::new(), |a| {
        (a..a + n)
            .take_while(|&j| on(j))
            .map(|j| row[j % n])
            .collect()
    })
}

/// `|v|` to the power of `by` with the sign of `v`.
pub fn bent(v: f32, by: f32) -> f32 {
    v.abs().powf(by).copysign(v)
}
