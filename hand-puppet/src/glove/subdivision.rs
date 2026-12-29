//! The smooth cloth over the cage: Catmull-Clark subdivision, worked out once as weights of the
//! control points, so that a frame only has to add them up.

use std::collections::HashMap;

use fearless_simd::{Level, Simd, dispatch, f32x4, prelude::*};

use super::cage::Cage;
use super::topology::{PALM_PART, Quad, Topology};
use crate::math::{Vec3, smoothstep, vec3};

/// A point as a weighted sum of control points.
#[derive(Clone)]
struct Mix(Vec<(u16, f64)>);

/// Adds up mixes. The control points of the sum keep the order they come in.
struct Mixer {
    sums: Vec<f64>,
    seen: Vec<u32>,
    round: u32,
}

impl Mixer {
    fn new(points: usize) -> Self {
        Self {
            sums: vec![0.0; points],
            seen: vec![0; points],
            round: 0,
        }
    }

    fn mix(&mut self, parts: &[(&Mix, f64)]) -> Mix {
        self.round += 1;
        let mut order: Vec<u16> = Vec::new();
        for (mix, share) in parts {
            for &(point, weight) in &mix.0 {
                let p = usize::from(point);
                if self.seen[p] != self.round {
                    self.seen[p] = self.round;
                    self.sums[p] = 0.0;
                    order.push(point);
                }
                self.sums[p] += weight * share;
            }
        }
        Mix(order
            .into_iter()
            .map(|p| (p, self.sums[usize::from(p)]))
            .collect())
    }
}

/// A face seen from one of its corners: the corner after it, the one across, the one before it and
/// the number of the face.
#[derive(Clone, Copy, PartialEq)]
struct Corner {
    next: u16,
    across: u16,
    before: u16,
    face: usize,
}

/// The faces round a point in order. At the rim of the cloth they do not close.
struct Fan {
    corners: Vec<Corner>,
    open: bool,
}

fn fans(points: usize, faces: &[Quad]) -> Vec<Fan> {
    let mut around: Vec<Vec<Corner>> = vec![Vec::new(); points];
    for (face, f) in faces.iter().enumerate() {
        for k in 0..4 {
            around[usize::from(f[k])].push(Corner {
                next: f[(k + 1) & 3],
                across: f[(k + 2) & 3],
                before: f[(k + 3) & 3],
                face,
            });
        }
    }
    around
        .into_iter()
        .map(|list| {
            let rim = list
                .iter()
                .find(|a| !list.iter().any(|b| b.before == a.next))
                .copied();
            let first = rim.unwrap_or(list[0]);
            let mut corners = vec![first];
            while corners.len() < list.len() {
                let last = corners[corners.len() - 1];
                match list.iter().find(|b| b.next == last.before) {
                    Some(&c) if c != first => corners.push(c),
                    _ => break,
                }
            }
            Fan {
                corners,
                open: rim.is_some(),
            }
        })
        .collect()
}

fn edge_key(a: u16, b: u16) -> (u16, u16) {
    (a.min(b), a.max(b))
}

/// One round of Catmull-Clark.
fn refine(mixer: &mut Mixer, points: &[Mix], faces: &[Quad]) -> (Vec<Mix>, Vec<Quad>) {
    let n = points.len();
    let point = |v: u16| &points[usize::from(v)];
    let centres: Vec<Mix> = faces
        .iter()
        .map(|f| mixer.mix(&f.map(|v| (point(v), 0.25))))
        .collect();
    let mut edges: Vec<(u16, u16, Vec<usize>)> = Vec::new();
    let mut edge_of: HashMap<(u16, u16), usize> = HashMap::new();
    for (i, f) in faces.iter().enumerate() {
        for k in 0..4 {
            let (a, b) = (f[k], f[(k + 1) & 3]);
            let e = *edge_of.entry(edge_key(a, b)).or_insert_with(|| {
                edges.push((a, b, Vec::new()));
                edges.len() - 1
            });
            edges[e].2.push(i);
        }
    }
    let mut out: Vec<Mix> = Vec::with_capacity(n + edges.len() + faces.len());
    for (v, fan) in fans(n, faces).iter().enumerate() {
        let m = fan.corners.len();
        let own = &points[v];
        if fan.open {
            let (first, last) = (fan.corners[0].next, fan.corners[m - 1].before);
            out.push(mixer.mix(&[(own, 0.75), (point(first), 0.125), (point(last), 0.125)]));
        } else {
            let m = m as f64;
            let share = 1.0 / (m * m);
            let mut parts = vec![(own, (m - 2.0) / m)];
            for c in &fan.corners {
                parts.push((point(c.next), share));
                parts.push((&centres[c.face], share));
            }
            out.push(mixer.mix(&parts));
        }
    }
    for (a, b, sides) in &edges {
        let (a, b) = (point(*a), point(*b));
        out.push(if let [s, t] = sides[..] {
            mixer.mix(&[
                (a, 0.25),
                (b, 0.25),
                (&centres[s], 0.25),
                (&centres[t], 0.25),
            ])
        } else {
            mixer.mix(&[(a, 0.5), (b, 0.5)])
        });
    }
    let first_face = n + edges.len();
    let edge = |a: u16, b: u16| (n + edge_of[&edge_key(a, b)]) as u16;
    let mut finer = Vec::with_capacity(faces.len() * 4);
    for (i, f) in faces.iter().enumerate() {
        for k in 0..4 {
            finer.push([
                f[k],
                edge(f[k], f[(k + 1) & 3]),
                (first_face + i) as u16,
                edge(f[k], f[(k + 3) & 3]),
            ]);
        }
    }
    out.extend(centres);
    (out, finer)
}

/// Where every point ends up on the smooth surface, and two directions along the surface there.
fn limits(mixer: &mut Mixer, points: &[Mix], faces: &[Quad]) -> Vec<[Mix; 3]> {
    use std::f64::consts::{PI, TAU};
    let point = |v: u16| &points[usize::from(v)];
    fans(points.len(), faces)
        .iter()
        .enumerate()
        .map(|(v, fan)| {
            let own = &points[v];
            let count = fan.corners.len();
            if fan.open {
                let (a, b) = (
                    point(fan.corners[0].next),
                    point(fan.corners[count - 1].before),
                );
                let inwards = if count > 1 {
                    point(fan.corners[0].before)
                } else {
                    point(fan.corners[0].across)
                };
                return [
                    mixer.mix(&[(own, 2.0 / 3.0), (a, 1.0 / 6.0), (b, 1.0 / 6.0)]),
                    mixer.mix(&[(a, 1.0), (b, -1.0)]),
                    mixer.mix(&[(inwards, 1.0), (own, -1.0)]),
                ];
            }
            let n = count as f64;
            let k = 1.0 / (n * (n + 5.0));
            let turn = (TAU / n).cos();
            let wide = 1.0 + turn + (PI / n).cos() * (2.0 * (9.0 + turn)).sqrt();
            let mut at = vec![(own, n * n * k)];
            let (mut u, mut w) = (Vec::new(), Vec::new());
            for (i, c) in fan.corners.iter().enumerate() {
                let (p, q) = (TAU * i as f64 / n, TAU * (i + 1) as f64 / n);
                let (edge, face) = (point(c.next), point(c.across));
                at.extend([(edge, 4.0 * k), (face, k)]);
                u.extend([(edge, wide * p.cos()), (face, p.cos() + q.cos())]);
                w.extend([(edge, wide * p.sin()), (face, p.sin() + q.sin())]);
            }
            [mixer.mix(&at), mixer.mix(&u), mixer.mix(&w)]
        })
        .collect()
}

/// Added to the number of a finger on its outer half.
pub const TIP: u8 = 8;
/// The first ring of a finger that is on its outer half.
const FIRST_TIP_RING: usize = 4;
/// The rows of the palm where the wrist and the cuff begin.
const FIRST_WRIST_ROW: usize = 4;
const FIRST_CUFF_ROW: usize = 10;

/// The part with the largest share.
fn most(shares: &[f64; 6]) -> u8 {
    let mut best = 0;
    for (k, share) in shares.iter().enumerate() {
        if *share > shares[best] {
            best = k;
        }
    }
    best as u8
}

/// A control point's share in a point of the surface and in the two directions along it there.
#[derive(Clone, Copy)]
struct Share {
    control: u32,
    at: f32,
    u: f32,
    v: f32,
}

/// A point of the cloth in the world this frame. `facing` is the cosine between the normal and the
/// line to the eye: above 0 the cloth faces the eye.
#[derive(Clone, Copy, Debug, Default)]
pub struct SurfacePoint {
    pub at: Vec3,
    pub normal: Vec3,
    pub facing: f32,
}

/// The cloth as triangles over weighted sums of the control points.
pub struct Surface {
    /// The shares of point `i` are `shares[starts[i]..starts[i + 1]]`.
    starts: Vec<u32>,
    shares: Vec<Share>,
    pub triangles: Vec<[u16; 3]>,
    /// The edges the triangles share, and the three edges of each triangle.
    pub edges: Vec<[u16; 2]>,
    pub triangle_edges: Vec<[u16; 3]>,
    /// The part of the hand a point is on: the finger, or 5.
    pub part: Vec<u8>,
    /// The points that are palm for at least a half.
    pub palm: Vec<usize>,
    /// The part a point counts to where fingers touch: like `part`, but the root of a finger is
    /// palm, and the outer half of a finger has [`TIP`] added.
    pub touching: Vec<u8>,
    /// How much of a point is on the mound of the thumb.
    pub mound: Vec<f32>,
    /// How much of a point is on the lining turned into the cuff.
    pub lining: Vec<f32>,
    /// How far down the arm a point is: 0 on the hand, 1 on the wrist, 2 on the cuff.
    pub zone: Vec<f32>,
    level: Level,
}

impl Surface {
    pub fn new(topology: &Topology, cage: &Cage) -> Self {
        let count = topology.point_count();
        let mut mixer = Mixer::new(count);
        let own: Vec<Mix> = (0..count).map(|i| Mix(vec![(i as u16, 1.0)])).collect();
        let (points, faces) = refine(&mut mixer, &own, &topology.faces);
        let mut starts = vec![0];
        let mut shares = Vec::new();
        for mixes in &limits(&mut mixer, &points, &faces) {
            let mut order: Vec<(u16, [f64; 3])> = Vec::new();
            for (k, mix) in mixes.iter().enumerate() {
                for &(p, w) in &mix.0 {
                    let slot = order.iter().position(|e| e.0 == p).unwrap_or_else(|| {
                        order.push((p, [0.0; 3]));
                        order.len() - 1
                    });
                    order[slot].1[k] += w;
                }
            }
            for (p, [at, u, v]) in order {
                if at.abs() + u.abs() + v.abs() >= 1e-6 {
                    shares.push(Share {
                        control: u32::from(p),
                        at: at as f32,
                        u: u as f32,
                        v: v as f32,
                    });
                }
            }
            starts.push(shares.len() as u32);
        }

        let triangles: Vec<[u16; 3]> = faces
            .iter()
            .flat_map(|&[a, b, c, d]| [[a, b, c], [a, c, d]])
            .collect();
        let mut edges: Vec<[u16; 2]> = Vec::new();
        let mut edge_of: HashMap<(u16, u16), u16> = HashMap::new();
        let triangle_edges = triangles
            .iter()
            .map(|&[a, b, c]| {
                [(a, b), (b, c), (c, a)].map(|(a, b)| {
                    *edge_of.entry(edge_key(a, b)).or_insert_with(|| {
                        edges.push([a, b]);
                        (edges.len() - 1) as u16
                    })
                })
            })
            .collect();

        let mut roots = vec![false; count];
        let mut tips = vec![false; count];
        for (f, tube) in topology.fingers.iter().enumerate() {
            for (i, ring) in tube.rings.iter().enumerate() {
                for &p in ring {
                    roots[usize::from(p)] = f > 0 && i == 0;
                    tips[usize::from(p)] = i >= FIRST_TIP_RING;
                }
            }
        }
        let zone_of = |p: usize| match topology.row(p) {
            Some(FIRST_WRIST_ROW..FIRST_CUFF_ROW) => 1.0,
            Some(FIRST_CUFF_ROW..) => 2.0,
            _ => 0.0,
        };
        let mut part = Vec::with_capacity(points.len());
        let mut palm = Vec::new();
        let mut touching = Vec::with_capacity(points.len());
        let mut zone = Vec::with_capacity(points.len());
        let mut mound = Vec::with_capacity(points.len());
        let mut lining = Vec::with_capacity(points.len());
        for Mix(terms) in &points {
            let (mut of_part, mut of_mound, mut of_lining) = ([0.0f64; 6], 0.0, 0.0);
            let (mut of_touching, mut of_tip, mut of_zone) = ([0.0f64; 6], 0.0, 0.0);
            for &(p, w) in terms {
                let p = usize::from(p);
                of_part[usize::from(topology.parts[p])] += w;
                let near = if roots[p] {
                    PALM_PART
                } else {
                    topology.parts[p]
                };
                of_touching[usize::from(near)] += w;
                if tips[p] {
                    of_tip += w;
                }
                of_zone += w * zone_of(p);
                of_mound += w * f64::from(cage.mound(p));
                if topology.row(p).is_some_and(|r| r + 2 >= topology.rows) {
                    of_lining += w;
                }
            }
            if of_part[usize::from(PALM_PART)] >= of_part.iter().sum::<f64>() * 0.5 - 1e-6 {
                palm.push(part.len());
            }
            part.push(most(&of_part));
            touching.push(most(&of_touching) + if of_tip > 0.5 { TIP } else { 0 });
            zone.push(of_zone as f32);
            mound.push(smoothstep(0.0, 1.0, (of_mound * 2.2) as f32));
            lining.push(of_lining as f32);
        }
        Self {
            starts,
            shares,
            triangles,
            edges,
            triangle_edges,
            part,
            palm,
            touching,
            mound,
            lining,
            zone,
            level: Level::new(),
        }
    }

    fn point_count(&self) -> usize {
        self.part.len()
    }

    /// Lay the cloth over the control points, seen from `eye`. `side` is -1 for control points that
    /// have been mirrored, 1 for the others.
    pub fn lay(&self, controls: &[[f32; 4]], side: f32, eye: Vec3, out: &mut Vec<SurfacePoint>) {
        out.clear();
        out.reserve(self.point_count());
        dispatch!(self.level, simd => self.lay_simd(simd, controls, side, eye, out));
    }

    #[inline(always)]
    fn lay_simd<S: Simd>(
        &self,
        simd: S,
        controls: &[[f32; 4]],
        side: f32,
        eye: Vec3,
        out: &mut Vec<SurfacePoint>,
    ) {
        for span in self.starts.windows(2) {
            let mut at = f32x4::splat(simd, 0.0);
            let mut u = at;
            let mut v = at;
            for share in &self.shares[span[0] as usize..span[1] as usize] {
                let control = f32x4::simd_from(simd, controls[share.control as usize]);
                at = control.mul_add(f32x4::splat(simd, share.at), at);
                u = control.mul_add(f32x4::splat(simd, share.u), u);
                v = control.mul_add(f32x4::splat(simd, share.v), v);
            }
            let (at, u, v): ([f32; 4], [f32; 4], [f32; 4]) = (at.into(), u.into(), v.into());
            let at = vec3(at[0], at[1], at[2]);
            let normal = (vec3(u[0], u[1], u[2]).cross(vec3(v[0], v[1], v[2])) * side).unit();
            out.push(SurfacePoint {
                at,
                normal,
                facing: normal.dot((eye - at).unit()),
            });
        }
    }
}
