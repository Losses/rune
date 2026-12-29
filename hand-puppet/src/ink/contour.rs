//! The outline: the curve on the cloth where the line of sight just grazes it. It is only drawn
//! where the cloth bulges outwards; where it turns hollow the line ends by itself.

use super::cuff::Cuff;
use super::groove::{Groove, Ring};
use super::stroke::{Break, Pen, Run};
use super::{Drawing, direction};
use crate::camera::{Camera, Seen};
use crate::glove::{Surface, SurfacePoint};
use crate::math::smoothstep;
use crate::raster::part_id;
use crate::style::Style;

/// The outline is lifted this far towards the eye, in metres, so that its own cloth does not hide
/// it.
const LIFT: f32 = 0.0009;
/// A gap between two parts of the outline at least this clean is where the pen is lifted.
const CLEAN: f32 = 0.995;

/// A point where the outline crosses an edge of the mesh.
#[derive(Clone, Copy)]
pub(super) struct Crossing {
    pub at: Seen,
    /// Away from the cloth, in the picture.
    pub out: [f32; 2],
    pub mound: f32,
    /// How far down the arm it is: 0 on the hand, 1 on the wrist, 2 on the cuff.
    pub zone: f32,
    /// How wide the line is, in outline widths.
    pub pen: f32,
    /// The part of the hand, numbered like the raster does it, and 0 for none.
    pub part: u8,
    /// Above 0 the cloth bulges here.
    bulge: f32,
    triangles: u8,
    next: [Option<u32>; 2],
    seen: bool,
}

impl Crossing {
    /// A point of a line that goes on past the outline.
    pub fn drawn(at: Seen, out: [f32; 2], pen: f32) -> Self {
        Self {
            at,
            out,
            mound: 0.0,
            zone: 1.0,
            pen,
            part: 0,
            bulge: 1.0,
            triangles: 0,
            next: [None; 2],
            seen: true,
        }
    }
}

/// What the outline of a hand does at the groove of its cuff.
enum Way<'a> {
    Plain,
    /// It grows into the ends of the groove.
    Corners(Cuff<'a>),
    /// It is led into the ring that the groove is.
    Ring(&'a mut Ring),
}

/// Where the lines of a picture are laid down.
struct Sheet<'a> {
    way: Way<'a>,
    camera: &'a Camera,
    out: &'a mut Drawing,
}

/// Finds the outline of one hand after another.
pub struct Contour {
    crossings: Vec<Crossing>,
    on_edge: Vec<Option<u32>>,
    chain: Vec<u32>,
    pen: Pen,
}

/// A stretch of a chain that bulges, and how clean the gap after it is.
#[derive(Clone, Copy)]
struct Stretch {
    from: usize,
    to: usize,
    gap: f32,
}

impl Contour {
    pub fn new(style: Style) -> Self {
        Self {
            crossings: Vec::new(),
            on_edge: Vec::new(),
            chain: Vec::new(),
            pen: Pen::new(style),
        }
    }

    /// Draws the outline of hand number `hand`. It takes along what it meets of the `groove`.
    pub fn draw(
        &mut self,
        surface: &Surface,
        cloth: &[SurfacePoint],
        camera: &Camera,
        hand: usize,
        groove: Option<&mut Groove>,
        out: &mut Drawing,
    ) {
        self.cross_edges(surface, cloth, camera, hand);
        self.link(surface, cloth, camera);
        let way = match groove {
            None => Way::Plain,
            Some(Groove::Arc(arc)) => Way::Corners(Cuff::new(arc, camera.line)),
            Some(Groove::Ring(ring)) => Way::Ring(ring),
        };
        let mut sheet = Sheet { way, camera, out };
        for start in 0..self.crossings.len() {
            if !self.crossings[start].seen {
                let closed = self.follow(start as u32);
                if self.chain.len() >= 3 {
                    self.split(closed, &mut sheet);
                }
            }
        }
        if let Way::Corners(cuff) = sheet.way {
            for run in cuff.join() {
                self.pen.draw(run, None, camera, sheet.out);
            }
        }
    }

    /// Draw a stretch, or keep it until all that meet at the cuff are known.
    fn lay(&mut self, run: Run, sheet: &mut Sheet) {
        let (run, ring) = match &mut sheet.way {
            Way::Plain => (Some(run), None),
            Way::Corners(cuff) => (cuff.take(run), None),
            Way::Ring(ring) => (Some(run), Some(&mut **ring)),
        };
        if let Some(run) = run {
            self.pen.draw(run, ring, sheet.camera, sheet.out);
        }
    }

    fn cross_edges(
        &mut self,
        surface: &Surface,
        cloth: &[SurfacePoint],
        camera: &Camera,
        hand: usize,
    ) {
        self.crossings.clear();
        self.on_edge.clear();
        for &[a, b] in &surface.edges {
            let (a, b) = (usize::from(a), usize::from(b));
            let (p, q) = (&cloth[a], &cloth[b]);
            if (p.facing > 0.0) == (q.facing > 0.0) {
                self.on_edge.push(None);
                continue;
            }
            let t = p.facing / (p.facing - q.facing);
            let s = 1.0 - t;
            // The edge is straight; its middle is lifted back onto the curved cloth.
            let flat = p.at * s + q.at * t;
            let lift = p.normal * (0.5 * s * (flat - p.at).dot(p.normal))
                + q.normal * (0.5 * t * (flat - q.at).dot(q.normal));
            let at = flat - lift;
            let normal = p.normal * s + q.normal * t;
            let raised = at + (camera.eye - at).unit() * LIFT;
            let seen = camera.see(raised);
            let beside = camera.see(raised + normal * 0.001);
            self.on_edge.push(Some(self.crossings.len() as u32));
            self.crossings.push(Crossing {
                at: seen,
                out: direction(beside.x - seen.x, beside.y - seen.y),
                mound: surface.mound[a] * s + surface.mound[b] * t,
                zone: surface.zone[a] * s + surface.zone[b] * t,
                pen: 1.0,
                part: part_id(hand, surface.part[if s > 0.5 { a } else { b }]),
                bulge: 0.0,
                triangles: 0,
                next: [None; 2],
                seen: false,
            });
        }
    }

    /// Join the crossings of every triangle, and measure there whether the cloth bulges.
    fn link(&mut self, surface: &Surface, cloth: &[SurfacePoint], camera: &Camera) {
        for (corners, edges) in surface.triangles.iter().zip(&surface.triangle_edges) {
            let [p, q, r] = corners.map(|i| &cloth[usize::from(i)]);
            let faces = [p, q, r].map(|c| c.facing > 0.0);
            if faces[0] == faces[1] && faces[1] == faces[2] {
                continue;
            }
            let mut on = edges.iter().filter_map(|&e| self.on_edge[usize::from(e)]);
            let (Some(u), Some(v)) = (on.next(), on.next()) else {
                continue;
            };
            let (a, b) = (q.at - p.at, r.at - p.at);
            let m = a.cross(b);
            let slope = b.cross(m) * (q.facing - p.facing) + m.cross(a) * (r.facing - p.facing);
            let sight = camera.eye - p.at;
            let scale = (slope.dot(slope) * sight.dot(sight)).sqrt();
            let bulge = if scale > 0.0 {
                slope.dot(sight) / scale
            } else {
                0.0
            };
            for (one, other) in [(u, v), (v, u)] {
                let c = &mut self.crossings[one as usize];
                c.bulge += bulge;
                c.triangles += 1;
                let slot = usize::from(c.next[0].is_some());
                c.next[slot] = Some(other);
            }
        }
        for c in &mut self.crossings {
            if c.triangles > 0 {
                c.bulge /= f32::from(c.triangles);
            }
        }
    }

    fn step(&self, at: u32, from: Option<u32>) -> Option<u32> {
        let next = self.crossings[at as usize].next;
        if next[0] == from { next[1] } else { next[0] }
    }

    /// Collect the whole curve through `start`; whether it is closed.
    fn follow(&mut self, start: u32) -> bool {
        let (mut at, mut from) = (start, None);
        for _ in 0..self.crossings.len() {
            match self.step(at, from) {
                Some(next) if next != start => (from, at) = (Some(at), next),
                _ => break,
            }
        }
        let closed = self.crossings[at as usize].next[1].is_some();
        self.chain.clear();
        let (mut next, mut from) = (Some(at), None);
        while let Some(b) = next {
            let c = &mut self.crossings[b as usize];
            if c.seen {
                break;
            }
            c.seen = true;
            self.chain.push(b);
            next = self.step(b, from);
            from = Some(b);
        }
        closed
    }

    fn at(&self, k: usize) -> &Crossing {
        &self.crossings[self.chain[k % self.chain.len()] as usize]
    }

    fn gap(&self, k: usize) -> f32 {
        let (p, q) = (self.at(k).at, self.at(k + 1).at);
        (p.x - q.x).hypot(p.y - q.y)
    }

    /// Cut the curve where the cloth turns hollow and draw what is left of it.
    fn split(&mut self, closed: bool, sheet: &mut Sheet) {
        let n = self.chain.len();
        let mut run = Run::default();
        let Some(first) = (0..n).find(|&k| self.at(k).bulge <= 0.0) else {
            let count = if closed { n + 1 } else { n };
            run.points.extend((0..count).map(|k| *self.at(k)));
            run.closed = closed;
            self.lay(run, sheet);
            return;
        };
        let start = if closed { first } else { 0 };
        let mut stretches: Vec<Stretch> = Vec::new();
        let mut from = None;
        for k in start..start + n {
            match (self.at(k).bulge > 0.0, from) {
                (true, None) => from = Some(k),
                (false, Some(a)) => {
                    stretches.push(Stretch {
                        from: a,
                        to: k,
                        gap: 1.0,
                    });
                    from = None;
                }
                _ => {}
            }
        }
        if let Some(a) = from {
            stretches.push(Stretch {
                from: a,
                to: start + n,
                gap: 1.0,
            });
        }
        let count = stretches.len();
        if count == 0 {
            return;
        }
        // The last clean gap of a closed curve is where the drawing starts.
        let mut clean = None;
        for i in 0..count {
            let next = match stretches.get(i + 1) {
                Some(&e) => e,
                None if closed => Stretch {
                    from: stretches[0].from + n,
                    to: stretches[0].to + n,
                    gap: 1.0,
                },
                None => continue,
            };
            stretches[i].gap = self.breach(&stretches[i], &next, sheet.camera.line);
            if let Way::Corners(cuff) = &sheet.way {
                stretches[i].gap *= cuff.apart(self.at(stretches[i].to - 1), self.at(next.from));
            }
            if closed && stretches[i].gap > CLEAN {
                clean = Some(i);
            }
        }
        let round = closed && clean.is_none();
        let order = self.order(&stretches, closed, clean);
        run.starts_free = !round && (closed || order[0].from > 0);
        for (q, s) in order.iter().enumerate() {
            run.points.extend((s.from..s.to).map(|k| *self.at(k)));
            let Some(next) = order.get(q + 1) else {
                run.ends_free = !round && (closed || s.to < n);
                run.closed = round;
                self.lay(run, sheet);
                return;
            };
            if s.gap > CLEAN {
                run.ends_free = true;
                self.lay(std::mem::take(&mut run), sheet);
                run.starts_free = true;
                continue;
            }
            let last = run.points.len() - 1;
            run.points.extend((s.to..next.from).map(|k| *self.at(k)));
            run.breaks.push(Break::new(last, run.points.len(), s.gap));
        }
    }

    /// The stretches in the order they are drawn. A closed curve with no clean gap starts in the
    /// middle of its longest stretch and comes back to it.
    fn order(&self, stretches: &[Stretch], closed: bool, clean: Option<usize>) -> Vec<Stretch> {
        let (n, count) = (self.chain.len(), stretches.len());
        let turned = |start: usize, q: usize| {
            let e = stretches[(start + q) % count];
            let over = if start + q >= count { n } else { 0 };
            Stretch {
                from: e.from + over,
                to: e.to + over,
                gap: e.gap,
            }
        };
        match clean {
            _ if !closed => stretches.to_vec(),
            Some(r) => (1..=count).map(|q| turned(r, q)).collect(),
            None => {
                let mut longest = 0;
                for (i, s) in stretches.iter().enumerate() {
                    if s.to - s.from > stretches[longest].to - stretches[longest].from {
                        longest = i;
                    }
                }
                let s = stretches[longest];
                let middle = (s.from + s.to) / 2;
                let mut order = vec![Stretch { from: middle, ..s }];
                order.extend((1..count).map(|q| turned(longest, q)));
                order.push(Stretch {
                    from: s.from + n,
                    to: middle + n + 1,
                    gap: 1.0,
                });
                order
            }
        }
    }

    /// How much the outline breaks between two stretches, 0 to 1. A short gap whose sides go the
    /// same way is no break. In between it is a matter of degree, so that the picture never jumps.
    fn breach(&self, a: &Stretch, b: &Stretch, line: f32) -> f32 {
        let (gone, back) = (a.to, b.from);
        let mut deepest = 1.0f32;
        let mut wide = 0.0;
        for k in gone..back {
            deepest = deepest.min(self.at(k).bulge);
            if k + 1 < back {
                wide += self.gap(k);
            }
        }
        // The gap starts and ends where the bulge is exactly 0, so that it opens smoothly.
        let share = |inner: f32, outer: f32| -inner / nonzero(outer - inner);
        wide += self.gap(gone - 1) * share(self.at(gone).bulge, self.at(gone - 1).bulge);
        wide += self.gap(back - 1) * share(self.at(back - 1).bulge, self.at(back).bulge);
        let wide = wide / line;

        let far = line * 6.0;
        let (mut i, mut l) = (gone - 1, 0.0);
        while i > a.from && l < far {
            i -= 1;
            l += self.gap(i);
        }
        let (mut j, mut m) = (back, 0.0);
        while j < b.to - 1 && m < far {
            m += self.gap(j);
            j += 1;
        }
        let (p, q) = (self.at(i).at, self.at(gone - 1).at);
        let (r, t) = (self.at(back).at, self.at(j).at);
        let (before, after) = ([q.x - p.x, q.y - p.y], [t.x - r.x, t.y - r.y]);
        let scale = before[0].hypot(before[1]) * after[0].hypot(after[1]);
        let straight = if scale > 1e-6 {
            (before[0] * after[0] + before[1] * after[1]) / scale
        } else {
            0.0
        };
        smoothstep(0.1, 1.8, wide)
            * (1.0
                - smoothstep(0.3, 0.8, straight)
                    * smoothstep(-0.8, -0.5, deepest)
                    * (1.0 - smoothstep(5.0, 12.0, wide)))
    }
}

fn nonzero(x: f32) -> f32 {
    if x == 0.0 { 1.0 } else { x }
}
