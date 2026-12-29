//! A stretch of the outline as one stroke of the pen: evened out, smoothed, thinned where it ends.

use super::contour::Crossing;
use super::groove::Ring;
use super::{Drawing, LineKind, Sample, direction};
use crate::camera::Camera;
use crate::math::{lerp, smoothstep};
use crate::style::Style;

/// The side of the picture the pen presses harder on: down and a little to the right.
const HEAVY: [f32; 2] = [0.5, -0.86];
const HEAVIER: f32 = 0.30;
/// The ends of a stroke thin out over this many line widths.
const TAPER: f32 = 7.0;
/// Samples along a stroke at most.
const MOST: usize = 1200;
/// How far a stroke comes forward where it is joined to the groove, in metres.
const JOINED_LIFT: f32 = 0.0048;

/// How wide half the line is on the side `across` points to.
pub(super) fn pressed(width: f32, across: [f32; 2]) -> f32 {
    width * (1.0 + HEAVIER * (across[0] * HEAVY[0] + across[1] * HEAVY[1])) * 0.5
}

/// A place where the outline turned hollow for a moment. `cut` says how much the stroke thins out
/// there, 1 for all the way.
#[derive(Clone, Copy)]
pub(super) struct Break {
    pub from: usize,
    pub to: usize,
    pub cut: f32,
    /// Where it is along the stroke, in pixels.
    start: f32,
    end: f32,
    /// How far the two sides ran on past the corner where they cross.
    over_before: f32,
    over_after: f32,
}

impl Break {
    pub fn new(from: usize, to: usize, cut: f32) -> Self {
        Self {
            from,
            to,
            cut,
            start: 0.0,
            end: 0.0,
            over_before: 0.0,
            over_after: 0.0,
        }
    }

    /// The same break between two other points.
    pub fn moved(self, from: usize, to: usize) -> Self {
        Self { from, to, ..self }
    }
}

/// A stretch of the outline to draw. A free end is one where the line stops and thins out.
#[derive(Default)]
pub(super) struct Run {
    pub points: Vec<Crossing>,
    pub breaks: Vec<Break>,
    pub starts_free: bool,
    pub ends_free: bool,
    pub closed: bool,
    /// How its start and its end go on into the ring round the cuff.
    pub joins: [Join; 2],
}

/// How an end of a stroke goes on into another line.
#[derive(Clone, Copy, Default)]
pub(super) struct Join {
    /// How much of it does, 0 for an end that just thins out.
    pub share: f32,
    /// Over how many line widths the rest is thinned.
    pub over: f32,
}

impl Join {
    /// How thick the line is `far` from the end, where it would be `thick` without the join.
    fn thicken(self, thick: f32, far: f32, line: f32) -> f32 {
        if self.share > 0.0 {
            lerp(thick, smoothstep(0.0, line * self.over, far), self.share)
        } else {
            thick
        }
    }
}

type Point = [f32; 2];

fn gap(a: Point, b: Point) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn minus(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot(a: Point, b: Point) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

fn cross(a: Point, b: Point) -> f32 {
    a[0] * b[1] - a[1] * b[0]
}

fn mix(a: Point, b: Point, t: f32) -> Point {
    [lerp(a[0], b[0], t), lerp(a[1], b[1], t)]
}

/// What is left past a corner where two sides of a break cross.
struct Tail {
    points: Vec<TailPoint>,
    length: f32,
    cut: f32,
}

#[derive(Clone, Copy)]
struct TailPoint {
    at: Point,
    depth: f32,
    out: Point,
    mound: f32,
    pen: f32,
}

/// A sample of the evened stroke.
#[derive(Clone, Copy)]
struct Even {
    at: Point,
    depth: f32,
    out: Point,
    mound: f32,
    pen: f32,
    part: u8,
}

pub(super) struct Pen {
    style: Style,
    at: Vec<Point>,
    spare: Vec<Point>,
    moved: Vec<usize>,
    gaps: Vec<f32>,
    slopes: Vec<Point>,
    even: Vec<Even>,
    depths: Vec<f32>,
    bends: Vec<f32>,
    sides: Vec<f32>,
}

impl Pen {
    pub fn new(style: Style) -> Self {
        Self {
            style,
            at: Vec::new(),
            spare: Vec::new(),
            moved: Vec::new(),
            gaps: Vec::new(),
            slopes: Vec::new(),
            even: Vec::new(),
            depths: Vec::new(),
            bends: Vec::new(),
            sides: Vec::new(),
        }
    }

    /// `ring` is the groove round the cuff if one looks along the arm.
    pub fn draw(
        &mut self,
        mut run: Run,
        ring: Option<&mut Ring>,
        camera: &Camera,
        out: &mut Drawing,
    ) {
        let line = camera.line;
        if let Some(ring) = ring {
            ring.take_up(&mut run, line);
        }
        self.at.clear();
        self.at.extend(run.points.iter().map(|c| [c.at.x, c.at.y]));
        let length: f32 = self.at.windows(2).map(|w| gap(w[0], w[1])).sum();
        if self.at.len() < 3 || length < line * 4.0 {
            return;
        }
        self.merge(&mut run, line);
        self.drop_reversals(&mut run, line);
        if self.at.len() < 3 {
            return;
        }
        // The toon glove is round and even. There is nothing to smooth, and it would make corners.
        if self.style == Style::Dress {
            self.smooth();
        }
        let tails = self.trim_corners(&mut run, line);
        if self.at.len() < 3 {
            return;
        }
        let total = self.measure(&mut run);
        // The cuts can leave nothing but points on one spot.
        if total > 1e-3 {
            self.tangents(&run);
            self.even_out(&run, total, line);
            self.lay_down(&run, total, line, out);
        }
        for tail in &tails {
            draw_tail(tail, line, out);
        }
    }

    /// Merge points that crowd together or step back a little: they would tie the tangent in knots.
    fn merge(&mut self, run: &mut Run, line: f32) {
        let m = self.at.len();
        self.moved.clear();
        self.moved.push(0);
        let mut n = 1;
        for i in 1..m {
            let step = minus(self.at[i], self.at[n - 1]);
            let d = step[0].hypot(step[1]);
            let mut keep = d > line * 0.5;
            if keep && n > 1 && d < line * 1.5 {
                keep = dot(step, minus(self.at[n - 1], self.at[n - 2])) >= 0.0;
            }
            let last = i == m - 1;
            if !keep && last && n > 1 {
                n -= 1;
            }
            if keep || last {
                self.at[n] = self.at[i];
                run.points[n] = run.points[i];
                self.moved.push(n);
                n += 1;
            } else {
                self.moved.push(n - 1);
            }
        }
        for b in &mut run.breaks {
            b.from = self.moved[b.from].min(n - 1);
            b.to = self.moved[b.to].min(n - 1);
        }
        self.at.truncate(n);
        run.points.truncate(n);
    }

    fn remove(&mut self, run: &mut Run, from: usize, to: usize) {
        self.at.drain(from..to);
        run.points.drain(from..to);
    }

    /// Where the outline runs along the line of sight its picture goes back on itself. Take that
    /// out.
    fn drop_reversals(&mut self, run: &mut Run, line: f32) {
        let mut i = 1;
        while i + 2 < self.at.len() {
            let [ux, uy] = {
                let u = minus(self.at[i], self.at[i - 1]);
                if u[0].hypot(u[1]) < 1e-6 {
                    i += 1;
                    continue;
                }
                direction(u[0], u[1])
            };
            if dot(minus(self.at[i + 1], self.at[i]), [ux, uy]) >= 0.0 {
                i += 1;
                continue;
            }
            let mut l = 0.0;
            let mut k = i + 1;
            while k < self.at.len() && l < line * 14.0 {
                l += gap(self.at[k], self.at[k - 1]);
                let d = minus(self.at[k], self.at[i]);
                if dot(d, [ux, uy]) > 0.0 {
                    if cross(d, [ux, uy]).abs() < line * 1.2 {
                        self.remove(run, i + 1, k);
                        let cut = k - i - 1;
                        for b in &mut run.breaks {
                            if b.to > i && b.from < k {
                                b.cut = 0.0;
                            }
                            for e in [&mut b.from, &mut b.to] {
                                *e = match *e {
                                    e if e <= i => e,
                                    e if e < k => i,
                                    e => e - cut,
                                };
                            }
                        }
                    }
                    break;
                }
                k += 1;
            }
            i += 1;
        }
    }

    /// Smooth without shrinking: once flat, once back.
    fn smooth(&mut self) {
        let m = self.at.len();
        for share in [0.5, -0.53] {
            self.spare.clone_from(&self.at);
            for i in 1..m - 1 {
                let middle = mix(self.spare[i - 1], self.spare[i + 1], 0.5);
                self.at[i] = mix(self.spare[i], middle, share);
            }
        }
    }

    /// At a break the two sides may run past the corner and cross. Cut them there and join them;
    /// what stuck out is drawn on its own.
    fn trim_corners(&mut self, run: &mut Run, line: f32) -> Vec<Tail> {
        let mut tails = Vec::new();
        let far = line * 7.0;
        for k in 0..run.breaks.len() {
            let Break { from, to, cut, .. } = run.breaks[k];
            let Some((i, j, corner)) = self.crossing(from, to, far) else {
                continue;
            };
            let before = self.snip(run, corner, (i + 1..=from).collect(), cut);
            let after = self.snip(run, corner, (to..=j).rev().collect(), cut);
            run.breaks[k].over_before = before.length;
            run.breaks[k].over_after = after.length;
            tails.extend(
                [before, after]
                    .into_iter()
                    .filter(|t| t.cut > 0.02 && t.points.len() > 1),
            );
            self.at[i + 1] = corner;
            self.remove(run, i + 2, j + 1);
            let gone = j - i - 1;
            run.breaks[k].from = i + 1;
            run.breaks[k].to = i + 1;
            // The cut may reach past the breaks before this one and after it.
            for b in &mut run.breaks {
                for e in [&mut b.from, &mut b.to] {
                    *e = match *e {
                        e if e <= i + 1 => e,
                        e if e <= j => i + 1,
                        e => e - gone,
                    };
                }
            }
        }
        tails
    }

    /// Where a step before `from` crosses a step after `to`, both within `far` pixels of the break.
    fn crossing(&self, from: usize, to: usize, far: f32) -> Option<(usize, usize, Point)> {
        let mut l = 0.0;
        for i in (0..from).rev() {
            if l >= far {
                break;
            }
            let a = minus(self.at[i + 1], self.at[i]);
            l += a[0].hypot(a[1]);
            let mut g = 0.0;
            for j in to..self.at.len() - 1 {
                if g >= far {
                    break;
                }
                let b = minus(self.at[j + 1], self.at[j]);
                g += b[0].hypot(b[1]);
                let d = cross(a, b);
                if d.abs() < 1e-9 {
                    continue;
                }
                let p = minus(self.at[j], self.at[i]);
                let (t, u) = (cross(p, b) / d, cross(p, a) / d);
                if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
                    return Some((i, j, mix(self.at[i], self.at[i + 1], t)));
                }
            }
        }
        None
    }

    /// The points `path`, from a corner out to the tip.
    fn snip(&self, run: &Run, corner: Point, path: Vec<usize>, cut: f32) -> Tail {
        let point = |k: usize, at: Point| {
            let c = &run.points[k];
            TailPoint {
                at,
                depth: c.at.depth,
                out: c.out,
                mound: c.mound,
                pen: c.pen,
            }
        };
        let mut tail = Tail {
            points: path
                .first()
                .map(|&k| point(k, corner))
                .into_iter()
                .collect(),
            length: 0.0,
            cut,
        };
        let mut last = corner;
        for k in path {
            let g = gap(self.at[k], last);
            if g < 0.05 {
                continue;
            }
            tail.length += g;
            last = self.at[k];
            tail.points.push(point(k, last));
        }
        tail
    }

    /// The gaps between the points, where the breaks are along the stroke, and how long it is.
    fn measure(&mut self, run: &mut Run) -> f32 {
        self.gaps.clear();
        self.gaps
            .extend(self.at.windows(2).map(|w| gap(w[0], w[1])));
        for b in &mut run.breaks {
            b.start = self.gaps[..b.from].iter().sum();
            b.end = b.start + self.gaps[b.from..b.to.max(b.from)].iter().sum::<f32>();
        }
        self.gaps.iter().sum()
    }

    /// The direction of the stroke at every point. In the picture the outline is at right angles to
    /// the normal, so that even a coarse one is round; only corners go by their neighbours.
    fn tangents(&mut self, run: &Run) {
        let m = self.at.len();
        self.slopes.clear();
        for k in 0..m {
            let before = match k {
                0 if run.closed => Some((m - 2, self.gaps[m - 2])),
                0 => None,
                _ => Some((k - 1, self.gaps[k - 1])),
            }
            .filter(|b| b.1 > 1e-6);
            let after = if k + 1 < m {
                Some((k + 1, self.gaps[k]))
            } else if run.closed {
                Some((1, self.gaps[0]))
            } else {
                None
            }
            .filter(|a| a.1 > 1e-6);
            let here = self.at[k];
            let slope = |(i, h): (usize, f32), way: f32| {
                let d = minus(self.at[i], here);
                [d[0] / h * way, d[1] / h * way]
            };
            let mut d = match (before, after) {
                (Some(b), Some(a)) => mix(slope(b, -1.0), slope(a, 1.0), b.1 / (b.1 + a.1)),
                (None, Some(a)) => slope(a, 1.0),
                (Some(b), None) => slope(b, -1.0),
                (None, None) => [0.0, 0.0],
            };
            let l = d[0].hypot(d[1]);
            if l > 1e-6 {
                let out = run.points[k].out;
                let mut t = [-out[1], out[0]];
                let mut along = dot(t, d) / l;
                if along < 0.0 {
                    t = [-t[0], -t[1]];
                    along = -along;
                }
                let share = smoothstep(0.80, 0.94, along) * smoothstep(0.75, 0.95, l);
                d = mix(d, t, share);
            }
            self.slopes.push(d);
        }
        for b in &run.breaks {
            let k = b.from;
            if b.over_before + b.over_after > 0.0 && k > 0 && k < m - 1 {
                let span = self.gaps[k] + self.gaps[k - 1];
                let d = minus(self.at[k + 1], self.at[k - 1]);
                let span = if span > 0.0 { span } else { 1.0 };
                self.slopes[k] = [d[0] / span, d[1] / span];
            }
        }
    }

    /// Samples at even distances along the smooth curve through the points.
    fn even_out(&mut self, run: &Run, total: f32, line: f32) {
        let step = (line * 0.45).max(2.0);
        let count = ((total / step).round() as usize + 1).clamp(4, MOST);
        let m = self.at.len();
        self.even.clear();
        let (mut k, mut done) = (0, 0.0);
        for i in 0..count {
            let s = total * i as f32 / (count - 1) as f32;
            while k < m - 2 && done + self.gaps[k] < s {
                done += self.gaps[k];
                k += 1;
            }
            let h = self.gaps[k].max(1e-6);
            let t = ((s - done) / h).clamp(0.0, 1.0);
            let (t2, t3) = (t * t, t * t * t);
            let weights = [
                2.0 * t3 - 3.0 * t2 + 1.0,
                (t3 - 2.0 * t2 + t) * h,
                3.0 * t2 - 2.0 * t3,
                (t3 - t2) * h,
            ];
            let on = |c: usize| {
                self.at[k][c] * weights[0]
                    + self.slopes[k][c] * weights[1]
                    + self.at[k + 1][c] * weights[2]
                    + self.slopes[k + 1][c] * weights[3]
            };
            let (a, b) = (&run.points[k], &run.points[k + 1]);
            self.even.push(Even {
                at: [on(0), on(1)],
                depth: lerp(a.at.depth, b.at.depth, t),
                out: mix(a.out, b.out, t),
                mound: lerp(a.mound, b.mound, t),
                pen: lerp(a.pen, b.pen, t),
                part: if t < 0.5 { a.part } else { b.part },
            });
        }
        // Once more over the even samples, which takes out the corners the mesh leaves.
        for round in 0..12 {
            let share = if round % 2 == 1 { -0.52 } else { 0.5 };
            self.spare.clear();
            self.spare.extend(self.even.iter().map(|e| e.at));
            let first = usize::from(!run.closed);
            for i in first..count - 1 {
                let a = self.spare[if i > 0 { i - 1 } else { count - 2 }];
                let b = self.spare[i + 1];
                self.even[i].at = mix(self.spare[i], mix(a, b, 0.5), share);
            }
            if run.closed {
                self.even[count - 1].at = self.even[0].at;
            }
        }
    }

    /// How heavily each part between two breaks is drawn: a short one on its own is light, one that
    /// is hardly cut off counts its neighbours too.
    fn weights(&self, run: &Run, total: f32, line: f32) -> Vec<f32> {
        let breaks = &run.breaks;
        let n = breaks.len();
        let toon = self.style == Style::Toon;
        let [light, full] = self.style.pick([4.0, 14.0], [8.5, 15.0]);
        let heavy = |long: f32| smoothstep(line * light, line * full, long);
        if run.closed && n == 0 {
            return vec![if toon { heavy(total) } else { 1.0 }];
        }
        let mut parts: Vec<f32> = (0..=n)
            .map(|i| {
                let end = breaks.get(i).map_or(total, |b| b.start);
                let start = if i > 0 { breaks[i - 1].end } else { 0.0 };
                (end - start).max(0.0)
            })
            .collect();
        if run.closed {
            parts[0] += parts[n];
            parts[n] = parts[0];
        }
        (0..=n)
            .map(|i| {
                let mut l = parts[i];
                if run.closed {
                    let left = &breaks[if i > 0 { i - 1 } else { n - 1 }];
                    let right = &breaks[if i < n { i } else { 0 }];
                    l += (1.0 - left.cut) * parts[if i > 0 { i - 1 } else { n - 1 }];
                    l += (1.0 - right.cut) * parts[if i < n { i + 1 } else { 1 }];
                    if toon {
                        l = l.min(total);
                    }
                } else {
                    let mut joined = 1.0;
                    for k in (0..i).rev() {
                        joined *= 1.0 - breaks[k].cut;
                        l += joined * parts[k];
                    }
                    joined = 1.0;
                    for k in i..n {
                        joined *= 1.0 - breaks[k].cut;
                        l += joined * parts[k + 1];
                    }
                }
                let mut weight = heavy(l);
                if i == 0 {
                    weight = weight.max(run.joins[0].share);
                }
                if i == n {
                    weight = weight.max(run.joins[1].share);
                }
                weight
            })
            .collect()
    }

    /// How sharply the line folds back on itself at each sample, 0 to 1; whether it does anywhere.
    fn folds(&mut self, reach: usize) -> bool {
        let n = self.even.len();
        self.bends.clear();
        self.bends.resize(n, 0.0);
        let mut any = false;
        for i in reach..n.saturating_sub(reach) {
            let here = self.even[i].at;
            let before = minus(here, self.even[i - reach].at);
            let after = minus(self.even[i + reach].at, here);
            let l = before[0].hypot(before[1]) * after[0].hypot(after[1]);
            if l > 1e-6 {
                self.bends[i] = 1.0 - smoothstep(-0.85, -0.3, dot(before, after) / l);
                any |= self.bends[i] > 0.02;
            }
        }
        any
    }

    /// Which samples to draw. Where the first or the last bit of a stroke folds back on itself, it
    /// begins at the fold.
    fn unfolded(&self, run: &Run, step: f32, line: f32) -> Option<[usize; 2]> {
        let n = self.even.len();
        if self.style == Style::Dress || run.closed {
            return Some([0, n - 1]);
        }
        let far = (n - 3).min((line * 4.0 / step).round() as usize);
        let folds = |i: usize| {
            let a = minus(self.even[i].at, self.even[i - 2].at);
            let b = minus(self.even[i + 2].at, self.even[i].at);
            dot(a, b) < -0.1 * a[0].hypot(a[1]) * b[0].hypot(b[1])
        };
        let (mut first, mut last) = (0, n - 1);
        if run.starts_free {
            first = (2..=far).rev().find(|&i| folds(i)).unwrap_or(first);
        }
        if run.ends_free {
            last = (n - 1 - far..=n - 3).find(|&i| folds(i)).unwrap_or(last);
        }
        (last >= first + 4).then_some([first, last])
    }

    /// Which side of the way it runs the ink is on at every sample, 1 for the left. Where the
    /// outline turns down into the groove its normal flips but the line goes straight on. The ink
    /// stays on the side of the longer part, or it would tie a knot there.
    fn choose_sides(&mut self, [first, last]: [usize; 2], reach: usize) {
        let n = self.even.len();
        self.sides.clear();
        self.sides.extend((0..n).map(|i| {
            let d = minus(
                self.even[(i + 1).min(n - 1)].at,
                self.even[i.saturating_sub(1)].at,
            );
            if dot([-d[1], d[0]], self.even[i].out) < 0.0 {
                -1.0
            } else {
                1.0
            }
        }));
        for _ in 0..6 {
            let mut shortest: Option<(usize, usize)> = None;
            let mut least = usize::MAX;
            let mut from = first;
            for i in first + 1..=last {
                if self.sides[i] == self.sides[i - 1] {
                    continue;
                }
                let around = i.saturating_sub(reach).max(first)..=(i + reach).min(last);
                if self.bends[around].iter().any(|&b| b > 0.3) {
                    from = i;
                    continue;
                }
                let mut to = i;
                while to < last && self.sides[to + 1] == self.sides[i] {
                    to += 1;
                }
                if i - from < least {
                    least = i - from;
                    shortest = Some((from, i - 1));
                }
                if to - i + 1 < least {
                    least = to - i + 1;
                    shortest = Some((i, to));
                }
                from = i;
            }
            let Some((a, b)) = shortest else {
                break;
            };
            for side in &mut self.sides[a..=b] {
                *side = -*side;
            }
        }
    }

    fn lay_down(&mut self, run: &Run, total: f32, line: f32, out: &mut Drawing) {
        let n = self.even.len();
        let step = total / (n - 1) as f32;
        let taper = line * TAPER;
        let weights = self.weights(run, total, line);
        let Some([first, last]) = self.unfolded(run, step, line) else {
            return;
        };
        let lone = self.style == Style::Toon && !run.closed;
        // A short line that is joined at one end thins out faster at the other one.
        let short = taper.min((total * 0.5).max(line * 1.5));
        let tapers = [
            lerp(taper, short, run.joins[1].share),
            lerp(taper, short, run.joins[0].share),
        ];
        // Along the line of sight the depth changes fast. The nearest one close by keeps the hand
        // from hiding its own line.
        let around = ((line * 2.0 / step).round() as usize).max(1);
        self.depths.clear();
        self.depths.extend((0..n).map(|i| {
            self.even[i.saturating_sub(around)..(i + around + 1).min(n)]
                .iter()
                .fold(f32::MAX, |d, e| d.min(e.depth))
        }));
        let bend = ((line * 1.6 / step).round() as usize).max(1);
        let folded = self.folds(bend);
        if lone {
            self.choose_sides([first, last], bend);
        }
        let fold_reach = (line * 5.5 / step).ceil() as usize;
        let (starts, ends) = (step * first as f32, step * last as f32);
        let mut part = 0;
        for i in first..=last {
            let a = if i > 0 {
                i - 1
            } else if run.closed {
                n - 2
            } else {
                0
            };
            let b = if i + 1 < n {
                i + 1
            } else if run.closed {
                1
            } else {
                n - 1
            };
            let e = self.even[i];
            let d = minus(self.even[b].at, self.even[a].at);
            let [dx, dy] = direction(d[0], d[1]);
            let mut across = [-dy, dx];
            let flipped = if lone {
                self.sides[i] < 0.0
            } else {
                dot(across, e.out) < 0.0
            };
            if flipped {
                across = [dy, -dx];
            }
            let s = step * i as f32;
            let mut thick = 1.0f32;
            if run.starts_free {
                let far = s - starts;
                thick = run.joins[0].thicken(smoothstep(-line * 0.5, tapers[0], far), far, line);
            }
            if run.ends_free {
                let far = ends - s;
                let end = smoothstep(-line * 0.5, tapers[1], far);
                thick = thick.min(run.joins[1].thicken(end, far, line));
            }
            while part < run.breaks.len() && s > run.breaks[part].end {
                part += 1;
            }
            let mut weight = weights[part];
            if let Some(b) = run.breaks.get(part).filter(|b| s > b.start) {
                let t = if b.end > b.start {
                    (s - b.start) / (b.end - b.start)
                } else {
                    0.5
                };
                weight = lerp(weight, weights[part + 1], t);
            }
            for b in &run.breaks {
                let mut d = if s < b.start {
                    b.start - s + b.over_before
                } else if s > b.end {
                    s - b.end + b.over_after
                } else {
                    0.0
                };
                if run.closed {
                    d = d
                        .min((s + total - b.end).abs() + b.over_after)
                        .min((b.start + total - s).abs() + b.over_before);
                }
                if d < taper {
                    thick *= 1.0 - b.cut * (1.0 - smoothstep(-line * 0.5, taper, d));
                }
            }
            if folded {
                let from = i.saturating_sub(fold_reach);
                let to = (i + fold_reach + 1).min(n);
                let mut thin = 1.0f32;
                for (k, &bend) in self.bends[from..to].iter().enumerate() {
                    if bend > 0.02 {
                        let d = (from + k).abs_diff(i) as f32 * step;
                        thin =
                            thin.min(1.0 - bend * (1.0 - smoothstep(-line * 0.5, line * 5.5, d)));
                    }
                }
                thick *= thin;
            }
            // Where it is joined it comes forward a little, or the rolled cuff would eat into it.
            let joined = [(0, s - starts), (1, ends - s)]
                .map(|(end, far)| {
                    run.joins[end].share * (1.0 - smoothstep(line * 2.0, line * 6.0, far))
                })
                .into_iter()
                .fold(0.0, f32::max);
            let half = pressed(line * e.pen * thick * weight, across);
            out.samples.push(Sample {
                joined: joined > 0.02,
                ..outline_sample(
                    &Even {
                        depth: self.depths[i] - JOINED_LIFT * joined,
                        ..e
                    },
                    across,
                    half,
                    line,
                    i == first,
                )
            });
        }
    }
}

/// A sample of the outline. Its inner edge stays on the cloth and it grows outwards.
fn outline_sample(e: &Even, across: Point, half: f32, line: f32, starts: bool) -> Sample {
    let out = half - 0.35;
    let probe = line * 0.65;
    Sample {
        x: e.at[0] + across[0] * out,
        y: e.at[1] + across[1] * out,
        depth: e.depth,
        across,
        half,
        alpha: 1.0,
        kind: LineKind::Outline {
            mound: e.mound,
            part: e.part,
        },
        probe: [
            e.at[0] + across[0] * probe,
            e.at[1] + across[1] * probe,
            e.depth,
        ],
        starts,
        joined: false,
    }
}

fn draw_tail(tail: &Tail, line: f32, out: &mut Drawing) {
    let points = &tail.points;
    let count = ((tail.length / (line * 0.5).max(1.5)).round() as usize + 1).clamp(4, 40);
    let mut even: Vec<Even> = Vec::with_capacity(count);
    let (mut k, mut done) = (0, 0.0);
    for i in 0..count {
        let s = tail.length * i as f32 / (count - 1) as f32;
        let mut h = gap(points[k + 1].at, points[k].at);
        while k + 2 < points.len() && done + h < s {
            done += h;
            k += 1;
            h = gap(points[k + 1].at, points[k].at);
        }
        let t = ((s - done) / if h > 0.0 { h } else { 1.0 }).clamp(0.0, 1.0);
        let (a, b) = (&points[k], &points[k + 1]);
        even.push(Even {
            at: mix(a.at, b.at, t),
            depth: lerp(a.depth, b.depth, t),
            out: mix(a.out, b.out, t),
            mound: lerp(a.mound, b.mound, t),
            pen: lerp(a.pen, b.pen, t),
            part: 0,
        });
    }
    for _ in 0..4 {
        let mut before = even[0].at;
        for i in 1..count - 1 {
            let here = even[i].at;
            even[i].at = mix(here, mix(before, even[i + 1].at, 0.5), 0.5);
            before = here;
        }
    }
    for i in 0..count {
        let d = minus(
            even[(i + 1).min(count - 1)].at,
            even[i.saturating_sub(1)].at,
        );
        let [dx, dy] = direction(d[0], d[1]);
        let mut across = [-dy, dx];
        if dot(across, even[i].out) < 0.0 {
            across = [dy, -dx];
        }
        let left = tail.length * (1.0 - i as f32 / (count - 1) as f32);
        let width = line * even[i].pen * tail.cut * smoothstep(-line * 0.5, line * 7.0, left);
        out.samples.push(outline_sample(
            &even[i],
            across,
            pressed(width, across),
            line,
            i == 0,
        ));
    }
}
