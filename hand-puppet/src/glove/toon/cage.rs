//! The control cage of the toon glove: every point rides on a bone, the base of the thumb grows out
//! of the flesh of the palm, and the cuff slides round the heel of the hand.

use super::flesh::Flesh;
use super::relax::{Relaxed, faces_round};
use super::topology::{COLUMNS, HOLE_COLUMN, PALM_ROWS, palm, resting, ring_point, turn};
use crate::glove::topology::{AROUND, Ring, Topology};
use crate::math::{Frame, Quat, Vec3, vec3};
use crate::rig::hose::{MM, THUMB_RINGS, WRIST, section};
use crate::rig::{Bones, Finger, PALM, Posture, Rig, Thumb};
use crate::style::Style;

/// How much the last rows of the palm bend with the wrist.
const SOFT_ROWS: [(usize, f32); 3] = [(5, 0.05), (6, 0.18), (7, 0.42)];
/// How far the cuff hangs down towards the eye, as a part of its width, and how much of that the
/// rows of the palm before it do.
const SMILE: f32 = 0.24;
const SMILING_ROWS: [(usize, f32); 3] = [(6, 0.12), (7, 0.42), (8, 0.86)];

/// The points round the base of the thumb, which lie on the flesh, and after them those next to
/// them.
struct Patch {
    points: Vec<u16>,
    /// The neighbours of each point on the flesh, as places in `points`.
    neighbours: Vec<Vec<u16>>,
}

pub struct ToonCage {
    /// Where every point sits on its frame.
    resting: Vec<Vec3>,
    frames: Vec<u8>,
    /// Rows of the palm and the cuff together.
    rows: usize,
    /// The hole of the thumb and its rings.
    hole: Ring,
    thumb: Vec<Ring>,
    flesh: Flesh,
    relaxed: Relaxed,
    patch: Patch,
    /// The points of [`Self::patch`] in millimetres of the palm.
    here: Vec<Vec3>,
    smoothed: Vec<Vec3>,
    /// The control points as they are now, `x y z 1`.
    pub points: Vec<[f32; 4]>,
    /// How much of the way to the eye the cuff opens: over 0 one looks into it.
    pub tilt: f32,
}

/// The posture that the glove is made in.
pub fn open_hand() -> Posture {
    Posture {
        thumb: Thumb {
            base: Quat::euler(-40.0, -30.0, -66.0),
            mcp: 0.0,
            ip: 0.0,
            bow: 0.0,
        },
        fingers: [-2.0, 0.0, 4.0, 4.0].map(|yaw| Finger {
            mcp: 4.0,
            pip: 6.0,
            dip: 4.0,
            yaw,
            ..Finger::default()
        }),
        stretch: 1.0,
    }
}

impl Patch {
    fn new(topology: &Topology, hole: &Ring) -> Self {
        let mut points: Vec<u16> = (2..=7)
            .flat_map(|r| (HOLE_COLUMN - 7..=HOLE_COLUMN + 8).map(move |c| palm(r, c)))
            .filter(|i| !hole.contains(i))
            .collect();
        let count = points.len();
        let neighbours = (0..count)
            .map(|n| {
                let own = points[n];
                let mut beside: Vec<u16> = Vec::new();
                for face in faces_round(topology, own) {
                    for k in 0..4 {
                        let (a, b) = (face[k], face[(k + 1) & 3]);
                        let other = match own {
                            _ if own == a => b,
                            _ if own == b => a,
                            _ => continue,
                        };
                        let place = points.iter().position(|&p| p == other);
                        let place = place.unwrap_or_else(|| {
                            points.push(other);
                            points.len() - 1
                        }) as u16;
                        if !beside.contains(&place) {
                            beside.push(place);
                        }
                    }
                }
                beside
            })
            .collect();
        Self { points, neighbours }
    }
}

impl ToonCage {
    pub fn new(topology: &Topology) -> Self {
        let resting = resting();
        debug_assert_eq!(resting.len(), topology.point_count());
        let thumb = &topology.fingers[0];
        let mut cage = Self {
            points: vec![[0.0, 0.0, 0.0, 1.0]; resting.len()],
            resting,
            frames: topology.frames.clone(),
            rows: topology.rows,
            hole: thumb.base,
            thumb: thumb.rings.clone(),
            flesh: Flesh::new(),
            relaxed: Relaxed::default(),
            patch: Patch::new(topology, &thumb.base),
            here: Vec::new(),
            smoothed: Vec::new(),
            tilt: 0.0,
        };
        let still = Frame::IDENTITY;
        let bones = Rig::new(Style::Toon).pose(&open_hand(), &still, &still);
        cage.ride(&bones);
        cage.root_thumb(&bones);
        cage.untwist(&bones);
        cage.ride(&bones);
        cage.root_thumb(&bones);
        cage.relaxed = Relaxed::new(topology, &cage.points, &cage.hole);
        cage
    }

    pub fn drape(&mut self, bones: &Bones) {
        self.ride(bones);
        self.root_thumb(bones);
        self.relaxed.lay(&mut self.points);
        self.melt(&bones[PALM]);
        self.bend_heel(bones);
    }

    /// `eye` is where the hand is seen from, mirrored like the hand.
    pub fn drape_for(&mut self, bones: &Bones, eye: Vec3) {
        self.drape(bones);
        self.smile(bones.forearm(), eye);
    }

    fn get(&self, i: u16) -> Vec3 {
        let p = self.points[usize::from(i)];
        vec3(p[0], p[1], p[2])
    }

    fn put(&mut self, i: u16, p: Vec3) {
        self.points[usize::from(i)] = [p.x, p.y, p.z, 1.0];
    }

    fn ride(&mut self, bones: &Bones) {
        for ((out, &p), &frame) in self.points.iter_mut().zip(&self.resting).zip(&self.frames) {
            let at = bones[usize::from(frame)].place(p);
            *out = [at.x, at.y, at.z, 1.0];
        }
    }

    /// Turns the rings of the thumb so that their points are opposite those of the hole, and no
    /// cloth is wrung.
    fn untwist(&mut self, bones: &Bones) {
        let middle = self
            .hole
            .iter()
            .fold(Vec3::ZERO, |sum, &i| sum + self.get(i))
            * 0.125;
        let root = &bones[section(0, 0)];
        let (mut across, mut up) = (0.0, 0.0);
        for (k, &i) in self.hole.iter().enumerate() {
            let v = root.components(self.get(i) - middle);
            let (sin, cos) = (v.y.atan2(v.x) - (22.5 + 45.0 * k as f32).to_radians()).sin_cos();
            across += cos;
            up += sin;
        }
        let twist = up.atan2(across).to_degrees() / 45.0;
        for (ring, &size) in self.thumb.iter().zip(&THUMB_RINGS[1..]) {
            for (k, &i) in ring.iter().enumerate() {
                self.resting[usize::from(i)] = ring_point(size, k, twist);
            }
        }
    }

    /// The first rings of the thumb: from the eight points of the third one a line goes over the
    /// flesh towards the palm and ends a little past the fillet, where the hole is. The two rings
    /// between share its length. Where the palm is nearer the line is shorter, and so the rings
    /// slant by themselves.
    fn root_thumb(&mut self, bones: &Bones) {
        const STEPS: usize = 11;
        const STEP: f32 = 2.0;
        const EDGE: f32 = 0.5;
        let hand = bones[PALM];
        self.flesh.thumb = std::array::from_fn(|k| to_palm(&hand, bones[section(0, k)].at));
        let axis = (self.flesh.thumb[2] - self.flesh.thumb[3]).unit();
        for k in 0..AROUND {
            let mut path = [Vec3::ZERO; STEPS + 1];
            path[0] = to_palm(&hand, self.get(self.thumb[2][k]));
            let mut way = axis;
            let mut felt = self.flesh.at(path[0]);
            let mut end = None;
            for i in 1..=STEPS {
                let out = felt.out.unit();
                way = (way - out * way.dot(out)).unit();
                let next = path[i - 1] + way * STEP;
                let before = felt.thumb;
                felt = self.flesh.at(next);
                path[i] = next + felt.to_surface(STEP);
                if end.is_none() && felt.thumb < EDGE {
                    let step = before - felt.thumb;
                    let part = (before - EDGE) / if step == 0.0 { 1.0 } else { step };
                    end = Some((i - 1) as f32 + part.clamp(0.0, 1.0));
                }
            }
            let end = end.unwrap_or(STEPS as f32).clamp(3.0, STEPS as f32 - 1.0);
            let on = |t: f32| {
                let i = (t as usize).min(STEPS - 1);
                from_palm(&hand, path[i].lerp(path[i + 1], t - i as f32))
            };
            self.put(self.thumb[1][k], on(end / 3.0));
            self.put(self.thumb[0][k], on(end * 2.0 / 3.0));
            self.put(self.hole[k], on(end));
        }
    }

    /// Lets the cloth round the base of the thumb sink onto the flesh, smooth all over.
    fn melt(&mut self, hand: &Frame) {
        self.here.clear();
        for &i in &self.patch.points {
            let p = self.points[usize::from(i)];
            self.here.push(to_palm(hand, vec3(p[0], p[1], p[2])));
        }
        for round in 0..3 {
            self.smoothed.clear();
            for (own, beside) in self.here.iter().zip(&self.patch.neighbours) {
                let mut p = *own;
                if round > 0 {
                    let sum = beside
                        .iter()
                        .fold(Vec3::ZERO, |sum, &n| sum + self.here[usize::from(n)]);
                    p = p * 0.5 + sum * (0.5 / beside.len() as f32);
                }
                for _ in 0..2 {
                    p += self.flesh.at(p).to_surface(f32::MAX);
                }
                self.smoothed.push(p);
            }
            self.here[..self.smoothed.len()].copy_from_slice(&self.smoothed);
        }
        for (&i, &p) in self.patch.points.iter().zip(&self.smoothed) {
            let at = from_palm(hand, p);
            self.points[usize::from(i)] = [at.x, at.y, at.z, 1.0];
        }
    }

    /// The heel of the hand goes with the wrist a little.
    fn bend_heel(&mut self, bones: &Bones) {
        let (hand, wrist) = (bones[PALM], bones[WRIST]);
        for (r, share) in SOFT_ROWS {
            for i in (0..COLUMNS).map(|c| palm(r, c)) {
                let p = self.get(i);
                let bent = wrist.place(hand.components(p - hand.at));
                self.put(i, p.lerp(bent, share));
            }
        }
    }

    /// The cuff is a curve that hangs down in the picture, however the hand is turned: the side
    /// towards the eye sinks and both ends rise. Where one would look into it a little, it is
    /// turned flat.
    fn smile(&mut self, arm: &Frame, eye: Vec3) {
        const FLAT: f32 = 0.42;
        let to = arm.components(eye - arm.at);
        let across = to.x.hypot(to.y);
        let across = if across > 0.0 { across } else { 1.0 };
        let (u, v) = (to.x / across, to.y / across);
        let [_, half_width, half_thickness, _] = PALM_ROWS[PALM_ROWS.len() - 1];
        let wide = (v * half_width).hypot(u * half_thickness);
        let hang = (across / across.hypot(to.z)).powi(2) * SMILE * wide;
        self.tilt = to.z / across;
        let flat = if self.tilt > 0.0 {
            FLAT * (self.tilt / FLAT).tanh()
        } else {
            0.0
        };
        for r in SMILING_ROWS[0].0..self.rows {
            let share = SMILING_ROWS.iter().find(|s| s.0 == r).map_or(1.0, |s| s.1);
            for c in 0..COLUMNS {
                let (sin, cos) = turn(c).sin_cos();
                let (x, y) = (cos * half_width, sin * half_thickness);
                let t = (x * v - y * u) / wide;
                let down = (0.62 - t * t) * hang + (x * u + y * v) * flat;
                let i = palm(r, c);
                self.put(i, self.get(i) + arm.z * (down * share * MM));
            }
        }
    }
}

/// A point of the world in millimetres of the palm.
fn to_palm(hand: &Frame, p: Vec3) -> Vec3 {
    hand.components(p - hand.at) * (1.0 / MM)
}

fn from_palm(hand: &Frame, p: Vec3) -> Vec3 {
    hand.place(p * MM)
}
