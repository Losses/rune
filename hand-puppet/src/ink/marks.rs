//! The lines on the cloth: seams, stitches and folds. Each is pinned to triangles of the cloth once
//! and then follows it.

use std::collections::HashMap;

use super::groove::Groove;
use super::{Drawing, LineKind, Sample, between, direction};
use crate::camera::{Camera, Seen};
use crate::glove::dress::DressCage;
use crate::glove::{Cage, Surface, SurfacePoint};
use crate::math::{Vec3, lerp, smoothstep, vec3};

/// A point of the cloth: a triangle and the shares of its corners.
#[derive(Clone, Copy)]
pub struct Pin {
    pub corners: [u16; 3],
    pub shares: [f32; 3],
}

impl Pin {
    pub fn on(&self, points: &[SurfacePoint]) -> Vec3 {
        let [a, b, c] = self.corners.map(|i| points[usize::from(i)].at);
        a * self.shares[0] + b * self.shares[1] + c * self.shares[2]
    }

    /// The point on the curved cloth rather than on the flat triangle, and how it faces the eye.
    fn settle(&self, points: &[SurfacePoint], eye: Vec3) -> (Vec3, f32) {
        let flat = self.on(points);
        let (mut at, mut normal) = (flat, Vec3::ZERO);
        for (&i, &share) in self.corners.iter().zip(&self.shares) {
            let p = &points[usize::from(i)];
            at -= p.normal * (0.5 * share * (flat - p.at).dot(p.normal));
            normal += p.normal * share;
        }
        (at, normal.dot((eye - at).unit()))
    }
}

/// What makes a fold deep, 0 for not there at all. Fingers count from the thumb, 0.
#[derive(Clone, Copy, Debug)]
pub enum Depth {
    Always,
    /// The groove round the cuff of the toon glove, until one looks into the cuff.
    Cuff,
    /// The fold `n` of the wrist.
    Wrist(usize),
    /// A joint that bends between two angles in degrees, times a share.
    Joint {
        finger: usize,
        joint: usize,
        from: f32,
        to: f32,
        share: f32,
    },
    /// Between this finger and the next, on the inside of the hand.
    Web {
        finger: usize,
        most: f32,
    },
    /// Between this knuckle and the next, on the back.
    Knuckles {
        finger: usize,
    },
    /// Across the palm where these two fingers bend.
    Palm {
        fingers: [usize; 2],
    },
    /// The skin between thumb and index finger, pulled tight.
    ThumbWide,
}

impl Depth {
    fn now(self, cage: &Cage) -> f32 {
        match (self, cage) {
            (Self::Always, _) => 1.0,
            (Self::Cuff, Cage::Toon(cage)) => 1.0 - smoothstep(0.38, 0.62, cage.tilt),
            (_, Cage::Dress(cage)) => self.folded(cage),
            (_, Cage::Toon(_)) => 0.0,
        }
    }

    /// How deep a fold of the dress glove is.
    fn folded(self, cage: &DressCage) -> f32 {
        let bent = |f: usize, a: f32, b: f32| smoothstep(a, b, cage.posed.bend(f, 0).to_degrees());
        match self {
            Self::Always => 1.0,
            Self::Cuff => 0.0,
            Self::Wrist(n) => cage.fold_depths[n],
            Self::Joint {
                finger,
                joint,
                from,
                to,
                share,
            } => smoothstep(from, to, cage.posed.bend(finger, joint).to_degrees()) * share,
            Self::Web { finger, most } => {
                let both = cage
                    .posed
                    .bend(finger, 0)
                    .min(cage.posed.bend(finger + 1, 0));
                most * bent(finger, 9.0, 62.0).max(bent(finger + 1, 9.0, 62.0))
                    * (1.0 - smoothstep(1.0, 1.35, both))
            }
            Self::Knuckles { finger } => {
                let both = (bent(finger, 40.0, 84.0) + bent(finger + 1, 40.0, 84.0)) / 2.0;
                0.95 * smoothstep(0.4, 1.0, both)
            }
            Self::Palm { fingers: [a, b] } => (bent(a, 48.0, 84.0) + bent(b, 48.0, 84.0)) / 2.0,
            Self::ThumbWide => {
                let (palm, thumb) = (&cage.posed.frames[0], &cage.posed.frames[1]);
                let out = -thumb.z.dot(palm.x);
                let up = thumb.z.dot(palm.y);
                0.9 * smoothstep(0.40, 0.66, out) * smoothstep(0.75, 0.45, up)
            }
        }
    }
}

/// How a mark is drawn.
#[derive(Clone, Debug)]
pub enum MarkStyle {
    /// Grey, and gone where the cloth turns away: fully at the first cosine, not at all from the
    /// second on.
    Seam { away: [f32; 2] },
    /// A seam of stitches, this many to the millimetre.
    Stitch { per_mm: f32 },
    /// A valley that starts at the outline and runs `reach` metres into the cloth. `envelope` is
    /// how deep it is along its length.
    Crease {
        reach: f32,
        one_way: bool,
        envelope: Vec<f32>,
    },
    /// A fold that thins out towards its end. `web` hides it as the cloth turns away, `soft` lets
    /// it begin thin too.
    Fold { web: bool, soft: bool },
    /// One stroke of the pen that thins out at both ends. It comes as the middle of it turns to the
    /// eye, between these two cosines.
    Stroke { faces: [f32; 2] },
    /// The groove round the cuff. The outline of the hand grows into it. A glove has one at most.
    Groove,
}

/// What [`Marks::seam`] lays along a mark.
#[derive(Clone, Copy)]
enum Thread {
    /// It is not drawn beside the outline: gone at the first cosine, whole from the second on.
    Seam([f32; 2]),
    /// So many stitches to the millimetre.
    Stitch(f32),
    /// Ink, and how much of it there is.
    Stroke(f32),
}

pub struct Mark {
    pub pins: Vec<Pin>,
    /// How far along the mark each pin is, in millimetres.
    pub along: Vec<f32>,
    pub style: MarkStyle,
    pub depth: Depth,
    /// In outline widths.
    pub width: f32,
    /// Fade in and out over this many millimetres.
    pub fade: [f32; 2],
}

pub struct Marks {
    marks: Vec<Mark>,
    seen: Vec<Seen>,
    facing: Vec<f32>,
    path: Vec<Along>,
    line: Vec<Seen>,
}

/// A point along a seam between two pins.
#[derive(Clone, Copy)]
struct Along {
    at: Seen,
    facing: f32,
    shown: f32,
    mm: f32,
}

fn round_corners(path: &mut [Seen], times: usize) {
    for _ in 0..times {
        let mut before = path[0];
        for i in 1..path.len() - 1 {
            let (here, after) = (path[i], path[i + 1]);
            path[i].x = here.x * 0.5 + (before.x + after.x) * 0.25;
            path[i].y = here.y * 0.5 + (before.y + after.y) * 0.25;
            before = here;
        }
    }
}

/// A sample in the middle of `path[i]`, across the way the path runs there.
pub(super) fn sample(path: &[Seen], i: usize, half: f32, alpha: f32, kind: LineKind) -> Sample {
    let (a, b) = (path[i.saturating_sub(1)], path[(i + 1).min(path.len() - 1)]);
    let [dx, dy] = direction(b.x - a.x, b.y - a.y);
    let here = path[i];
    Sample {
        x: here.x,
        y: here.y,
        depth: here.depth,
        across: [-dy, dx],
        half,
        alpha,
        kind,
        probe: [here.x, here.y, here.depth],
        starts: false,
        joined: false,
    }
}

fn spline(at: impl Fn(usize) -> f32, k: usize, t: f32, n: usize) -> f32 {
    let (b, c) = (at(k), at(k + 1));
    let a = if k > 0 { at(k - 1) } else { 2.0 * b - c };
    let d = if k + 2 < n { at(k + 2) } else { 2.0 * c - b };
    0.5 * (2.0 * b
        + (c - a) * t
        + (2.0 * a - 5.0 * b + 4.0 * c - d) * t * t
        + (3.0 * b - a - 3.0 * c + d) * t * t * t)
}

/// A seam goes away where it would run beside the outline. One that turns sideways only for a
/// moment stays.
fn keep_short_gaps(path: &mut [Along], full: f32) {
    let count = path.len();
    let grazing = |p: &Along| p.facing > 0.0 && p.facing < full;
    let mut i = 0;
    while i < count {
        if !grazing(&path[i]) {
            i += 1;
            continue;
        }
        let from = i;
        while i + 1 < count && grazing(&path[i + 1]) {
            i += 1;
        }
        let through = (from > 0 && path[from - 1].facing <= 0.0)
            || (i + 1 < count && path[i + 1].facing <= 0.0);
        let long = path[(i + 1).min(count - 1)].mm - path[from.saturating_sub(1)].mm;
        let keep = 1.0 - smoothstep(5.0, 11.0, long * if through { 1.0 } else { 0.5 });
        if keep > 0.0 {
            for p in &mut path[from..=i] {
                p.shown = p.shown.max(keep * smoothstep(0.0, 0.10, p.facing));
            }
        }
        i += 1;
    }
}

impl Marks {
    pub fn new(marks: Vec<Mark>) -> Self {
        Self {
            marks,
            seen: Vec::new(),
            facing: Vec::new(),
            path: Vec::new(),
            line: Vec::new(),
        }
    }

    /// Draws all marks but the groove, which waits for the outline that grows into it.
    pub fn draw(
        &mut self,
        cage: &Cage,
        cloth: &[SurfacePoint],
        camera: &Camera,
        out: &mut Drawing,
    ) -> Option<Groove> {
        let mut groove = None;
        for n in 0..self.marks.len() {
            let depth = self.marks[n].depth.now(cage);
            if depth < 0.03 {
                continue;
            }
            self.look(n, cloth, camera);
            match &self.marks[n].style {
                MarkStyle::Seam { away } => {
                    let away = *away;
                    self.seam(n, Thread::Seam(away), camera, out);
                }
                MarkStyle::Stitch { per_mm } => {
                    let per_mm = *per_mm;
                    self.seam(n, Thread::Stitch(per_mm), camera, out);
                }
                MarkStyle::Stroke { faces: [from, to] } => {
                    let turned = smoothstep(*from, *to, self.facing[self.facing.len() / 2]);
                    if turned >= 0.05 {
                        self.seam(n, Thread::Stroke(turned), camera, out);
                    }
                }
                MarkStyle::Groove => {
                    let width = self.marks[n].width * depth;
                    groove = Groove::find(&self.seen, &self.facing, width, camera.line);
                }
                MarkStyle::Crease { one_way, .. } => {
                    let ways: &[bool] = if *one_way { &[true] } else { &[true, false] };
                    for &onwards in ways {
                        self.crease(n, onwards, depth, camera, out);
                    }
                }
                MarkStyle::Fold { web, soft } => {
                    let (web, soft) = (*web, *soft);
                    self.fold(n, web, soft, depth, camera, out);
                }
            }
        }
        groove
    }

    /// Where the pins of mark `n` are in the picture.
    fn look(&mut self, n: usize, cloth: &[SurfacePoint], camera: &Camera) {
        const LIFT: f32 = 0.0006;
        const FOLD_LIFT: f32 = 0.0009;
        const GROOVE_LIFT: f32 = 0.009;
        let mark = &self.marks[n];
        let lift = match mark.style {
            MarkStyle::Seam { .. } | MarkStyle::Stitch { .. } | MarkStyle::Stroke { .. } => LIFT,
            MarkStyle::Groove => GROOVE_LIFT,
            MarkStyle::Crease { .. } | MarkStyle::Fold { .. } => FOLD_LIFT,
        };
        self.seen.clear();
        self.facing.clear();
        for pin in &mark.pins {
            let (at, facing) = pin.settle(cloth, camera.eye);
            self.seen.push(camera.see_raised(at, lift));
            self.facing.push(facing);
        }
    }

    fn seam(&mut self, n: usize, thread: Thread, camera: &Camera, out: &mut Drawing) {
        let mark = &self.marks[n];
        let line = camera.line;
        let [gone, full] = match thread {
            Thread::Seam(away) => away,
            Thread::Stitch(_) => [0.0, 0.14],
            Thread::Stroke(_) => [0.22, 0.36],
        };
        let count = (self.seen.len() - 1) * 2 + 1;
        self.path.clear();
        self.line.clear();
        for i in 0..count {
            let k = (i / 2).min(self.seen.len() - 2);
            let t = i as f32 / 2.0 - k as f32;
            let facing = lerp(self.facing[k], self.facing[k + 1], t);
            let points = self.seen.len();
            let at = Seen {
                x: spline(|j| self.seen[j].x, k, t, points),
                y: spline(|j| self.seen[j].y, k, t, points),
                depth: lerp(self.seen[k].depth, self.seen[k + 1].depth, t),
            };
            self.line.push(at);
            self.path.push(Along {
                at,
                facing,
                shown: smoothstep(gone, full, facing),
                mm: lerp(mark.along[k], mark.along[k + 1], t),
            });
        }
        if let Thread::Seam(_) = thread {
            keep_short_gaps(&mut self.path, full);
        }
        round_corners(&mut self.line, 10);
        for (p, at) in self.path.iter_mut().zip(&self.line) {
            p.at = *at;
        }
        let half = (line * 0.5 * 0.40).max(0.4);
        let length = mark.along[mark.along.len() - 1];
        let [fade_in, fade_out] = mark.fade;
        let faded = |mm: f32, over: f32| {
            if over > 0.0 {
                smoothstep(0.0, over, mm)
            } else {
                1.0
            }
        };
        let mut i = 0;
        while i < count {
            if self.path[i].shown < 0.01 {
                i += 1;
                continue;
            }
            let from = i;
            let mut long = 0.0;
            while i + 1 < count && self.path[i + 1].shown >= 0.01 {
                let (a, b) = (self.path[i].at, self.path[i + 1].at);
                long += between(b.x - a.x, b.y - a.y);
                i += 1;
            }
            // A bit too short to read as a line would only leave a speck.
            let share = match thread {
                Thread::Stroke(_) => smoothstep(line, line * 3.0, long),
                _ => smoothstep(line * 4.0, line * 10.0, long),
            };
            if share > 0.02 {
                for q in from..=i {
                    let p = self.path[q];
                    let ends = faded(p.mm, fade_in) * faded(length - p.mm, fade_out);
                    let (half, alpha, kind) = match thread {
                        Thread::Seam(_) => (half, p.shown * share * ends, LineKind::Seam),
                        Thread::Stitch(per_mm) => (
                            half,
                            p.shown * share * ends,
                            LineKind::Stitch(p.mm * per_mm),
                        ),
                        Thread::Stroke(turned) => {
                            let pressed = ends.sqrt() * p.shown * share * turned;
                            let half = line * 0.5 * mark.width * pressed;
                            (half.max(0.05), 1.0, LineKind::Stroke)
                        }
                    };
                    out.samples.push(Sample {
                        starts: q == from,
                        ..sample(&self.line, q, half, alpha, kind)
                    });
                }
            }
            i += 1;
        }
    }

    /// From where the valley comes over the outline, or from its end where that faces the eye, one
    /// way into the cloth.
    fn crease(&mut self, n: usize, onwards: bool, depth: f32, camera: &Camera, out: &mut Drawing) {
        let mark = &self.marks[n];
        let MarkStyle::Crease {
            reach, envelope, ..
        } = &mark.style
        else {
            return;
        };
        let line = camera.line;
        let count = self.seen.len() as i32;
        let way = if onwards { 1 } else { -1 };
        let end = if onwards { 0 } else { count - 1 };
        let facing = |i: i32| self.facing[i as usize];
        let (start, turned) = if facing(end) > 0.0 {
            (end, 1.0 - smoothstep(0.0, 0.24, facing(end)))
        } else {
            let over = (0..count - 1)
                .map(|k| end + k * way)
                .find(|&i| facing(i) <= 0.0 && facing(i + way) > 0.0);
            match over {
                Some(i) => (i, 1.0),
                None => return,
            }
        };
        let deep = (depth * envelope.get(start as usize).copied().unwrap_or(1.0)).min(1.2);
        let shown = smoothstep(0.10, 0.30, deep) * turned;
        if shown < 0.08 {
            return;
        }
        let next = start + way;
        let t = if facing(start) > 0.0 {
            0.0
        } else {
            facing(start) / (facing(start) - facing(next))
        };
        let longest = reach * camera.px_per_metre * (0.25 + 0.75 * deep) * (0.3 + 0.7 * shown);

        // Walk it once: it ends at the far outline, at its own end, or where it turns back.
        let (a, b) = (self.seen[start as usize], self.seen[next as usize]);
        self.line.clear();
        self.line.push(Seen {
            x: lerp(a.x, b.x, t),
            y: lerp(a.y, b.y, t),
            depth: lerp(a.depth, b.depth, t),
        });
        let mut lengths = vec![0.0];
        let (mut long, mut heading, mut turned_back) = (0.0, [0.0, 0.0], false);
        let mut i = next;
        while (0..count).contains(&i) && facing(i) >= 0.0 {
            let (p, last) = (self.seen[i as usize], self.line[self.line.len() - 1]);
            let d = [p.x - last.x, p.y - last.y];
            let g = between(d[0], d[1]);
            if g >= 0.05 {
                if long < line * 2.0 {
                    heading = [heading[0] + d[0], heading[1] + d[1]];
                } else if d[0] * heading[0] + d[1] * heading[1]
                    < 0.1 * g * between(heading[0], heading[1])
                {
                    turned_back = true;
                    break;
                }
                long += g;
                self.line.push(p);
                lengths.push(long);
                if long >= longest {
                    break;
                }
            }
            i += way;
        }
        let there = smoothstep(line * 6.0, line * 14.0, long) * shown;
        if self.line.len() < 2 || there < 0.02 {
            return;
        }
        let taper = if turned_back || !(0..count).contains(&i) {
            long.min(longest)
        } else {
            longest
        };
        let drawn = long.min(taper);
        let steps = ((drawn / (line * 0.6).max(2.0)).round() as usize + 1).clamp(4, 60);
        let mut k = 0;
        let mut even: Vec<Seen> = (0..steps)
            .map(|i| {
                let s = drawn * i as f32 / (steps - 1) as f32;
                while k + 2 < lengths.len() && lengths[k + 1] < s {
                    k += 1;
                }
                let t = ((s - lengths[k]) / (lengths[k + 1] - lengths[k])).clamp(0.0, 1.0);
                let (a, b) = (self.line[k], self.line[k + 1]);
                Seen {
                    x: lerp(a.x, b.x, t),
                    y: lerp(a.y, b.y, t),
                    depth: lerp(a.depth, b.depth, t),
                }
            })
            .collect();
        round_corners(&mut even, 6);
        let width = line * 0.5 * mark.width * (0.5 + 0.5 * deep.min(1.0)) * there;
        // Hidden at its root it is not drawn at all, so that no half of it floats on the hand.
        let root = even[2.min(steps - 1)];
        for i in 0..steps {
            let left = 1.0 - (drawn * i as f32 / (steps - 1) as f32 / taper).min(1.0);
            out.samples.push(Sample {
                starts: i == 0,
                probe: [root.x, root.y, root.depth],
                ..sample(
                    &even,
                    i,
                    (width * left.powf(0.85)).max(0.04),
                    (left * 6.0).min(1.0),
                    LineKind::Crease,
                )
            });
        }
    }

    fn fold(
        &self,
        n: usize,
        web: bool,
        soft: bool,
        depth: f32,
        camera: &Camera,
        out: &mut Drawing,
    ) {
        let count = self.seen.len();
        let turned = if web {
            smoothstep(-0.05, 0.22, self.facing[(count as f32 * 0.45) as usize])
        } else {
            1.0
        };
        if turned < 0.02 {
            return;
        }
        let long = 0.3 + 0.7 * depth.min(1.0);
        let width = camera.line * 0.5 * self.marks[n].width * (0.55 + 0.45 * depth.min(1.0));
        for i in 0..count {
            let t = i as f32 / (count - 1) as f32 / long;
            if t > 1.0 {
                break;
            }
            let begin = if soft {
                [
                    0.3 + 0.7 * smoothstep(0.0, 0.16, t),
                    smoothstep(-0.03, 0.12, t),
                ]
            } else {
                [1.0, 1.0]
            };
            let half = (width * (1.0 - t).powf(0.8) * begin[0]).max(0.15);
            let alpha = smoothstep(-0.3, -0.02, self.facing[i])
                * turned
                * ((1.0 - t) * 6.0).min(1.0)
                * smoothstep(0.03, 0.12, depth)
                * begin[1];
            out.samples.push(Sample {
                starts: i == 0,
                ..sample(
                    &self.seen,
                    i,
                    half * (0.3 + 0.7 * turned),
                    alpha,
                    LineKind::Fold,
                )
            });
        }
    }
}

/// The cloth of the open hand, which marks are pinned to.
pub struct Pattern<'a> {
    pub surface: &'a Surface,
    pub cloth: Vec<SurfacePoint>,
    pub controls: Vec<Vec3>,
    /// The triangles round every point.
    around: Vec<Vec<u32>>,
    /// The points by where they are.
    cells: HashMap<[i32; 3], Vec<u32>>,
}

/// The cube of space `p` is in.
fn cell(p: Vec3) -> [i32; 3] {
    const SIZE: f32 = 0.006;
    [p.x, p.y, p.z].map(|v| (v / SIZE).floor() as i32)
}

impl<'a> Pattern<'a> {
    pub fn new(surface: &'a Surface, cage: &Cage, eye: Vec3) -> Self {
        let mut cloth = Vec::new();
        surface.lay(cage.points(), 1.0, eye, &mut cloth);
        let mut around = vec![Vec::new(); cloth.len()];
        for (t, corners) in surface.triangles.iter().enumerate() {
            for &c in corners {
                around[usize::from(c)].push(t as u32);
            }
        }
        let mut cells: HashMap<[i32; 3], Vec<u32>> = HashMap::new();
        for (i, p) in cloth.iter().enumerate() {
            cells.entry(cell(p.at)).or_default().push(i as u32);
        }
        Self {
            surface,
            cloth,
            controls: cage
                .points()
                .iter()
                .map(|p| vec3(p[0], p[1], p[2]))
                .collect(),
            around,
            cells,
        }
    }

    /// The point of the cloth nearest to `p`, on a side that faces `towards` if one is given.
    fn pin(&self, p: Vec3, towards: Option<Vec3>) -> Option<Pin> {
        const NEAR: usize = 14;
        let away = |i: &u32| {
            let d = self.cloth[*i as usize].at - p;
            d.dot(d)
        };
        let [x, y, z] = cell(p);
        let mut near: Vec<u32> = Vec::new();
        for (dx, dy, dz) in (0..27).map(|n| (n / 9 - 1, n / 3 % 3 - 1, n % 3 - 1)) {
            if let Some(points) = self.cells.get(&[x + dx, y + dy, z + dz]) {
                near.extend(points);
            }
        }
        near.sort_by(|a, b| away(a).total_cmp(&away(b)));
        near.truncate(NEAR);
        let mut best: Option<(f32, Pin)> = None;
        for t in near.iter().flat_map(|&i| &self.around[i as usize]) {
            let corners = self.surface.triangles[*t as usize];
            let first = &self.cloth[usize::from(corners[0])];
            if towards.is_some_and(|d| first.normal.dot(d) < -0.2) {
                continue;
            }
            let u = self.cloth[usize::from(corners[1])].at - first.at;
            let v = self.cloth[usize::from(corners[2])].at - first.at;
            let q = p - first.at;
            let (uu, uv, vv) = (u.dot(u), u.dot(v), v.dot(v));
            let (qu, qv) = (q.dot(u), q.dot(v));
            let scale = uu * vv - uv * uv;
            if scale <= 0.0 {
                continue;
            }
            let mut s = ((vv * qu - uv * qv) / scale).max(0.0);
            let mut t = ((uu * qv - uv * qu) / scale).max(0.0);
            if s + t > 1.0 {
                (s, t) = (s / (s + t), t / (s + t));
            }
            let off = q - u * s - v * t;
            let d = off.dot(off);
            if best.as_ref().is_none_or(|b| d < b.0) {
                best = Some((
                    d,
                    Pin {
                        corners,
                        shares: [1.0 - s - t, s, t],
                    },
                ));
            }
        }
        best.map(|b| b.1)
    }

    /// Pin a path of points to the cloth: press it on, smooth it, press it on again.
    pub fn press(&self, path: Vec<Vec3>, towards: Option<Vec3>) -> (Vec<Pin>, Vec<f32>) {
        let mut path = path;
        let mut pins = Vec::new();
        for _ in 0..4 {
            pins = path
                .iter()
                .filter_map(|&p| self.pin(p, towards))
                .collect::<Vec<_>>();
            let on: Vec<Vec3> = pins.iter().map(|p| p.on(&self.cloth)).collect();
            path = (0..on.len())
                .map(|i| {
                    if i == 0 || i + 1 == on.len() {
                        on[i]
                    } else {
                        on[i] * 0.5 + (on[i - 1] + on[i + 1]) * 0.25
                    }
                })
                .collect();
        }
        let mut along = vec![0.0];
        for w in pins.windows(2) {
            let step = (w[1].on(&self.cloth) - w[0].on(&self.cloth)).len() * 1000.0;
            along.push(along[along.len() - 1] + step);
        }
        (pins, along)
    }
}
