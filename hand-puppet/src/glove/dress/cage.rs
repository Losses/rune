//! The control cage of the dress glove: every point rides on a bone, and the joints, the knuckles,
//! the wrist and neighbouring fingers push the cloth about.

use super::measured::{FOLLOW, POINTS, THUMB_AXES};
use super::topology::{COLUMNS, CUFF, FIRST_MIDDLE, FRAME_COUNT, column, middle, palm};
use crate::glove::topology::{Ring, Topology};
use crate::math::{Frame, Quat, Vec3, lerp, smoothstep, vec3};
use crate::rig::jointed::{BONE_COUNT, FOREARM, phalanx, relaxed_joint};
use crate::rig::{Bones, PALM};

const HUNDREDTH_MM: f32 = 1e-5;
const MM: f32 = 1e-3;
const MIDDLE_COUNT: usize = FRAME_COUNT - FIRST_MIDDLE;

/// The bones and, for every joint, the frame that halves its bend, with how far the joint bends.
pub struct CageFrames {
    pub frames: [Frame; FRAME_COUNT],
    bends: [f32; MIDDLE_COUNT],
}

impl Default for CageFrames {
    fn default() -> Self {
        Self {
            frames: [Frame::IDENTITY; FRAME_COUNT],
            bends: [0.0; MIDDLE_COUNT],
        }
    }
}

impl CageFrames {
    /// How far joint `j` of finger `f` (thumb first) bends, in radians.
    pub fn bend(&self, f: usize, j: usize) -> f32 {
        self.bend_of(middle(f, j))
    }

    fn bend_of(&self, middle: usize) -> f32 {
        self.bends[middle - FIRST_MIDDLE]
    }

    fn set(&mut self, bones: &Bones) {
        for (frame, bone) in self.frames[..BONE_COUNT].iter_mut().zip(bones.iter()) {
            *frame = *bone;
        }
        for (m, (a, b)) in joints().into_iter().enumerate() {
            let (a, b) = (&bones[a], &bones[b]);
            let z = (a.z + b.z).unit();
            let x = a.x + b.x;
            let x = (x - z * x.dot(z)).unit();
            self.frames[FIRST_MIDDLE + m] = Frame {
                x,
                y: z.cross(x),
                z,
                at: b.at,
            };
            self.bends[m] = b.z.dot(a.y).atan2(b.z.dot(a.z));
        }
    }
}

/// The bones on either side of every frame of [`middle`], and the wrist last.
fn joints() -> [(usize, usize); MIDDLE_COUNT] {
    let mut out = [(0, 0); MIDDLE_COUNT];
    out[0] = (1, 2);
    out[1] = (2, 3);
    for f in 1..5 {
        let first = 2 + (f - 1) * 3;
        out[first] = (0, 5 * f + 1);
        out[first + 1] = (5 * f + 1, 5 * f + 2);
        out[first + 2] = (5 * f + 2, 5 * f + 3);
    }
    out[MIDDLE_COUNT - 1] = (FOREARM, 0);
    out
}

/// A ring of cloth on a joint, and the rings either side, which may not cross its fold.
struct JointRing {
    middle: usize,
    ring: Ring,
    /// The points near it that keep their distance, and the side they stay on.
    near: Vec<(Vec<u16>, f32)>,
}

/// A point on the side of a finger, next to finger `other`.
struct SidePoint {
    point: u16,
    other: usize,
    /// Which way out of the other finger it is.
    side: f32,
    /// The lower-numbered finger of the two.
    pair: usize,
}

/// A knuckle point: how far the bone pushes it out of the back of the hand and towards the tip.
struct Knuckle {
    point: u16,
    middle: usize,
    out: f32,
    along: f32,
}

/// A crease of the cloth round the wrist: it runs `extent` degrees either way from `side`, starts
/// `from` mm past the wrist, climbs `slope` mm in 60 degrees and is `slack` deep on a straight arm.
pub struct WristFold {
    pub side: f32,
    pub extent: f32,
    from: f32,
    slope: f32,
    slack: f32,
}

const fn wrist_fold(side: f32, extent: f32, from: f32, slope: f32, slack: f32) -> WristFold {
    WristFold {
        side,
        extent,
        from,
        slope,
        slack,
    }
}

pub const WRIST_FOLDS: [WristFold; 5] = [
    wrist_fold(-38.0, 78.0, 5.5, 5.5, 0.52),
    wrist_fold(-150.0, 74.0, 12.5, -5.0, 0.45),
    wrist_fold(22.0, 62.0, 15.0, 4.0, 0.28),
    wrist_fold(112.0, 72.0, 5.0, -4.0, 0.12),
    wrist_fold(-95.0, 66.0, 3.5, 2.0, 0.05),
];

impl WristFold {
    /// How far from the wrist the crease is, `d` degrees from its middle, in mm.
    pub fn at(&self, d: f32) -> f32 {
        self.from + self.slope * (d / 60.0)
    }
}

/// How much a wrist fold moves a point: outwards and along the arm.
struct FoldPoint {
    point: u16,
    fold: usize,
    out: [f32; 2],
    raise: f32,
    along: f32,
}

/// Half the width of each phalanx at its two ends, where two fingers press together.
type HalfWidths = [[f32; 2]; 3];

pub struct DressCage {
    /// Where every point sits on its frame.
    local: Vec<Vec3>,
    frames: Vec<u8>,
    /// How much a point of the palm turns with the thumb.
    with_thumb: Vec<f32>,
    joints: Vec<JointRing>,
    sides: Vec<SidePoint>,
    half_widths: [HalfWidths; 4],
    folds: Vec<FoldPoint>,
    knuckles: Vec<Knuckle>,
    thumb_base: Frame,
    /// The control points as they are now, `x y z 1`.
    pub points: Vec<[f32; 4]>,
    pub posed: CageFrames,
    /// How deep each wrist fold is now.
    pub fold_depths: [f32; 5],
}

impl DressCage {
    pub fn new(topology: &Topology) -> Self {
        let local: Vec<Vec3> = POINTS
            .as_chunks::<3>()
            .0
            .iter()
            .map(|p| vec3(f32::from(p[0]), f32::from(p[1]), f32::from(p[2])) * HUNDREDTH_MM)
            .collect();
        debug_assert_eq!(local.len(), topology.point_count());
        let [tx, ty, tz] = THUMB_AXES.map(|a| vec3(a[0], a[1], a[2]));
        let thumb_at = relaxed_joint(1);
        let thumb_base = Frame {
            x: tx,
            y: ty,
            z: tz,
            at: thumb_at,
        };
        Self {
            with_thumb: with_thumb(topology, &local, thumb_at, tz),
            joints: joint_rings(topology, &local, thumb_at, tz),
            sides: side_points(topology),
            half_widths: half_widths(topology, &local),
            folds: fold_points(&local),
            knuckles: knuckles(),
            thumb_base,
            points: vec![[0.0, 0.0, 0.0, 1.0]; local.len()],
            frames: topology.frames.clone(),
            local,
            posed: CageFrames::default(),
            fold_depths: [0.0; 5],
        }
    }

    /// How much of point `i` belongs to the mound of the thumb.
    pub fn mound(&self, i: usize) -> f32 {
        self.with_thumb[i]
    }

    pub fn local(&self, i: usize) -> Vec3 {
        self.local[i]
    }

    /// Puts the control points on the bones.
    pub fn drape(&mut self, bones: &Bones) {
        self.posed.set(bones);
        self.ride(bones);
        self.crease_wrist(bones);
        self.bend_joints();
        self.raise_knuckles();
        self.press_fingers();
    }

    fn get(&self, i: u16) -> Vec3 {
        let p = self.points[usize::from(i)];
        vec3(p[0], p[1], p[2])
    }

    fn put(&mut self, i: u16, p: Vec3) {
        self.points[usize::from(i)] = [p.x, p.y, p.z, 1.0];
    }

    fn ride(&mut self, bones: &Bones) {
        let turned = bones[PALM]
            .inverse()
            .then(&bones[1])
            .then(&self.thumb_base.inverse())
            .rotation();
        for i in 0..self.local.len() {
            let frame = usize::from(self.frames[i]);
            let share = self.with_thumb[i];
            let mut p = self.local[i];
            if share > 0.0 && frame == 0 {
                let q = Quat {
                    x: turned.x * share,
                    y: turned.y * share,
                    z: turned.z * share,
                    w: 1.0 + (turned.w - 1.0) * share,
                }
                .unit();
                p = q.rotate(p - self.thumb_base.at) + self.thumb_base.at;
            }
            self.put(i as u16, self.posed.frames[frame].place(p));
        }
        for f in &FOLLOW {
            let at = vec3(f32::from(f.at[0]), f32::from(f.at[1]), f32::from(f.at[2]));
            let there = self.posed.frames[usize::from(f.bone)].place(at * HUNDREDTH_MM);
            self.put(f.point, self.get(f.point).lerp(there, f.weight));
        }
    }

    fn crease_wrist(&mut self, bones: &Bones) {
        let arm = bones[FOREARM];
        let (tx, ty) = (-bones[PALM].z.dot(arm.x), -bones[PALM].z.dot(arm.y));
        for (depth, fold) in self.fold_depths.iter_mut().zip(&WRIST_FOLDS) {
            let (ny, nx) = fold.side.to_radians().sin_cos();
            *depth = (fold.slack + (nx * tx + ny * ty) * 1.7).clamp(0.0, 1.15);
        }
        for f in &self.folds {
            let depth = self.fold_depths[f.fold];
            if depth < 0.01 {
                continue;
            }
            let out = (arm.x * f.out[0] + arm.y * f.out[1]) * (f.raise * depth);
            let moved = self.get(f.point) + out + arm.z * (f.along * depth);
            self.points[usize::from(f.point)] = [moved.x, moved.y, moved.z, 1.0];
        }
    }

    /// The back of a bent joint sticks out, its inside folds in, and no ring crosses the fold.
    fn bend_joints(&mut self) {
        const CLOSEST: f32 = 0.0010;
        const FREE: f32 = 0.0038;
        for n in 0..self.joints.len() {
            let joint = &self.joints[n];
            let f = self.posed.frames[joint.middle];
            let bend = self.posed.bend_of(joint.middle);
            let out = 1.0 + (1.0 / (bend.abs().min(1.9) / 2.0).cos() - 1.0) * 0.62;
            let fold = 1.0 - 0.55 * smoothstep(0.25, 1.75, bend);
            for i in joint.ring {
                let y = self.local[usize::from(i)].y;
                let grow = if y > 0.0 { out } else { fold };
                let p = self.points[usize::from(i)];
                let p = vec3(p[0], p[1], p[2]) + f.y * (y * (grow - 1.0));
                self.points[usize::from(i)] = [p.x, p.y, p.z, 1.0];
            }
            if bend.abs() <= 0.08 {
                continue;
            }
            let inwards = if bend < 0.0 { -1.0 } else { 1.0 };
            for (points, side) in &joint.near {
                for &i in points {
                    let p = self.points[usize::from(i)];
                    let p = vec3(p[0], p[1], p[2]);
                    let d = (p - f.at).dot(f.z) * side;
                    if d >= FREE {
                        continue;
                    }
                    let push =
                        CLOSEST + (FREE - CLOSEST) * ((d - FREE) / (FREE - CLOSEST)).exp() - d;
                    let p = p + f.z * (side * push) - f.y * (push * 0.30 * inwards);
                    self.points[usize::from(i)] = [p.x, p.y, p.z, 1.0];
                }
            }
        }
    }

    /// In a fist the heads of the metacarpals stand out and the cloth between them sinks.
    fn raise_knuckles(&mut self) {
        for n in 0..self.knuckles.len() {
            let k = &self.knuckles[n];
            let f = self.posed.frames[k.middle];
            let share = smoothstep(0.30, 1.45, self.posed.bend_of(k.middle));
            let moved = f.y * (k.out * share) + f.z * (k.along * share);
            let i = k.point;
            self.put(i, self.get(i) + moved);
        }
    }

    /// Fingers side by side flatten each other a little and leave a gap as wide as a line; two
    /// bent together close it.
    fn press_fingers(&mut self) {
        let mut together = [0.0f32; 4];
        for (f, t) in together.iter_mut().enumerate().skip(1) {
            let (a, b) = (self.posed.bend(f, 0), self.posed.bend(f + 1, 0));
            *t = smoothstep(0.6, 1.25, a.min(b)) * smoothstep(0.5, 0.15, (a - b).abs());
        }
        for n in 0..self.sides.len() {
            let SidePoint {
                point,
                other,
                side,
                pair,
            } = self.sides[n];
            let bent = together[pair];
            let p = self.get(point);
            let (mut most, mut away) = (0.0f32, Vec3::ZERO);
            let mut pull: Option<(f32, f32, Vec3)> = None;
            for j in 0..3 {
                let f = &self.posed.frames[5 * other + 1 + j];
                let c = f.components(p - f.at);
                let along = -c.z / phalanx(other, j);
                if !(-0.3..=1.3).contains(&along) {
                    continue;
                }
                let (x, y) = (c.x * side, c.y.abs());
                let [near, far] = self.half_widths[other - 1][j];
                let width = lerp(near, far, along.clamp(0.0, 1.0)) + 0.0009;
                if bent > 0.0 && x > width - 0.0004 {
                    let gap = x - width + 0.0005;
                    let share = bent
                        * smoothstep(-0.25, 0.05, along)
                        * smoothstep(1.25, 0.95, along)
                        * (1.0 - smoothstep(0.0085, 0.0130, y))
                        * smoothstep(0.0085, 0.0045, gap);
                    if share > 0.0 && pull.is_none_or(|(g, ..)| gap < g) {
                        pull = Some((gap, share, f.x));
                    }
                }
                if x > width + 0.0012 || x < 0.0 {
                    continue;
                }
                let deep = width - x;
                let push = if deep > 0.0006 {
                    deep
                } else {
                    0.0006 * (deep / 0.0006 - 1.0).exp()
                };
                let push = push.min(0.0045)
                    * smoothstep(-0.3, 0.02, along)
                    * smoothstep(1.3, 0.98, along)
                    * (1.0 - smoothstep(0.0090, 0.0145, y));
                if push > most {
                    (most, away) = (push, f.x);
                }
            }
            match pull {
                Some((gap, share, x)) if most < 0.0002 => {
                    self.put(point, p - x * ((gap * 0.5).min(0.0030) * share * side));
                }
                _ if most > 0.0 => self.put(point, p + away * (most * 0.5 * side)),
                _ => {}
            }
        }
    }
}

/// How far, in mm, `p` is from the thumb's metacarpal.
fn from_metacarpal(p: Vec3, base: Vec3, axis: Vec3) -> f32 {
    let along = -axis * phalanx(0, 0);
    let t = ((p - base).dot(along) / along.dot(along)).clamp(0.0, 1.0);
    (p - (base + along * t)).len() / MM
}

fn with_thumb(topology: &Topology, local: &[Vec3], base: Vec3, axis: Vec3) -> Vec<f32> {
    let mut out = vec![0.0; local.len()];
    for r in 2..8 {
        for i in r * COLUMNS..(r + 1) * COLUMNS {
            let near = smoothstep(40.0, 14.0, from_metacarpal(local[i], base, axis));
            out[i] = 0.92 * near * if r == 7 { 0.6 } else { 1.0 };
        }
    }
    for i in topology.fingers[0].rings[0] {
        out[usize::from(i)] = 1.0;
    }
    out
}

fn joint_rings(topology: &Topology, local: &[Vec3], base: Vec3, axis: Vec3) -> Vec<JointRing> {
    let mut out = Vec::new();
    for (f, tube) in topology.fingers.iter().enumerate() {
        for j in 0..2 {
            let k: usize = match (f, j) {
                (0, 0) => 1,
                (0, _) => 5,
                (_, 0) => 2,
                _ => 6,
            };
            let phalanx_before = if f > 0 && j == 0 { 0 } else { j };
            let length = phalanx(f, phalanx_before);
            let near = [
                (k.checked_sub(1), 1.0),
                (Some(k + 1), -1.0),
                (k.checked_sub(2), 1.0),
                (Some(k + 2), -1.0),
            ];
            let near = near
                .into_iter()
                .filter_map(|(ring, side)| Some((tube.rings.get(ring?)?, side)))
                .map(|(ring, side)| {
                    let kept = ring
                        .iter()
                        .copied()
                        .filter(|&i| {
                            let i = usize::from(i);
                            let z = if f == 0 && topology.frames[i] == 0 {
                                (local[i] - base).dot(axis)
                            } else {
                                local[i].z
                            };
                            // A point near the fold of a straight finger is not kept off it.
                            (if side > 0.0 { z + length } else { -z }) > 0.0042
                        })
                        .collect();
                    (kept, side)
                })
                .collect();
            out.push(JointRing {
                middle: middle(f, if f > 0 { j + 1 } else { j }),
                ring: tube.rings[k],
                near,
            });
        }
    }
    out
}

fn side_points(topology: &Topology) -> Vec<SidePoint> {
    let mut out = Vec::new();
    for pair in 1..4 {
        for (finger, other, side, columns) in [
            (pair, pair + 1, 1.0, [3, 4]),
            (pair + 1, pair, -1.0, [0, 7]),
        ] {
            for ring in &topology.fingers[finger].rings {
                for k in columns {
                    out.push(SidePoint {
                        point: ring[k],
                        other,
                        side,
                        pair,
                    });
                }
            }
        }
    }
    out
}

fn half_widths(topology: &Topology, local: &[Vec3]) -> [HalfWidths; 4] {
    std::array::from_fn(|n| {
        let rings = &topology.fingers[n + 1].rings;
        let width = |r: usize| {
            [0, 7, 3, 4]
                .iter()
                .map(|&k| local[usize::from(rings[r][k])].x.abs())
                .sum::<f32>()
                / 4.0
                * 0.96
        };
        [
            [width(0), width(2)],
            [width(2), width(6)],
            [width(6), width(9) * 0.86],
        ]
    })
}

fn fold_points(local: &[Vec3]) -> Vec<FoldPoint> {
    let bump = |d: f32, at: f32, wide: f32| (-((d - at) / wide).powi(2)).exp();
    let profile = |d: f32| bump(d, -5.0, 2.8) - bump(d, 0.4, 2.2) * 1.15 + bump(d, 5.2, 2.6) * 0.45;
    let mut out = Vec::new();
    for r in 8..16 {
        for c in 0..COLUMNS {
            let i = r * COLUMNS + c;
            let p = local[i];
            let across = p.x.hypot(p.y);
            let around = p.y.atan2(p.x).to_degrees();
            for (n, fold) in WRIST_FOLDS.iter().enumerate() {
                let d = (around - fold.side + 540.0) % 360.0 - 180.0;
                let fade = if d.abs() < fold.extent {
                    (d / fold.extent * 90.0).to_radians().cos().powf(1.2)
                } else {
                    0.0
                };
                let from = p.z / MM - fold.at(d);
                let raise = profile(from) * fade;
                if raise.abs() > 0.03 {
                    out.push(FoldPoint {
                        point: i as u16,
                        fold: n,
                        out: [p.x / across, p.y / across],
                        raise: raise * 0.0030,
                        along: (-((from + 4.0) / 3.0).powi(2)).exp() * fade * 0.0016,
                    });
                }
            }
        }
    }
    out
}

fn knuckles() -> Vec<Knuckle> {
    const SIZE: [f32; 4] = [1.0, 1.12, 1.0, 0.86];
    let mut out = Vec::new();
    for f in 1..5 {
        let valley = |outer: bool| if outer { 0.0006 } else { -0.0016 };
        let points = [
            (1, 1, 0.0048, -0.0010),
            (1, 2, 0.0048, -0.0010),
            (1, 0, valley(f == 1), 0.0),
            (1, 3, valley(f == 4), 0.0),
            (0, 1, 0.0022, 0.0),
            (0, 2, 0.0022, 0.0),
            (2, 1, 0.0012, 0.0),
            (2, 2, 0.0012, 0.0),
        ];
        for (row, k, outwards, along) in points {
            out.push(Knuckle {
                point: palm(row, column(f, k) as i32),
                middle: middle(f, 0),
                out: outwards * SIZE[f - 1],
                along: along * SIZE[f - 1],
            });
        }
    }
    out
}

/// The row of the sleeve that is `z` mm past the wrist, as a fraction.
pub fn cuff_row(z: f32) -> f32 {
    if z <= 0.0 {
        return 8.0 + z / 13.0;
    }
    if z < CUFF[0] {
        return 8.0 + z / CUFF[0];
    }
    CUFF.windows(2).position(|w| z < w[1]).map_or(20.0, |i| {
        9.0 + i as f32 + (z - CUFF[i]) / (CUFF[i + 1] - CUFF[i])
    })
}
