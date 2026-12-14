//! Procedural tree, shrub, rock, and foliage template/chunk mesh builder for Meadow.

#![allow(dead_code)]

use std::collections::HashMap;
use std::f32::consts::{PI, TAU};

use super::world::{Mulberry, ROCK_DENSITY, SPECIES, Terrain, Zones, mulberry, path_x};

pub const CHUNK: i32 = 32;
pub const CELL: i32 = 8;
pub const VARIANTS: usize = 6;

/// Mesh vertex stride: `aC(3), aO(3), aN(3), aK(2), aB(4)` = 15 floats.
pub const MESH_STRIDE: usize = 15;
/// Blob vertex stride: `aP(3), aQ(2), aD(4), aB(4), aG(4)` = 17 floats.
pub const BLOB_STRIDE: usize = 17;
/// Template vertex stride: `c(3), off(3), n(3), kind(1), t(1)` = 11 floats.
pub const TMPL_STRIDE: usize = 11;

pub const CORNERS: [[f32; 2]; 4] = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];

pub const SHRUB_SHARE: f32 = 0.32;
pub const SHRUB_LONE: f32 = 0.06;

#[allow(non_snake_case)]
pub mod KIND {
    pub const BARK: u8 = 0;
    pub const BIRCH: u8 = 1;
    pub const NEEDLE: u8 = 2;
    pub const DEAD: u8 = 3;
    pub const ALIEN: u8 = 4;
    pub const ROCK: u8 = 5;
    pub const STEM: u8 = 6;
    pub const CAP: u8 = 7;
    pub const CRYSTAL: u8 = 8;
    pub const CACTUS: u8 = 9;
    pub const TOAD: u8 = 10;
    pub const PALE: u8 = 11;
    pub const BONE: u8 = 12;
    pub const LOG: u8 = 13;
}

#[allow(non_snake_case)]
pub mod LEAF {
    pub const BROAD: u8 = 0;
    pub const BLOSSOM: u8 = 1;
    pub const NEEDLE: u8 = 2;
    pub const ORB: u8 = 3;
    pub const FLAME: u8 = 4;
    pub const FLOWER: u8 = 5;
    pub const HANG: u8 = 11;
    pub const FRUIT: u8 = 17;
}

#[allow(non_snake_case)]
pub mod FR {
    pub const APPLE: u8 = 0;
    pub const ORANGE: u8 = 1;
    pub const PEAR: u8 = 2;
    pub const CHERRY: u8 = 3;
    pub const PERSIMMON: u8 = 4;
    pub const PLUM: u8 = 5;
    pub const BERRY: u8 = 6;
    pub const JUNIPER: u8 = 7;
    pub const EMBER: u8 = 8;
    pub const GOLD: u8 = 9;
    pub const VIOLET: u8 = 10;
    pub const HOLLY: u8 = 11;
}

#[allow(non_snake_case)]
pub mod FT {
    pub const MAGNOLIA: u8 = 0;
    pub const APPLE: u8 = 1;
    pub const JACARANDA: u8 = 2;
    pub const LABURNUM: u8 = 3;
    pub const FLAME: u8 = 4;
    pub const WISTERIA: u8 = 5;
}

#[allow(clippy::upper_case_acronyms)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PROFILE {
    Boulder,
    Slab,
    Pillar,
    Column,
}

#[inline]
pub const fn is_crown(k: u8) -> bool {
    k == LEAF::BROAD
        || k == LEAF::BLOSSOM
        || k == LEAF::NEEDLE
        || (k >= LEAF::FLOWER && k < LEAF::HANG)
        || k >= LEAF::FRUIT
}

#[inline]
fn add3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

#[inline]
fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
fn mul3(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

#[inline]
fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
fn len3(v: [f32; 3]) -> f32 {
    dot3(v, v).sqrt()
}

#[inline]
fn norm3(v: [f32; 3]) -> [f32; 3] {
    let l = len3(v);
    if l > 1e-8 {
        [v[0] / l, v[1] / l, v[2] / l]
    } else {
        [0.0, 1.0, 0.0]
    }
}

#[inline]
fn rot_y(v: [f32; 3], s: f32, c: f32) -> [f32; 3] {
    [v[0] * c + v[2] * s, v[1], -v[0] * s + v[2] * c]
}

#[derive(Clone, Copy, Debug)]
pub struct Blob {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub r: f32,
    pub kind: u8,
    pub seed: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Crown {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub r: f32,
}

#[derive(Clone, Debug)]
pub struct TemplateMesh {
    /// Packed `TMPL_STRIDE` (11) floats per vertex: `c[0..3], off[0..3], n[0..3], kind, t`.
    pub verts: Vec<f32>,
    pub indices: Vec<u32>,
}

#[derive(Clone, Debug)]
pub struct TreeTemplate {
    pub mesh: TemplateMesh,
    pub blobs: Vec<Blob>,
    pub far_blobs: Vec<Blob>,
    pub crown: Option<Crown>,
    pub ymin: f32,
    pub top: f32,
}

pub fn far_blobs(bl: &[Blob], crown: Option<Crown>) -> Vec<Blob> {
    #[derive(Clone, Copy)]
    struct CellAccum {
        sx: f32,
        sy: f32,
        sz: f32,
        sw: f32,
        max_r: f32,
        count: f32,
        seed: f32,
    }

    let cs = crown.map(|c| (c.r * 0.55).max(1.0)).unwrap_or(1.1);
    let mut cells: HashMap<(u8, i32, i32, i32), CellAccum> = HashMap::new();
    let mut out = Vec::with_capacity(bl.len() / 2 + 4);
    let mut hang_idx = 0usize;
    let mut flame_idx = 0usize;

    for b in bl {
        if is_crown(b.kind) {
            let key = (
                b.kind,
                (b.x / cs).floor() as i32,
                (b.y / cs).floor() as i32,
                (b.z / cs).floor() as i32,
            );
            let w = (b.r * b.r).max(0.01);
            let entry = cells.entry(key).or_insert(CellAccum {
                sx: 0.0,
                sy: 0.0,
                sz: 0.0,
                sw: 0.0,
                max_r: 0.0,
                count: 0.0,
                seed: b.seed,
            });
            entry.sx += b.x * w;
            entry.sy += b.y * w;
            entry.sz += b.z * w;
            entry.sw += w;
            entry.max_r = entry.max_r.max(b.r);
            entry.count += 1.0;
        } else if b.kind >= LEAF::HANG && b.kind < LEAF::FRUIT {
            if hang_idx.is_multiple_of(3) {
                out.push(Blob {
                    r: b.r * 1.35,
                    ..*b
                });
            }
            hang_idx += 1;
        } else if b.kind == LEAF::FLAME {
            if flame_idx.is_multiple_of(2) {
                out.push(*b);
            }
            flame_idx += 1;
        } else {
            out.push(*b);
        }
    }

    for ((kind, _, _, _), acc) in cells {
        let inv = 1.0 / acc.sw.max(1e-6);
        let merged_r = (acc.max_r * (1.0 + 0.14 * (acc.count - 1.0).min(4.0))).min(cs * 1.45);
        out.push(Blob {
            x: acc.sx * inv,
            y: acc.sy * inv,
            z: acc.sz * inv,
            r: merged_r,
            kind,
            seed: acc.seed,
        });
    }
    out
}

pub struct TreeBuilder {
    verts: Vec<f32>,
    indices: Vec<u32>,
    blobs: Vec<Blob>,
    ymin: f32,
    top: f32,
}

impl Default for TreeBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl TreeBuilder {
    pub fn new() -> Self {
        Self {
            verts: Vec::with_capacity(512 * TMPL_STRIDE),
            indices: Vec::with_capacity(1024),
            blobs: Vec::with_capacity(96),
            ymin: f32::INFINITY,
            top: 0.0,
        }
    }

    #[inline]
    fn push_vert(&mut self, c: [f32; 3], off: [f32; 3], n: [f32; 3], kind: u8) -> u32 {
        let idx = (self.verts.len() / TMPL_STRIDE) as u32;
        let wy = c[1] + off[1];
        if wy < self.ymin {
            self.ymin = wy;
        }
        if wy > self.top {
            self.top = wy;
        }
        self.verts.extend_from_slice(&[
            c[0],
            c[1],
            c[2],
            off[0],
            off[1],
            off[2],
            n[0],
            n[1],
            n[2],
            kind as f32,
            0.0,
        ]);
        idx
    }

    #[inline]
    fn push_tri(&mut self, a: u32, b: u32, c: u32) {
        self.indices.extend_from_slice(&[a, b, c]);
    }

    pub fn blob(&mut self, x: f32, y: f32, z: f32, r: f32, kind: u8, seed: f32) {
        if y - r < self.ymin {
            self.ymin = y - r;
        }
        if y + r > self.top {
            self.top = y + r;
        }
        self.blobs.push(Blob {
            x,
            y,
            z,
            r: r.max(0.05),
            kind,
            seed,
        });
    }

    pub fn segs(&mut self, p0: [f32; 3], p1: [f32; 3], r0: f32, r1: f32, kind: u8, rib: bool) {
        let diff = sub3(p1, p0);
        let len = len3(diff);
        if len < 1e-4 {
            return;
        }
        let dir = mul3(diff, 1.0 / len);
        let s_count: usize = if kind == KIND::CACTUS { 14 } else { 5 };
        let back = (r0 * 0.6).min(len * 0.25);
        let start = sub3(p0, mul3(dir, back));

        let ref_v = if dir[1].abs() < 0.9 {
            [0.0, 1.0, 0.0]
        } else {
            [1.0, 0.0, 0.0]
        };
        let u = norm3(cross3(ref_v, dir));
        let v = cross3(dir, u);

        let base_idx = (self.verts.len() / TMPL_STRIDE) as u32;
        for k in 0..s_count {
            let ang = (k as f32) * TAU / (s_count as f32);
            let (sa, ca) = ang.sin_cos();
            let rad_dir = add3(mul3(u, ca), mul3(v, sa));
            let rib_mul = if rib && (k & 1) == 1 { 0.86 } else { 1.0 };
            let rr0 = r0 * rib_mul;
            let rr1 = r1 * rib_mul;
            let pos0 = add3(start, mul3(rad_dir, rr0));
            let pos1 = add3(p1, mul3(rad_dir, rr1));
            let n = norm3(rad_dir);
            self.push_vert([0.0, 0.0, 0.0], pos0, n, kind);
            self.push_vert([0.0, 0.0, 0.0], pos1, n, kind);
        }

        for k in 0..s_count {
            let next = (k + 1) % s_count;
            let a0 = base_idx + (k * 2) as u32;
            let a1 = base_idx + (k * 2 + 1) as u32;
            let b0 = base_idx + (next * 2) as u32;
            let b1 = base_idx + (next * 2 + 1) as u32;
            self.push_tri(a0, b0, b1);
            self.push_tri(a0, b1, a1);
        }

        if r1 > 0.03 {
            let tip = add3(p1, mul3(dir, r1 * (if rib { 0.45 } else { 0.15 })));
            let tip_idx = self.push_vert([0.0, 0.0, 0.0], tip, dir, kind);
            for k in 0..s_count {
                let next = (k + 1) % s_count;
                let a1 = base_idx + (k * 2 + 1) as u32;
                let b1 = base_idx + (next * 2 + 1) as u32;
                self.push_tri(a1, b1, tip_idx);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn cones(
        &mut self,
        base: [f32; 3],
        r: f32,
        h: f32,
        sides: usize,
        kind: u8,
        under: f32,
        wob: Option<f32>,
        wy: Option<f32>,
        rng: &mut Mulberry,
    ) {
        let sides = sides.max(3);
        let wob = wob.unwrap_or(if kind == KIND::CRYSTAL { 0.02 } else { 0.16 });
        let wy = wy.unwrap_or(if kind == KIND::CRYSTAL { 0.0 } else { 0.12 });

        let apex = [base[0], base[1] + h, base[2]];
        let under_c = [base[0], base[1] - h * under * 0.15, base[2]];
        let ang_off = rng.range(0.0, TAU);

        let mut rim = Vec::with_capacity(sides);
        for k in 0..sides {
            let ang = ang_off + (k as f32) * TAU / (sides as f32);
            let rr = r * (1.0 + rng.range(-wob, wob));
            let dy = h * rng.range(-wy, wy);
            let (sa, ca) = ang.sin_cos();
            rim.push([base[0] + ca * rr, base[1] + dy, base[2] + sa * rr]);
        }

        for k in 0..sides {
            let v0 = rim[k];
            let v1 = rim[(k + 1) % sides];
            let n = norm3(cross3(sub3(v1, v0), sub3(apex, v0)));
            let i0 = self.push_vert([0.0, 0.0, 0.0], v0, n, kind);
            let i1 = self.push_vert([0.0, 0.0, 0.0], v1, n, kind);
            let ia = self.push_vert([0.0, 0.0, 0.0], apex, n, kind);
            self.push_tri(i0, i1, ia);

            if under > 0.0 {
                let nu = norm3(cross3(sub3(under_c, v0), sub3(v1, v0)));
                let u0 = self.push_vert([0.0, 0.0, 0.0], v0, nu, kind);
                let u1 = self.push_vert([0.0, 0.0, 0.0], v1, nu, kind);
                let uc = self.push_vert([0.0, 0.0, 0.0], under_c, nu, kind);
                self.push_tri(u0, uc, u1);
            }
        }
    }

    pub fn cones_default(&mut self, base: [f32; 3], r: f32, h: f32, rng: &mut Mulberry) {
        self.cones(base, r, h, 7, KIND::NEEDLE, 0.35, None, None, rng);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn fluff(
        &mut self,
        cx: f32,
        cy: f32,
        cz: f32,
        r: f32,
        n: usize,
        kind: u8,
        stretch_y: f32,
        rng: &mut Mulberry,
    ) {
        for _ in 0..n {
            let ang = rng.range(0.0, TAU);
            let elev = rng.range(-0.6, 0.85);
            let dist = r * rng.range(0.2, 0.95);
            let ce = elev.cos();
            let bx = cx + ang.cos() * ce * dist;
            let by = cy + elev.sin() * dist * stretch_y;
            let bz = cz + ang.sin() * ce * dist;
            let br = r * rng.range(0.38, 0.68);
            self.blob(bx, by, bz, br, kind, rng.next_f32());
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn branch(
        &mut self,
        p0: [f32; 3],
        dir: [f32; 3],
        len: f32,
        r0: f32,
        r1: f32,
        depth: u8,
        kind: u8,
        leaf_kind: u8,
        leaf_r: f32,
        rng: &mut Mulberry,
    ) {
        let p1 = add3(p0, mul3(dir, len));
        self.segs(p0, p1, r0, r1, kind, false);
        if depth == 0 {
            if leaf_r > 0.05 {
                self.fluff(p1[0], p1[1], p1[2], leaf_r, 3, leaf_kind, 0.85, rng);
            }
            return;
        }
        let n_sub = if depth >= 2 { 3 } else { 2 };
        let base_ang = rng.range(0.0, TAU);
        for i in 0..n_sub {
            let a = base_ang + (i as f32) * TAU / (n_sub as f32) + rng.range(-0.35, 0.35);
            let spread = rng.range(0.35, 0.72);
            let up_bias = rng.range(0.25, 0.65);
            let sub_dir = norm3([
                dir[0] * 0.55 + a.cos() * spread,
                dir[1] * 0.6 + up_bias,
                dir[2] * 0.55 + a.sin() * spread,
            ]);
            self.branch(
                p1,
                sub_dir,
                len * rng.range(0.58, 0.78),
                r1 * 0.92,
                r1 * 0.55,
                depth - 1,
                kind,
                leaf_kind,
                leaf_r * 0.82,
                rng,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn umbrella(
        &mut self,
        h: f32,
        r: f32,
        trunk_kind: u8,
        leaf_kind: u8,
        accent_kind: Option<u8>,
        rng: &mut Mulberry,
    ) {
        let lean = [rng.range(-0.14, 0.14), 1.0, rng.range(-0.14, 0.14)];
        let mid = [lean[0] * h * 0.3, h * 0.45, lean[2] * h * 0.3];
        let fork = [lean[0] * h * 0.5, h * 0.72, lean[2] * h * 0.5];
        self.segs([0.0, 0.0, 0.0], mid, r * 0.11, r * 0.08, trunk_kind, false);
        self.segs(mid, fork, r * 0.08, r * 0.06, trunk_kind, false);

        let limbs = 5;
        let a0 = rng.range(0.0, TAU);
        for i in 0..limbs {
            let a = a0 + (i as f32) * TAU / (limbs as f32) + rng.range(-0.2, 0.2);
            let tip = [
                fork[0] + a.cos() * r * rng.range(0.65, 0.92),
                fork[1] + h * rng.range(0.14, 0.24),
                fork[2] + a.sin() * r * rng.range(0.65, 0.92),
            ];
            self.segs(fork, tip, r * 0.045, r * 0.02, trunk_kind, false);
            self.fluff(tip[0], tip[1], tip[2], r * 0.45, 4, leaf_kind, 0.42, rng);
            if let Some(ak) = accent_kind {
                self.blob(
                    tip[0] + rng.range(-0.3, 0.3),
                    tip[1] - r * 0.15,
                    tip[2] + rng.range(-0.3, 0.3),
                    r * 0.14,
                    ak,
                    rng.next_f32(),
                );
            }
        }
        self.fluff(
            fork[0],
            fork[1] + h * 0.22,
            fork[2],
            r * 0.52,
            4,
            leaf_kind,
            0.40,
            rng,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn fruit_tree(
        &mut self,
        h: f32,
        r: f32,
        trunk_kind: u8,
        leaf_kind: u8,
        fr: u8,
        ft: Option<u8>,
        rng: &mut Mulberry,
    ) {
        let fork = [rng.range(-0.15, 0.15), h * 0.42, rng.range(-0.15, 0.15)];
        self.segs([0.0, 0.0, 0.0], fork, r * 0.12, r * 0.08, trunk_kind, false);
        let n_br = 4;
        let a0 = rng.range(0.0, TAU);
        for i in 0..n_br {
            let a = a0 + (i as f32) * TAU / (n_br as f32) + rng.range(-0.25, 0.25);
            let dir = norm3([a.cos() * 0.65, 0.78, a.sin() * 0.65]);
            self.branch(
                fork,
                dir,
                h * rng.range(0.28, 0.36),
                r * 0.065,
                r * 0.03,
                1,
                trunk_kind,
                leaf_kind,
                r * 0.38,
                rng,
            );
            let fx = fork[0] + dir[0] * h * 0.32 + rng.range(-r * 0.3, r * 0.3);
            let fy = fork[1] + dir[1] * h * 0.30 + rng.range(-r * 0.2, r * 0.2);
            let fz = fork[2] + dir[2] * h * 0.32 + rng.range(-r * 0.3, r * 0.3);
            self.blob(fx, fy, fz, r * 0.085, LEAF::FRUIT + fr, rng.next_f32());
            if let Some(ft_id) = ft {
                self.blob(
                    fx + rng.range(-0.25, 0.25),
                    fy + r * 0.12,
                    fz + rng.range(-0.25, 0.25),
                    r * 0.16,
                    LEAF::FLOWER + ft_id,
                    rng.next_f32(),
                );
            }
        }
    }

    pub fn shrub(
        &mut self,
        h: f32,
        r: f32,
        trunk_kind: u8,
        leaf_kind: u8,
        flower: Option<u8>,
        rng: &mut Mulberry,
    ) {
        let stems = 3;
        let a0 = rng.range(0.0, TAU);
        for i in 0..stems {
            let a = a0 + (i as f32) * TAU / (stems as f32) + rng.range(-0.3, 0.3);
            let tip = [
                a.cos() * r * rng.range(0.25, 0.55),
                h * rng.range(0.45, 0.75),
                a.sin() * r * rng.range(0.25, 0.55),
            ];
            self.segs([0.0, 0.0, 0.0], tip, r * 0.06, r * 0.025, trunk_kind, false);
            self.fluff(tip[0], tip[1], tip[2], r * 0.52, 3, leaf_kind, 0.75, rng);
            if let Some(ft_id) = flower {
                self.blob(
                    tip[0] + rng.range(-0.2, 0.2),
                    tip[1] + r * 0.22,
                    tip[2] + rng.range(-0.2, 0.2),
                    r * 0.16,
                    LEAF::FLOWER + ft_id,
                    rng.next_f32(),
                );
            }
        }
    }

    pub fn toadstool(
        &mut self,
        h: f32,
        r: f32,
        stem_kind: u8,
        cap_kind: u8,
        glow: Option<u8>,
        rng: &mut Mulberry,
    ) {
        let mid = [rng.range(-0.1, 0.1) * r, h * 0.45, rng.range(-0.1, 0.1) * r];
        let top = [mid[0] * 0.5, h * 0.82, mid[2] * 0.5];
        self.segs([0.0, 0.0, 0.0], mid, r * 0.18, r * 0.13, stem_kind, false);
        self.segs(mid, top, r * 0.13, r * 0.11, stem_kind, false);
        self.cones(
            [top[0], top[1] - h * 0.04, top[2]],
            r * 0.85,
            h * 0.28,
            8,
            cap_kind,
            0.25,
            Some(0.08),
            Some(0.05),
            rng,
        );
        if let Some(gk) = glow {
            for _ in 0..4 {
                let a = rng.range(0.0, TAU);
                let d = r * rng.range(0.25, 0.65);
                self.blob(
                    top[0] + a.cos() * d,
                    top[1] + h * 0.08,
                    top[2] + a.sin() * d,
                    r * 0.15,
                    gk,
                    rng.next_f32(),
                );
            }
        }
    }

    pub fn build(mut self) -> TreeTemplate {
        if !self.ymin.is_finite() {
            self.ymin = 0.0;
        }
        let mut max_d = 0.0f32;
        for chunk in self.verts.as_chunks::<TMPL_STRIDE>().0 {
            let x = chunk[0] + chunk[3];
            let y = chunk[1] + chunk[4];
            let z = chunk[2] + chunk[5];
            let d = (x * x + y * y + z * z).sqrt();
            if d > max_d {
                max_d = d;
            }
        }
        for b in &self.blobs {
            let d = (b.x * b.x + b.y * b.y + b.z * b.z).sqrt() + b.r;
            if d > max_d {
                max_d = d;
            }
        }
        let inv_max = 1.0 / max_d.max(1e-4);
        for chunk in self.verts.as_chunks_mut::<TMPL_STRIDE>().0 {
            let kind = chunk[9].round() as u8;
            if kind == KIND::CRYSTAL {
                chunk[10] = 0.0;
            } else {
                let x = chunk[0] + chunk[3];
                let y = chunk[1] + chunk[4];
                let z = chunk[2] + chunk[5];
                chunk[10] = (x * x + y * y + z * z).sqrt() * inv_max;
            }
        }

        // Compute crown bounding sphere from crown blobs
        let mut cx = 0.0f32;
        let mut cy = 0.0f32;
        let mut cz = 0.0f32;
        let mut cw = 0.0f32;
        for b in &self.blobs {
            if is_crown(b.kind) {
                let w = b.r * b.r;
                cx += b.x * w;
                cy += b.y * w;
                cz += b.z * w;
                cw += w;
            }
        }
        let crown = if cw > 1e-5 {
            let cx = cx / cw;
            let cy = cy / cw;
            let cz = cz / cw;
            let mut cr = 0.0f32;
            for b in &self.blobs {
                if is_crown(b.kind) {
                    let dx = b.x - cx;
                    let dy = b.y - cy;
                    let dz = b.z - cz;
                    let d = (dx * dx + dy * dy + dz * dz).sqrt() + b.r;
                    if d > cr {
                        cr = d;
                    }
                }
            }
            Some(Crown {
                x: cx,
                y: cy,
                z: cz,
                r: cr.max(0.5),
            })
        } else {
            None
        };

        let far = far_blobs(&self.blobs, crown);
        TreeTemplate {
            mesh: TemplateMesh {
                verts: self.verts,
                indices: self.indices,
            },
            blobs: self.blobs,
            far_blobs: far,
            crown,
            ymin: self.ymin,
            top: self.top,
        }
    }
}

pub type GrowFn = fn(&mut TreeBuilder, f32, f32, &mut Mulberry);

fn grow_blossom(b: &mut TreeBuilder, h: f32, r: f32, rng: &mut Mulberry, ft: u8) {
    let fork = [rng.range(-0.15, 0.15), h * 0.42, rng.range(-0.15, 0.15)];
    b.segs([0.0, 0.0, 0.0], fork, r * 0.12, r * 0.08, KIND::BARK, false);
    let n = 4;
    let a0 = rng.range(0.0, TAU);
    for i in 0..n {
        let a = a0 + (i as f32) * TAU / (n as f32) + rng.range(-0.25, 0.25);
        let dir = norm3([a.cos() * 0.65, 0.78, a.sin() * 0.65]);
        b.branch(
            fork,
            dir,
            h * rng.range(0.28, 0.36),
            r * 0.07,
            r * 0.03,
            1,
            KIND::BARK,
            LEAF::BLOSSOM,
            r * 0.42,
            rng,
        );
        b.blob(
            fork[0] + dir[0] * h * 0.34,
            fork[1] + dir[1] * h * 0.34,
            fork[2] + dir[2] * h * 0.34,
            r * 0.22,
            LEAF::FLOWER + ft,
            rng.next_f32(),
        );
    }
}

fn grow_broad(b: &mut TreeBuilder, h: f32, r: f32, trunk_kind: u8, rng: &mut Mulberry) {
    let fork = [rng.range(-0.12, 0.12), h * 0.45, rng.range(-0.12, 0.12)];
    b.segs(
        [0.0, 0.0, 0.0],
        fork,
        r * 0.13,
        r * 0.085,
        trunk_kind,
        false,
    );
    let n = 5;
    let a0 = rng.range(0.0, TAU);
    for i in 0..n {
        let a = a0 + (i as f32) * TAU / (n as f32) + rng.range(-0.2, 0.2);
        let dir = norm3([a.cos() * 0.58, 0.82, a.sin() * 0.58]);
        b.branch(
            fork,
            dir,
            h * rng.range(0.26, 0.35),
            r * 0.07,
            r * 0.03,
            1,
            trunk_kind,
            LEAF::BROAD,
            r * 0.44,
            rng,
        );
    }
    b.fluff(
        fork[0],
        h * 0.78,
        fork[2],
        r * 0.55,
        4,
        LEAF::BROAD,
        0.8,
        rng,
    );
}

fn grow_weeping(
    b: &mut TreeBuilder,
    h: f32,
    r: f32,
    trunk_kind: u8,
    leaf_kind: u8,
    rng: &mut Mulberry,
) {
    let fork = [rng.range(-0.1, 0.1), h * 0.50, rng.range(-0.1, 0.1)];
    b.segs([0.0, 0.0, 0.0], fork, r * 0.13, r * 0.08, trunk_kind, false);
    let n = 6;
    let a0 = rng.range(0.0, TAU);
    for i in 0..n {
        let a = a0 + (i as f32) * TAU / (n as f32) + rng.range(-0.2, 0.2);
        let tip = [
            fork[0] + a.cos() * r * rng.range(0.55, 0.88),
            fork[1] + h * rng.range(0.18, 0.30),
            fork[2] + a.sin() * r * rng.range(0.55, 0.88),
        ];
        b.segs(fork, tip, r * 0.055, r * 0.025, trunk_kind, false);
        b.fluff(tip[0], tip[1], tip[2], r * 0.42, 4, leaf_kind, 0.75, rng);
        for d in 1..=3 {
            b.blob(
                tip[0] + rng.range(-0.2, 0.2),
                tip[1] - (d as f32) * h * 0.11,
                tip[2] + rng.range(-0.2, 0.2),
                r * 0.16,
                LEAF::HANG,
                rng.next_f32(),
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn grow_conifer(
    b: &mut TreeBuilder,
    h: f32,
    r: f32,
    trunk_kind: u8,
    cone_kind: u8,
    tiers: usize,
    narrow: bool,
    rng: &mut Mulberry,
) {
    b.segs(
        [0.0, 0.0, 0.0],
        [0.0, h * 0.92, 0.0],
        r * 0.14,
        r * 0.03,
        trunk_kind,
        false,
    );
    let base_y = h * 0.22;
    let span = h * 0.76;
    for t in 0..tiers {
        let f = t as f32 / (tiers as f32);
        let y = base_y + f * span;
        let rr = r * (1.0 - f * 0.78) * (if narrow { 0.75 } else { 1.05 });
        let ch = (span / tiers as f32) * (if narrow { 1.65 } else { 1.35 });
        b.cones([0.0, y, 0.0], rr, ch, 7, cone_kind, 0.35, None, None, rng);
    }
}

fn grow_gnarled(
    b: &mut TreeBuilder,
    h: f32,
    r: f32,
    trunk_kind: u8,
    accent: Option<u8>,
    rng: &mut Mulberry,
) {
    let mid = [
        rng.range(-0.25, 0.25) * r,
        h * 0.42,
        rng.range(-0.25, 0.25) * r,
    ];
    b.segs([0.0, 0.0, 0.0], mid, r * 0.14, r * 0.09, trunk_kind, false);
    let n = 4;
    let a0 = rng.range(0.0, TAU);
    for i in 0..n {
        let a = a0 + (i as f32) * TAU / (n as f32) + rng.range(-0.35, 0.35);
        let dir = norm3([a.cos() * 0.72, 0.68, a.sin() * 0.72]);
        b.branch(
            mid,
            dir,
            h * rng.range(0.28, 0.40),
            r * 0.07,
            r * 0.02,
            1,
            trunk_kind,
            accent.unwrap_or(LEAF::ORB),
            if accent.is_some() { r * 0.28 } else { 0.0 },
            rng,
        );
    }
}

fn grow_crystal(b: &mut TreeBuilder, h: f32, r: f32, accent: u8, rng: &mut Mulberry) {
    let n = 4;
    b.cones(
        [0.0, 0.0, 0.0],
        r * 0.34,
        h,
        6,
        KIND::CRYSTAL,
        0.0,
        None,
        None,
        rng,
    );
    let a0 = rng.range(0.0, TAU);
    for i in 0..n {
        let a = a0 + (i as f32) * TAU / (n as f32) + rng.range(-0.25, 0.25);
        let d = r * rng.range(0.25, 0.50);
        let sh = h * rng.range(0.42, 0.72);
        b.cones(
            [a.cos() * d, 0.0, a.sin() * d],
            r * rng.range(0.18, 0.26),
            sh,
            5,
            KIND::CRYSTAL,
            0.0,
            None,
            None,
            rng,
        );
        b.blob(
            a.cos() * d,
            sh * 0.85,
            a.sin() * d,
            r * 0.22,
            accent,
            rng.next_f32(),
        );
    }
}

fn grow_cactus(b: &mut TreeBuilder, h: f32, r: f32, arms: usize, rng: &mut Mulberry) {
    let rad = (r * 0.22).max(0.18);
    b.segs(
        [0.0, 0.0, 0.0],
        [0.0, h, 0.0],
        rad,
        rad * 0.88,
        KIND::CACTUS,
        true,
    );
    let a0 = rng.range(0.0, TAU);
    for i in 0..arms {
        let a = a0 + (i as f32) * TAU / (arms.max(1) as f32) + rng.range(-0.35, 0.35);
        let ay = h * rng.range(0.35, 0.58);
        let out = r * rng.range(0.55, 0.85);
        let elbow = [a.cos() * out, ay + h * 0.06, a.sin() * out];
        let tip = [elbow[0], ay + h * rng.range(0.26, 0.38), elbow[2]];
        b.segs(
            [0.0, ay, 0.0],
            elbow,
            rad * 0.75,
            rad * 0.70,
            KIND::CACTUS,
            true,
        );
        b.segs(elbow, tip, rad * 0.70, rad * 0.62, KIND::CACTUS, true);
    }
}

pub const GROW: [GrowFn; 47] = [
    // 0: Spring Cherry Blossom
    |b, h, r, rng| grow_blossom(b, h, r, rng, FT::APPLE),
    // 1: Spring Magnolia
    |b, h, r, rng| grow_blossom(b, h, r, rng, FT::MAGNOLIA),
    // 2: Spring Oak
    |b, h, r, rng| grow_broad(b, h, r, KIND::BARK, rng),
    // 3: Spring Birch
    |b, h, r, rng| grow_broad(b, h, r, KIND::BIRCH, rng),
    // 4: Spring Weeping Willow
    |b, h, r, rng| grow_weeping(b, h, r, KIND::BARK, LEAF::BROAD, rng),
    // 5: Spring Apple Fruit
    |b, h, r, rng| {
        b.fruit_tree(
            h,
            r,
            KIND::BARK,
            LEAF::BLOSSOM,
            FR::APPLE,
            Some(FT::APPLE),
            rng,
        )
    },
    // 6: Summer Great Oak
    |b, h, r, rng| grow_broad(b, h, r, KIND::BARK, rng),
    // 7: Summer Pine
    |b, h, r, rng| grow_conifer(b, h, r, KIND::BARK, KIND::NEEDLE, 5, false, rng),
    // 8: Summer Banyan/Weeping
    |b, h, r, rng| grow_weeping(b, h, r, KIND::BARK, LEAF::BROAD, rng),
    // 9: Summer Pear/Fruit
    |b, h, r, rng| b.fruit_tree(h, r, KIND::BARK, LEAF::BROAD, FR::PEAR, None, rng),
    // 10: Summer Cypress
    |b, h, r, rng| grow_conifer(b, h, r, KIND::BARK, KIND::NEEDLE, 6, true, rng),
    // 11: Autumn Red Maple
    |b, h, r, rng| grow_blossom(b, h, r, rng, FT::FLAME),
    // 12: Autumn Golden Oak
    |b, h, r, rng| b.fruit_tree(h, r, KIND::BARK, LEAF::BROAD, FR::PERSIMMON, None, rng),
    // 13: Autumn Birch
    |b, h, r, rng| grow_broad(b, h, r, KIND::BIRCH, rng),
    // 14: Autumn Crimson
    |b, h, r, rng| grow_blossom(b, h, r, rng, FT::FLAME),
    // 15: Autumn Weeping
    |b, h, r, rng| grow_weeping(b, h, r, KIND::BARK, LEAF::BROAD, rng),
    // 16: Winter Snow Pine
    |b, h, r, rng| grow_conifer(b, h, r, KIND::BARK, KIND::NEEDLE, 5, false, rng),
    // 17: Winter Spruce
    |b, h, r, rng| grow_conifer(b, h, r, KIND::BARK, KIND::NEEDLE, 6, false, rng),
    // 18: Winter Silver Birch
    |b, h, r, rng| grow_broad(b, h, r, KIND::BIRCH, rng),
    // 19: Winter Frost Gnarled
    |b, h, r, rng| grow_gnarled(b, h, r, KIND::DEAD, Some(LEAF::FRUIT + FR::HOLLY), rng),
    // 20: Winter Tall Snow Cypress
    |b, h, r, rng| grow_conifer(b, h, r, KIND::BARK, KIND::NEEDLE, 7, true, rng),
    // 21: Hell Charred
    |b, h, r, rng| grow_gnarled(b, h, r, KIND::DEAD, Some(LEAF::FLAME), rng),
    // 22: Hell Obsidian Dead
    |b, h, r, rng| grow_gnarled(b, h, r, KIND::DEAD, None, rng),
    // 23: Hell Flame Spire
    |b, h, r, rng| grow_crystal(b, h, r, LEAF::FLAME, rng),
    // 24: Hell Ember Gnarled
    |b, h, r, rng| grow_gnarled(b, h, r, KIND::DEAD, Some(LEAF::FRUIT + FR::EMBER), rng),
    // 25: Hell Magma Crystal
    |b, h, r, rng| grow_crystal(b, h, r, LEAF::FLAME, rng),
    // 26: Otherworld Crystal
    |b, h, r, rng| grow_crystal(b, h, r, LEAF::ORB, rng),
    // 27: Otherworld Violet Blossom
    |b, h, r, rng| grow_blossom(b, h, r, rng, FT::JACARANDA),
    // 28: Otherworld Cyan Weeping
    |b, h, r, rng| grow_weeping(b, h, r, KIND::ALIEN, LEAF::BROAD, rng),
    // 29: Otherworld Toadstool
    |b, h, r, rng| b.toadstool(h, r, KIND::STEM, KIND::CAP, Some(LEAF::ORB), rng),
    // 30: Otherworld Great Canopy
    |b, h, r, rng| grow_broad(b, h, r, KIND::ALIEN, rng),
    // 31: Desert Tall Cactus
    |b, h, r, rng| grow_cactus(b, h, r, 3, rng),
    // 32: Desert Small Cactus
    |b, h, r, rng| grow_cactus(b, h, r, 2, rng),
    // 33: Desert Umbrella Acacia
    |b, h, r, rng| {
        b.umbrella(
            h,
            r,
            KIND::BARK,
            LEAF::BROAD,
            Some(LEAF::FRUIT + FR::JUNIPER),
            rng,
        )
    },
    // 34: Desert Date Palm
    |b, h, r, rng| {
        b.umbrella(
            h,
            r,
            KIND::BARK,
            LEAF::BROAD,
            Some(LEAF::FRUIT + FR::GOLD),
            rng,
        )
    },
    // 35: Desert Dry Scrub
    |b, h, r, rng| {
        b.shrub(
            h * 0.65,
            r,
            KIND::DEAD,
            LEAF::BROAD,
            Some(FT::LABURNUM),
            rng,
        )
    },
    // 36: Heaven Golden Canopy
    |b, h, r, rng| grow_blossom(b, h, r, rng, FT::LABURNUM),
    // 37: Heaven Emerald Broadleaf
    |b, h, r, rng| grow_broad(b, h, r, KIND::PALE, rng),
    // 38: Heaven Silver Weeping
    |b, h, r, rng| grow_weeping(b, h, r, KIND::PALE, LEAF::BLOSSOM, rng),
    // 39: Heaven Blossom
    |b, h, r, rng| {
        b.fruit_tree(
            h,
            r,
            KIND::PALE,
            LEAF::BLOSSOM,
            FR::GOLD,
            Some(FT::WISTERIA),
            rng,
        )
    },
    // 40: Heaven Spire
    |b, h, r, rng| grow_conifer(b, h, r, KIND::PALE, KIND::NEEDLE, 6, true, rng),
    // 41: Dark Gnarled
    |b, h, r, rng| grow_gnarled(b, h, r, KIND::DEAD, Some(LEAF::FRUIT + FR::BERRY), rng),
    // 42: Dark Shadow Weeping
    |b, h, r, rng| grow_weeping(b, h, r, KIND::DEAD, LEAF::BROAD, rng),
    // 43: Dark Black Pine
    |b, h, r, rng| grow_conifer(b, h, r, KIND::DEAD, KIND::NEEDLE, 5, false, rng),
    // 44: Dark Bone Tree
    |b, h, r, rng| grow_gnarled(b, h, r, KIND::BONE, Some(LEAF::ORB), rng),
    // 45: Dark Toadstool / Spore
    |b, h, r, rng| b.toadstool(h, r, KIND::STEM, KIND::TOAD, Some(LEAF::ORB), rng),
    // 46: Dark Twisted Broadleaf
    |b, h, r, rng| grow_broad(b, h, r, KIND::BARK, rng),
];

pub fn build_template(species_id: usize, variant: usize) -> TreeTemplate {
    let sp = &SPECIES[species_id.min(SPECIES.len() - 1)];
    let seed = (species_id as u32)
        .wrapping_mul(0x9E37_79B9)
        .wrapping_add((variant as u32).wrapping_mul(0x85EB_CA6B))
        ^ 0x27D4_EB2D;
    let mut rng = mulberry(seed);
    let mut b = TreeBuilder::new();
    let h = sp.height * rng.range(0.90, 1.12);
    let r = sp.radius * rng.range(0.90, 1.12);
    GROW[species_id.min(GROW.len() - 1)](&mut b, h, r, &mut rng);
    b.build()
}

#[derive(Clone, Copy, Debug)]
pub struct TreeInstance {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub scale: f32,
    pub yaw: f32,
    pub species: usize,
    pub variant: usize,
    pub is_shrub: bool,
    pub seed: f32,
    pub theme: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct RockInstance {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub rx: f32,
    pub ry: f32,
    pub rz: f32,
    pub yaw: f32,
    pub profile: PROFILE,
    pub bob: f32,
    pub seed: f32,
    pub theme: usize,
}

#[derive(Clone, Debug)]
pub struct ChunkMesh {
    pub kx: i32,
    pub kz: i32,
    pub ox: f32,
    pub oz: f32,
    pub mv: Vec<f32>,
    pub mi: Vec<u32>,
    pub bv: Vec<f32>,
    pub bi: Vec<u32>,
    pub fv: Vec<f32>,
    pub fi: Vec<u32>,
    pub trees: usize,
    pub ymin: f32,
    pub top: f32,
}

fn emit_rock(
    r: &RockInstance,
    mv: &mut Vec<f32>,
    mi: &mut Vec<u32>,
    ymin: &mut f32,
    top: &mut f32,
) {
    let mut rng = mulberry((r.seed * 4_294_967_295.0) as u32);
    let (sides, rings, sx, sy, sz, flat_top) = match r.profile {
        PROFILE::Boulder => (7usize, 4usize, r.rx, r.ry, r.rz, false),
        PROFILE::Slab => (8, 3, r.rx * 1.35, r.ry * 0.45, r.rz * 1.2, true),
        PROFILE::Pillar => (6, 4, r.rx * 0.65, r.ry * 1.75, r.rz * 0.65, false),
        PROFILE::Column => (6, 3, r.rx * 0.55, r.ry * 2.1, r.rz * 0.55, true),
    };

    let (syaw, cyaw) = r.yaw.sin_cos();
    let ctr = [0.0f32, sy * 0.35, 0.0];
    let mut ring_verts: Vec<Vec<[f32; 3]>> = Vec::with_capacity(rings + 1);

    for ri in 0..=rings {
        let v = ri as f32 / rings as f32;
        let phi = v * PI;
        let rad_sin = if flat_top && ri == rings {
            0.35
        } else {
            phi.sin().max(0.08)
        };
        let yy = if flat_top && ri == rings {
            sy * 0.85
        } else {
            (0.5 - 0.5 * phi.cos()) * sy * 0.95 - sy * 0.15
        };

        let mut ring = Vec::with_capacity(sides);
        for si in 0..sides {
            let ang = (si as f32) * TAU / (sides as f32) + rng.range(-0.15, 0.15);
            let jit = rng.range(0.76, 1.24);
            let lx = ang.cos() * rad_sin * sx * jit;
            let lz = ang.sin() * rad_sin * sz * jit;
            let p = rot_y([lx, yy, lz], syaw, cyaw);
            ring.push(p);
        }
        ring_verts.push(ring);
    }

    let mut push_tri = |p0: [f32; 3], p1: [f32; 3], p2: [f32; 3]| {
        let m = mul3(add3(add3(p0, p1), p2), 1.0 / 3.0);
        let mut n = cross3(sub3(p1, p0), sub3(p2, p0));
        let (a, b, c) = if dot3(n, sub3(m, ctr)) < 0.0 {
            n = mul3(n, -1.0);
            (p0, p2, p1)
        } else {
            (p0, p1, p2)
        };
        let n = norm3(n);
        let base = (mv.len() / MESH_STRIDE) as u32;
        for p in [a, b, c] {
            let wy = r.y + p[1];
            if wy < *ymin {
                *ymin = wy;
            }
            if wy > *top {
                *top = wy;
            }
            mv.extend_from_slice(&[
                r.x,
                r.y,
                r.z,
                p[0],
                p[1],
                p[2],
                n[0],
                n[1],
                n[2],
                KIND::ROCK as f32,
                r.bob,
                0.0,
                r.seed,
                0.0,
                r.theme as f32,
            ]);
        }
        mi.extend_from_slice(&[base, base + 1, base + 2]);
    };

    for ri in 0..rings {
        for si in 0..sides {
            let next = (si + 1) % sides;
            let a0 = ring_verts[ri][si];
            let a1 = ring_verts[ri][next];
            let b0 = ring_verts[ri + 1][si];
            let b1 = ring_verts[ri + 1][next];
            push_tri(a0, a1, b1);
            push_tri(a0, b1, b0);
        }
    }
}

pub struct Forest {
    pub seed: u32,
    pub templates: Vec<TreeTemplate>,
    pub shrub_templates: Vec<TreeTemplate>,
    terrain: Terrain,
    zones: Zones,
}

impl Forest {
    pub fn new(seed: u32, terrain: &Terrain, zones: &Zones) -> Self {
        let mut templates = Vec::with_capacity(SPECIES.len() * VARIANTS);
        for sp in 0..SPECIES.len() {
            for v in 0..VARIANTS {
                templates.push(build_template(sp, v));
            }
        }
        let mut shrub_templates = Vec::with_capacity(VARIANTS);
        for v in 0..VARIANTS {
            let mut rng = mulberry(seed ^ ((v as u32).wrapping_mul(0x9E37_79B9)) ^ 0x517C_C1B7);
            let mut b = TreeBuilder::new();
            let flower = if v.is_multiple_of(2) {
                Some((v % 6) as u8)
            } else {
                None
            };
            b.shrub(
                rng.range(1.1, 1.8),
                rng.range(0.9, 1.5),
                KIND::BARK,
                LEAF::BROAD,
                flower,
                &mut rng,
            );
            shrub_templates.push(b.build());
        }
        Self {
            seed,
            templates,
            shrub_templates,
            terrain: terrain.clone(),
            zones: zones.clone(),
        }
    }

    #[inline]
    fn template(&self, species: usize, variant: usize) -> &TreeTemplate {
        let sp = species.min(SPECIES.len() - 1);
        let var = variant % VARIANTS;
        &self.templates[sp * VARIANTS + var]
    }

    pub fn trees_in(
        &self,
        kx: i32,
        kz: i32,
        terrain: &Terrain,
        zones: &Zones,
    ) -> Vec<TreeInstance> {
        let cells_per_side = CHUNK / CELL;
        let ox = (kx * CHUNK) as f32;
        let oz = (kz * CHUNK) as f32;
        let mut out = Vec::with_capacity((cells_per_side * cells_per_side) as usize);

        for cz_i in 0..cells_per_side {
            for cx_i in 0..cells_per_side {
                let gx = kx * cells_per_side + cx_i;
                let gz = kz * cells_per_side + cz_i;
                let cell_seed = self.seed
                    ^ (gx as u32).wrapping_mul(0x9E37_79B9)
                    ^ (gz as u32).wrapping_mul(0x85EB_CA6B);
                let mut rng = mulberry(cell_seed);

                let px = ox + (cx_i * CELL) as f32 + rng.range(0.8, CELL as f32 - 0.8);
                let pz = oz + (cz_i * CELL) as f32 + rng.range(0.8, CELL as f32 - 0.8);
                if (px - path_x(pz)).abs() < 3.8 {
                    continue;
                }
                let (rn, _, _) = terrain.water_rn(px, pz);
                if rn < 1.2 {
                    continue;
                }

                let theme = zones.zone_at(pz);
                let g = terrain.grove(px, pz);
                let sp_list = zones.zone_species(pz);
                let sp = sp_list[(rng.next_u32() as usize) % sp_list.len()];
                let var = (rng.next_u32() as usize) % VARIANTS;
                let py = terrain.height(px, pz);
                let yaw = rng.range(0.0, TAU);
                let seed_f = rng.next_f32();
                let roll = rng.next_f32();

                let tree_prob = 0.18 + 0.72 * g;
                if roll < tree_prob {
                    let is_shrub = rng.next_f32() < SHRUB_SHARE;
                    let scale = if is_shrub {
                        zones.zone_shrubs(pz).scale * rng.range(0.8, 1.25)
                    } else {
                        rng.range(0.82, 1.22)
                    };
                    out.push(TreeInstance {
                        x: px,
                        y: py,
                        z: pz,
                        scale,
                        yaw,
                        species: sp,
                        variant: var,
                        is_shrub,
                        seed: seed_f,
                        theme,
                    });
                } else if roll < tree_prob + SHRUB_LONE {
                    let scale = zones.zone_shrubs(pz).scale * rng.range(0.75, 1.15);
                    out.push(TreeInstance {
                        x: px,
                        y: py,
                        z: pz,
                        scale,
                        yaw,
                        species: sp,
                        variant: var,
                        is_shrub: true,
                        seed: seed_f,
                        theme,
                    });
                }
            }
        }
        out
    }

    pub fn rocks_in(
        &self,
        kx: i32,
        kz: i32,
        terrain: &Terrain,
        zones: &Zones,
    ) -> Vec<RockInstance> {
        let cells_per_side = CHUNK / CELL;
        let ox = (kx * CHUNK) as f32;
        let oz = (kz * CHUNK) as f32;
        let mut out = Vec::new();

        for cz_i in 0..cells_per_side {
            for cx_i in 0..cells_per_side {
                let gx = kx * cells_per_side + cx_i;
                let gz = kz * cells_per_side + cz_i;
                let cell_seed = self.seed
                    ^ (gx as u32).wrapping_mul(0xC2B2_AE35)
                    ^ (gz as u32).wrapping_mul(0x27D4_EB2D);
                let mut rng = mulberry(cell_seed);

                let rx = ox + (cx_i * CELL) as f32 + rng.range(0.8, CELL as f32 - 0.8);
                let rz = oz + (cz_i * CELL) as f32 + rng.range(0.8, CELL as f32 - 0.8);
                if (rx - path_x(rz)).abs() < 2.8 {
                    continue;
                }
                let (rn, _, _) = terrain.water_rn(rx, rz);
                if rn < -0.5 {
                    continue;
                }

                let theme = zones.zone_at(rz);
                let rden = ROCK_DENSITY[theme.min(ROCK_DENSITY.len() - 1)];
                if rng.next_f32() >= rden * 0.48 {
                    continue;
                }

                let ry = terrain.height(rx, rz);
                let profile = match rng.next_u32() % 4 {
                    0 => PROFILE::Boulder,
                    1 => PROFILE::Slab,
                    2 => PROFILE::Pillar,
                    _ => PROFILE::Column,
                };
                out.push(RockInstance {
                    x: rx,
                    y: ry,
                    z: rz,
                    rx: rng.range(0.55, 1.35),
                    ry: rng.range(0.45, 1.15),
                    rz: rng.range(0.55, 1.35),
                    yaw: rng.range(0.0, TAU),
                    profile,
                    bob: rng.next_f32(),
                    seed: rng.next_f32(),
                    theme,
                });
            }
        }
        out
    }

    pub fn build(&self, kx: i32, kz: i32) -> ChunkMesh {
        self.build_chunk(kx, kz, &self.terrain, &self.zones)
    }

    pub fn build_chunk(&self, kx: i32, kz: i32, terrain: &Terrain, zones: &Zones) -> ChunkMesh {
        let ox = (kx * CHUNK) as f32;
        let oz = (kz * CHUNK) as f32;
        let trees = self.trees_in(kx, kz, terrain, zones);
        let rocks = self.rocks_in(kx, kz, terrain, zones);

        let mut mv = Vec::with_capacity(trees.len() * 128 * MESH_STRIDE);
        let mut mi = Vec::with_capacity(trees.len() * 256);
        let mut bv = Vec::with_capacity(trees.len() * 40 * 4 * BLOB_STRIDE);
        let mut bi = Vec::with_capacity(trees.len() * 40 * 6);
        let mut fv = Vec::with_capacity(trees.len() * 16 * 4 * BLOB_STRIDE);
        let mut fi = Vec::with_capacity(trees.len() * 16 * 6);
        let mut ymin = f32::INFINITY;
        let mut top = f32::NEG_INFINITY;

        for inst in &trees {
            let tmpl = if inst.is_shrub {
                &self.shrub_templates[inst.variant % VARIANTS]
            } else {
                self.template(inst.species, inst.variant)
            };
            let sp = &SPECIES[inst.species.min(SPECIES.len() - 1)];
            let (syaw, cyaw) = inst.yaw.sin_cos();
            let s = inst.scale;

            let base_v = (mv.len() / MESH_STRIDE) as u32;
            for v in tmpl.mesh.verts.as_chunks::<TMPL_STRIDE>().0 {
                let c = rot_y([v[0], v[1], v[2]], syaw, cyaw);
                let off = rot_y([v[3], v[4], v[5]], syaw, cyaw);
                let n = norm3(rot_y([v[6], v[7], v[8]], syaw, cyaw));
                let wx = inst.x + c[0] * s;
                let wy = inst.y + c[1] * s;
                let wz = inst.z + c[2] * s;
                let vy = wy + off[1] * s;
                if vy < ymin {
                    ymin = vy;
                }
                if vy > top {
                    top = vy;
                }
                mv.extend_from_slice(&[
                    wx,
                    wy,
                    wz,
                    off[0] * s,
                    off[1] * s,
                    off[2] * s,
                    n[0],
                    n[1],
                    n[2],
                    v[9],
                    v[10],
                    inst.species as f32,
                    inst.seed,
                    sp.sway,
                    inst.theme as f32,
                ]);
            }
            for &idx in &tmpl.mesh.indices {
                mi.push(base_v + idx);
            }

            let crown_w = match tmpl.crown {
                Some(cr) => {
                    let rc = rot_y([cr.x, cr.y, cr.z], syaw, cyaw);
                    [
                        inst.x + rc[0] * s,
                        inst.y + rc[1] * s,
                        inst.z + rc[2] * s,
                        cr.r * s,
                    ]
                }
                None => [inst.x, inst.y + tmpl.top * 0.5 * s, inst.z, s],
            };

            emit_blobs(
                &tmpl.blobs,
                inst,
                syaw,
                cyaw,
                sp.sway,
                crown_w,
                &mut bv,
                &mut bi,
                &mut ymin,
                &mut top,
            );
            emit_blobs(
                &tmpl.far_blobs,
                inst,
                syaw,
                cyaw,
                sp.sway,
                crown_w,
                &mut fv,
                &mut fi,
                &mut ymin,
                &mut top,
            );
        }

        for r in &rocks {
            emit_rock(r, &mut mv, &mut mi, &mut ymin, &mut top);
        }

        if !ymin.is_finite() {
            ymin = 0.0;
        }
        if !top.is_finite() {
            top = 0.0;
        }

        ChunkMesh {
            kx,
            kz,
            ox,
            oz,
            mv,
            mi,
            bv,
            bi,
            fv,
            fi,
            trees: trees.len(),
            ymin,
            top,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_blobs(
    blobs: &[Blob],
    inst: &TreeInstance,
    syaw: f32,
    cyaw: f32,
    sway: f32,
    crown_w: [f32; 4],
    bv: &mut Vec<f32>,
    bi: &mut Vec<u32>,
    ymin: &mut f32,
    top: &mut f32,
) {
    let s = inst.scale;
    for b in blobs {
        let p = rot_y([b.x, b.y, b.z], syaw, cyaw);
        let px = inst.x + p[0] * s;
        let py = inst.y + p[1] * s;
        let pz = inst.z + p[2] * s;
        let br = b.r * s;
        if py - br < *ymin {
            *ymin = py - br;
        }
        if py + br > *top {
            *top = py + br;
        }
        let base_v = (bv.len() / BLOB_STRIDE) as u32;
        for corner in &CORNERS {
            bv.extend_from_slice(&[
                px,
                py,
                pz,
                corner[0],
                corner[1],
                br,
                b.kind as f32,
                b.seed,
                s,
                inst.species as f32,
                inst.seed,
                sway,
                inst.theme as f32,
                crown_w[0],
                crown_w[1],
                crown_w[2],
                crown_w[3],
            ]);
        }
        bi.extend_from_slice(&[
            base_v,
            base_v + 1,
            base_v + 2,
            base_v,
            base_v + 2,
            base_v + 3,
        ]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::builtin_states::meadow::world::{Terrain, Zones};

    #[test]
    fn all_47_species_templates_non_empty_and_finite() {
        for sp in 0..SPECIES.len() {
            let tmpl = build_template(sp, 0);
            assert!(
                !tmpl.mesh.verts.is_empty(),
                "species {sp} produced empty mesh verts"
            );
            assert!(
                !tmpl.mesh.indices.is_empty(),
                "species {sp} produced empty mesh indices"
            );
            assert_eq!(tmpl.mesh.verts.len() % TMPL_STRIDE, 0);
            assert!(tmpl.mesh.verts.iter().all(|f| f.is_finite()));
            let vcount = (tmpl.mesh.verts.len() / TMPL_STRIDE) as u32;
            assert!(
                tmpl.mesh.indices.iter().all(|&i| i < vcount),
                "species {sp} has out-of-bounds index"
            );
            assert!(tmpl.top > 0.0, "species {sp} top={} <= 0", tmpl.top);
            for b in &tmpl.blobs {
                assert!(b.x.is_finite() && b.y.is_finite() && b.z.is_finite() && b.r.is_finite());
            }
            for b in &tmpl.far_blobs {
                assert!(b.x.is_finite() && b.y.is_finite() && b.z.is_finite() && b.r.is_finite());
            }
        }
    }

    #[test]
    fn forest_chunk_build_valid_indices_and_strides() {
        let terrain = Terrain::new(12345);
        let zones = Zones::new(12345, 0.0);
        let forest = Forest::new(12345, &terrain, &zones);

        for (kx, kz) in [(0, 0), (1, 2)] {
            let chunk = forest.build_chunk(kx, kz, &terrain, &zones);
            assert_eq!(chunk.mv.len() % MESH_STRIDE, 0);
            assert_eq!(chunk.bv.len() % BLOB_STRIDE, 0);
            assert_eq!(chunk.fv.len() % BLOB_STRIDE, 0);
            assert!(chunk.mv.iter().all(|f| f.is_finite()));
            assert!(chunk.bv.iter().all(|f| f.is_finite()));
            assert!(chunk.fv.iter().all(|f| f.is_finite()));

            let mv_count = (chunk.mv.len() / MESH_STRIDE) as u32;
            let bv_count = (chunk.bv.len() / BLOB_STRIDE) as u32;
            let fv_count = (chunk.fv.len() / BLOB_STRIDE) as u32;

            assert!(chunk.mi.iter().all(|&i| i < mv_count));
            assert!(chunk.bi.iter().all(|&i| i < bv_count));
            assert!(chunk.fi.iter().all(|&i| i < fv_count));
        }
    }
}
