//! The groove between the wrist and the rolled cuff of the toon glove. It is drawn as an arc over
//! the side that faces the eye, and grows thin towards its middle. Where its ends meet the outline
//! of the hand one stroke runs through both, see [`super::cuff`]. When the eye looks along the arm
//! all of it can be seen, and it is a ring that the outline is led into.

use super::contour::Crossing;
use super::marks::sample;
use super::stroke::{Break, Join, Run, pressed};
use super::{Drawing, LineKind, Sample, between, direction};
use crate::camera::Seen;
use crate::math::{lerp, smoothstep};

/// Where the arc starts to thin out and where nothing is left of it, in shares of its length.
const THINS: [f32; 2] = [0.03, 0.35];

/// The groove as it is in a picture.
pub enum Groove {
    Arc(Arc),
    Ring(Ring),
}

/// The part of the groove that faces the eye. It has two ends, 0 and 1.
pub struct Arc {
    pub(super) points: Vec<Seen>,
    /// In outline widths.
    pub(super) width: f32,
    /// How far it goes from either end before it turns away, in pixels.
    pub(super) reach: [f32; 2],
    pub(super) length: f32,
    /// Whether the outline has drawn it from this end.
    pub(super) drawn: [bool; 2],
}

/// The whole groove, seen from the end of the arm.
pub struct Ring {
    points: Vec<Seen>,
    /// In outline widths.
    width: f32,
    /// Over how many outline widths an end thins out, 0 for not at all.
    thins: [f32; 2],
    links: Vec<Vec<Inked>>,
}

/// A cross-section of a stroke that leads the outline into the ring.
#[derive(Clone, Copy)]
struct Inked {
    at: Seen,
    half: f32,
}

fn step(a: Seen, b: Seen) -> f32 {
    between(b.x - a.x, b.y - a.y)
}

fn towards(a: Seen, b: Seen, t: f32) -> Seen {
    Seen {
        x: lerp(a.x, b.x, t),
        y: lerp(a.y, b.y, t),
        depth: lerp(a.depth, b.depth, t),
    }
}

/// Twice as many points round the closed line `seen`, smoothed, and how each faces the eye.
fn refined(seen: &[Seen], facing: &[f32]) -> (Vec<Seen>, Vec<f32>) {
    let turns = seen.len() - 1;
    let count = turns * 2;
    let value = |of: &dyn Fn(usize) -> f32, i: usize| {
        let k = i / 2;
        if i.is_multiple_of(2) {
            of(k)
        } else {
            (9.0 * (of(k) + of((k + 1) % turns))
                - of((k + turns - 1) % turns)
                - of((k + 2) % turns))
                / 16.0
        }
    };
    let mut points: Vec<Seen> = (0..count)
        .map(|i| Seen {
            x: value(&|k| seen[k].x, i),
            y: value(&|k| seen[k].y, i),
            depth: value(&|k| seen[k].depth, i),
        })
        .collect();
    let facing = (0..count).map(|i| value(&|k| facing[k], i)).collect();
    for _ in 0..8 {
        let before = points.clone();
        for (i, p) in points.iter_mut().enumerate() {
            let (a, b) = (before[(i + count - 1) % count], before[(i + 1) % count]);
            p.x = before[i].x * 0.5 + (a.x + b.x) * 0.25;
            p.y = before[i].y * 0.5 + (a.y + b.y) * 0.25;
        }
    }
    (points, facing)
}

impl Groove {
    /// What there is to draw of a groove. The first pin is where the last one is.
    pub(super) fn find(seen: &[Seen], facing: &[f32], width: f32, line: f32) -> Option<Self> {
        let (mut points, facing) = refined(seen, facing);
        if facing.iter().all(|&f| f > 0.0) {
            points.push(points[0]);
            return Some(Self::Ring(Ring {
                points,
                width,
                thins: [0.0; 2],
                links: Vec::new(),
            }));
        }
        Arc::find(&points, &facing, width, line).map(Self::Arc)
    }

    /// Draw what the outline has left of it.
    pub fn draw(&self, line: f32, out: &mut Drawing) {
        match self {
            Self::Arc(arc) => arc.draw(line, out),
            Self::Ring(ring) => ring.draw(line, out),
        }
    }
}

impl Arc {
    /// From the point nearest to the eye it goes either way until the last point that can be seen.
    fn find(points: &[Seen], facing: &[f32], width: f32, line: f32) -> Option<Self> {
        let count = points.len() as i32;
        let mut nearest = 0;
        for (i, p) in points.iter().enumerate() {
            if p.depth < points[nearest].depth {
                nearest = i;
            }
        }
        let at = |i: i32| (nearest as i32 + i).rem_euclid(count) as usize;
        let farthest = (count as f32 * 0.30).round() as i32;
        let last = |way: i32| (0..=farthest).rev().find(|&i| facing[at(way * i)] > 0.0);
        let (one, other) = (last(-1), last(1));
        if one.is_none() && other.is_none() {
            return None;
        }
        // Where it goes over the edge of the cloth, between a point that can be seen and the next.
        let edge = |i: i32, o: i32| {
            let (p, q) = (at(i), at(o));
            (facing[q] <= 0.0)
                .then(|| towards(points[p], points[q], facing[p] / (facing[p] - facing[q])))
        };
        let (from, to) = (-one.unwrap_or(0), other.unwrap_or(0));
        let mut path: Vec<Seen> = Vec::new();
        if one.is_some() {
            path.extend(edge(from, from - 1));
        }
        let head = path.len();
        path.extend((from..=to).map(|i| points[at(i)]));
        if other.is_some() {
            path.extend(edge(to, to + 1));
        }
        let steps: Vec<f32> = path.windows(2).map(|w| step(w[0], w[1])).collect();
        let mut reach = [0.0; 2];
        if one.is_some() {
            let mut e = from;
            while e < to && facing[at(e + 1)] > 0.0 {
                e += 1;
            }
            reach[0] = steps[..head + (e - from) as usize].iter().sum();
        }
        if other.is_some() {
            let mut e = to;
            while e > from && facing[at(e - 1)] > 0.0 {
                e -= 1;
            }
            reach[1] = steps[head + (e - from) as usize..].iter().sum();
        }
        let length: f32 = steps.iter().sum();
        (length > line * 3.0).then_some(Self {
            points: path,
            width,
            reach,
            length,
            drawn: [false; 2],
        })
    }

    /// How much of its width is left `far` pixels from the end `side`.
    pub(super) fn left(&self, side: usize, far: f32, line: f32) -> f32 {
        let thinned = 1.0 - smoothstep(THINS[0], THINS[1], far / self.length);
        let reach = self.reach[side];
        let turned = if reach < self.length - 1.0 {
            smoothstep(0.0, line * 5.0, reach - far)
        } else {
            1.0
        };
        ((thinned * turned - 0.05) / 0.95).max(0.0)
    }

    /// Its points from the end `side` on.
    pub(super) fn from(&self, side: usize) -> impl Iterator<Item = Seen> + '_ {
        let last = self.points.len() - 1;
        (0..=last).map(move |i| self.points[if side == 0 { i } else { last - i }])
    }

    pub(super) fn end(&self, side: usize) -> Seen {
        self.points[if side == 0 { 0 } else { self.points.len() - 1 }]
    }

    fn draw(&self, line: f32, out: &mut Drawing) {
        let half = line * 0.5 * self.width;
        let (mut far, mut lifted) = (0.0, true);
        for i in 0..self.points.len() {
            if i > 0 {
                far += step(self.points[i - 1], self.points[i]);
            }
            let back = self.length - far;
            let side = usize::from(far >= back);
            let left = self.left(side, far.min(back), line);
            if left < 0.01 || self.drawn[side] {
                lifted = true;
                continue;
            }
            let ends = smoothstep(-0.1, 7.0, far / line).min(smoothstep(-0.1, 7.0, back / line));
            out.samples.push(Sample {
                starts: lifted,
                ..sample(
                    &self.points,
                    i,
                    (half * left.sqrt() * ends).max(0.05),
                    (left * 8.0).min(1.0),
                    LineKind::Groove,
                )
            });
            lifted = false;
        }
    }
}

/// A place where a line meets the ring.
#[derive(Clone, Copy)]
struct Meeting {
    /// How far along the line, in lengths of its direction.
    along: f32,
    at: usize,
    end: Option<End>,
}

/// An end of the ring that a line meets, or the straight line on from there.
#[derive(Clone, Copy)]
struct End {
    /// The way the ring goes from there.
    heading: [f32; 2],
    /// How far past the end the line meets it, in pixels.
    past: f32,
}

/// The middle of the ink of a stroke from its tip backwards.
struct Tip {
    at: Vec<[f32; 2]>,
    far: Vec<f32>,
}

impl Tip {
    fn new(points: impl Iterator<Item = Crossing>, line: f32) -> Self {
        let mut out = Self {
            at: Vec::new(),
            far: Vec::new(),
        };
        let mut far = 0.0;
        for c in points {
            if far >= line * 5.5 {
                break;
            }
            let half = pressed(line * c.pen, c.out) - 0.35;
            let at = [c.at.x + c.out[0] * half, c.at.y + c.out[1] * half];
            if let Some(last) = out.at.last() {
                far += between(at[0] - last[0], at[1] - last[1]);
            }
            out.at.push(at);
            out.far.push(far);
        }
        out
    }

    /// The first point at least `far` pixels behind point `from`, or number `last`.
    fn behind(&self, from: usize, far: f32, last: usize) -> usize {
        let mut i = from;
        while i < last && self.far[i] - self.far[from] < far {
            i += 1;
        }
        i
    }
}

fn heading(from: [f32; 2], to: [f32; 2]) -> [f32; 2] {
    direction(to[0] - from[0], to[1] - from[1])
}

impl Ring {
    /// Lead the ends of a stroke of the outline into the ring, and the places where the outline
    /// turns from the wrist into the cuff without a break.
    pub(super) fn take_up(&mut self, run: &mut Run, line: f32) {
        for b in 0..run.breaks.len() {
            let Break { from, to, .. } = run.breaks[b];
            let last = run.points.len() - 1;
            let zones = [from, to.min(last)].map(|i| run.points[i].zone);
            let (low, high) = (zones[0].min(zones[1]), zones[0].max(zones[1]));
            if high < 1.3 || low < 0.3 {
                continue;
            }
            let share = smoothstep(1.3, 1.6, high) * smoothstep(0.3, 0.6, low);
            run.breaks[b].cut *= 1.0 - share;
            if zones[0] < zones[1] {
                let mut end = run.points[..=from].to_vec();
                self.lead_in(&mut end, true, line, true);
            } else {
                let mut end = run.points[to.min(last)..].to_vec();
                self.lead_in(&mut end, false, line, true);
            }
        }
        if run.closed || run.points.len() <= 3 {
            return;
        }
        if run.ends_free {
            let before = run.points.len();
            run.joins[1] = self.lead_in(&mut run.points, true, line, false);
            if run.points.len() < before {
                let last = run.points.len() - 1;
                run.breaks.retain_mut(|b| {
                    b.to = b.to.min(last);
                    b.from < last
                });
            }
        }
        if run.starts_free {
            let before = run.points.len();
            run.joins[0] = self.lead_in(&mut run.points, false, line, false);
            let cut = before - run.points.len();
            if cut > 0 {
                run.breaks.retain_mut(|b| {
                    if b.to <= cut {
                        return false;
                    }
                    b.from = b.from.saturating_sub(cut);
                    b.to -= cut;
                    true
                });
            }
        }
    }

    /// Where the line from `o` along `v` meets the ring or the straight lines on from its ends,
    /// between `low` and `high` lengths of `v`.
    fn meetings(&self, o: [f32; 2], v: [f32; 2], [low, high]: [f32; 2], line: f32) -> Vec<Meeting> {
        let hit = |a: [f32; 2], b: [f32; 2]| {
            let u = [b[0] - a[0], b[1] - a[1]];
            let d = v[0] * u[1] - v[1] * u[0];
            if d == 0.0 || d.abs() < 0.25 * between(u[0], u[1]) * between(v[0], v[1]) {
                return None;
            }
            let p = [a[0] - o[0], a[1] - o[1]];
            let along = (p[0] * u[1] - p[1] * u[0]) / d;
            let on = (p[0] * v[1] - p[1] * v[0]) / d;
            ((0.0..=1.0).contains(&on) && (low..=high).contains(&along)).then_some((along, on))
        };
        let mut found = Vec::new();
        for (at, w) in self.points.windows(2).enumerate() {
            if let Some((along, _)) = hit([w[0].x, w[0].y], [w[1].x, w[1].y]) {
                found.push(Meeting {
                    along,
                    at,
                    end: None,
                });
            }
        }
        for side in 0..2 {
            let at = self.end(side);
            let j = self.inwards(side, at, line * 0.8, 0);
            let from = [self.points[at].x, self.points[at].y];
            let way = heading(from, [self.points[j].x, self.points[j].y]);
            let on = line * 3.5;
            let to = [from[0] - way[0] * on, from[1] - way[1] * on];
            if let Some((along, share)) = hit(from, to) {
                found.push(Meeting {
                    along,
                    at,
                    end: Some(End {
                        heading: way,
                        past: share * on,
                    }),
                });
            }
        }
        found
    }

    fn end(&self, side: usize) -> usize {
        if side == 0 { 0 } else { self.points.len() - 1 }
    }

    /// The point at least `far` pixels inwards from `at`. It stays `spare` points off the other
    /// end.
    fn inwards(&self, side: usize, at: usize, far: f32, spare: usize) -> usize {
        let (mut j, mut gone) = (at, 0.0);
        while gone < far {
            let next = if side == 0 { j + 1 } else { j.wrapping_sub(1) };
            if next < spare || next + spare >= self.points.len() {
                break;
            }
            gone += step(self.points[j], self.points[next]);
            j = next;
        }
        j
    }

    /// An end of the ring that a stroke runs towards almost head on, so that it would not cross it.
    /// How much the two belong together, the end, and the distance.
    fn head_on(&self, tip: [f32; 2], way: [f32; 2], line: f32) -> Option<(f32, usize)> {
        let last = self.points.len() - 1;
        let mut best: Option<(f32, usize)> = None;
        for side in 0..2 {
            let i = self.end(side);
            let j = if side == 0 {
                2.min(last)
            } else {
                last.saturating_sub(2)
            };
            let (p, q) = (self.points[i], self.points[j]);
            let [wx, wy] = direction(q.x - p.x, q.y - p.y);
            let e = [p.x - tip[0], p.y - tip[1]];
            let d = between(e[0], e[1]);
            let ahead = (e[0] * way[0] + e[1] * way[1]) / if d > 0.0 { d } else { 1.0 };
            let same_way =
                smoothstep(0.2, 0.55, ahead) * smoothstep(-0.1, 0.2, way[0] * wx + way[1] * wy);
            let share = (1.0 - smoothstep(3.0, 4.5, d / line))
                * (1.0 - smoothstep(0.8, 2.0, d / line)).max(same_way);
            if share > best.map_or(0.0, |b| b.0) {
                best = Some((share, side));
            }
        }
        best
    }

    /// The outline of the wrist stops before the groove, which begins beside it. Lead the stroke on
    /// the way it goes until it meets the ring, and cut it there if it is past it already. The
    /// corner at an end of the ring is rounded off. `whole` leaves the stroke as it is.
    fn lead_in(&mut self, points: &mut Vec<Crossing>, tail: bool, line: f32, whole: bool) -> Join {
        let from_tip =
            |points: &[Crossing], k: usize| points[if tail { points.len() - 1 - k } else { k }];
        let zone = from_tip(points, 0).zone;
        if !(0.3..=1.75).contains(&zone) {
            return Join::default();
        }
        let tip = Tip::new((0..points.len()).map(|k| from_tip(points, k)), line);
        let last = tip.at.len() - 1;
        if last < 2 {
            return Join::default();
        }
        let crossed = (0..last).find_map(|k| {
            let (a, b) = (tip.at[k + 1], tip.at[k]);
            self.meetings(a, [b[0] - a[0], b[1] - a[1]], [0.0, 1.0], line)
                .first()
                .map(|&m| {
                    let at = [lerp(a[0], b[0], m.along), lerp(a[1], b[1], m.along)];
                    (k + 1, at, Meeting { along: 0.0, ..m })
                })
        });
        let (from, start) = crossed.map_or((0, tip.at[0]), |(k, at, _)| (k, at));
        let q = tip.behind(from, line * 1.3, last);
        if q == from {
            return Join::default();
        }
        let way = heading(tip.at[q], start);
        let near = smoothstep(0.3, 0.6, zone);
        let meeting = crossed.map(|c| c.2).or_else(|| {
            self.meetings(start, way, [-line * 0.4, line * 5.0], line)
                .into_iter()
                .min_by(|a, b| a.along.abs().total_cmp(&b.along.abs()))
        });
        let Some(met) = meeting else {
            return match self.head_on(start, way, line) {
                Some((share, side)) if share * near >= 0.02 => {
                    self.lead_head_on(from_tip(points, 0), &tip, side, share * near, line)
                }
                _ => Join::default(),
            };
        };
        let past = met.end.map_or(0.0, |e| e.past);
        let share = (1.0 - smoothstep(3.0, 5.0, met.along / line))
            * (1.0 - smoothstep(2.2, 3.5, past / line))
            * (1.0 - smoothstep(3.0, 5.0, tip.far[from] / line))
            * near;
        if share < 0.02 {
            return Join::default();
        }
        if share > 0.5 && !whole {
            if tail {
                points.truncate(points.len() - from);
            } else {
                points.drain(..from);
            }
        }
        let e = from_tip(points, 0);
        let corner = [start[0] + way[0] * met.along, start[1] + way[1] * met.along];
        let p = tip.at[tip.behind(from, line, last)];
        self.lead_across((e, p), met, corner, share, line);
        Join { share, over: 0.9 }
    }

    /// Lead a stroke into an end of the ring that it runs towards. It goes a little way along the
    /// ring first, which spreads out how far off it was.
    fn lead_head_on(&mut self, e: Crossing, tip: &Tip, side: usize, share: f32, line: f32) -> Join {
        let full = smoothstep(0.0, 0.4, share);
        let widths = [pressed(line * e.pen, e.out), line * 0.5 * self.width];
        let last = tip.at.len() - 1;
        let b = tip.behind(0, line * 2.4, last - 1);
        let p = tip.at[b];
        let [ix, iy] = heading(tip.at[(b + 1).min(last)], tip.at[b.saturating_sub(1)]);
        let j = self.inwards(side, self.end(side), line * 1.3, 1);
        let next = if side == 0 { j + 1 } else { j - 1 };
        let q = self.points[j];
        let [gx, gy] = direction(self.points[next].x - q.x, self.points[next].y - q.y);
        let h = between(q.x - p[0], q.y - p[1]);
        self.thins[side] = 1.3;
        let mut link: Vec<Inked> = (0..=14)
            .map(|i| {
                let t = i as f32 / 14.0;
                let (t2, t3) = (t * t, t * t * t);
                let a = 2.0 * t3 - 3.0 * t2 + 1.0;
                let b = (t3 - 2.0 * t2 + t) * h;
                let c = 3.0 * t2 - 2.0 * t3;
                let d = (t3 - t2) * h;
                Inked {
                    at: Seen {
                        x: p[0] * a + ix * b + q.x * c + gx * d,
                        y: p[1] * a + iy * b + q.y * c + gy * d,
                        depth: lerp(e.at.depth, q.depth, t),
                    },
                    half: lerp(widths[0], widths[1], t) * full,
                }
            })
            .collect();
        link.push(Inked {
            at: Seen {
                x: q.x + gx * line * 0.6,
                y: q.y + gy * line * 0.6,
                depth: q.depth,
            },
            half: widths[1] * full,
        });
        self.links.push(link);
        Join { share, over: 2.3 }
    }

    /// Lead a stroke, that ends with `e` and whose ink is left at `p`, straight on to `corner` on
    /// the ring. At an end of it the corner is rounded.
    fn lead_across(
        &mut self,
        (e, p): (Crossing, [f32; 2]),
        met: Meeting,
        corner: [f32; 2],
        share: f32,
        line: f32,
    ) {
        let full = smoothstep(0.0, 0.4, share);
        let widths = [pressed(line * e.pen, e.out), line * 0.5 * self.width];
        let depths = [e.at.depth, self.points[met.at].depth];
        let long = between(corner[0] - p[0], corner[1] - p[1]);
        let [ix, iy] = heading(p, corner);
        let inked = |at: [f32; 2], t: f32| Inked {
            at: Seen {
                x: at[0],
                y: at[1],
                depth: lerp(depths[0], depths[1], t),
            },
            half: lerp(widths[0], widths[1], t) * full,
        };
        let mut link = vec![inked(p, 0.0)];
        let end = met.end.or_else(|| self.cut_short(met.at, corner, line));
        let Some(end) = end else {
            link.extend((1..=4).map(|i| {
                let t = i as f32 / 4.0;
                inked([p[0] + ix * long * t, p[1] + iy * long * t], t)
            }));
            self.links.push(link);
            return;
        };
        let [gx, gy] = end.heading;
        let round = (line * 0.75).min(long * 0.9);
        let a = [corner[0] - ix * round, corner[1] - iy * round];
        let b = [corner[0] + gx * round, corner[1] + gy * round];
        link.extend((0..=14).map(|i| {
            let t = i as f32 / 14.0;
            let u = 1.0 - t;
            let on = |k: usize| a[k] * u * u + corner[k] * 2.0 * t * u + b[k] * t * t;
            inked([on(0), on(1)], t)
        }));
        let on = end.past + line * 0.5;
        if on > round {
            link.push(inked([corner[0] + gx * on, corner[1] + gy * on], 1.0));
        }
        self.links.push(link);
    }

    /// Where less than a line's width of the ring is left past the point it is met at, that is the
    /// end of it from now on.
    fn cut_short(&mut self, at: usize, corner: [f32; 2], line: f32) -> Option<End> {
        let last = self.points.len() - 1;
        let long = |part: &[Seen]| part.windows(2).map(|w| step(w[0], w[1])).sum::<f32>();
        let before = long(&self.points[..=at]);
        let after = long(&self.points[(at + 1).min(last)..]);
        if before.min(after) >= line * 1.2 {
            return None;
        }
        let side = usize::from(before >= after);
        let next = if side == 0 {
            (at + 2).min(last)
        } else {
            at.saturating_sub(2)
        };
        let way = heading(corner, [self.points[next].x, self.points[next].y]);
        let here = Seen {
            x: corner[0],
            y: corner[1],
            depth: self.points[at].depth,
        };
        if side == 0 {
            self.points.splice(..=at, [here]);
        } else {
            self.points.truncate(at + 1);
            self.points.push(here);
        }
        Some(End {
            heading: way,
            past: 0.0,
        })
    }

    fn draw(&self, line: f32, out: &mut Drawing) {
        let length: f32 = self.points.windows(2).map(|w| step(w[0], w[1])).sum();
        let half = line * 0.5 * self.width;
        let thinned = |side: usize, far: f32| {
            if self.thins[side] > 0.0 {
                smoothstep(0.0, self.thins[side], far / line)
            } else {
                1.0
            }
        };
        let mut far = 0.0;
        for i in 0..self.points.len() {
            if i > 0 {
                far += step(self.points[i - 1], self.points[i]);
            }
            let ends = thinned(0, far).min(thinned(1, length - far));
            out.samples.push(Sample {
                starts: i == 0,
                ..sample(
                    &self.points,
                    i,
                    (half * ends).max(0.05),
                    1.0,
                    LineKind::Groove,
                )
            });
        }
        for link in &self.links {
            let path: Vec<Seen> = link.iter().map(|p| p.at).collect();
            for (i, p) in link.iter().enumerate() {
                out.samples.push(Sample {
                    starts: i == 0,
                    ..sample(&path, i, p.half, 1.0, LineKind::Groove)
                });
            }
        }
    }
}
