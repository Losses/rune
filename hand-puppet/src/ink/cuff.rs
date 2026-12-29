//! The corners where the outline of the hand meets the cuff of the toon glove. The outline of the
//! palm does not stop there: it turns into the groove and thins out along it, all in one stroke,
//! and the outline of the rolled cuff begins under that stroke.
//!
//! The outline is cut where it goes from the palm over to the cuff. When all pieces are known, the
//! one in front at each corner takes the groove with it and the other one runs up to it.

use super::contour::Crossing;
use super::groove::Arc;
use super::stroke::{Break, Run};
use super::{between, direction};
use crate::camera::Seen;
use crate::math::{lerp, smoothstep};

/// Cloth on the palm's side of the groove is in a zone below this one.
const PALM: f32 = 1.2;

fn far_from(c: &Crossing, at: [f32; 2]) -> f32 {
    between(c.at.x - at[0], c.at.y - at[1])
}

fn step(a: &Crossing, b: &Crossing) -> f32 {
    far_from(a, [b.at.x, b.at.y])
}

fn middle(a: &Crossing, b: &Crossing) -> [f32; 2] {
    [(a.at.x + b.at.x) / 2.0, (a.at.y + b.at.y) / 2.0]
}

/// Where `p` is nearest to the line from `a` to `b`, as a share of it, and how far off.
fn nearest_on(a: [f32; 2], b: [f32; 2], p: [f32; 2]) -> (f32, f32) {
    let u = [b[0] - a[0], b[1] - a[1]];
    let long = u[0] * u[0] + u[1] * u[1];
    let along = (p[0] - a[0]) * u[0] + (p[1] - a[1]) * u[1];
    let t = if long > 0.0 {
        (along / long).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (t, between(a[0] + u[0] * t - p[0], a[1] + u[1] * t - p[1]))
}

/// Where the lines `a` and `b` cross, as a share of either.
fn crossing(a: [[f32; 2]; 2], b: [[f32; 2]; 2]) -> Option<(f32, f32)> {
    let w = [a[1][0] - a[0][0], a[1][1] - a[0][1]];
    let v = [b[1][0] - b[0][0], b[1][1] - b[0][1]];
    let d = v[0] * w[1] - v[1] * w[0];
    if d.abs() < 1e-6 {
        return None;
    }
    let e = [a[0][0] - b[0][0], a[0][1] - b[0][1]];
    let on_b = (e[0] * w[1] - e[1] * w[0]) / d;
    let on_a = (e[0] * v[1] - e[1] * v[0]) / d;
    ((0.0..=1.0).contains(&on_a) && (0.0..=1.0).contains(&on_b)).then_some((on_a, on_b))
}

fn place(c: &Crossing) -> [f32; 2] {
    [c.at.x, c.at.y]
}

fn spot(s: Seen) -> [f32; 2] {
    [s.x, s.y]
}

/// An end of the groove.
struct Corner {
    /// The end of the arc.
    side: usize,
    at: Seen,
    /// The stroke that took the groove with it, near the corner. The other one stops at it.
    path: Vec<Crossing>,
}

/// A piece of the outline between two corners.
struct Piece {
    points: Vec<Crossing>,
    breaks: Vec<Break>,
    /// At its start and at its end: the corner it runs into, whether the line stops there, and
    /// whether it is on the palm's side.
    corners: [Option<usize>; 2],
    free: [bool; 2],
    on_palm: [bool; 2],
}

/// Which end of which piece, 0 for its start.
type PieceEnd = (usize, usize);

/// The points of a piece from one of its ends on.
fn inwards(points: &[Crossing], tail: bool) -> impl Fn(usize) -> Crossing + '_ {
    move |i| points[if tail { points.len() - 1 - i } else { i }]
}

/// The corners of one hand in a picture and the pieces of its outline that go there.
pub(super) struct Cuff<'a> {
    arc: &'a mut Arc,
    corners: Vec<Corner>,
    pieces: Vec<Piece>,
    line: f32,
}

impl<'a> Cuff<'a> {
    pub fn new(arc: &'a mut Arc, line: f32) -> Self {
        let corners = (0..2)
            .filter(|&side| arc.reach[side] > line * 2.0)
            .map(|side| Corner {
                side,
                at: arc.end(side),
                path: Vec::new(),
            })
            .collect();
        Self {
            arc,
            corners,
            pieces: Vec::new(),
            line,
        }
    }

    /// How much a break between `a` and `b` counts: at a corner the line goes through.
    pub fn apart(&self, a: &Crossing, b: &Crossing) -> f32 {
        self.corners.iter().fold(1.0, |least, g| {
            let far = far_from(a, spot(g.at)).max(far_from(b, spot(g.at)));
            least.min(smoothstep(5.0, 9.0, far / self.line))
        })
    }

    fn is_drawn(&self, corner: usize) -> bool {
        self.arc.drawn[self.corners[corner].side]
    }

    fn mark_drawn(&mut self, corner: usize) {
        self.arc.drawn[self.corners[corner].side] = true;
    }

    /// The corner nearest to `p` within `reach` outline widths. `fresh` leaves out drawn ones.
    fn near(&self, p: [f32; 2], reach: f32, fresh: bool) -> Option<usize> {
        let mut best = None;
        let mut least = reach * self.line;
        for (n, g) in self.corners.iter().enumerate() {
            let far = between(g.at.x - p[0], g.at.y - p[1]);
            if far < least && !(fresh && self.is_drawn(n)) {
                (best, least) = (Some(n), far);
            }
        }
        best
    }

    /// Cut a stretch of the outline at the corners and keep the pieces. One that goes nowhere near
    /// a corner is given back.
    pub fn take(&mut self, run: Run) -> Option<Run> {
        if self.corners.is_empty() || run.points.len() < 4 {
            return Some(run);
        }
        let mut ends = [None; 2];
        let mut free = [run.starts_free, run.ends_free];
        let (points, breaks) = if run.closed {
            let Some((k, g)) = self.opening(&run.points) else {
                return Some(run);
            };
            ends = [Some(g); 2];
            free = [false; 2];
            opened(&run, k)
        } else {
            (run.points.clone(), run.breaks.clone())
        };
        let last = points.len() - 1;
        let on_palm = |i: usize| points[i].zone < PALM;
        for (end, i) in [(0, 0), (1, last)] {
            let p = &points[i];
            if ends[end].is_none() && free[end] && p.zone > 0.45 && p.zone < 1.95 {
                ends[end] = self.near(place(p), 7.0, on_palm(i));
            }
        }
        if !run.closed && points.len() > 5 {
            for end in 0..2 {
                if ends[end].is_none() && free[end] {
                    ends[end] = self.crosses_arc(&points, end == 1);
                }
            }
        }
        let mut cuts: Vec<(usize, Option<usize>)> = (0..last)
            .filter(|&i| on_palm(i) != on_palm(i + 1))
            .filter_map(|i| {
                let g = self.near(middle(&points[i], &points[i + 1]), 5.0, false)?;
                Some((i, Some(g)))
            })
            .collect();
        if cuts.is_empty() && ends == [None; 2] {
            return Some(run);
        }
        cuts.push((last, ends[1]));
        let (mut from, mut before) = (0, ends[0]);
        for (to, after) in cuts {
            if to > from {
                self.pieces.push(Piece {
                    points: points[from..=to].to_vec(),
                    breaks: breaks
                        .iter()
                        .filter(|b| b.from >= from && b.to <= to)
                        .map(|b| b.moved(b.from - from, b.to - from))
                        .collect(),
                    corners: [before, after],
                    free: [
                        before.is_none() && free[0] && from == 0,
                        after.is_none() && free[1] && to == last,
                    ],
                    on_palm: [on_palm(from), on_palm(to)],
                });
            }
            (from, before) = (to + 1, after);
        }
        None
    }

    /// Where to cut open a closed outline: after which point, and at which corner.
    fn opening(&self, points: &[Crossing]) -> Option<(usize, usize)> {
        let count = points.len() - 1;
        let over = (0..count).find_map(|i| {
            let (a, b) = (&points[i], &points[i + 1]);
            if (a.zone < PALM) == (b.zone < PALM) {
                return None;
            }
            Some((i, self.near(middle(a, b), 5.0, false)?))
        });
        if over.is_some() {
            return over;
        }
        // All of it is on the cuff and it just touches the end of the groove.
        let mut least = 3.0 * self.line;
        let mut best = None;
        for (n, g) in self.corners.iter().enumerate() {
            for (i, p) in points[..count].iter().enumerate() {
                let far = far_from(p, spot(g.at));
                if far < least {
                    (best, least) = (Some((i, n)), far);
                }
            }
        }
        best
    }

    /// The end is far from a corner but went over the groove on its way. Where the groove is still
    /// thick there, the two are joined. Where it is about to end, the outline ends by itself and
    /// the groove is left out, so that no two tips lie on each other.
    fn crosses_arc(&mut self, points: &[Crossing], tail: bool) -> Option<usize> {
        let zone = inwards(points, tail)(0).zone;
        if !(0.45..PALM).contains(&zone) {
            return None;
        }
        for n in 0..self.corners.len() {
            if self.is_drawn(n) {
                continue;
            }
            let Some((_, far)) = self.touch(points, tail, n) else {
                continue;
            };
            if self.arc.left(self.corners[n].side, far, self.line) > 0.3 {
                return Some(n);
            }
            self.mark_drawn(n);
        }
        None
    }

    /// How far into the groove from a corner is worth looking at.
    fn searched(&self, corner: usize) -> f32 {
        (self.arc.length * 0.35).min(self.arc.reach[self.corners[corner].side])
    }

    /// The part of the arc near a corner: its steps and how far each begins from there.
    fn arc_steps(&self, corner: usize) -> Vec<([[f32; 2]; 2], f32, f32)> {
        let end = self.searched(corner);
        let points: Vec<Seen> = self.arc.from(self.corners[corner].side).collect();
        let mut out = Vec::new();
        let mut far = 0.0;
        for w in points.windows(2) {
            if far >= end {
                break;
            }
            let (a, b) = (spot(w[0]), spot(w[1]));
            let long = between(b[0] - a[0], b[1] - a[1]);
            out.push(([a, b], far, long));
            far += long;
        }
        out
    }

    /// The point of the arc nearest to `p`: how far along from the corner, and how far from `p`.
    fn foot(&self, corner: usize, p: [f32; 2]) -> (f32, f32) {
        let mut best = (0.0, f32::MAX);
        for ([a, b], far, long) in self.arc_steps(corner) {
            let (t, d) = nearest_on(a, b, p);
            if d < best.1 {
                best = (far + t * long, d);
            }
        }
        best
    }

    /// Where the outline, coming from the palm, first touches the groove; what follows are small
    /// folds down into it. How many points there are after that, and how far along the arc it is.
    fn touch(&self, points: &[Crossing], tail: bool, corner: usize) -> Option<(usize, f32)> {
        let at = inwards(points, tail);
        let steps = self.arc_steps(corner);
        let (mut hit, mut gone) = (None, 0.0);
        for i in 0..points.len().saturating_sub(4) {
            if gone >= self.line * 12.0 {
                break;
            }
            let (a, b) = (place(&at(i)), place(&at(i + 1)));
            gone += between(b[0] - a[0], b[1] - a[1]);
            for &(arc, far, long) in &steps {
                if let Some((_, on_arc)) = crossing([a, b], arc) {
                    hit = Some((i + 1, far + on_arc * long));
                }
                let (t, d) = nearest_on(arc[0], arc[1], b);
                if d < self.line * 0.45 {
                    hit = Some((i + 1, far + t * long));
                }
            }
        }
        hit
    }

    /// Join the pieces at the corners and give the strokes back.
    pub fn join(mut self) -> Vec<Run> {
        let line = self.line;
        let span = |points: &[Crossing]| {
            let mut long = 0.0;
            for w in points.windows(2) {
                if long >= line * 6.0 {
                    break;
                }
                long += step(&w[0], &w[1]);
            }
            long
        };
        // A bit that turns down into the groove and comes out again is no outline.
        let mut pieces = std::mem::take(&mut self.pieces);
        pieces.retain(|p| {
            let long = span(&p.points);
            long >= line * 3.0 && (long >= line * 6.0 || p.on_palm == [false; 2])
        });
        let leads: Vec<Option<PieceEnd>> = (0..self.corners.len())
            .map(|n| self.leader(&pieces, n))
            .collect();
        for first in [true, false] {
            for (j, piece) in pieces.iter_mut().enumerate() {
                for t in [1, 0] {
                    let Some(n) = piece.corners[t] else {
                        continue;
                    };
                    if (leads[n] == Some((j, t))) != first {
                        continue;
                    }
                    if first && self.passes(&piece.points, t == 1, n) {
                        piece.corners[t] = None;
                        piece.free[t] = true;
                        continue;
                    }
                    if first {
                        self.lead(piece, t == 1, n);
                    } else {
                        self.follow(piece, t == 1, n);
                    }
                }
            }
        }
        pieces
            .into_iter()
            .filter(|p| p.points.len() > 2)
            .map(|p| {
                let last = p.points.len() - 1;
                Run {
                    breaks: p
                        .breaks
                        .into_iter()
                        .filter(|b| b.from >= 1 && b.to < last)
                        .collect(),
                    points: p.points,
                    starts_free: p.free[0],
                    ends_free: p.free[1],
                    ..Run::default()
                }
            })
            .collect()
    }

    /// The piece that takes the groove with it at a corner: the palm's or the cuff's, whichever is
    /// in front.
    fn leader(&self, pieces: &[Piece], corner: usize) -> Option<PieceEnd> {
        let nearest = |on_palm: bool| {
            let mut best: Option<(PieceEnd, f32)> = None;
            for (j, piece) in pieces.iter().enumerate() {
                for t in 0..2 {
                    if piece.corners[t] != Some(corner) || piece.on_palm[t] != on_palm {
                        continue;
                    }
                    let count = piece.points.len().min(4);
                    let at = inwards(&piece.points, t == 1);
                    let depth = (0..count).map(|i| at(i).at.depth).sum::<f32>() / count as f32;
                    if best.is_none_or(|b| depth < b.1) {
                        best = Some(((j, t), depth));
                    }
                }
            }
            best.map(|b| b.0)
        };
        match (nearest(true), nearest(false)) {
            (Some(palm), Some(cuff)) if !self.is_in_front(pieces, palm, cuff) => Some(cuff),
            (Some(palm), _) => Some(palm),
            (None, cuff) => cuff,
        }
    }

    /// Whether the palm is in front of the cuff where the two lines cross, or at their ends. About
    /// as near counts as in front.
    fn is_in_front(&self, pieces: &[Piece], palm: PieceEnd, cuff: PieceEnd) -> bool {
        let a = inwards(&pieces[palm.0].points, palm.1 == 1);
        let b = inwards(&pieces[cuff.0].points, cuff.1 == 1);
        let mut depths = [a(0).at.depth, b(0).at.depth];
        let mut gone = 0.0;
        for i in 0..pieces[palm.0].points.len() - 1 {
            if gone >= self.line * 10.0 {
                break;
            }
            let (p, q) = (a(i), a(i + 1));
            gone += step(&p, &q);
            let mut other = 0.0;
            for j in 0..pieces[cuff.0].points.len() - 1 {
                if other >= self.line * 10.0 {
                    break;
                }
                let (r, s) = (b(j), b(j + 1));
                other += step(&r, &s);
                let cross = crossing([place(&p), place(&q)], [place(&r), place(&s)]);
                if let Some((on_a, on_b)) = cross {
                    depths = [
                        lerp(p.at.depth, q.at.depth, on_a),
                        lerp(r.at.depth, s.at.depth, on_b),
                    ];
                }
            }
        }
        depths[0] < depths[1] + 0.003
    }

    /// The cloth bulges over the groove, and the outline goes over it without touching the arc. It
    /// ends by itself and covers this end of the groove, which need not be drawn.
    fn passes(&mut self, points: &[Crossing], tail: bool, corner: usize) -> bool {
        if self.is_drawn(corner) || self.touch(points, tail, corner).is_some() {
            return false;
        }
        let (along, off) = self.foot(corner, place(&inwards(points, tail)(0)));
        if off < self.line * 1.7 || along < self.line * 1.5 {
            return false;
        }
        self.mark_drawn(corner);
        self.corners[corner].path = points.to_vec();
        true
    }

    /// Bring the end of a piece forward to `depth` where it is behind that, less and less from
    /// `near` to `far` outline widths off.
    fn pull_forward(&self, piece: &mut Piece, tail: bool, depth: f32, [near, far]: [f32; 2]) {
        let count = piece.points.len();
        let at = |i: usize| if tail { count - 1 - i } else { i };
        let mut gone = 0.0;
        for i in 0..count - 1 {
            if gone >= self.line * far {
                break;
            }
            let share = 1.0 - smoothstep(near, far, gone / self.line);
            let next = piece.points[at(i + 1)];
            let p = &mut piece.points[at(i)];
            if depth < p.at.depth {
                p.at.depth = lerp(p.at.depth, depth, share);
            }
            gone += step(p, &next);
        }
    }

    /// The stroke in front goes on along the groove and gets thinner.
    fn lead(&mut self, piece: &mut Piece, tail: bool, corner: usize) {
        let line = self.line;
        let side = self.corners[corner].side;
        let end = self.corners[corner].at;
        let is_drawn = self.is_drawn(corner);
        let hit = if is_drawn {
            None
        } else {
            self.touch(&piece.points, tail, corner)
        };
        // The last bit is taken back, which spreads out how far the two lines are apart.
        let mut cut = 0;
        {
            let at = inwards(&piece.points, tail);
            let (mut i, mut gone) = (0, 0.0);
            while i + 3 < piece.points.len() && gone < line * 1.1 {
                gone += step(&at(i), &at(i + 1));
                i += 1;
                if gone < line * 1.1 {
                    cut = i;
                }
            }
        }
        self.pull_forward(piece, tail, end.depth, [8.0, 16.0]);
        piece.shorten(tail, hit.map_or(cut, |h| h.0));
        let last = inwards(&piece.points, tail)(0);
        let mut more = Extension::from(last, line);
        if is_drawn {
            more.push(end, last.pen, 0.0);
            piece.extend(tail, more.points);
            return;
        }
        let begins = hit.map_or_else(|| self.foot(corner, place(&last)).0, |h| h.1);
        self.mark_drawn(corner);
        let mut far = 0.0;
        let mut before: Option<Seen> = None;
        for p in self.arc.from(side) {
            if let Some(b) = before {
                far += between(p.x - b.x, p.y - b.y);
            }
            before = Some(p);
            let left = self.arc.left(side, far, line);
            if left < 0.004 {
                break;
            }
            if far >= begins + line * 1.6 {
                more.push(p, last.pen * self.arc.width * left.sqrt(), 0.8);
            }
        }
        let added = more.points.len();
        piece.extend(tail, more.points);
        self.corners[corner].path = around(piece, tail, added, line);
    }

    /// The stroke behind runs up to the one in front and hides its end under the ink of that.
    fn follow(&mut self, piece: &mut Piece, tail: bool, corner: usize) {
        let line = self.line;
        let end = self.corners[corner].at;
        self.pull_forward(piece, tail, end.depth, [1.0, 4.0]);
        let last = inwards(&piece.points, tail)(0);
        let mut more = Extension::from(last, line);
        more.push(end, last.pen, 0.0);
        let path = &self.corners[corner].path;
        if let Some((from_tip, stop)) = stops_at(piece, tail, &more.points, path, line) {
            let cut = from_tip.saturating_sub(more.points.len());
            if cut + 3 <= piece.points.len() {
                piece.shorten(tail, cut);
                let last = inwards(&piece.points, tail)(0);
                more = Extension::from(last, line);
                let at = Seen {
                    x: stop[0],
                    y: stop[1],
                    depth: last.at.depth.min(end.depth),
                };
                more.push(at, last.pen, 0.0);
            }
        }
        piece.extend(tail, more.points);
    }
}

/// A closed outline as an open one that starts after point `k`.
fn opened(run: &Run, k: usize) -> (Vec<Crossing>, Vec<Break>) {
    let count = run.points.len() - 1;
    let turned = |i: usize| (i % count + count - (k + 1) % count) % count;
    let points = (0..count)
        .map(|i| run.points[(k + 1 + i) % count])
        .collect();
    let mut breaks: Vec<Break> = run
        .breaks
        .iter()
        .map(|b| b.moved(turned(b.from), turned(b.to)))
        .filter(|b| b.to >= b.from)
        .collect();
    breaks.sort_by_key(|b| b.from);
    (points, breaks)
}

/// The stroke round a corner, from the piece into the `added` points along the groove.
fn around(piece: &Piece, tail: bool, added: usize, line: f32) -> Vec<Crossing> {
    let at = inwards(&piece.points, tail);
    let count = piece.points.len();
    let mut out = Vec::new();
    let mut gone = 0.0;
    for i in added..count {
        if gone >= line * 10.0 {
            break;
        }
        out.push(at(i));
        if i + 1 < count {
            gone += step(&at(i), &at(i + 1));
        }
    }
    out.reverse();
    gone = 0.0;
    for i in (0..added).rev() {
        if gone >= line * 8.0 {
            break;
        }
        out.push(at(i));
        if i > 0 {
            gone += step(&at(i), &at(i - 1));
        }
    }
    out
}

/// Where the edge of the ink of a piece, coming towards its end, first touches the stroke `path`:
/// how many points from the tip, `added` ones first, and the place.
fn stops_at(
    piece: &Piece,
    tail: bool,
    added: &[Crossing],
    path: &[Crossing],
    line: f32,
) -> Option<(usize, [f32; 2])> {
    if path.is_empty() {
        return None;
    }
    let on = inwards(&piece.points, tail);
    let at = |i: usize| added.get(i).copied().unwrap_or_else(|| on(i - added.len()));
    let count = piece.points.len() + added.len();
    let is_free = |p: [f32; 2], out: [f32; 2]| {
        let mut nearest = (f32::MAX, [0.0, 0.0]);
        for w in path.windows(2) {
            let (a, b) = (place(&w[0]), place(&w[1]));
            let (t, d) = nearest_on(a, b, p);
            if d < nearest.0 {
                let there = [lerp(a[0], b[0], t), lerp(a[1], b[1], t)];
                nearest = (d, direction(there[0] - p[0], there[1] - p[1]));
            }
        }
        let (d, way) = nearest;
        let outwards = (out[0] * way[0] + out[1] * way[1]).max(0.0);
        d >= line * (0.35 + 0.8 * outwards)
    };
    let (mut far, mut gone) = (0, 0.0);
    while far + 2 < count && gone < line * 12.0 {
        gone += step(&at(far), &at(far + 1));
        far += 1;
    }
    for i in (1..=far).rev() {
        let (a, b) = (at(i), at(i - 1));
        let steps = (step(&a, &b) / (line * 0.3)).ceil().max(1.0) as usize;
        for k in 1..=steps {
            let t = k as f32 / steps as f32;
            let p = [lerp(a.at.x, b.at.x, t), lerp(a.at.y, b.at.y, t)];
            let out = [lerp(a.out[0], b.out[0], t), lerp(a.out[1], b.out[1], t)];
            if !is_free(p, out) {
                return Some((i, p));
            }
        }
    }
    None
}

impl Piece {
    /// Takes `count` points off an end. The breaks move along.
    fn shorten(&mut self, tail: bool, count: usize) {
        if tail {
            let left = self.points.len() - count;
            self.points.truncate(left);
            self.breaks.retain(|b| b.to < left);
            return;
        }
        self.points.drain(..count);
        self.breaks.retain_mut(|b| {
            if b.from < count {
                return false;
            }
            b.from -= count;
            b.to -= count;
            true
        });
    }

    /// Adds points to an end, the one next to it first.
    fn extend(&mut self, tail: bool, more: Vec<Crossing>) {
        if tail {
            self.points.extend(more);
            return;
        }
        for b in &mut self.breaks {
            b.from += more.len();
            b.to += more.len();
        }
        self.points.splice(..0, more.into_iter().rev());
    }
}

/// The points a stroke goes on with.
struct Extension {
    points: Vec<Crossing>,
    last: Crossing,
    at: [f32; 2],
    line: f32,
}

impl Extension {
    fn from(last: Crossing, line: f32) -> Self {
        Self {
            points: Vec::new(),
            last,
            at: place(&last),
            line,
        }
    }

    /// Go on to `to`. `inside` says how much of half the line lies on the inner side of it.
    fn push(&mut self, to: Seen, pen: f32, inside: f32) {
        let way = [to.x - self.at[0], to.y - self.at[1]];
        let long = between(way[0], way[1]);
        if long < 0.6 {
            return;
        }
        let mut out = [-way[1] / long, way[0] / long];
        if out[0] * self.last.out[0] + out[1] * self.last.out[1] < 0.0 {
            out = [-out[0], -out[1]];
        }
        let back = self.line * pen * 0.5 * inside;
        self.at = [to.x, to.y];
        self.last = Crossing::drawn(
            Seen {
                x: to.x - out[0] * back,
                y: to.y - out[1] * back,
                ..to
            },
            out,
            pen,
        );
        self.points.push(self.last);
    }
}
