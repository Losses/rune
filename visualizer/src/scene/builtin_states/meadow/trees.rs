//! Verbatim 1:1 Rust port of `trees.js` for the Meadow visualizer scene.
//!
//! Generates deterministic procedural geometry for all 47 flora, rock, landmark,
//! and field-prop species, builds pre-baked template variants, and packs chunk
//! mesh and foliage-blob buffers for rendering.

#![allow(dead_code)]

use std::collections::HashMap;

use super::world::{
    Mulberry, NUM_SPECIES, POOL_H, ROCK_DENSITY, SHRUB_LONE, SHRUB_SHARE, SpeciesId, TAU,
    THEME_ROCKS, Terrain, Zones, compute_zone_shrubs, compute_zone_species, mulberry, path_x,
    smooth, wmod,
};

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

pub const CHUNK: f32 = 32.0;
pub const CELL: f32 = 8.0;
pub const VARIANTS: usize = 6;
pub const MESH_STRIDE: usize = 15;
pub const BLOB_STRIDE: usize = 17;
pub const CORNERS: [[f32; 2]; 4] = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];

#[inline]
pub const fn is_crown(k: u8) -> bool {
    k == LEAF::BROAD
        || k == LEAF::BLOSSOM
        || k == LEAF::NEEDLE
        || (k >= LEAF::FLOWER && k < LEAF::HANG)
        || k >= LEAF::FRUIT
}

#[inline]
fn v_add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

#[inline]
fn v_sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
fn v_mul(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

#[inline]
fn v_dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn v_cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
fn v_len(a: [f32; 3]) -> f32 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

#[inline]
fn v_norm(a: [f32; 3]) -> [f32; 3] {
    let l = v_len(a);
    let l = if l == 0.0 { 1.0 } else { l };
    [a[0] / l, a[1] / l, a[2] / l]
}

pub fn tilt(d: [f32; 3], a: f32, az: f32) -> [f32; 3] {
    let r = if d[1].abs() < 0.9 {
        [0.0, 1.0, 0.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let u = v_norm(v_cross(r, d));
    let v = v_cross(d, u);
    let side = v_add(v_mul(u, az.cos()), v_mul(v, az.sin()));
    v_norm(v_add(v_mul(d, a.cos()), v_mul(side, a.sin())))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RockProfile {
    Boulder,
    Slab,
    Pillar,
    Column,
}

#[derive(Clone, Copy, Debug)]
pub struct ProfileDef {
    pub sides: usize,
    pub jit: f32,
    pub pts: [[f32; 2]; 5],
}

pub const PROFILE_BOULDER: ProfileDef = ProfileDef {
    sides: 7,
    jit: 0.16,
    pts: [
        [0.0, 1.0],
        [0.66, 0.78],
        [1.0, 0.12],
        [0.86, -0.6],
        [0.0, -1.0],
    ],
};

pub const PROFILE_SLAB: ProfileDef = ProfileDef {
    sides: 7,
    jit: 0.1,
    pts: [
        [0.0, 1.0],
        [0.86, 0.84],
        [1.0, 0.15],
        [0.94, -0.55],
        [0.0, -1.0],
    ],
};

pub const PROFILE_PILLAR: ProfileDef = ProfileDef {
    sides: 6,
    jit: 0.12,
    pts: [
        [0.0, 1.0],
        [0.7, 0.9],
        [1.0, 0.45],
        [0.95, -0.5],
        [0.0, -1.0],
    ],
};

pub const PROFILE_COLUMN: ProfileDef = ProfileDef {
    sides: 6,
    jit: 0.03,
    pts: [
        [0.0, 1.0],
        [0.9, 0.97],
        [1.0, 0.9],
        [1.0, -1.0],
        [0.0, -1.0],
    ],
};

#[inline]
pub const fn profile_def(prof: RockProfile) -> &'static ProfileDef {
    match prof {
        RockProfile::Boulder => &PROFILE_BOULDER,
        RockProfile::Slab => &PROFILE_SLAB,
        RockProfile::Pillar => &PROFILE_PILLAR,
        RockProfile::Column => &PROFILE_COLUMN,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Seg {
    pub a: [f32; 3],
    pub b: [f32; 3],
    pub r0: f32,
    pub r1: f32,
    pub d0: f32,
    pub d1: f32,
    pub kind: u8,
}

#[derive(Clone, Copy, Debug)]
pub struct RawBlob {
    pub c: [f32; 3],
    pub r: f32,
    pub kind: u8,
    pub dist: f32,
    pub seed: f32,
    pub hang: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Cone {
    pub c: [f32; 3],
    pub h: f32,
    pub r: f32,
    pub dist: f32,
    pub rot: f32,
    pub kind: Option<u8>,
    pub under: Option<f32>,
    pub sides: Option<usize>,
}

#[derive(Clone, Copy, Debug)]
pub struct Rock {
    pub c: [f32; 3],
    pub rx: f32,
    pub ry: f32,
    pub rz: f32,
    pub prof: RockProfile,
    pub yaw: f32,
    pub bob: f32,
    pub seed: f32,
}

#[derive(Clone, Debug)]
pub struct Branch {
    pub pts: Vec<[f32; 3]>,
    pub ds: Vec<f32>,
    pub dir: [f32; 3],
    pub len: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct BranchPoint {
    pub p: [f32; 3],
    pub d: [f32; 3],
    pub dist: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct DomeTip {
    pub p: [f32; 3],
    pub dist: f32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct WalkOpts {
    pub steps: Option<usize>,
    pub gnarl: Option<f32>,
    pub up: Option<f32>,
    pub d0: Option<f32>,
    pub kind: Option<u8>,
}

pub struct TreeBuilder {
    pub rng: Mulberry,
    pub segs: Vec<Seg>,
    pub blobs: Vec<RawBlob>,
    pub cones: Vec<Cone>,
    pub rocks: Vec<Rock>,
}

impl TreeBuilder {
    pub fn new(rng: Mulberry) -> Self {
        Self {
            rng,
            segs: Vec::new(),
            blobs: Vec::new(),
            cones: Vec::new(),
            rocks: Vec::new(),
        }
    }

    #[inline]
    pub fn rng_next(&mut self) -> f32 {
        self.rng.next_f32()
    }

    #[inline]
    pub fn r(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.rng.next_f32()
    }

    #[inline]
    pub fn rv(&mut self) -> [f32; 3] {
        [
            self.rng.next_f32() * 2.0 - 1.0,
            self.rng.next_f32() * 2.0 - 1.0,
            self.rng.next_f32() * 2.0 - 1.0,
        ]
    }

    pub fn walk(
        &mut self,
        p: [f32; 3],
        dir: [f32; 3],
        len: f32,
        r0: f32,
        r1: f32,
        o: WalkOpts,
    ) -> Branch {
        let steps = match o.steps {
            Some(s) if s > 0 => s,
            _ => 2usize.max((len / 1.1).round() as usize),
        };
        let gnarl = match o.gnarl {
            Some(g) if g != 0.0 => g,
            _ => 0.1,
        };
        let up = o.up.unwrap_or(0.0);
        let mut dist = o.d0.unwrap_or(0.0);
        let kind = o.kind.unwrap_or(KIND::BARK);

        let mut pts = Vec::with_capacity(steps + 1);
        pts.push(p);
        let mut ds = Vec::with_capacity(steps + 1);
        ds.push(dist);
        let mut d = dir;
        let mut q = p;
        let step_len = len / steps as f32;

        for i in 0..steps {
            let rv = self.rv();
            d = v_norm(v_add(d, v_mul(rv, gnarl)));
            if up != 0.0 {
                d = v_norm(v_add(d, [0.0, up, 0.0]));
            }
            let n = v_add(q, v_mul(d, step_len));
            let ra = r0 + (r1 - r0) * (i as f32 / steps as f32);
            let rb = r0 + (r1 - r0) * ((i + 1) as f32 / steps as f32);
            self.segs.push(Seg {
                a: q,
                b: n,
                r0: ra,
                r1: rb,
                d0: dist,
                d1: dist + step_len,
                kind,
            });
            dist += step_len;
            q = n;
            pts.push(n);
            ds.push(dist);
        }

        Branch {
            pts,
            ds,
            dir: d,
            len,
        }
    }

    pub fn at(&self, br: &Branch, u: f32) -> BranchPoint {
        let f = u * (br.pts.len() - 1) as f32;
        let i = (br.pts.len() - 2).min(f.floor().max(0.0) as usize);
        let t = f - i as f32;
        let a = br.pts[i];
        let b = br.pts[i + 1];
        BranchPoint {
            p: v_add(a, v_mul(v_sub(b, a), t)),
            d: v_norm(v_sub(b, a)),
            dist: br.ds[i] + (br.ds[i + 1] - br.ds[i]) * t,
        }
    }

    pub fn tip(&self, br: &Branch) -> BranchPoint {
        BranchPoint {
            p: *br.pts.last().unwrap(),
            d: br.dir,
            dist: *br.ds.last().unwrap(),
        }
    }

    pub fn dome(&mut self, br: &Branch, r: f32, kind: u8) -> DomeTip {
        let t = self.tip(br);
        let d = t.d;
        let th = [0.0_f32, 0.45, 0.9, 1.25, 1.5];
        let mut q = t.p;
        let mut dist = t.dist;
        for i in 0..4 {
            let h = r * (th[i + 1].sin() - th[i].sin());
            let n = v_add(q, v_mul(d, h));
            self.segs.push(Seg {
                a: q,
                b: n,
                r0: r * th[i].cos(),
                r1: r * th[i + 1].cos(),
                d0: dist,
                d1: dist + h,
                kind,
            });
            q = n;
            dist += h;
        }
        DomeTip { p: q, dist }
    }

    pub fn blob(&mut self, p: [f32; 3], r: f32, kind: u8, dist: f32) {
        let seed = self.rng.next_f32();
        self.blobs.push(RawBlob {
            c: p,
            r,
            kind,
            dist,
            seed,
            hang: false,
        });
    }

    pub fn chain(&mut self, p: [f32; 3], pal: u8, n: usize, dist: f32) {
        let mut r = self.r(0.2, 0.26);
        let mut q = p;
        for _ in 0..n {
            let seed = self.rng.next_f32();
            self.blobs.push(RawBlob {
                c: q,
                r,
                kind: LEAF::HANG + pal,
                dist,
                seed,
                hang: true,
            });
            let dx = self.r(-0.04, 0.04);
            let dz = self.r(-0.04, 0.04);
            q = v_add(q, [dx, -r * 1.15, dz]);
            r *= 0.84;
        }
    }

    pub fn rock(&mut self, c: [f32; 3], rx: f32, ry: f32, rz: f32, prof: RockProfile, bob: f32) {
        let yaw = self.r(0.0, TAU);
        let seed = self.rng.next_f32();
        self.rocks.push(Rock {
            c,
            rx,
            ry,
            rz,
            prof,
            yaw,
            bob,
            seed,
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FruitShape {
    Round,
    Tall,
    Wide,
    Ball,
}

fn umbrella(b: &mut TreeBuilder, pal: u8) {
    let a = b.r(0.05, 0.2);
    let az = b.r(0.0, TAU);
    let len = b.r(2.4, 3.2);
    let trunk = b.walk(
        [0.0, -0.3, 0.0],
        tilt([0.0, 1.0, 0.0], a, az),
        len,
        0.24,
        0.15,
        WalkOpts {
            steps: Some(3),
            gnarl: Some(0.1),
            ..Default::default()
        },
    );
    let n = 4 + b.r(0.0, 2.99).floor() as usize;
    let az0 = b.r(0.0, TAU);
    for i in 0..n {
        let su = b.r(0.8, 1.0);
        let s = b.at(&trunk, su);
        let la = b.r(0.95, 1.25);
        let laz = az0 + (i as f32 / n as f32) * TAU + b.r(-0.25, 0.25);
        let llen = b.r(2.8, 3.6);
        let limb = b.walk(
            s.p,
            tilt([0.0, 1.0, 0.0], la, laz),
            llen,
            0.12,
            0.05,
            WalkOpts {
                steps: Some(3),
                gnarl: Some(0.15),
                up: Some(0.1),
                d0: Some(s.dist),
                ..Default::default()
            },
        );
        let mut u = 0.5_f32;
        while u <= 1.0 {
            let m = b.at(&limb, u);
            let ox = b.r(-0.3, 0.3);
            let oz = b.r(-0.3, 0.3);
            let br = b.r(0.95, 1.25);
            b.blob(v_add(m.p, [ox, 0.45, oz]), br, LEAF::FLOWER + pal, m.dist);
            u += 0.25;
        }
    }
    let top = b.tip(&trunk);
    let br = b.r(1.0, 1.25);
    b.blob(
        v_add(top.p, [0.0, 0.9, 0.0]),
        br,
        LEAF::FLOWER + pal,
        top.dist + 1.0,
    );
}

fn fruit_tree(b: &mut TreeBuilder, pal: u8, shape: FruitShape) {
    let k = LEAF::FRUIT + pal;
    let (th, tilt_rng, len_rng, base_n) = match shape {
        FruitShape::Round => ([1.3_f32, 1.8], [0.75_f32, 1.15], [2.0_f32, 2.7], 4usize),
        FruitShape::Tall => ([2.0, 2.6], [0.35, 0.6], [2.0, 2.8], 5),
        FruitShape::Wide => ([1.6, 2.2], [0.95, 1.25], [2.5, 3.3], 4),
        FruitShape::Ball => ([0.9, 1.3], [0.7, 1.05], [1.4, 1.9], 5),
    };
    let ta = b.r(0.03, 0.18);
    let taz = b.r(0.0, TAU);
    let tlen = b.r(th[0], th[1]);
    let trunk = b.walk(
        [0.0, -0.3, 0.0],
        tilt([0.0, 1.0, 0.0], ta, taz),
        tlen,
        0.22,
        0.16,
        WalkOpts {
            steps: Some(2),
            gnarl: Some(0.15),
            ..Default::default()
        },
    );
    let n = base_n + b.r(0.0, 1.99).floor() as usize;
    let az0 = b.r(0.0, TAU);
    for i in 0..n {
        let su = b.r(0.7, 1.0);
        let s = b.at(&trunk, su);
        let la = b.r(tilt_rng[0], tilt_rng[1]);
        let laz = az0 + (i as f32 / n as f32) * TAU + b.r(-0.3, 0.3);
        let llen = b.r(len_rng[0], len_rng[1]);
        let limb = b.walk(
            s.p,
            tilt([0.0, 1.0, 0.0], la, laz),
            llen,
            0.12,
            0.05,
            WalkOpts {
                steps: Some(3),
                gnarl: Some(0.22),
                up: Some(0.08),
                d0: Some(s.dist),
                ..Default::default()
            },
        );
        let t = b.tip(&limb);
        let tr = b.r(1.0, 1.3) * if shape == FruitShape::Ball { 1.1 } else { 1.0 };
        b.blob(v_add(t.p, [0.0, 0.3, 0.0]), tr, k, t.dist);
        let m = b.at(&limb, 0.5);
        let mr = b.r(0.9, 1.15);
        b.blob(v_add(m.p, [0.0, 0.7, 0.0]), mr, k, m.dist);
        if shape == FruitShape::Wide {
            let s2 = b.at(&limb, 0.75);
            let sa = b.r(0.5, 0.9);
            let saz = b.r(0.0, TAU);
            let slen = b.r(0.9, 1.4);
            let sub = b.walk(
                s2.p,
                tilt(s2.d, sa, saz),
                slen,
                0.06,
                0.025,
                WalkOpts {
                    steps: Some(2),
                    gnarl: Some(0.25),
                    up: Some(0.1),
                    d0: Some(s2.dist),
                    ..Default::default()
                },
            );
            let st = b.tip(&sub);
            let sr = b.r(0.8, 1.0);
            b.blob(st.p, sr, k, st.dist);
        }
    }
    let top = b.tip(&trunk);
    let topr = b.r(1.0, 1.3);
    b.blob(
        v_add(
            top.p,
            [0.0, if shape == FruitShape::Tall { 2.0 } else { 1.2 }, 0.0],
        ),
        topr,
        k,
        top.dist + 1.0,
    );
}

fn shrub(b: &mut TreeBuilder, kind: u8, size: f32) {
    let s_scale = size * b.r(0.85, 1.15);
    let n = 3 + b.r(0.0, 2.99).floor() as usize;
    let az0 = b.r(0.0, TAU);
    for i in 0..n {
        let az = az0 + (i as f32 / n as f32) * TAU + b.r(-0.4, 0.4);
        let a = b.r(0.25, 0.65);
        let len = b.r(0.6, 1.0) * s_scale;
        let st = b.walk(
            [az.cos() * 0.12, -0.15, az.sin() * 0.12],
            tilt([0.0, 1.0, 0.0], a, az),
            len,
            0.05,
            0.025,
            WalkOpts {
                steps: Some(2),
                gnarl: Some(0.2),
                up: Some(0.05),
                ..Default::default()
            },
        );
        let t = b.tip(&st);
        let br = b.r(0.5, 0.72) * s_scale;
        b.blob(v_add(t.p, [0.0, 0.1, 0.0]), br, kind, t.dist);
    }
    let ox = b.r(-0.1, 0.1);
    let oz = b.r(-0.1, 0.1);
    let br = b.r(0.7, 0.85) * s_scale;
    b.blob([ox, 0.55 * s_scale, oz], br, kind, 0.5);
}

fn toadstool(b: &mut TreeBuilder, p: [f32; 3], r: f32) {
    let a = b.r(0.0, 0.25);
    let az = b.r(0.0, TAU);
    let len = r * b.r(1.3, 2.2);
    let st = b.walk(
        p,
        tilt([0.0, 1.0, 0.0], a, az),
        len,
        r * 0.28,
        r * 0.22,
        WalkOpts {
            steps: Some(2),
            gnarl: Some(0.05),
            up: Some(0.1),
            kind: Some(KIND::PALE),
            ..Default::default()
        },
    );
    let t = b.tip(&st);
    let h = r * b.r(0.45, 0.8);
    let rot = b.r(0.0, TAU);
    b.cones.push(Cone {
        c: [t.p[0], t.p[1] - 0.1 * r, t.p[2]],
        h,
        r,
        dist: 0.0,
        rot,
        kind: Some(KIND::TOAD),
        under: Some(0.1 * r),
        sides: Some(7),
    });
}

fn grow_oak(b: &mut TreeBuilder) {
    let ta = b.r(0.0, 0.12);
    let taz = b.r(0.0, TAU);
    let tlen = b.r(2.4, 3.2);
    let trunk = b.walk(
        [0.0, -0.3, 0.0],
        tilt([0.0, 1.0, 0.0], ta, taz),
        tlen,
        0.32,
        0.2,
        WalkOpts {
            steps: Some(3),
            gnarl: Some(0.1),
            ..Default::default()
        },
    );
    let n = 3 + b.r(0.0, 2.99).floor() as usize;
    let az0 = b.r(0.0, TAU);
    for i in 0..n {
        let su = b.r(0.8, 1.0);
        let s = b.at(&trunk, su);
        let la = b.r(0.55, 0.95);
        let laz = az0 + (i as f32 / n as f32) * TAU + b.r(-0.3, 0.3);
        let dir = v_norm(v_add(tilt([0.0, 1.0, 0.0], la, laz), [0.0, 0.1, 0.0]));
        let llen = b.r(2.2, 3.0);
        let limb = b.walk(
            s.p,
            dir,
            llen,
            0.17,
            0.08,
            WalkOpts {
                steps: Some(3),
                gnarl: Some(0.22),
                up: Some(0.06),
                d0: Some(s.dist),
                ..Default::default()
            },
        );
        let subs = 2 + b.r(0.0, 1.99).floor() as usize;
        for _ in 0..subs {
            let s2u = b.r(0.45, 0.9);
            let s2 = b.at(&limb, s2u);
            let sa = b.r(0.4, 0.8);
            let saz = b.r(0.0, TAU);
            let slen = b.r(1.1, 1.8);
            let sub = b.walk(
                s2.p,
                tilt(s2.d, sa, saz),
                slen,
                0.07,
                0.03,
                WalkOpts {
                    steps: Some(2),
                    gnarl: Some(0.25),
                    up: Some(0.1),
                    d0: Some(s2.dist),
                    ..Default::default()
                },
            );
            let t = b.tip(&sub);
            let br = b.r(1.0, 1.4);
            b.blob(t.p, br, LEAF::BROAD, t.dist);
        }
        let t = b.tip(&limb);
        let tr = b.r(1.2, 1.6);
        b.blob(v_add(t.p, [0.0, 0.3, 0.0]), tr, LEAF::BROAD, t.dist);
        let m = b.at(&limb, 0.55);
        let mr = b.r(1.0, 1.3);
        b.blob(v_add(m.p, [0.0, 0.9, 0.0]), mr, LEAF::BROAD, m.dist);
    }
    let top = b.tip(&trunk);
    let topr = b.r(1.3, 1.7);
    b.blob(
        v_add(top.p, [0.0, 1.6, 0.0]),
        topr,
        LEAF::BROAD,
        top.dist + 1.0,
    );
}

fn grow_birch(b: &mut TreeBuilder) {
    let ta = b.r(0.0, 0.08);
    let taz = b.r(0.0, TAU);
    let tlen = b.r(6.5, 8.5);
    let trunk = b.walk(
        [0.0, -0.3, 0.0],
        tilt([0.0, 1.0, 0.0], ta, taz),
        tlen,
        0.15,
        0.05,
        WalkOpts {
            steps: Some(4),
            gnarl: Some(0.05),
            kind: Some(KIND::BIRCH),
            ..Default::default()
        },
    );
    let n = 7 + b.r(0.0, 3.99).floor() as usize;
    let mut az = b.r(0.0, TAU);
    for i in 0..n {
        let u = 0.32 + (i as f32 / (n - 1) as f32) * 0.6;
        let s = b.at(&trunk, u);
        az += 2.39996;
        let ba = b.r(0.55, 0.85);
        let blen = b.r(1.8, 2.6) * (1.0 - 0.45 * u);
        let br = b.walk(
            s.p,
            tilt(s.d, ba, az),
            blen,
            0.05,
            0.02,
            WalkOpts {
                steps: Some(2),
                gnarl: Some(0.2),
                up: Some(0.08),
                d0: Some(s.dist),
                kind: Some(KIND::BIRCH),
            },
        );
        let t = b.tip(&br);
        let tr = b.r(0.7, 0.95);
        b.blob(t.p, tr, LEAF::BROAD, t.dist);
        if b.rng_next() < 0.6 {
            let m = b.at(&br, 0.5);
            let mr = b.r(0.55, 0.75);
            b.blob(v_add(m.p, [0.0, 0.35, 0.0]), mr, LEAF::BROAD, m.dist);
        }
    }
    let top = b.tip(&trunk);
    let topr = b.r(0.8, 1.0);
    b.blob(v_add(top.p, [0.0, 0.4, 0.0]), topr, LEAF::BROAD, top.dist);
}

fn grow_blossom(b: &mut TreeBuilder) {
    let ta = b.r(0.05, 0.25);
    let taz = b.r(0.0, TAU);
    let tlen = b.r(1.6, 2.2);
    let trunk = b.walk(
        [0.0, -0.3, 0.0],
        tilt([0.0, 1.0, 0.0], ta, taz),
        tlen,
        0.25,
        0.18,
        WalkOpts {
            steps: Some(2),
            gnarl: Some(0.12),
            ..Default::default()
        },
    );
    let n = 4 + b.r(0.0, 1.99).floor() as usize;
    let az0 = b.r(0.0, TAU);
    for i in 0..n {
        let su = b.r(0.75, 1.0);
        let s = b.at(&trunk, su);
        let la = b.r(0.85, 1.15);
        let laz = az0 + (i as f32 / n as f32) * TAU + b.r(-0.25, 0.25);
        let llen = b.r(2.4, 3.2);
        let limb = b.walk(
            s.p,
            tilt([0.0, 1.0, 0.0], la, laz),
            llen,
            0.14,
            0.06,
            WalkOpts {
                steps: Some(3),
                gnarl: Some(0.18),
                up: Some(0.12),
                d0: Some(s.dist),
                ..Default::default()
            },
        );
        for _ in 0..2 {
            let s2u = b.r(0.4, 0.85);
            let s2 = b.at(&limb, s2u);
            let sa = b.r(0.5, 0.9);
            let saz = b.r(0.0, TAU);
            let slen = b.r(1.0, 1.6);
            let sub = b.walk(
                s2.p,
                tilt(s2.d, sa, saz),
                slen,
                0.06,
                0.025,
                WalkOpts {
                    steps: Some(2),
                    gnarl: Some(0.25),
                    up: Some(0.15),
                    d0: Some(s2.dist),
                    ..Default::default()
                },
            );
            let t = b.tip(&sub);
            let sr = b.r(1.0, 1.3);
            b.blob(t.p, sr, LEAF::BLOSSOM, t.dist);
        }
        let t = b.tip(&limb);
        let tr = b.r(1.1, 1.4);
        b.blob(v_add(t.p, [0.0, 0.25, 0.0]), tr, LEAF::BLOSSOM, t.dist);
        let m = b.at(&limb, 0.5);
        let mr = b.r(1.0, 1.25);
        b.blob(v_add(m.p, [0.0, 0.8, 0.0]), mr, LEAF::BLOSSOM, m.dist);
    }
}

fn grow_magnolia(b: &mut TreeBuilder) {
    let ta = b.r(0.05, 0.2);
    let taz = b.r(0.0, TAU);
    let tlen = b.r(1.2, 1.8);
    let trunk = b.walk(
        [0.0, -0.3, 0.0],
        tilt([0.0, 1.0, 0.0], ta, taz),
        tlen,
        0.2,
        0.14,
        WalkOpts {
            steps: Some(2),
            gnarl: Some(0.12),
            ..Default::default()
        },
    );
    let n = 4 + b.r(0.0, 2.99).floor() as usize;
    let az0 = b.r(0.0, TAU);
    for i in 0..n {
        let su = b.r(0.7, 1.0);
        let s = b.at(&trunk, su);
        let la = b.r(0.45, 0.8);
        let laz = az0 + (i as f32 / n as f32) * TAU + b.r(-0.3, 0.3);
        let llen = b.r(2.2, 3.0);
        let limb = b.walk(
            s.p,
            tilt([0.0, 1.0, 0.0], la, laz),
            llen,
            0.11,
            0.04,
            WalkOpts {
                steps: Some(3),
                gnarl: Some(0.15),
                up: Some(0.18),
                d0: Some(s.dist),
                ..Default::default()
            },
        );
        let t = b.tip(&limb);
        let tr = b.r(0.9, 1.15);
        b.blob(
            v_add(t.p, [0.0, 0.2, 0.0]),
            tr,
            LEAF::FLOWER + FT::MAGNOLIA,
            t.dist,
        );
        let m = b.at(&limb, 0.6);
        let mr = b.r(0.8, 1.0);
        b.blob(
            v_add(m.p, [0.0, 0.5, 0.0]),
            mr,
            LEAF::FLOWER + FT::MAGNOLIA,
            m.dist,
        );
    }
}

fn grow_apple(b: &mut TreeBuilder) {
    let ta = b.r(0.05, 0.25);
    let taz = b.r(0.0, TAU);
    let tlen = b.r(1.3, 1.8);
    let trunk = b.walk(
        [0.0, -0.3, 0.0],
        tilt([0.0, 1.0, 0.0], ta, taz),
        tlen,
        0.22,
        0.16,
        WalkOpts {
            steps: Some(2),
            gnarl: Some(0.18),
            ..Default::default()
        },
    );
    let n = 4 + b.r(0.0, 1.99).floor() as usize;
    let az0 = b.r(0.0, TAU);
    for i in 0..n {
        let su = b.r(0.75, 1.0);
        let s = b.at(&trunk, su);
        let la = b.r(0.8, 1.2);
        let laz = az0 + (i as f32 / n as f32) * TAU + b.r(-0.3, 0.3);
        let llen = b.r(2.0, 2.8);
        let limb = b.walk(
            s.p,
            tilt([0.0, 1.0, 0.0], la, laz),
            llen,
            0.12,
            0.05,
            WalkOpts {
                steps: Some(3),
                gnarl: Some(0.3),
                up: Some(0.08),
                d0: Some(s.dist),
                ..Default::default()
            },
        );
        let t = b.tip(&limb);
        let tr = b.r(1.1, 1.4);
        b.blob(
            v_add(t.p, [0.0, 0.35, 0.0]),
            tr,
            LEAF::FLOWER + FT::APPLE,
            t.dist,
        );
        let m = b.at(&limb, 0.5);
        let mr = b.r(1.0, 1.25);
        b.blob(
            v_add(m.p, [0.0, 0.8, 0.0]),
            mr,
            LEAF::FLOWER + FT::APPLE,
            m.dist,
        );
    }
    let top = b.tip(&trunk);
    let topr = b.r(1.1, 1.3);
    b.blob(
        v_add(top.p, [0.0, 1.3, 0.0]),
        topr,
        LEAF::FLOWER + FT::APPLE,
        top.dist + 1.0,
    );
}

fn grow_laburnum(b: &mut TreeBuilder) {
    let ta = b.r(0.0, 0.15);
    let taz = b.r(0.0, TAU);
    let tlen = b.r(2.2, 2.8);
    let trunk = b.walk(
        [0.0, -0.3, 0.0],
        tilt([0.0, 1.0, 0.0], ta, taz),
        tlen,
        0.17,
        0.1,
        WalkOpts {
            steps: Some(3),
            gnarl: Some(0.1),
            ..Default::default()
        },
    );
    let n = 4 + b.r(0.0, 1.99).floor() as usize;
    let az0 = b.r(0.0, TAU);
    for i in 0..n {
        let su = b.r(0.65, 1.0);
        let s = b.at(&trunk, su);
        let la = b.r(0.6, 0.95);
        let laz = az0 + (i as f32 / n as f32) * TAU + b.r(-0.3, 0.3);
        let llen = b.r(1.8, 2.4);
        let limb = b.walk(
            s.p,
            tilt([0.0, 1.0, 0.0], la, laz),
            llen,
            0.08,
            0.03,
            WalkOpts {
                steps: Some(3),
                gnarl: Some(0.2),
                up: Some(-0.02),
                d0: Some(s.dist),
                ..Default::default()
            },
        );
        let t = b.tip(&limb);
        let tr = b.r(0.85, 1.05);
        b.blob(v_add(t.p, [0.0, 0.3, 0.0]), tr, LEAF::BROAD, t.dist);
        for _ in 0..4 {
            let a = b.r(0.0, TAU);
            let rr = b.r(0.3, 0.8);
            let cn = 4 + b.r(0.0, 2.99).floor() as usize;
            b.chain(
                v_add(t.p, [a.cos() * rr, -0.35, a.sin() * rr]),
                FT::LABURNUM,
                cn,
                t.dist,
            );
        }
    }
    let top = b.tip(&trunk);
    let topr = b.r(0.9, 1.1);
    b.blob(v_add(top.p, [0.0, 0.6, 0.0]), topr, LEAF::BROAD, top.dist);
}

fn grow_wisteria(b: &mut TreeBuilder) {
    let ta = b.r(0.1, 0.3);
    let taz = b.r(0.0, TAU);
    let tlen = b.r(2.0, 2.6);
    let trunk = b.walk(
        [0.0, -0.3, 0.0],
        tilt([0.0, 1.0, 0.0], ta, taz),
        tlen,
        0.22,
        0.12,
        WalkOpts {
            steps: Some(4),
            gnarl: Some(0.3),
            ..Default::default()
        },
    );
    let n = 5 + b.r(0.0, 2.99).floor() as usize;
    let az0 = b.r(0.0, TAU);
    for i in 0..n {
        let su = b.r(0.6, 1.0);
        let s = b.at(&trunk, su);
        let la = b.r(1.0, 1.35);
        let laz = az0 + (i as f32 / n as f32) * TAU + b.r(-0.3, 0.3);
        let llen = b.r(2.0, 2.8);
        let limb = b.walk(
            s.p,
            tilt([0.0, 1.0, 0.0], la, laz),
            llen,
            0.09,
            0.03,
            WalkOpts {
                steps: Some(3),
                gnarl: Some(0.35),
                up: Some(-0.04),
                d0: Some(s.dist),
                ..Default::default()
            },
        );
        let mut u = 0.35_f32;
        while u <= 1.0 {
            let m = b.at(&limb, u);
            let mr = b.r(0.7, 0.9);
            b.blob(v_add(m.p, [0.0, 0.25, 0.0]), mr, LEAF::BROAD, m.dist);
            for _ in 0..2 {
                let a = b.r(0.0, TAU);
                let rr = b.r(0.2, 0.6);
                let cn = 4 + b.r(0.0, 2.99).floor() as usize;
                b.chain(
                    v_add(m.p, [a.cos() * rr, -0.3, a.sin() * rr]),
                    FT::WISTERIA,
                    cn,
                    m.dist,
                );
            }
            u += 0.32;
        }
    }
}

fn grow_pine(b: &mut TreeBuilder) {
    let h = b.r(8.0, 11.0);
    let trunk = b.walk(
        [0.0, -0.3, 0.0],
        [0.0, 1.0, 0.0],
        h,
        0.24,
        0.04,
        WalkOpts {
            steps: Some(3),
            gnarl: Some(0.02),
            ..Default::default()
        },
    );
    let tiers = 6 + b.r(0.0, 2.99).floor() as usize;
    for i in 0..tiers {
        let u = i as f32 / (tiers - 1) as f32;
        let yb = 1.3 + u * (h - 2.6);
        let s = b.at(&trunk, ((yb + 0.3) / h).min(1.0));
        let r = (2.7 - 2.0 * u) * b.r(0.88, 1.08);
        let rot = b.r(0.0, TAU);
        b.cones.push(Cone {
            c: [s.p[0], yb, s.p[2]],
            h: 2.0 + (1.0 - u) * 0.4,
            r,
            dist: s.dist,
            rot,
            kind: None,
            under: None,
            sides: None,
        });
    }
    let top = b.tip(&trunk);
    let rot = b.r(0.0, TAU);
    b.cones.push(Cone {
        c: [top.p[0], h - 1.4, top.p[2]],
        h: 2.2,
        r: 0.6,
        dist: top.dist,
        rot,
        kind: None,
        under: None,
        sides: None,
    });
}

fn grow_dead(b: &mut TreeBuilder) {
    let ta = b.r(0.0, 0.2);
    let taz = b.r(0.0, TAU);
    let tlen = b.r(3.0, 4.2);
    let trunk = b.walk(
        [0.0, -0.3, 0.0],
        tilt([0.0, 1.0, 0.0], ta, taz),
        tlen,
        0.3,
        0.16,
        WalkOpts {
            steps: Some(3),
            gnarl: Some(0.2),
            kind: Some(KIND::DEAD),
            ..Default::default()
        },
    );
    let n = 3 + b.r(0.0, 2.99).floor() as usize;
    let az0 = b.r(0.0, TAU);
    for i in 0..n {
        let su = b.r(0.6, 1.0);
        let s = b.at(&trunk, su);
        let la = b.r(0.5, 0.95);
        let laz = az0 + (i as f32 / n as f32) * TAU + b.r(-0.4, 0.4);
        let llen = b.r(2.2, 3.4);
        let limb = b.walk(
            s.p,
            tilt([0.0, 1.0, 0.0], la, laz),
            llen,
            0.14,
            0.05,
            WalkOpts {
                steps: Some(3),
                gnarl: Some(0.38),
                up: Some(0.05),
                d0: Some(s.dist),
                kind: Some(KIND::DEAD),
            },
        );
        for _ in 0..3 {
            let s2u = b.r(0.35, 0.95);
            let s2 = b.at(&limb, s2u);
            let sa = b.r(0.5, 1.0);
            let saz = b.r(0.0, TAU);
            let slen = b.r(0.9, 1.6);
            let sub = b.walk(
                s2.p,
                tilt(s2.d, sa, saz),
                slen,
                0.05,
                0.018,
                WalkOpts {
                    steps: Some(2),
                    gnarl: Some(0.45),
                    d0: Some(s2.dist),
                    kind: Some(KIND::DEAD),
                    ..Default::default()
                },
            );
            if b.rng_next() < 0.55 {
                let ft = b.tip(&sub);
                let fr = b.r(0.28, 0.45);
                b.blob(v_add(ft.p, [0.0, 0.15, 0.0]), fr, LEAF::FLAME, ft.dist);
            }
            if b.rng_next() < 0.6 {
                let s3u = b.r(0.4, 0.9);
                let s3 = b.at(&sub, s3u);
                let s3a = b.r(0.5, 1.0);
                let s3az = b.r(0.0, TAU);
                let s3len = b.r(0.4, 0.8);
                b.walk(
                    s3.p,
                    tilt(s3.d, s3a, s3az),
                    s3len,
                    0.02,
                    0.01,
                    WalkOpts {
                        steps: Some(1),
                        gnarl: Some(0.3),
                        d0: Some(s3.dist),
                        kind: Some(KIND::DEAD),
                        ..Default::default()
                    },
                );
            }
        }
    }
}

fn grow_lantern(b: &mut TreeBuilder) {
    let lean = b.r(0.0, TAU);
    let tlen = b.r(5.0, 7.0);
    let trunk = b.walk(
        [0.0, -0.3, 0.0],
        tilt([0.0, 1.0, 0.0], 0.12, lean),
        tlen,
        0.18,
        0.07,
        WalkOpts {
            steps: Some(4),
            gnarl: Some(0.12),
            kind: Some(KIND::ALIEN),
            ..Default::default()
        },
    );
    let n = 3 + b.r(0.0, 1.99).floor() as usize;
    let az0 = b.r(0.0, TAU);
    for i in 0..n {
        let su = b.r(0.5, 0.95);
        let s = b.at(&trunk, su);
        let aa = b.r(0.9, 1.3);
        let alen = b.r(2.0, 3.0);
        let arm = b.walk(
            s.p,
            tilt([0.0, 1.0, 0.0], aa, az0 + (i as f32 / n as f32) * TAU),
            alen,
            0.07,
            0.025,
            WalkOpts {
                steps: Some(4),
                gnarl: Some(0.1),
                up: Some(-0.22),
                d0: Some(s.dist),
                kind: Some(KIND::ALIEN),
            },
        );
        let t = b.tip(&arm);
        let tr = b.r(0.45, 0.7);
        b.blob(v_add(t.p, [0.0, -0.35, 0.0]), tr, LEAF::ORB, t.dist);
        let m = b.at(&arm, 0.55);
        let mr = b.r(0.22, 0.32);
        b.blob(v_add(m.p, [0.0, -0.3, 0.0]), mr, LEAF::ORB, m.dist);
    }
    let top = b.tip(&trunk);
    let topr = b.r(0.7, 0.95);
    b.blob(v_add(top.p, [0.0, 0.5, 0.0]), topr, LEAF::ORB, top.dist);
}

fn grow_shroom(b: &mut TreeBuilder) {
    let one =
        |b: &mut TreeBuilder, base: [f32; 3], h: f32, r: f32, r0: f32| -> (BranchPoint, f32) {
            let lean = b.r(0.3, 0.6);
            let az = b.r(0.0, TAU);
            let foot = b.walk(
                base,
                [0.0, 1.0, 0.0],
                h * 0.08,
                r0 * 1.45,
                r0 * 1.75,
                WalkOpts {
                    steps: Some(1),
                    gnarl: Some(0.0),
                    kind: Some(KIND::STEM),
                    ..Default::default()
                },
            );
            let f = b.tip(&foot);
            let neck = b.walk(
                f.p,
                tilt([0.0, 1.0, 0.0], lean * 0.5, az),
                h * 0.14,
                r0 * 1.75,
                r0,
                WalkOpts {
                    steps: Some(1),
                    gnarl: Some(0.0),
                    kind: Some(KIND::STEM),
                    d0: Some(f.dist),
                    ..Default::default()
                },
            );
            let nk = b.tip(&neck);
            let st = b.walk(
                nk.p,
                tilt([0.0, 1.0, 0.0], lean, az),
                h * 0.78,
                r0,
                r0 * 0.55,
                WalkOpts {
                    steps: Some(5),
                    gnarl: Some(0.04),
                    up: Some(0.24),
                    kind: Some(KIND::STEM),
                    d0: Some(nk.dist),
                },
            );
            let rp = b.at(&st, 0.8);
            b.walk(
                rp.p,
                [0.0, -1.0, 0.0],
                0.12 + r0 * 0.5,
                r0 * 0.7,
                r0 * 1.55,
                WalkOpts {
                    steps: Some(1),
                    gnarl: Some(0.0),
                    kind: Some(KIND::STEM),
                    d0: Some(rp.dist),
                    ..Default::default()
                },
            );
            let t = b.tip(&st);
            let rot = b.r(0.0, TAU);
            b.cones.push(Cone {
                c: [t.p[0], t.p[1] - 0.12 * r, t.p[2]],
                h: r * 0.42,
                r,
                dist: t.dist,
                rot,
                kind: Some(KIND::CAP),
                under: Some(0.12 * r),
                sides: Some(9),
            });
            (t, r)
        };
    let bh = b.r(3.0, 5.0);
    let br = b.r(2.0, 3.1);
    let br0 = b.r(0.34, 0.46);
    let (big_t, big_r) = one(b, [0.0, -0.3, 0.0], bh, br, br0);
    for _ in 0..4 {
        let a = big_t.p;
        let az = b.r(0.0, TAU);
        let dy = b.r(0.6, 1.3);
        let or = b.r(0.12, 0.2);
        b.blob(
            [
                a[0] + az.cos() * big_r * 0.8,
                a[1] - dy,
                a[2] + az.sin() * big_r * 0.8,
            ],
            or,
            LEAF::ORB,
            big_t.dist,
        );
    }
    let n = 1 + b.r(0.0, 2.99).floor() as usize;
    for _ in 0..n {
        let az = b.r(0.0, TAU);
        let d = b.r(1.2, 2.4);
        let sh = b.r(0.6, 1.3);
        let sr = b.r(0.4, 0.75);
        let sr0 = b.r(0.08, 0.13);
        one(b, [az.cos() * d, -0.2, az.sin() * d], sh, sr, sr0);
    }
}

fn grow_crystal(b: &mut TreeBuilder) {
    let h = b.r(4.5, 7.5);
    let r = b.r(0.55, 0.85);
    let rot = b.r(0.0, TAU);
    b.cones.push(Cone {
        c: [0.0, -0.4, 0.0],
        h,
        r,
        dist: h,
        rot,
        kind: Some(KIND::CRYSTAL),
        under: Some(-0.3),
        sides: Some(6),
    });
    let n = 3 + b.r(0.0, 3.99).floor() as usize;
    for _ in 0..n {
        let az = b.r(0.0, TAU);
        let d = b.r(0.6, 1.7);
        let ch = b.r(1.2, h * 0.6);
        let cr = b.r(0.25, 0.5);
        let crot = b.r(0.0, TAU);
        b.cones.push(Cone {
            c: [az.cos() * d, -0.3, az.sin() * d],
            h: ch,
            r: cr,
            dist: ch,
            rot: crot,
            kind: Some(KIND::CRYSTAL),
            under: Some(-0.3),
            sides: Some(6),
        });
    }
    for _ in 0..5 {
        let az = b.r(0.0, TAU);
        let d = b.r(1.4, 2.6);
        let y = b.r(1.8, h * 0.85);
        let or = b.r(0.14, 0.26);
        b.blob([az.cos() * d, y, az.sin() * d], or, LEAF::ORB, h);
    }
}

fn grow_cactus(b: &mut TreeBuilder) {
    let h = b.r(3.0, 5.2);
    let r = b.r(0.3, 0.36);
    let trunk = b.walk(
        [0.0, -0.3, 0.0],
        [0.0, 1.0, 0.0],
        h,
        r,
        r * 0.9,
        WalkOpts {
            steps: Some(5),
            gnarl: Some(0.015),
            kind: Some(KIND::CACTUS),
            ..Default::default()
        },
    );
    let top = b.dome(&trunk, r * 0.9, KIND::CACTUS);
    let n = b.r(0.0, 3.6).floor() as usize;
    let az0 = b.r(0.0, TAU);
    for i in 0..n {
        let su = b.r(0.4, 0.65);
        let s = b.at(&trunk, su);
        let az = az0 + i as f32 * 2.4 + b.r(-0.3, 0.3);
        let ra = r * b.r(0.6, 0.72);
        let out = [az.cos(), 0.15, az.sin()];
        let elen = b.r(0.8, 1.2);
        let elbow = b.walk(
            s.p,
            v_norm(out),
            elen,
            ra,
            ra,
            WalkOpts {
                steps: Some(4),
                gnarl: Some(0.0),
                up: Some(0.5),
                kind: Some(KIND::CACTUS),
                d0: Some(s.dist),
            },
        );
        let et = b.tip(&elbow);
        let ulen = b.r(0.7, 1.7);
        let up = b.walk(
            et.p,
            et.d,
            ulen,
            ra,
            ra * 0.92,
            WalkOpts {
                steps: Some(2),
                gnarl: Some(0.015),
                up: Some(0.6),
                kind: Some(KIND::CACTUS),
                d0: Some(et.dist),
            },
        );
        let end = b.dome(&up, ra * 0.92, KIND::CACTUS);
        if b.rng_next() < 0.35 {
            b.blob(
                v_add(end.p, [0.0, 0.05, 0.0]),
                0.18,
                LEAF::BLOSSOM,
                end.dist,
            );
        }
    }
    if b.rng_next() < 0.4 {
        b.blob(
            v_add(top.p, [0.0, 0.06, 0.0]),
            0.22,
            LEAF::BLOSSOM,
            top.dist,
        );
    }
}

fn grow_pomegranate(b: &mut TreeBuilder) {
    let ta = b.r(0.05, 0.25);
    let taz = b.r(0.0, TAU);
    let tlen = b.r(1.8, 2.6);
    let trunk = b.walk(
        [0.0, -0.3, 0.0],
        tilt([0.0, 1.0, 0.0], ta, taz),
        tlen,
        0.26,
        0.15,
        WalkOpts {
            steps: Some(3),
            gnarl: Some(0.25),
            kind: Some(KIND::DEAD),
            ..Default::default()
        },
    );
    let n = 4 + b.r(0.0, 1.99).floor() as usize;
    let az0 = b.r(0.0, TAU);
    for i in 0..n {
        let su = b.r(0.65, 1.0);
        let s = b.at(&trunk, su);
        let la = b.r(0.7, 1.1);
        let laz = az0 + (i as f32 / n as f32) * TAU + b.r(-0.3, 0.3);
        let llen = b.r(1.8, 2.6);
        let limb = b.walk(
            s.p,
            tilt([0.0, 1.0, 0.0], la, laz),
            llen,
            0.11,
            0.04,
            WalkOpts {
                steps: Some(3),
                gnarl: Some(0.35),
                up: Some(0.05),
                d0: Some(s.dist),
                kind: Some(KIND::DEAD),
            },
        );
        let t = b.tip(&limb);
        let tr = b.r(0.7, 0.95);
        b.blob(
            v_add(t.p, [0.0, 0.2, 0.0]),
            tr,
            LEAF::FRUIT + FR::EMBER,
            t.dist,
        );
        let m = b.at(&limb, 0.55);
        let mr = b.r(0.6, 0.8);
        b.blob(
            v_add(m.p, [0.0, 0.4, 0.0]),
            mr,
            LEAF::FRUIT + FR::EMBER,
            m.dist,
        );
    }
}

fn grow_juniper(b: &mut TreeBuilder) {
    let h = b.r(1.4, 2.4);
    b.walk(
        [0.0, -0.2, 0.0],
        [0.0, 1.0, 0.0],
        h * 0.6,
        0.07,
        0.03,
        WalkOpts {
            steps: Some(2),
            gnarl: Some(0.05),
            ..Default::default()
        },
    );
    let n = 4 + b.r(0.0, 1.99).floor() as usize;
    for i in 0..n {
        let u = i as f32 / (n - 1) as f32;
        let az = b.r(0.0, TAU);
        let d = (1.0 - u) * b.r(0.2, 0.45);
        let br = (0.85 - 0.45 * u) * b.r(0.9, 1.1);
        b.blob(
            [az.cos() * d, 0.35 + u * h * 0.85, az.sin() * d],
            br,
            LEAF::FRUIT + FR::JUNIPER,
            0.3 + u,
        );
    }
}

fn grow_sage(b: &mut TreeBuilder) {
    let n = 6 + b.r(0.0, 3.99).floor() as usize;
    for _ in 0..n {
        let az = b.r(0.0, TAU);
        let ox = b.r(-0.15, 0.15);
        let oz = b.r(-0.15, 0.15);
        let a = b.r(0.35, 0.9);
        let len = b.r(0.6, 1.0);
        let tw = b.walk(
            [ox, -0.1, oz],
            tilt([0.0, 1.0, 0.0], a, az),
            len,
            0.035,
            0.015,
            WalkOpts {
                steps: Some(2),
                gnarl: Some(0.3),
                up: Some(0.05),
                kind: Some(KIND::DEAD),
                ..Default::default()
            },
        );
        let t = b.tip(&tw);
        if b.rng_next() < 0.75 {
            let br = b.r(0.26, 0.4);
            b.blob(v_add(t.p, [0.0, 0.08, 0.0]), br, LEAF::BROAD, t.dist);
        }
    }
}

fn grow_barrel(b: &mut TreeBuilder) {
    let n = 1 + b.r(0.0, 2.99).floor() as usize;
    for i in 0..n {
        let az = b.r(0.0, TAU);
        let d = if i != 0 { b.r(0.6, 1.1) } else { 0.0 };
        let r = b.r(0.28, 0.42) * if i != 0 { 0.75 } else { 1.0 };
        let h = r * b.r(1.0, 1.8);
        let body = b.walk(
            [az.cos() * d, -0.15, az.sin() * d],
            [0.0, 1.0, 0.0],
            h,
            r,
            r * 0.95,
            WalkOpts {
                steps: Some(2),
                gnarl: Some(0.01),
                kind: Some(KIND::CACTUS),
                ..Default::default()
            },
        );
        let top = b.dome(&body, r * 0.95, KIND::CACTUS);
        if b.rng_next() < 0.5 {
            b.blob(
                v_add(top.p, [0.0, 0.03, 0.0]),
                r * 0.55,
                LEAF::BLOSSOM,
                top.dist,
            );
        }
    }
}

fn grow_emberbush(b: &mut TreeBuilder) {
    let n = 7 + b.r(0.0, 3.99).floor() as usize;
    for _ in 0..n {
        let ox = b.r(-0.2, 0.2);
        let oz = b.r(-0.2, 0.2);
        let a = b.r(0.2, 0.8);
        let az = b.r(0.0, TAU);
        let len = b.r(0.8, 1.6);
        let tw = b.walk(
            [ox, -0.1, oz],
            tilt([0.0, 1.0, 0.0], a, az),
            len,
            0.05,
            0.015,
            WalkOpts {
                steps: Some(3),
                gnarl: Some(0.35),
                kind: Some(KIND::DEAD),
                ..Default::default()
            },
        );
        let t = b.tip(&tw);
        if b.rng_next() < 0.4 {
            let fr = b.r(0.18, 0.3);
            b.blob(v_add(t.p, [0.0, 0.1, 0.0]), fr, LEAF::FLAME, t.dist);
        } else if b.rng_next() < 0.5 {
            let er = b.r(0.4, 0.55);
            b.blob(t.p, er, LEAF::FRUIT + FR::EMBER, t.dist);
        }
    }
}

fn grow_coral(b: &mut TreeBuilder) {
    let n = 3 + b.r(0.0, 2.99).floor() as usize;
    let az0 = b.r(0.0, TAU);
    for i in 0..n {
        let a = b.r(0.25, 0.6);
        let len = b.r(0.7, 1.2);
        let st = b.walk(
            [0.0, -0.1, 0.0],
            tilt([0.0, 1.0, 0.0], a, az0 + (i as f32 / n as f32) * TAU),
            len,
            0.07,
            0.04,
            WalkOpts {
                steps: Some(3),
                gnarl: Some(0.12),
                up: Some(0.1),
                kind: Some(KIND::ALIEN),
                ..Default::default()
            },
        );
        for _ in 0..2 {
            let su = b.r(0.55, 1.0);
            let s = b.at(&st, su);
            let fa = b.r(0.35, 0.7);
            let faz = b.r(0.0, TAU);
            let flen = b.r(0.4, 0.8);
            let fk = b.walk(
                s.p,
                tilt(s.d, fa, faz),
                flen,
                0.035,
                0.015,
                WalkOpts {
                    steps: Some(2),
                    gnarl: Some(0.15),
                    up: Some(0.15),
                    d0: Some(s.dist),
                    kind: Some(KIND::ALIEN),
                },
            );
            let t = b.tip(&fk);
            let or = b.r(0.09, 0.15);
            b.blob(t.p, or, LEAF::ORB, t.dist);
        }
        let t = b.tip(&st);
        let or = b.r(0.12, 0.18);
        b.blob(t.p, or, LEAF::ORB, t.dist);
    }
}

fn grow_thorn(b: &mut TreeBuilder) {
    let n = 6 + b.r(0.0, 3.99).floor() as usize;
    for _ in 0..n {
        let ox = b.r(-0.2, 0.2);
        let oz = b.r(-0.2, 0.2);
        let a = b.r(0.3, 1.0);
        let az = b.r(0.0, TAU);
        let len = b.r(0.9, 1.6);
        let tw = b.walk(
            [ox, -0.1, oz],
            tilt([0.0, 1.0, 0.0], a, az),
            len,
            0.045,
            0.012,
            WalkOpts {
                steps: Some(3),
                gnarl: Some(0.45),
                kind: Some(KIND::DEAD),
                ..Default::default()
            },
        );
        for _ in 0..2 {
            let su = b.r(0.3, 0.9);
            let s = b.at(&tw, su);
            let sa = b.r(0.7, 1.2);
            let saz = b.r(0.0, TAU);
            let slen = b.r(0.15, 0.3);
            b.walk(
                s.p,
                tilt(s.d, sa, saz),
                slen,
                0.015,
                0.004,
                WalkOpts {
                    steps: Some(1),
                    gnarl: Some(0.1),
                    d0: Some(s.dist),
                    kind: Some(KIND::DEAD),
                    ..Default::default()
                },
            );
        }
        let t = b.tip(&tw);
        if b.rng_next() < 0.6 {
            let vr = b.r(0.35, 0.5);
            b.blob(t.p, vr, LEAF::FRUIT + FR::VIOLET, t.dist);
        }
    }
}

fn grow_boulder(b: &mut TreeBuilder) {
    let r = b.r(1.1, 2.0);
    let ry = r * b.r(0.6, 0.85);
    let rz = r * b.r(0.75, 1.0);
    b.rock([0.0, r * 0.25, 0.0], r, ry, rz, RockProfile::Boulder, 0.0);
    let n = 1 + b.r(0.0, 2.99).floor() as usize;
    for _ in 0..n {
        let az = b.r(0.0, TAU);
        let rr = r * b.r(0.3, 0.55);
        let d = r * b.r(0.9, 1.4);
        b.rock(
            [az.cos() * d, rr * 0.25, az.sin() * d],
            rr,
            rr * 0.7,
            rr * 0.9,
            RockProfile::Boulder,
            0.0,
        );
    }
}

fn grow_cairn(b: &mut TreeBuilder) {
    let n = 4 + b.r(0.0, 2.99).floor() as usize;
    let mut y = -0.05_f32;
    let mut rr = b.r(0.6, 0.85);
    for _ in 0..n {
        let ry = rr * b.r(0.42, 0.55);
        let ox = b.r(-0.07, 0.07);
        let oz = b.r(-0.07, 0.07);
        let rz = rr * b.r(0.8, 1.0);
        b.rock([ox, y + ry * 0.85, oz], rr, ry, rz, RockProfile::Slab, 0.0);
        y += ry * 1.6;
        rr *= b.r(0.76, 0.88);
    }
}

fn grow_slabs(b: &mut TreeBuilder) {
    let n = 2 + b.r(0.0, 2.99).floor() as usize;
    let mut y = -0.1_f32;
    for i in 0..n {
        let rx = b.r(0.9, 1.6) * (1.0 - i as f32 * 0.12);
        let ry = b.r(0.22, 0.34);
        let ox = b.r(-0.3, 0.3);
        let oz = b.r(-0.3, 0.3);
        let rz = rx * b.r(0.55, 0.85);
        b.rock([ox, y + ry * 0.9, oz], rx, ry, rz, RockProfile::Slab, 0.0);
        y += ry * 1.75;
    }
}

fn grow_hoodoo(b: &mut TreeBuilder) {
    let m = 1 + b.r(0.0, 2.99).floor() as usize;
    for k in 0..m {
        let az = b.r(0.0, TAU);
        let d = if k != 0 { b.r(1.6, 3.2) } else { 0.0 };
        let bx = az.cos() * d;
        let bz = az.sin() * d;
        let n = 2 + b.r(0.0, 2.99).floor() as usize - if k != 0 { 1 } else { 0 };
        let mut y = -0.2_f32;
        let mut rr = b.r(0.7, 1.0);
        for _ in 0..n {
            let ry = b.r(0.7, 1.1);
            let ox = b.r(-0.08, 0.08);
            let oz = b.r(-0.08, 0.08);
            let rz = rr * b.r(0.85, 1.0);
            b.rock(
                [bx + ox, y + ry * 0.9, bz + oz],
                rr,
                ry,
                rz,
                RockProfile::Pillar,
                0.0,
            );
            y += ry * 1.7;
            rr *= b.r(0.72, 0.9);
        }
        let cr = b.r(1.0, 1.5);
        let cry = b.r(0.28, 0.4);
        let crz = cr * b.r(0.8, 1.0);
        b.rock([bx, y + 0.22, bz], cr, cry, crz, RockProfile::Slab, 0.0);
    }
}

fn grow_columns(b: &mut TreeBuilder) {
    let n = 5 + b.r(0.0, 4.99).floor() as usize;
    for i in 0..n {
        let az = i as f32 * 2.39996;
        let d = if i != 0 {
            0.95 * (i as f32).sqrt()
        } else {
            0.0
        };
        let h = b.r(0.8, 3.6) * (1.0 - d * 0.12);
        b.rock(
            [az.cos() * d, h * 0.5 - 0.3, az.sin() * d],
            0.5,
            h * 0.5 + 0.3,
            0.5,
            RockProfile::Column,
            0.0,
        );
    }
}

fn grow_menhir(b: &mut TreeBuilder) {
    let n = 4 + b.r(0.0, 2.99).floor() as usize;
    let r = b.r(2.4, 3.4);
    for i in 0..n {
        let az = (i as f32 / n as f32) * TAU + b.r(-0.15, 0.15);
        let h = b.r(1.3, 2.3);
        let rx = b.r(0.38, 0.55);
        let rz = b.r(0.25, 0.35);
        b.rock(
            [az.cos() * r, h * 0.8, az.sin() * r],
            rx,
            h,
            rz,
            RockProfile::Pillar,
            0.0,
        );
    }
    b.rock([0.0, 0.05, 0.0], 1.0, 0.28, 1.0, RockProfile::Slab, 0.0);
}

fn grow_floaters(b: &mut TreeBuilder) {
    let r = b.r(0.9, 1.3);
    b.rock(
        [0.0, r * 0.3, 0.0],
        r,
        r * 0.7,
        r,
        RockProfile::Boulder,
        0.0,
    );
    let mut y = r * 1.1;
    let mut rr = r * 0.8;
    let n = 3 + b.r(0.0, 2.99).floor() as usize;
    for i in 0..n {
        let ry = rr * b.r(0.45, 0.6);
        y += 0.55 + ry;
        let ox = b.r(-0.2, 0.2);
        let oz = b.r(-0.2, 0.2);
        let rz = rr * b.r(0.8, 1.0);
        b.rock(
            [ox, y, oz],
            rr,
            ry,
            rz,
            RockProfile::Slab,
            0.35 + i as f32 * 0.25,
        );
        y += ry;
        rr *= b.r(0.72, 0.9);
    }
}

fn grow_altar(b: &mut TreeBuilder) {
    let legs = 3usize;
    for i in 0..legs {
        let az = (i as f32 / legs as f32) * TAU;
        b.rock(
            [az.cos() * 0.9, 0.25, az.sin() * 0.9],
            0.35,
            0.4,
            0.35,
            RockProfile::Boulder,
            0.0,
        );
    }
    b.rock([0.0, 0.85, 0.0], 1.7, 0.3, 1.5, RockProfile::Slab, 0.0);
    b.rock([0.0, 2.4, 0.0], 0.4, 0.6, 0.4, RockProfile::Pillar, 0.4);
}

fn grow_log(b: &mut TreeBuilder) {
    let l = b.r(2.6, 4.6);
    let r = b.r(0.22, 0.34);
    let az = b.r(0.0, TAU);
    let dy = b.r(-0.04, 0.04);
    let dir = [az.cos(), dy, az.sin()];
    let mut p0 = v_mul(dir, -l * 0.5);
    p0[1] = r * 0.8 - 0.12;
    b.walk(
        v_add(p0, v_mul(dir, 0.06)),
        v_mul(dir, -1.0),
        0.07,
        r * 0.97,
        r * 0.2,
        WalkOpts {
            steps: Some(1),
            gnarl: Some(0.0),
            kind: Some(KIND::LOG),
            ..Default::default()
        },
    );
    let lg = b.walk(
        v_add(p0, v_mul(dir, 0.06)),
        dir,
        l - 0.12,
        r,
        r * 0.88,
        WalkOpts {
            steps: Some(3),
            gnarl: Some(0.02),
            kind: Some(KIND::LOG),
            ..Default::default()
        },
    );
    let t = b.tip(&lg);
    b.walk(
        t.p,
        t.d,
        0.07,
        r * 0.86,
        r * 0.18,
        WalkOpts {
            steps: Some(1),
            gnarl: Some(0.0),
            kind: Some(KIND::LOG),
            d0: Some(t.dist),
            ..Default::default()
        },
    );
    if b.rng_next() < 0.6 {
        let su = b.r(0.3, 0.7);
        let s = b.at(&lg, su);
        let sa = b.r(0.8, 1.2);
        let saz = b.r(0.0, TAU);
        let slen = b.r(0.4, 0.8);
        b.walk(
            s.p,
            tilt(s.d, sa, saz),
            slen,
            r * 0.35,
            r * 0.12,
            WalkOpts {
                steps: Some(1),
                gnarl: Some(0.1),
                kind: Some(KIND::LOG),
                ..Default::default()
            },
        );
    }
    if b.rng_next() < 0.5 {
        let su = b.r(0.2, 0.8);
        let s = b.at(&lg, su);
        let br = b.r(0.25, 0.35);
        b.blob(v_add(s.p, [0.0, r * 0.8, 0.0]), br, LEAF::BROAD, 0.0);
    }
}

fn grow_stump(b: &mut TreeBuilder) {
    let r = b.r(0.32, 0.5);
    let h = b.r(0.35, 0.7);
    let st = b.walk(
        [0.0, -0.2, 0.0],
        [0.0, 1.0, 0.0],
        h + 0.2,
        r * 1.25,
        r,
        WalkOpts {
            steps: Some(2),
            gnarl: Some(0.03),
            kind: Some(KIND::LOG),
            ..Default::default()
        },
    );
    let t = b.tip(&st);
    let rot = b.r(0.0, TAU);
    b.cones.push(Cone {
        c: [t.p[0], t.p[1] - 0.015, t.p[2]],
        h: 0.03,
        r: r * 1.02,
        dist: 0.0,
        rot,
        kind: Some(KIND::LOG),
        under: Some(-0.1),
        sides: Some(7),
    });
    for _ in 0..3 {
        let az = b.r(0.0, TAU);
        let rlen = b.r(0.3, 0.55);
        b.walk(
            [az.cos() * r * 0.8, 0.05, az.sin() * r * 0.8],
            tilt([az.cos(), -0.3, az.sin()], 0.1, 0.0),
            rlen,
            r * 0.35,
            r * 0.08,
            WalkOpts {
                steps: Some(1),
                gnarl: Some(0.1),
                kind: Some(KIND::LOG),
                ..Default::default()
            },
        );
    }
    if b.rng_next() < 0.5 {
        let oz = b.r(-0.3, 0.3);
        let tr = b.r(0.12, 0.18);
        toadstool(b, [r * 1.4, -0.05, oz], tr);
    }
}

fn grow_toadstools(b: &mut TreeBuilder) {
    let ring = b.rng_next() < 0.5;
    let n = if ring {
        7 + b.r(0.0, 5.99).floor() as usize
    } else {
        3 + b.r(0.0, 2.99).floor() as usize
    };
    let r = if ring { b.r(1.2, 2.0) } else { 0.4 };
    for i in 0..n {
        let az = if ring {
            (i as f32 / n as f32) * TAU + b.r(-0.2, 0.2)
        } else {
            b.r(0.0, TAU)
        };
        let d = if ring {
            r * b.r(0.92, 1.08)
        } else {
            b.r(0.0, r)
        };
        let tr = b.r(0.12, 0.22);
        toadstool(b, [az.cos() * d, -0.05, az.sin() * d], tr);
    }
}

fn grow_ribs(b: &mut TreeBuilder) {
    let l = b.r(3.5, 5.5);
    let az = b.r(0.0, TAU);
    let dir = [az.cos(), 0.0, az.sin()];
    let side = [-az.sin(), 0.0, az.cos()];
    let p0 = v_add(v_mul(dir, -l * 0.5), [0.0, 0.05, 0.0]);
    let sp = b.walk(
        p0,
        dir,
        l,
        0.16,
        0.08,
        WalkOpts {
            steps: Some(4),
            gnarl: Some(0.03),
            kind: Some(KIND::BONE),
            ..Default::default()
        },
    );
    let n = 4 + b.r(0.0, 2.99).floor() as usize;
    for i in 0..n {
        let u = 0.25 + 0.6 * i as f32 / (n - 1) as f32;
        let s = b.at(&sp, u);
        let len = b.r(1.6, 2.3) * (1.1 - 0.4 * (u - 0.5).abs());
        for k in [-1.0_f32, 1.0_f32] {
            if b.rng_next() < 0.15 {
                continue;
            }
            b.walk(
                s.p,
                v_norm(v_add(v_mul(side, k), [0.0, 1.2, 0.0])),
                len,
                0.08,
                0.035,
                WalkOpts {
                    steps: Some(4),
                    gnarl: Some(0.02),
                    up: Some(-0.2),
                    kind: Some(KIND::BONE),
                    ..Default::default()
                },
            );
        }
    }
    let t = b.tip(&sp);
    b.rock(
        v_add(t.p, v_add(v_mul(dir, 0.45), [0.0, 0.1, 0.0])),
        0.45,
        0.32,
        0.38,
        RockProfile::Boulder,
        0.0,
    );
}

fn grow_gate(b: &mut TreeBuilder) {
    let w = b.r(1.0, 1.4);
    let h = b.r(1.6, 2.4);
    for k in [-1.0_f32, 1.0_f32] {
        b.rock(
            [k * w, h * 0.5 - 0.2, 0.0],
            0.32,
            h * 0.5 + 0.2,
            0.32,
            RockProfile::Column,
            0.0,
        );
    }
    b.rock(
        [0.0, h + 0.18, 0.0],
        w + 0.55,
        0.22,
        0.42,
        RockProfile::Slab,
        0.0,
    );
    if b.rng_next() < 0.5 {
        let ox = b.r(-0.5, 0.5);
        let oz = b.r(0.8, 1.4);
        b.rock([ox, 0.12, oz], 0.35, 0.3, 0.32, RockProfile::Boulder, 0.0);
    }
}

fn grow_shards(b: &mut TreeBuilder) {
    let n = 3 + b.r(0.0, 3.99).floor() as usize;
    for i in 0..n {
        let az = b.r(0.0, TAU);
        let d = if i != 0 { b.r(0.3, 1.0) } else { 0.0 };
        let h = b.r(0.5, 1.5) * if i != 0 { 0.8 } else { 1.2 };
        let r = b.r(0.12, 0.24);
        let rot = b.r(0.0, TAU);
        b.cones.push(Cone {
            c: [az.cos() * d, -0.2, az.sin() * d],
            h,
            r,
            dist: h,
            rot,
            kind: Some(KIND::CRYSTAL),
            under: Some(-0.2),
            sides: Some(6),
        });
    }
}

pub fn grow(species: SpeciesId, b: &mut TreeBuilder) {
    match species {
        SpeciesId::Oak => grow_oak(b),
        SpeciesId::Birch => grow_birch(b),
        SpeciesId::Blossom => grow_blossom(b),
        SpeciesId::Magnolia => grow_magnolia(b),
        SpeciesId::Apple => grow_apple(b),
        SpeciesId::Jacaranda => umbrella(b, FT::JACARANDA),
        SpeciesId::Flametree => umbrella(b, FT::FLAME),
        SpeciesId::Laburnum => grow_laburnum(b),
        SpeciesId::Wisteria => grow_wisteria(b),
        SpeciesId::Pine => grow_pine(b),
        SpeciesId::Dead => grow_dead(b),
        SpeciesId::Lantern => grow_lantern(b),
        SpeciesId::Shroom => grow_shroom(b),
        SpeciesId::Crystal => grow_crystal(b),
        SpeciesId::Cactus => grow_cactus(b),
        SpeciesId::Orchard => fruit_tree(b, FR::APPLE, FruitShape::Round),
        SpeciesId::Cherry => fruit_tree(b, FR::CHERRY, FruitShape::Round),
        SpeciesId::Plum => fruit_tree(b, FR::PLUM, FruitShape::Round),
        SpeciesId::Pear => fruit_tree(b, FR::PEAR, FruitShape::Tall),
        SpeciesId::Persimmon => fruit_tree(b, FR::PERSIMMON, FruitShape::Wide),
        SpeciesId::Orange => fruit_tree(b, FR::ORANGE, FruitShape::Ball),
        SpeciesId::Goldapple => fruit_tree(b, FR::GOLD, FruitShape::Round),
        SpeciesId::Pomegranate => grow_pomegranate(b),
        SpeciesId::Bush => shrub(b, LEAF::BROAD, 1.0),
        SpeciesId::Berrybush => shrub(b, LEAF::FRUIT + FR::BERRY, 1.0),
        SpeciesId::Flowershrub => {
            const PALS: [u8; 5] = [
                FT::LABURNUM,
                FT::MAGNOLIA,
                FT::WISTERIA,
                FT::JACARANDA,
                FT::APPLE,
            ];
            let idx = (b.r(0.0, 4.99).floor() as usize).min(4);
            shrub(b, LEAF::FLOWER + PALS[idx], 1.0);
        }
        SpeciesId::Holly => shrub(b, LEAF::FRUIT + FR::HOLLY, 1.15),
        SpeciesId::Juniper => grow_juniper(b),
        SpeciesId::Sage => grow_sage(b),
        SpeciesId::Barrel => grow_barrel(b),
        SpeciesId::Emberbush => grow_emberbush(b),
        SpeciesId::Coral => grow_coral(b),
        SpeciesId::Thorn => grow_thorn(b),
        SpeciesId::Boulder => grow_boulder(b),
        SpeciesId::Cairn => grow_cairn(b),
        SpeciesId::Slabs => grow_slabs(b),
        SpeciesId::Hoodoo => grow_hoodoo(b),
        SpeciesId::Columns => grow_columns(b),
        SpeciesId::Menhir => grow_menhir(b),
        SpeciesId::Floaters => grow_floaters(b),
        SpeciesId::Altar => grow_altar(b),
        SpeciesId::Log => grow_log(b),
        SpeciesId::Stump => grow_stump(b),
        SpeciesId::Toadstools => grow_toadstools(b),
        SpeciesId::Ribs => grow_ribs(b),
        SpeciesId::Gate => grow_gate(b),
        SpeciesId::Shards => grow_shards(b),
    }
}

pub fn fluff(b: &mut TreeBuilder) {
    let mut out = Vec::with_capacity(b.blobs.len() * 4);
    let old_blobs = std::mem::take(&mut b.blobs);
    for o in old_blobs {
        if o.hang
            || (o.kind != LEAF::BROAD
                && o.kind != LEAF::BLOSSOM
                && !(o.kind >= LEAF::FLOWER && o.kind < LEAF::HANG)
                && o.kind < LEAF::FRUIT)
            || o.r < 0.4
        {
            out.push(o);
            continue;
        }
        out.push(RawBlob {
            c: o.c,
            r: o.r * 0.86,
            kind: o.kind,
            dist: o.dist,
            seed: o.seed,
            hang: false,
        });
        let n = 3 + if b.rng_next() < 0.5 { 1 } else { 0 };
        let az0 = b.r(0.0, TAU);
        for i in 0..n {
            let az = az0 + (i as f32 / n as f32) * TAU + b.r(-0.5, 0.5);
            let el = b.r(-0.35, 0.75);
            let d = [az.cos() * el.cos(), el.sin(), az.sin() * el.cos()];
            let r = o.r * b.r(0.5, 0.66);
            let seed = b.rng_next();
            out.push(RawBlob {
                c: v_add(o.c, v_mul(d, o.r * 0.72)),
                r,
                kind: o.kind,
                dist: o.dist,
                seed,
                hang: false,
            });
        }
    }
    let cones = b.cones.clone();
    for c in &cones {
        if c.r < 0.8 || (c.kind.is_some() && c.kind != Some(KIND::NEEDLE)) {
            continue;
        }
        let m = 4 + (c.r * 1.6).floor() as usize;
        for j in 0..m {
            let a = c.rot + ((j as f32 + b.r(-0.3, 0.3)) / m as f32) * TAU;
            let rr = c.r * b.r(0.72, 0.88);
            let dy = b.r(0.1, 0.35);
            let r = 0.32 + 0.12 * c.r * b.r(0.8, 1.2);
            let seed = b.rng_next();
            out.push(RawBlob {
                c: [c.c[0] + a.cos() * rr, c.c[1] + dy, c.c[2] - a.sin() * rr],
                r,
                kind: LEAF::NEEDLE,
                dist: c.dist,
                seed,
                hang: false,
            });
        }
    }
    b.blobs = out;
}

#[derive(Clone, Copy, Debug)]
pub struct Blob {
    pub c: [f32; 3],
    pub r: f32,
    pub kind: u8,
    pub seed: f32,
    pub t: f32,
    pub hang: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Crown {
    pub c: [f32; 3],
    pub r: f32,
}

#[derive(Clone, Debug)]
pub struct TreeTemplate {
    pub species: SpeciesId,
    pub mv: Vec<f32>,
    pub mi: Vec<u32>,
    pub lite_mv: Vec<f32>,
    pub lite_mi: Vec<u32>,
    pub blobs: Vec<Blob>,
    pub far_blobs: Vec<Blob>,
    pub lite_far_blobs: Vec<Blob>,
    pub top: f32,
    pub crown: Option<Crown>,
}

pub fn far_blobs(bl: &[Blob], crown: Option<Crown>) -> Vec<Blob> {
    far_blobs_scaled(bl, crown, 0.55, 1.0)
}

fn far_blobs_scaled(
    bl: &[Blob],
    crown: Option<Crown>,
    cell_scale: f32,
    radius_boost: f32,
) -> Vec<Blob> {
    struct FarGroup {
        m: Vec<Blob>,
        w: f32,
        c: [f32; 3],
    }

    let mut out = Vec::new();
    let mut groups: Vec<FarGroup> = Vec::new();
    let mut group_idx: HashMap<(u8, i32, i32, i32), usize> = HashMap::new();
    let cs = match crown {
        Some(cr) => (cr.r * cell_scale).max(1.0),
        None => 1.1 * (cell_scale / 0.55),
    };
    let mut nh = 0usize;
    let mut nf = 0usize;

    for &o in bl {
        if o.hang {
            if nh.is_multiple_of(3) {
                let mut copy = o;
                copy.r = o.r * 1.35;
                out.push(copy);
            }
            nh += 1;
            continue;
        }
        if o.kind == LEAF::FLAME {
            if nf.is_multiple_of(2) {
                out.push(o);
            }
            nf += 1;
            continue;
        }
        if !is_crown(o.kind) {
            out.push(o);
            continue;
        }
        let key = (
            o.kind,
            (o.c[0] / cs).floor() as i32,
            (o.c[1] / cs).floor() as i32,
            (o.c[2] / cs).floor() as i32,
        );
        let idx = *group_idx.entry(key).or_insert_with(|| {
            let i = groups.len();
            groups.push(FarGroup {
                m: Vec::new(),
                w: 0.0,
                c: [0.0, 0.0, 0.0],
            });
            i
        });
        let g = &mut groups[idx];
        let w = o.r * o.r;
        g.m.push(o);
        g.w += w;
        g.c[0] += o.c[0] * w;
        g.c[1] += o.c[1] * w;
        g.c[2] += o.c[2] * w;
    }

    for g in &groups {
        let c = [g.c[0] / g.w, g.c[1] / g.w, g.c[2] / g.w];
        let mut reach = 0.0_f32;
        let mut big = g.m[0];
        for &o in &g.m {
            let dx = o.c[0] - c[0];
            let dy = o.c[1] - c[1];
            let dz = o.c[2] - c[2];
            reach = reach.max((dx * dx + dy * dy + dz * dz).sqrt() + o.r);
            if o.r > big.r {
                big = o;
            }
        }
        let r = if g.m.len() == 1 {
            big.r * radius_boost
        } else {
            big.r.max((reach * 0.82).min(g.w.sqrt() * 1.05)) * radius_boost
        };
        out.push(Blob {
            c,
            r,
            kind: big.kind,
            seed: big.seed,
            t: big.t,
            hang: false,
        });
    }

    out
}

fn build_mesh_geometry(b: &TreeBuilder, max_d: f32, lite: bool) -> (Vec<f32>, Vec<u32>) {
    let mut mv: Vec<f32> = Vec::new();
    let mut mi: Vec<u32> = Vec::new();

    for s in &b.segs {
        if lite && s.r0 < 0.08 && s.r1 < 0.06 {
            continue;
        }
        let rib = s.kind == KIND::CACTUS;
        let sides: usize = if lite {
            if rib { 6 } else { 3 }
        } else if rib {
            14
        } else {
            5
        };
        let diff = v_sub(s.b, s.a);
        let d = v_norm(diff);
        let len = v_len(diff);
        let back = (s.r0 * 0.6).min(len * 0.25);
        let a = v_sub(s.a, v_mul(d, back));
        let ref_v = if d[1].abs() < 0.9 {
            [0.0, 1.0, 0.0]
        } else {
            [1.0, 0.0, 0.0]
        };
        let u = v_norm(v_cross(ref_v, d));
        let v = v_cross(d, u);
        let base = (mv.len() / 11) as u32;
        let slope = (s.r0 - s.r1) / len.max(1e-3);
        for ring in 0..2 {
            let c = if ring != 0 { s.b } else { a };
            let r = if ring != 0 { s.r1 } else { s.r0 };
            let t = (if ring != 0 { s.d1 } else { s.d0 }) / max_d;
            for k in 0..sides {
                let an = (k as f32 / sides as f32) * TAU;
                let rad = v_add(v_mul(u, an.cos()), v_mul(v, an.sin()));
                let n = v_norm(v_add(rad, v_mul(d, slope)));
                let rr = r * if rib && (k & 1) != 0 { 0.86 } else { 1.0 };
                mv.extend_from_slice(&[
                    c[0],
                    c[1],
                    c[2],
                    rad[0] * rr,
                    rad[1] * rr,
                    rad[2] * rr,
                    n[0],
                    n[1],
                    n[2],
                    s.kind as f32,
                    t,
                ]);
            }
        }
        let su = sides as u32;
        for k in 0..sides {
            let ku = k as u32;
            let k1 = ((k + 1) % sides) as u32;
            let a0 = base + ku;
            let a1 = base + k1;
            let b0 = base + su + ku;
            let b1 = base + su + k1;
            mi.extend_from_slice(&[a0, a1, b1, a0, b1, b0]);
        }
    }

    let flat = |mv: &mut Vec<f32>,
                mi: &mut Vec<u32>,
                p0: [f32; 3],
                mut p1: [f32; 3],
                mut p2: [f32; 3],
                kind: u8,
                t: f32,
                ctr: Option<[f32; 3]>| {
        let mut n = v_norm(v_cross(v_sub(p1, p0), v_sub(p2, p0)));
        if let Some(ctr) = ctr {
            let m = v_mul(v_add(v_add(p0, p1), p2), 1.0 / 3.0);
            if v_dot(n, v_sub(m, ctr)) < 0.0 {
                std::mem::swap(&mut p1, &mut p2);
                n = v_mul(n, -1.0);
            }
        }
        let base = (mv.len() / 11) as u32;
        for p in [p0, p1, p2] {
            mv.extend_from_slice(&[
                p[0],
                p[1],
                p[2],
                0.0,
                0.0,
                0.0,
                n[0],
                n[1],
                n[2],
                kind as f32,
                t,
            ]);
        }
        mi.extend_from_slice(&[base, base + 1, base + 2]);
    };

    for c in &b.cones {
        let base_sides = c.sides.unwrap_or(7);
        let c_sides = if lite { base_sides.min(4) } else { base_sides };
        let kind = c.kind.unwrap_or(KIND::NEEDLE);
        let apex = [c.c[0], c.c[1] + c.h, c.c[2]];
        let under = [c.c[0], c.c[1] + c.under.unwrap_or(0.35), c.c[2]];
        let t = if kind == KIND::CRYSTAL {
            0.0
        } else {
            c.dist / max_d
        };
        let wob = if kind == KIND::CRYSTAL { 0.02 } else { 0.16 };
        let wy = if kind == KIND::CRYSTAL { 0.0 } else { 0.12 };
        let mut ring = Vec::with_capacity(c_sides);
        for k in 0..c_sides {
            let an = c.rot + (k as f32 / c_sides as f32) * TAU;
            let rad = [an.cos(), 0.0, -an.sin()];
            let rr = c.r * (1.0 - wob * 0.5 + wob * (an * 3.0 + c.rot).sin());
            ring.push([
                c.c[0] + rad[0] * rr,
                c.c[1] - wy * (an * 2.0).cos(),
                c.c[2] + rad[2] * rr,
            ]);
        }
        for k in 0..c_sides {
            let k1 = (k + 1) % c_sides;
            flat(&mut mv, &mut mi, ring[k], ring[k1], apex, kind, t, None);
            flat(&mut mv, &mut mi, ring[k], under, ring[k1], kind, t, None);
        }
    }

    for r in &b.rocks {
        let pr = profile_def(r.prof);
        let s_sides = if lite { pr.sides.min(4) } else { pr.sides };
        let mut rng = mulberry((r.seed as f64 * 4_294_967_295.0).floor() as u32);
        let cy = r.yaw.cos();
        let sy = r.yaw.sin();
        let place = |x: f32, y: f32, z: f32| -> [f32; 3] {
            let x = x * r.rx;
            let y = y * r.ry;
            let z = z * r.rz;
            [
                r.c[0] + cy * x + sy * z,
                r.c[1] + y,
                r.c[2] - sy * x + cy * z,
            ]
        };
        let mut rings: Vec<Vec<[f32; 3]>> = Vec::with_capacity(pr.pts.len());
        for &[rad, y] in &pr.pts {
            if rad == 0.0 {
                rings.push(vec![place(0.0, y, 0.0)]);
            } else {
                let mut out = Vec::with_capacity(s_sides);
                for i in 0..s_sides {
                    let a = (i as f32 / s_sides as f32) * TAU;
                    let j = 1.0 + (rng.next_f32() - 0.5) * 2.0 * pr.jit;
                    let dy = (rng.next_f32() - 0.5)
                        * pr.jit
                        * 0.6
                        * if y.abs() < 0.99 { 1.0 } else { 0.0 };
                    out.push(place(a.cos() * rad * j, y + dy, -a.sin() * rad * j));
                }
                rings.push(out);
            }
        }
        for k in 0..(rings.len() - 1) {
            let a_ring = &rings[k];
            let b_ring = &rings[k + 1];
            for i in 0..s_sides {
                let i1 = (i + 1) % s_sides;
                if a_ring.len() == 1 {
                    flat(
                        &mut mv,
                        &mut mi,
                        a_ring[0],
                        b_ring[i],
                        b_ring[i1],
                        KIND::ROCK,
                        r.bob,
                        Some(r.c),
                    );
                } else if b_ring.len() == 1 {
                    flat(
                        &mut mv,
                        &mut mi,
                        a_ring[i],
                        b_ring[0],
                        a_ring[i1],
                        KIND::ROCK,
                        r.bob,
                        Some(r.c),
                    );
                } else {
                    flat(
                        &mut mv,
                        &mut mi,
                        a_ring[i],
                        b_ring[i],
                        b_ring[i1],
                        KIND::ROCK,
                        r.bob,
                        Some(r.c),
                    );
                    flat(
                        &mut mv,
                        &mut mi,
                        a_ring[i],
                        b_ring[i1],
                        a_ring[i1],
                        KIND::ROCK,
                        r.bob,
                        Some(r.c),
                    );
                }
            }
        }
    }

    (mv, mi)
}

pub fn build_template(species: SpeciesId, seed: u32) -> TreeTemplate {
    let mut b = TreeBuilder::new(mulberry(seed));
    grow(species, &mut b);
    fluff(&mut b);

    let mut max_d = 0.01_f32;
    for s in &b.segs {
        max_d = max_d.max(s.d1);
    }
    for c in &b.cones {
        max_d = max_d.max(c.dist);
    }

    let (mv, mi) = build_mesh_geometry(&b, max_d, false);
    let (lite_mv, lite_mi) = build_mesh_geometry(&b, max_d, true);

    let bl: Vec<Blob> = b
        .blobs
        .iter()
        .map(|o| Blob {
            c: o.c,
            r: o.r,
            kind: o.kind,
            seed: o.seed,
            t: o.dist / max_d,
            hang: o.hang,
        })
        .collect();

    let mut top = 0.0_f32;
    for s in &b.segs {
        top = top.max(s.b[1]);
    }
    for o in &bl {
        top = top.max(o.c[1] + o.r);
    }
    for c in &b.cones {
        top = top.max(c.c[1] + c.h);
    }
    for r in &b.rocks {
        top = top.max(r.c[1] + r.ry * 1.1 + r.bob * 0.4);
    }

    let mut cw = 0.0_f32;
    let mut cc = [0.0_f32; 3];
    for o in &bl {
        if o.hang || !is_crown(o.kind) {
            continue;
        }
        let w = o.r * o.r;
        cw += w;
        cc[0] += o.c[0] * w;
        cc[1] += o.c[1] * w;
        cc[2] += o.c[2] * w;
    }
    let mut crown = None;
    if cw > 0.0 {
        cc[0] /= cw;
        cc[1] /= cw;
        cc[2] /= cw;
        let mut r_max = 0.0_f32;
        for o in &bl {
            if o.hang || !is_crown(o.kind) {
                continue;
            }
            let dx = o.c[0] - cc[0];
            let dy = o.c[1] - cc[1];
            let dz = o.c[2] - cc[2];
            r_max = r_max.max((dx * dx + dy * dy + dz * dz).sqrt() + o.r);
        }
        if r_max > 1.2 {
            crown = Some(Crown { c: cc, r: r_max });
        }
    }

    let far = far_blobs(&bl, crown);
    let lite_far = far_blobs_scaled(&bl, crown, 1.55, 1.25);
    TreeTemplate {
        species,
        mv,
        mi,
        lite_mv,
        lite_mi,
        blobs: bl,
        far_blobs: far,
        lite_far_blobs: lite_far,
        top,
        crown,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TreeInstance {
    pub x: f32,
    pub z: f32,
    pub y: f32,
    pub sp: SpeciesId,
    pub vr: usize,
    pub rot: f32,
    pub s: f32,
    pub ph: f32,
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

pub struct Forest {
    pub seed: u32,
    pub tpl: Box<[[TreeTemplate; VARIANTS]; NUM_SPECIES]>,
}

impl Forest {
    pub fn new(seed: u32) -> Self {
        let mut all: Vec<[TreeTemplate; VARIANTS]> = Vec::with_capacity(NUM_SPECIES);
        for (sp_idx, &sp) in SpeciesId::ALL.iter().enumerate() {
            let variants: [TreeTemplate; VARIANTS] = std::array::from_fn(|v| {
                let tpl_seed = seed
                    .wrapping_mul(31)
                    .wrapping_add((sp_idx as u32).wrapping_mul(1013))
                    .wrapping_add((v as u32).wrapping_mul(7919));
                build_template(sp, tpl_seed)
            });
            all.push(variants);
        }
        let tpl: Box<[[TreeTemplate; VARIANTS]; NUM_SPECIES]> = all
            .into_boxed_slice()
            .try_into()
            .expect("NUM_SPECIES template table");
        Self { seed, tpl }
    }

    #[inline]
    pub fn template(&self, sp: SpeciesId, vr: usize) -> &TreeTemplate {
        &self.tpl[sp.index()][vr]
    }

    #[inline]
    pub fn cell_rng(&self, cx: i32, cz: i32) -> Mulberry {
        let h =
            self.seed ^ (cx.wrapping_mul(73_856_093) as u32) ^ (cz.wrapping_mul(19_349_663) as u32);
        mulberry(h)
    }

    pub fn trees_in(
        &self,
        kx: i32,
        kz: i32,
        terrain: &Terrain,
        zones: &Zones,
        now_ms: f64,
    ) -> Vec<TreeInstance> {
        let mut out = Vec::new();
        let n = (CHUNK / CELL) as i32;
        for j in 0..n {
            for i in 0..n {
                let cx = kx * n + i;
                let cz = kz * n + j;
                let mut r = self.cell_rng(cx, cz);
                let x0 = cx as f32 * CELL;
                let z0 = cz as f32 * CELL;
                let g = terrain.grove(x0 + 4.0, z0 + 4.0);
                let tk = zones.zone_at(z0 + 4.0, None).v.tree_k;
                let p = ((0.05 + 0.75 * smooth(0.47, 0.7, g)) * tk).min(0.95);
                let c1 = if r.next_f32() < p { 1 } else { 0 };
                let c2 = if g > (if tk > 1.3 { 0.56 } else { 0.66 })
                    && r.next_f32() < 0.55 * tk.min(1.5)
                {
                    1
                } else {
                    0
                };
                let count = c1 + c2;
                let mut here: Vec<TreeInstance> = Vec::new();

                let pick = |tab: &[(SpeciesId, f32)], r: &mut Mulberry| -> SpeciesId {
                    let mut tot = 0.0_f32;
                    for &(_, w) in tab {
                        tot += w;
                    }
                    let mut v = r.next_f32() * tot;
                    let mut sp = tab[0].0;
                    for &(cand, w) in tab {
                        v -= w;
                        if v <= 0.0 {
                            sp = cand;
                            break;
                        }
                    }
                    sp
                };

                let mut place = |shrub_only: bool, r: &mut Mulberry| {
                    let x = x0 + 0.5 + r.next_f32() * (CELL - 1.0);
                    let z = z0 + 0.5 + r.next_f32() * (CELL - 1.0);
                    if (x - path_x(wmod(z))).abs() < 4.5 {
                        return;
                    }
                    if terrain.height(x, z) < POOL_H + 0.4 {
                        return;
                    }
                    if terrain.water_rn(x, z) < 1.4 {
                        return;
                    }
                    if here.iter().any(|o| (o.x - x).hypot(o.z - z) < 3.5) {
                        return;
                    }
                    let w = zones.weights_at(z, true, now_ms);
                    let mut u = r.next_f32();
                    let mut th = 0usize;
                    for (k, &wk) in w.iter().enumerate() {
                        u -= wk;
                        if u <= 0.0 {
                            th = k;
                            break;
                        }
                        th = k;
                    }
                    let zn = &zones.zone_at(z, Some(th)).v;
                    let is_shrub = shrub_only || r.next_f32() < SHRUB_SHARE;
                    let tab = if is_shrub {
                        compute_zone_shrubs(zn, th)
                    } else {
                        compute_zone_species(zn, th)
                    };
                    let sp = pick(&tab, r);
                    let vr = ((r.next_f32() * VARIANTS as f32).floor() as usize).min(VARIANTS - 1);
                    let rot = r.next_f32() * TAU;
                    let s = 0.8 + r.next_f32() * 0.45;
                    let ph = r.next_f32() * 100.0;
                    let o = TreeInstance {
                        x,
                        z,
                        y: terrain.height(x, z) - 0.05,
                        sp,
                        vr,
                        rot,
                        s,
                        ph,
                    };
                    here.push(o);
                    out.push(o);
                };

                for _ in 0..count {
                    place(false, &mut r);
                }
                if r.next_f32() < SHRUB_LONE * (1.0 - smooth(0.47, 0.7, g)) * tk.sqrt() {
                    place(true, &mut r);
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
        now_ms: f64,
    ) -> Vec<TreeInstance> {
        let mut out = Vec::new();
        for j in 0..2 {
            for i in 0..2 {
                let cx = kx * 2 + i;
                let cz = kz * 2 + j;
                let mut r = self.cell_rng(cx * 7 + 3, cz * 13 + 11);
                let x = cx as f32 * 16.0 + 2.0 + r.next_f32() * 12.0;
                let z = cz as f32 * 16.0 + 2.0 + r.next_f32() * 12.0;
                let w = zones.weights_at(z, true, now_ms);
                let mut u = r.next_f32();
                let mut th = 0usize;
                for (k, &wk) in w.iter().enumerate() {
                    u -= wk;
                    if u <= 0.0 {
                        th = k;
                        break;
                    }
                    th = k;
                }
                let rv = &zones.zone_at(z, Some(th)).v;
                if r.next_f32() > ROCK_DENSITY[th] * rv.rock_k {
                    continue;
                }
                if (x - path_x(wmod(z))).abs() < 5.5 {
                    continue;
                }
                let y = terrain.height(x, z);
                if y < POOL_H + 0.6 {
                    continue;
                }
                if terrain.water_rn(x, z) < 1.1 {
                    continue;
                }
                let tab = THEME_ROCKS[th];
                let mut tot = 0.0_f32;
                for &(_, wt) in tab {
                    tot += wt;
                }
                let mut v = r.next_f32() * tot;
                let mut sp = tab[0].0;
                for &(cand, wt) in tab {
                    v -= wt;
                    if v <= 0.0 {
                        sp = cand;
                        break;
                    }
                }
                let vr = ((r.next_f32() * VARIANTS as f32).floor() as usize).min(VARIANTS - 1);
                let rot = r.next_f32() * TAU;
                let s = 0.75 + r.next_f32() * 0.6;
                let ph = r.next_f32() * 100.0;
                out.push(TreeInstance {
                    x,
                    z,
                    y: y - 0.12,
                    sp,
                    vr,
                    rot,
                    s,
                    ph,
                });
            }
        }
        out
    }

    pub fn build(
        &self,
        kx: i32,
        kz: i32,
        terrain: &Terrain,
        zones: &Zones,
        now_ms: f64,
    ) -> ChunkMesh {
        self.build_with_lod(kx, kz, terrain, zones, now_ms, false)
    }

    pub fn build_with_lod(
        &self,
        kx: i32,
        kz: i32,
        terrain: &Terrain,
        zones: &Zones,
        now_ms: f64,
        lite: bool,
    ) -> ChunkMesh {
        let mut trees = self.trees_in(kx, kz, terrain, zones, now_ms);
        trees.extend(self.rocks_in(kx, kz, terrain, zones, now_ms));
        let ox = kx as f32 * CHUNK;
        let oz = kz as f32 * CHUNK;

        let mut nv = 0usize;
        let mut ni = 0usize;
        let mut nb = 0usize;
        let mut nfb = 0usize;
        let mut top = 0.0_f32;
        for t in &trees {
            let tp = self.template(t.sp, t.vr);
            if lite {
                nv += tp.lite_mv.len() / 11;
                ni += tp.lite_mi.len();
                nfb += tp.lite_far_blobs.len();
            } else {
                nv += tp.mv.len() / 11;
                ni += tp.mi.len();
                nb += tp.blobs.len();
                nfb += tp.far_blobs.len();
            }
            top = top.max(t.y + tp.top * t.s);
        }

        let mut mv = Vec::with_capacity(nv * MESH_STRIDE);
        let mut mi = Vec::with_capacity(ni);
        let mut bv = Vec::with_capacity(nb * 4 * BLOB_STRIDE);
        let mut bi = Vec::with_capacity(nb * 6);
        let mut fv = Vec::with_capacity(nfb * 4 * BLOB_STRIDE);
        let mut fi = Vec::with_capacity(nfb * 6);

        let mut vbase = 0u32;
        let mut near_base = 0u32;
        let mut far_base = 0u32;
        let mut ymin = 1e9_f32;

        for t in &trees {
            let tp = self.template(t.sp, t.vr);
            let c = t.rot.cos();
            let s = t.rot.sin();
            let k = t.s;
            let lx = t.x - ox;
            let lz = t.z - oz;
            ymin = ymin.min(t.y);

            let (src, src_idx) = if lite {
                (&tp.lite_mv, &tp.lite_mi)
            } else {
                (&tp.mv, &tp.mi)
            };
            let mut q = 0usize;
            while q < src.len() {
                let px = src[q] * k;
                let py = src[q + 1] * k;
                let pz = src[q + 2] * k;
                let fx = src[q + 3] * k;
                let fy = src[q + 4] * k;
                let fz = src[q + 5] * k;
                let nx = src[q + 6];
                let ny = src[q + 7];
                let nz = src[q + 8];
                mv.extend_from_slice(&[
                    lx + c * px + s * pz,
                    t.y + py,
                    lz - s * px + c * pz,
                    c * fx + s * fz,
                    fy,
                    -s * fx + c * fz,
                    c * nx + s * nz,
                    ny,
                    -s * nx + c * nz,
                    src[q + 9],
                    src[q + 10],
                    lx,
                    t.y,
                    lz,
                    t.ph,
                ]);
                q += 11;
            }
            for &idx in src_idx {
                mi.push(idx + vbase);
            }
            vbase += (src.len() / 11) as u32;

            let (gx, gy, gz, g_r) = match tp.crown {
                Some(cr) => {
                    let px = cr.c[0] * k;
                    let py = cr.c[1] * k;
                    let pz = cr.c[2] * k;
                    (
                        lx + c * px + s * pz,
                        t.y + py,
                        lz - s * px + c * pz,
                        cr.r * k,
                    )
                }
                None => (0.0, 0.0, 0.0, 0.0),
            };

            let pack = |list: &[Blob], v: &mut Vec<f32>, idx_buf: &mut Vec<u32>, base: &mut u32| {
                for o in list {
                    let in_crown = !o.hang && is_crown(o.kind);
                    let px = o.c[0] * k;
                    let py = o.c[1] * k;
                    let pz = o.c[2] * k;
                    let cx = lx + c * px + s * pz;
                    let cy = t.y + py;
                    let cz = lz - s * px + c * pz;
                    let seed_mod = (o.seed + t.ph * 0.37) % 1.0;
                    let crown_r = if in_crown { g_r } else { 0.0 };
                    for corner in &CORNERS {
                        v.extend_from_slice(&[
                            cx,
                            cy,
                            cz,
                            corner[0],
                            corner[1],
                            o.r * k,
                            o.kind as f32,
                            seed_mod,
                            t.y,
                            lx,
                            t.y,
                            lz,
                            t.ph,
                            gx,
                            gy,
                            gz,
                            crown_r,
                        ]);
                    }
                    let b = *base;
                    idx_buf.extend_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
                    *base += 4;
                }
            };

            if lite {
                pack(&tp.lite_far_blobs, &mut fv, &mut fi, &mut far_base);
            } else {
                pack(&tp.blobs, &mut bv, &mut bi, &mut near_base);
                pack(&tp.far_blobs, &mut fv, &mut fi, &mut far_base);
            }
        }

        let tree_count = trees.len();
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
            trees: tree_count,
            ymin: if tree_count > 0 { ymin } else { 0.0 },
            top,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mesh_kinds(tp: &TreeTemplate) -> Vec<u8> {
        let mut kinds = Vec::new();
        let mut i = 0;
        while i < tp.mv.len() {
            let k = tp.mv[i + 9].round() as u8;
            if !kinds.contains(&k) {
                kinds.push(k);
            }
            i += 11;
        }
        kinds
    }

    #[test]
    fn all_47_species_build_non_empty_geometry() {
        assert_eq!(SpeciesId::ALL.len(), 47);
        for (idx, &sp) in SpeciesId::ALL.iter().enumerate() {
            let tp = build_template(sp, 12345u32.wrapping_add((idx as u32) * 1013));
            assert!(
                !tp.mv.is_empty() || !tp.blobs.is_empty(),
                "species {:?} produced empty geometry",
                sp
            );
            assert_eq!(tp.mv.len() % 11, 0, "species {:?} mv stride mismatch", sp);
            let nverts = (tp.mv.len() / 11) as u32;
            for &ix in &tp.mi {
                assert!(ix < nverts, "species {:?} index out of bounds", sp);
            }

            let kinds = mesh_kinds(&tp);
            match sp {
                SpeciesId::Log | SpeciesId::Stump => {
                    assert!(
                        kinds.contains(&KIND::LOG),
                        "species {:?} should use KIND::LOG, got {:?}",
                        sp,
                        kinds
                    );
                }
                SpeciesId::Ribs => {
                    assert!(
                        kinds.contains(&KIND::BONE),
                        "ribs should use KIND::BONE, got {:?}",
                        kinds
                    );
                }
                SpeciesId::Toadstools => {
                    assert!(
                        kinds.contains(&KIND::TOAD) && kinds.contains(&KIND::PALE),
                        "toadstools should use KIND::TOAD and KIND::PALE, got {:?}",
                        kinds
                    );
                }
                SpeciesId::Boulder
                | SpeciesId::Cairn
                | SpeciesId::Slabs
                | SpeciesId::Hoodoo
                | SpeciesId::Columns
                | SpeciesId::Menhir
                | SpeciesId::Floaters
                | SpeciesId::Altar
                | SpeciesId::Gate => {
                    assert!(
                        kinds.contains(&KIND::ROCK),
                        "species {:?} should use KIND::ROCK, got {:?}",
                        sp,
                        kinds
                    );
                }
                SpeciesId::Shards | SpeciesId::Crystal => {
                    assert!(
                        kinds.contains(&KIND::CRYSTAL),
                        "species {:?} should use KIND::CRYSTAL, got {:?}",
                        sp,
                        kinds
                    );
                }
                _ => {}
            }
        }
    }

    #[test]
    fn forest_build_chunk_produces_trees_shrubs_and_rocks() {
        let seed = 2025_0614;
        let terrain = Terrain::new(seed);
        let zones = Zones::new(seed, 0.0);
        let forest = Forest::new(seed);

        let mut total_trees = 0usize;
        let mut total_rocks = 0usize;
        for kz in 0..4 {
            for kx in -2..=2 {
                let ts = forest.trees_in(kx, kz, &terrain, &zones, 0.0);
                let rs = forest.rocks_in(kx, kz, &terrain, &zones, 0.0);
                total_trees += ts.len();
                total_rocks += rs.len();

                let chunk = forest.build(kx, kz, &terrain, &zones, 0.0);
                assert_eq!(chunk.trees, ts.len() + rs.len());
                assert_eq!(chunk.mv.len() % MESH_STRIDE, 0);
                assert_eq!(chunk.bv.len() % BLOB_STRIDE, 0);
                assert_eq!(chunk.fv.len() % BLOB_STRIDE, 0);

                let mv_count = (chunk.mv.len() / MESH_STRIDE) as u32;
                for &ix in &chunk.mi {
                    assert!(ix < mv_count, "mi out of bounds");
                }
                let bv_count = (chunk.bv.len() / BLOB_STRIDE) as u32;
                for &ix in &chunk.bi {
                    assert!(ix < bv_count, "bi out of bounds");
                }
                let fv_count = (chunk.fv.len() / BLOB_STRIDE) as u32;
                for &ix in &chunk.fi {
                    assert!(ix < fv_count, "fi out of bounds");
                }
            }
        }
        assert!(
            total_trees > 0,
            "expected trees/shrubs across sample chunks"
        );
        assert!(total_rocks > 0, "expected rocks/props across sample chunks");
    }
}
