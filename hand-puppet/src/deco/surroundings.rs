//! What is in the way of the things on a finger: the other fingers, both palms and the props that
//! stand still.

use crate::cloth::Cloth;
use crate::glove::Cage;
use crate::hand::{Hand, INDEX, LEFT, RIGHT, posture};
use crate::math::{Frame, Vec3, lerp, vec3};
use crate::props::Props;
use crate::rig::jointed::first_joint;
use crate::rig::{Rig, hose};
use crate::style::Style;

/// Nothing is near.
const CLEAR: f32 = 1.0;

/// How far every place round a palm and its cuff is from the cloth, as it is on an open hand. A
/// palm hardly bends, so that this goes with its bone.
pub struct PalmField {
    from: Vec3,
    count: [usize; 3],
    above: Vec<f32>,
}

/// A place between eight points of the field.
struct Cell {
    corners: [f32; 8],
    part: [f32; 3],
}

impl PalmField {
    /// The distance between two points of the field and how far it goes on round the hand.
    const STEP: f32 = 0.0045;
    const RIM: f32 = 0.009;

    pub fn new(rig: &Rig, cage: &mut Cage, cloth: &Cloth) -> Self {
        let surface = cloth.surface();
        let open = posture(&rig.style().shapes().open);
        cage.drape(&rig.pose(&open, &Frame::IDENTITY, &Frame::IDENTITY), 1.0);
        let mut points = Vec::new();
        surface.lay(cage.points(), 1.0, vec3(0.0, 0.0, 1.0), &mut points);
        let mut palm: Vec<(Vec3, Vec3)> = surface
            .palm
            .iter()
            .map(|&i| (points[i].at, points[i].normal))
            .collect();
        palm.sort_unstable_by(|a, b| a.0.x.total_cmp(&b.0.x));
        let rim = vec3(1.0, 1.0, 1.0) * Self::RIM;
        let (mut low, mut high) = (palm[0].0, palm[0].0);
        for (p, _) in &palm {
            low = vec3(low.x.min(p.x), low.y.min(p.y), low.z.min(p.z));
            high = vec3(high.x.max(p.x), high.y.max(p.y), high.z.max(p.z));
        }
        let from = low - rim;
        let size = high + rim - from;
        let count = [size.x, size.y, size.z].map(|v| (v / Self::STEP).ceil() as usize + 1);
        let mut above = Vec::with_capacity(count.iter().product());
        for z in 0..count[2] {
            for y in 0..count[1] {
                for x in 0..count[0] {
                    let at = from + vec3(x as f32, y as f32, z as f32) * Self::STEP;
                    above.push(nearest(&palm, at));
                }
            }
        }
        Self { from, count, above }
    }

    fn cell(&self, p: Vec3) -> Option<Cell> {
        let q = (p - self.from) * (1.0 / Self::STEP);
        let q = [q.x, q.y, q.z];
        let inside = |k: usize| q[k] >= 0.0 && q[k] < self.count[k] as f32 - 1.0;
        if !(0..3).all(inside) {
            return None;
        }
        let [i, j, k] = q.map(|v| v as usize);
        let (row, sheet) = (self.count[0], self.count[0] * self.count[1]);
        let first = k * sheet + j * row + i;
        let corner = |n: usize| {
            let aside = (n & 1) + if n & 2 == 0 { 0 } else { row };
            self.above[first + aside + if n & 4 == 0 { 0 } else { sheet }]
        };
        Some(Cell {
            corners: [0, 1, 2, 3, 4, 5, 6, 7].map(corner),
            part: q.map(f32::fract),
        })
    }
}

impl Cell {
    fn above(&self) -> f32 {
        let v = &self.corners;
        let [a, b, c] = self.part;
        let low = lerp(lerp(v[0], v[1], a), lerp(v[2], v[3], a), b);
        let high = lerp(lerp(v[4], v[5], a), lerp(v[6], v[7], a), b);
        lerp(low, high, c)
    }

    /// The way out of the palm, in the coordinates of its bone.
    fn out(&self) -> Vec3 {
        let v = &self.corners;
        let [a, b, c] = self.part;
        let x = lerp(
            lerp(v[1] - v[0], v[3] - v[2], b),
            lerp(v[5] - v[4], v[7] - v[6], b),
            c,
        );
        let y = lerp(
            lerp(v[2] - v[0], v[3] - v[1], a),
            lerp(v[6] - v[4], v[7] - v[5], a),
            c,
        );
        let z = lerp(
            lerp(v[4] - v[0], v[5] - v[1], a),
            lerp(v[6] - v[2], v[7] - v[3], a),
            b,
        );
        vec3(x, y, z).unit()
    }
}

/// How far `at` is from the nearest of `points`, which are in the order of their x. Under 0 it is
/// behind it.
fn nearest(points: &[(Vec3, Vec3)], at: Vec3) -> f32 {
    let middle = points.partition_point(|p| p.0.x < at.x);
    let (mut best, mut found) = (f32::MAX, 0);
    let mut look = |i: usize| {
        let away = at - points[i].0;
        let far = away.dot(away);
        if far < best {
            (best, found) = (far, i);
        }
        away.x * away.x < best
    };
    for i in middle..points.len() {
        if !look(i) {
            break;
        }
    }
    for i in (0..middle).rev() {
        if !look(i) {
            break;
        }
    }
    let (point, normal) = points[found];
    best.sqrt().copysign((at - point).dot(normal))
}

/// A part of a finger as a pipe with round ends.
#[derive(Clone, Copy, Debug)]
pub struct Pipe {
    from: Vec3,
    to: Vec3,
    pub radius: f32,
    pub hand: usize,
    pub finger: usize,
    /// Which part of the finger it is, 0 at its root.
    pub part: usize,
}

impl Pipe {
    /// The point in the middle of the pipe that is nearest to `p`.
    pub fn nearest(&self, p: Vec3) -> Vec3 {
        let way = self.to - self.from;
        let t = (p - self.from).dot(way) / way.dot(way).max(1e-9);
        self.from + way * t.clamp(0.0, 1.0)
    }

    pub fn above(&self, p: Vec3) -> f32 {
        (p - self.nearest(p)).len() - self.radius
    }
}

/// All fingers of a hand.
fn pipes(hand: &Hand, out: &mut Vec<Pipe>) {
    /// The rings of a hose where the parts of a toon finger end, and how thick they are.
    const TOON: [(usize, usize, f32); 3] = [(0, 3, 14.4), (3, 5, 14.6), (5, 7, 13.6)];
    const THUMB: [f32; 3] = [11.0, 9.6, 8.0];
    const FINGER: [f32; 3] = [8.6, 7.8, 6.4];
    const LITTLE: [f32; 3] = [7.6, 6.8, 5.4];
    let at = |bone: usize| hand.bones[bone].at.sided(hand.mirror());
    let mut put = |finger: usize, part: usize, from: usize, to: usize, thick: f32| {
        out.push(Pipe {
            from: at(from),
            to: at(to),
            radius: thick * 0.001,
            hand: hand.side,
            finger,
            part,
        });
    };
    match hand.bones.style {
        Style::Toon => {
            for finger in 0..=hose::FINGERS {
                for (part, (from, to, thick)) in TOON.into_iter().enumerate() {
                    let bone = |ring| hose::section(finger, ring);
                    put(finger, part, bone(from), bone(to), thick);
                }
            }
        }
        Style::Dress => {
            for (finger, thick) in [THUMB, FINGER, FINGER, FINGER, LITTLE].iter().enumerate() {
                let first = if finger == 0 {
                    1
                } else {
                    first_joint(finger) + 1
                };
                for part in 0..3 {
                    put(finger, part, first + part, first + part + 1, thick[part]);
                }
            }
        }
    }
}

/// Which parts of its own index finger something does not mind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Own {
    /// All of it.
    All,
    /// All but its root, which is in the way when the finger is bent.
    Outer,
}

/// Everything that is in the way in this frame.
pub struct Surroundings<'a> {
    field: &'a PalmField,
    /// The bones of the palms, and -1 for one that is mirrored.
    palms: [(Frame, f32); 2],
    pub pipes: Vec<Pipe>,
    pub props: &'a Props,
}

impl<'a> Surroundings<'a> {
    pub fn new(field: &'a PalmField, hands: &[Hand; 2], props: &'a Props) -> Self {
        let mut all = Vec::with_capacity(30);
        hands.iter().for_each(|hand| pipes(hand, &mut all));
        Self {
            field,
            palms: [LEFT, RIGHT].map(|h| (*hands[h].bones.palm(), hands[h].mirror())),
            pipes: all,
            props,
        }
    }

    fn cell(&self, h: usize, p: Vec3) -> Option<Cell> {
        let (palm, side) = &self.palms[h];
        self.field.cell(palm.components(p.sided(*side) - palm.at))
    }

    /// How far `p` is above the nearer palm.
    pub fn above_palms(&self, p: Vec3) -> f32 {
        (0..2)
            .filter_map(|h| self.cell(h, p))
            .fold(CLEAR, |least, cell| least.min(cell.above()))
    }

    /// The same for the palm of one hand, with the way out of it.
    pub fn palm(&self, h: usize, p: Vec3) -> Option<(f32, Vec3)> {
        let (palm, side) = &self.palms[h];
        self.cell(h, p)
            .map(|cell| (cell.above(), palm.turn(cell.out()).sided(*side)))
    }

    /// How far `p`, which belongs to something on the index finger of `hand`, is from everything.
    pub fn above(&self, p: Vec3, hand: usize, own: Own) -> f32 {
        let mut near = self.above_palms(p);
        if let Some(wall) = self.props.wall(p) {
            near = near.min(wall.above);
        }
        for pipe in &self.pipes {
            let mine = pipe.hand == hand && pipe.finger == INDEX;
            if !(mine && (own == Own::All || pipe.part > 0)) {
                near = near.min(pipe.above(p));
            }
        }
        near
    }
}
