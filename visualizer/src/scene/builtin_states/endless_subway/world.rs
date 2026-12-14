//! Procedural infinite subway world generator, path topology, static cell data
//! packing, and 1:1 geometry builder ported verbatim from `world.js` in
//! `subway-loop-v12.html`.

use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, TAU};

use super::math::{CS, Mulberry32, NSLOT, SLOT_V, Vertex, WIN, hash32, mat, pal};

pub const DIRS: [[i32; 2]; 4] = [[1, 0], [0, 1], [-1, 0], [0, -1]];
pub const BANDS: [u8; 5] = [pal::TEAL, pal::ORANGE, pal::GREEN, pal::PURPLE, pal::NAVY];
pub const HUES: [[f32; 3]; 3] = [[1.0, 0.13, 0.1], [0.32, 1.0, 0.3], [0.62, 0.22, 1.0]];
pub const SKIN_STEP: f32 = 0.2;

const PROP_V: usize = 256;
const PROP_TYPES: usize = 6;
const PROP_H: [f32; 6] = [0.88, 0.88, 0.88, 0.66, 0.43, 0.9];
const PROP_DRAFT: [f32; 6] = [0.42, 0.42, 0.42, 0.12, 0.2, 0.3];

#[allow(dead_code)]
#[inline]
pub const fn opp(d: usize) -> usize {
    (d + 2) & 3
}

/// Texture atlas lookup trait decoupled from the pixel-drawing implementation.
pub trait AtlasRects {
    fn rect(&self, name: &str) -> Option<[u32; 4]>;
    fn size(&self) -> (u32, u32);
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PathPose {
    pub x: f32,
    pub z: f32,
    pub hx: f32,
    pub hz: f32,
}

#[derive(Clone, Copy, Debug)]
pub enum PathSeg {
    Line {
        s0: f32,
        len: f32,
        px: f32,
        pz: f32,
        dx: f32,
        dz: f32,
    },
    Arc {
        s0: f32,
        len: f32,
        ox: f32,
        oz: f32,
        r: f32,
        a0: f32,
        sw: f32,
    },
}

impl PathSeg {
    #[inline]
    pub fn s0(&self) -> f32 {
        match *self {
            PathSeg::Line { s0, .. } | PathSeg::Arc { s0, .. } => s0,
        }
    }

    #[inline]
    pub fn s1(&self) -> f32 {
        match *self {
            PathSeg::Line { s0, len, .. } | PathSeg::Arc { s0, len, .. } => s0 + len,
        }
    }

    #[inline]
    pub fn eval(&self, s: f32) -> PathPose {
        match *self {
            PathSeg::Line {
                s0, px, pz, dx, dz, ..
            } => {
                let u = s - s0;
                PathPose {
                    x: px + dx * u,
                    z: pz + dz * u,
                    hx: dx,
                    hz: dz,
                }
            }
            PathSeg::Arc {
                s0,
                ox,
                oz,
                r,
                a0,
                sw,
                ..
            } => {
                let u = s - s0;
                let ang = a0 + sw * u / r;
                PathPose {
                    x: ox + ang.cos() * r,
                    z: oz + ang.sin() * r,
                    hx: -ang.sin() * sw,
                    hz: ang.cos() * sw,
                }
            }
        }
    }

    fn shift(&mut self, dx: f32, dz: f32) {
        match self {
            PathSeg::Line { px, pz, .. } => {
                *px -= dx;
                *pz -= dz;
            }
            PathSeg::Arc { ox, oz, .. } => {
                *ox -= dx;
                *oz -= dz;
            }
        }
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub struct PosterSlot {
    pub cell_id: u32,
    pub k: usize,
    pub kind: u8,
    pub pd: f32,
    pub x: f32,
    pub z: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellKind {
    Corr,
    Hall,
    Plat,
    Pit,
    Gate,
    Stairs,
    Toilet,
    Shop,
    Dead,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StubKind {
    Stairs,
    Toilet,
    Dead,
    Shop,
    Pass,
    Branch,
}

#[derive(Clone, Copy, Debug)]
pub struct StubMeta {
    pub kind: StubKind,
    pub depth: usize,
    pub sd: usize,
    pub last: bool,
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub struct HallMeta {
    pub a: i32,
    pub b: i32,
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub struct PlatMeta {
    pub a: i32,
    pub b: i32,
    pub toward: usize,
    pub mouth: i8,
    pub train: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct FloatProp {
    pub prop_type: usize,
    pub x: f32,
    pub z: f32,
    pub base_y: f32,
    pub yaw: f32,
    pub h: f32,
    pub draft: f32,
}

#[derive(Clone, Debug)]
pub struct Cell {
    pub id: u32,
    pub seed: u32,
    pub i: i32,
    pub j: i32,
    pub kind: CellKind,
    pub ex: u8,
    pub ez: u8,
    pub dx: Option<[f32; 2]>,
    pub dz: Option<[f32; 2]>,
    pub ceil: f32,
    pub floor_y: f32,
    pub top_y: f32,
    pub axis: u8,
    pub pd: f32,
    pub light: bool,
    pub lb: f32,
    pub lcol: [f32; 3],
    pub dead_light: bool,
    pub faulty_light: bool,
    pub base: (bool, bool, f32, [f32; 3]),
    pub occ: Option<[f32; 5]>,
    pub has_sec: bool,
    pub sec: [f32; 4],
    pub built: bool,
    pub dirty: bool,
    pub written: bool,
    pub slot: Option<usize>,
    pub poster_slots: Vec<usize>,
    pub band: u8,
    pub station: u32,
    pub tin: i8,
    pub tout: i8,
    pub skin: u8,
    pub skin_amt: f32,
    pub hue: [f32; 3],
    pub pillar: bool,
    pub desk: Option<usize>,
    pub hall: Option<HallMeta>,
    pub stub: Option<StubMeta>,
    pub plat: Option<PlatMeta>,
    pub side: [Option<StubKind>; 4],
    pub props: Vec<FloatProp>,
}

#[allow(dead_code)]
impl Cell {
    #[inline]
    pub fn cx(&self) -> f32 {
        (self.i as f32 + 0.5) * CS
    }

    #[inline]
    pub fn cz(&self) -> f32 {
        (self.j as f32 + 0.5) * CS
    }
}

/// Wall frame of side `d` of cell `(i, j)`: origin at the left end seen from inside,
/// `r` pointing right along the wall, `n` pointing inward into the cell.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub o: [f32; 3],
    pub r: [f32; 3],
    pub n: [f32; 3],
}

#[inline]
pub fn frame_of(i: i32, j: i32, d: usize) -> Frame {
    let x0 = i as f32 * CS;
    let x1 = x0 + CS;
    let z0 = j as f32 * CS;
    let z1 = z0 + CS;
    match d {
        0 => Frame {
            o: [x1, 0.0, z0],
            r: [0.0, 0.0, 1.0],
            n: [-1.0, 0.0, 0.0],
        },
        2 => Frame {
            o: [x0, 0.0, z1],
            r: [0.0, 0.0, -1.0],
            n: [1.0, 0.0, 0.0],
        },
        1 => Frame {
            o: [x1, 0.0, z1],
            r: [-1.0, 0.0, 0.0],
            n: [0.0, 0.0, -1.0],
        },
        _ => Frame {
            o: [x0, 0.0, z0],
            r: [1.0, 0.0, 0.0],
            n: [0.0, 0.0, 1.0],
        },
    }
}

#[inline]
fn fp(f: &Frame, t: f32, y: f32, n: f32) -> [f32; 3] {
    [
        f.o[0] + f.r[0] * t + f.n[0] * n,
        y,
        f.o[2] + f.r[2] * t + f.n[2] * n,
    ]
}

#[inline]
fn fbox(f: &Frame, t0: f32, t1: f32, y0: f32, y1: f32, n0: f32, n1: f32) -> [f32; 6] {
    let a = fp(f, t0, y0, n0);
    let b = fp(f, t1, y1, n1);
    [
        a[0].min(b[0]),
        y0,
        a[2].min(b[2]),
        a[0].max(b[0]),
        y1,
        a[2].max(b[2]),
    ]
}

#[inline]
fn is_front(f: &Frame, nx: i32, ny: i32, nz: i32) -> bool {
    ny == 0 && nx == f.n[0] as i32 && nz == f.n[2] as i32
}

#[inline]
fn is_not_text(name: &str) -> bool {
    const PREFIXES: [&str; 19] = [
        "train", "bin", "locker", "door", "vent", "hydrant", "shutter", "vend", "signal", "root",
        "vein", "shroom", "grass", "weed", "tree", "vine", "flower", "clock", "adblank",
    ];
    PREFIXES.iter().any(|p| name.starts_with(p))
}

#[inline]
fn pack_nrm(n: [f32; 3], tag: i8) -> [i8; 4] {
    let q = |v: f32| -> i8 { (v * 127.0).round().clamp(-127.0, 127.0) as i8 };
    [q(n[0]), q(n[1]), q(n[2]), tag]
}

/// Static atlas sprite name tables matching `buildAtlas` in `subway-loop-v12.html`.
fn sign_name(lab: usize, dir: char) -> &'static str {
    const TABLE: [[&str; 3]; 9] = [
        ["sign0U", "sign0L", "sign0R"],
        ["sign1U", "sign1L", "sign1R"],
        ["sign2U", "sign2L", "sign2R"],
        ["sign3U", "sign3L", "sign3R"],
        ["sign4U", "sign4L", "sign4R"],
        ["sign5U", "sign5L", "sign5R"],
        ["sign6U", "sign6L", "sign6R"],
        ["sign7U", "sign7L", "sign7R"],
        ["sign8U", "sign8L", "sign8R"],
    ];
    let col = match dir {
        'U' => 0,
        'L' => 1,
        _ => 2,
    };
    TABLE[lab % 9][col]
}

fn pillar_name(k: usize) -> &'static str {
    const N: [&str; 5] = ["pillar0", "pillar1", "pillar2", "pillar3", "pillar4"];
    N[k % 5]
}

fn board_name(k: usize) -> &'static str {
    const N: [&str; 5] = ["board0", "board1", "board2", "board3", "board4"];
    N[k % 5]
}

fn map_name(k: usize) -> &'static str {
    const N: [&str; 5] = ["map0", "map1", "map2", "map3", "map4"];
    N[k % 5]
}

fn vend_name(k: usize) -> &'static str {
    const N: [&str; 3] = ["vend0", "vend1", "vend2"];
    N[k % 3]
}

fn locker_name(k: usize) -> &'static str {
    const N: [&str; 2] = ["locker0", "locker1"];
    N[k % 2]
}

fn bin_name(k: usize) -> &'static str {
    const N: [&str; 3] = ["bin0", "bin1", "bin2"];
    N[k % 3]
}

fn shop_name(k: usize) -> &'static str {
    const N: [&str; 3] = ["shop0", "shop1", "shop2"];
    N[k % 3]
}

fn grass_name(k: usize) -> &'static str {
    const N: [&str; 3] = ["grass0", "grass1", "grass2"];
    N[k % 3]
}

fn flower_name(k: usize) -> &'static str {
    const N: [&str; 3] = ["flower0", "flower1", "flower2"];
    N[k % 3]
}

fn tree_name(k: usize) -> &'static str {
    const N: [&str; 2] = ["tree0", "tree1"];
    N[k % 2]
}

fn vine_name(k: usize) -> &'static str {
    const N: [&str; 2] = ["vine0", "vine1"];
    N[k % 2]
}

fn root_name(k: usize) -> &'static str {
    const N: [&str; 3] = ["root0", "root1", "root2"];
    N[k % 3]
}

fn roottree_name(k: usize) -> &'static str {
    const N: [&str; 2] = ["roottree0", "roottree1"];
    N[k % 2]
}

fn vein_name(k: usize) -> &'static str {
    const N: [&str; 2] = ["vein0", "vein1"];
    N[k % 2]
}

fn shroom_name(k: usize) -> &'static str {
    const N: [&str; 3] = ["shroom0", "shroom1", "shroom2"];
    N[k % 3]
}

/// Geometry writer matching `Writer` in `world.js` verbatim.
struct Writer<'a> {
    dst: &'a mut [Vertex],
    n: usize,
    over: bool,
    tag: i8,
}

impl<'a> Writer<'a> {
    fn new(dst: &'a mut [Vertex], tag: i8) -> Self {
        Self {
            dst,
            n: 0,
            over: false,
            tag,
        }
    }

    #[inline]
    fn v(&mut self, pos: [f32; 3], uv: [f32; 2], n: [f32; 3], mt: [u8; 4]) {
        if self.n >= self.dst.len() {
            self.over = true;
            return;
        }
        self.dst[self.n] = Vertex {
            pos,
            uv,
            nrm: pack_nrm(n, self.tag),
            mat: mt,
        };
        self.n += 1;
    }

    /// Quad: corners bottom-left, bottom-right, top-right, top-left as seen from the front (CCW).
    fn quad(&mut self, p: [[f32; 3]; 4], n: [f32; 3], mt: [u8; 4], uv: Option<[f32; 4]>) {
        let u = uv.unwrap_or([0.0, 0.0, 1.0, 1.0]);
        let t = [[u[0], u[1]], [u[2], u[1]], [u[2], u[3]], [u[0], u[3]]];
        for k in [0usize, 1, 2, 0, 2, 3] {
            self.v(p[k], t[k], n, mt);
        }
    }

    /// Axis-aligned box; `face(nx, ny, nz)` returns `Some((mat, uv))` or `None` to skip.
    fn wbox<F>(&mut self, b: [f32; 6], mut face: F)
    where
        F: FnMut(i32, i32, i32) -> Option<([u8; 4], Option<[f32; 4]>)>,
    {
        let [x0, y0, z0, x1, y1, z1] = b;
        let faces: [([i32; 3], [[f32; 3]; 4]); 6] = [
            (
                [1, 0, 0],
                [[x1, y0, z1], [x1, y0, z0], [x1, y1, z0], [x1, y1, z1]],
            ),
            (
                [-1, 0, 0],
                [[x0, y0, z0], [x0, y0, z1], [x0, y1, z1], [x0, y1, z0]],
            ),
            (
                [0, 0, 1],
                [[x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]],
            ),
            (
                [0, 0, -1],
                [[x1, y0, z0], [x0, y0, z0], [x0, y1, z0], [x1, y1, z0]],
            ),
            (
                [0, 1, 0],
                [[x0, y1, z1], [x1, y1, z1], [x1, y1, z0], [x0, y1, z0]],
            ),
            (
                [0, -1, 0],
                [[x0, y0, z0], [x1, y0, z0], [x1, y0, z1], [x0, y0, z1]],
            ),
        ];
        for (ni, p) in faces {
            if let Some((mt, uv)) = face(ni[0], ni[1], ni[2]) {
                self.quad(p, [ni[0] as f32, ni[1] as f32, ni[2] as f32], mt, uv);
            }
        }
    }

    /// Wall-mounted box in frame `f`: skips the back face lying on the wall plane when `n0 ~= 0`.
    #[allow(clippy::too_many_arguments)]
    fn fb<F>(
        &mut self,
        f: &Frame,
        t0: f32,
        t1: f32,
        y0: f32,
        y1: f32,
        n0: f32,
        n1: f32,
        mut face: F,
    ) where
        F: FnMut(i32, i32, i32) -> Option<([u8; 4], Option<[f32; 4]>)>,
    {
        let skip = n0.abs() < 1e-3;
        let b = fbox(f, t0, t1, y0, y1, n0, n1);
        let fnx = -(f.n[0] as i32);
        let fnz = -(f.n[2] as i32);
        self.wbox(b, |nx, ny, nz| {
            if skip && ny == 0 && nx == fnx && nz == fnz {
                None
            } else {
                face(nx, ny, nz)
            }
        });
    }

    /// Bar between two points with square cross-section `s`, for handrails.
    fn bar(&mut self, a: [f32; 3], b: [f32; 3], s: f32, mt: [u8; 4]) {
        let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-6);
        let f = [d[0] / len, d[1] / len, d[2] / len];
        let mut up = [0.0f32, 1.0, 0.0];
        let mut side = [
            f[1] * up[2] - f[2] * up[1],
            f[2] * up[0] - f[0] * up[2],
            f[0] * up[1] - f[1] * up[0],
        ];
        let sl = (side[0] * side[0] + side[1] * side[1] + side[2] * side[2])
            .sqrt()
            .max(1e-6);
        side = [side[0] / sl, side[1] / sl, side[2] / sl];
        up = [
            side[1] * f[2] - side[2] * f[1],
            side[2] * f[0] - side[0] * f[2],
            side[0] * f[1] - side[1] * f[0],
        ];
        let h = s * 0.5;
        let pt = |p: [f32; 3], sx: f32, sy: f32| -> [f32; 3] {
            [
                p[0] + side[0] * sx + up[0] * sy,
                p[1] + side[1] * sx + up[1] * sy,
                p[2] + side[2] * sx + up[2] * sy,
            ]
        };
        const SIDES: [[f32; 2]; 4] = [[1.0, 0.0], [0.0, 1.0], [-1.0, 0.0], [0.0, -1.0]];
        for k in 0..4 {
            let [ax, ay] = SIDES[k];
            let [bx, by] = SIDES[(k + 1) & 3];
            let c0 = [ax * h + bx * h, ay * h + by * h];
            let c1 = [ax * h - bx * h, ay * h - by * h];
            let n = [
                side[0] * ax + up[0] * ay,
                side[1] * ax + up[1] * ay,
                side[2] * ax + up[2] * ay,
            ];
            let mut q = [
                pt(a, c1[0], c1[1]),
                pt(b, c1[0], c1[1]),
                pt(b, c0[0], c0[1]),
                pt(a, c0[0], c0[1]),
            ];
            let e1 = [q[1][0] - q[0][0], q[1][1] - q[0][1], q[1][2] - q[0][2]];
            let e2 = [q[3][0] - q[0][0], q[3][1] - q[0][1], q[3][2] - q[0][2]];
            let cr = [
                e1[1] * e2[2] - e1[2] * e2[1],
                e1[2] * e2[0] - e1[0] * e2[2],
                e1[0] * e2[1] - e1[1] * e2[0],
            ];
            if cr[0] * n[0] + cr[1] * n[1] + cr[2] * n[2] < 0.0 {
                q.reverse();
            }
            self.quad(q, n, mt, None);
        }
    }
}

/// Atlas UV lookup helper (tracks per-cell otherworld text scramble state).
struct UvLookup<'a> {
    atlas: &'a dyn AtlasRects,
    odd_text: u32,
    odd_n: u32,
}

impl<'a> UvLookup<'a> {
    fn new(atlas: &'a dyn AtlasRects, odd_text: u32) -> Self {
        Self {
            atlas,
            odd_text,
            odd_n: 0,
        }
    }

    fn auv(&mut self, name: &str, flip_x: bool) -> [f32; 4] {
        let Some(r) = self.atlas.rect(name) else {
            #[cfg(test)]
            panic!("Missing atlas sprite: {name}");
            #[cfg(not(test))]
            return [0.0, 0.0, 0.0, 0.0];
        };
        let (s, sh) = self.atlas.size();
        let s = s.max(1) as f32;
        let sh = sh.max(1) as f32;
        let u0 = r[0] as f32 / s;
        let u1 = (r[0] + r[2]) as f32 / s;
        let v0 = (r[1] + r[3]) as f32 / sh;
        let v1 = r[1] as f32 / sh;
        let mut flip = flip_x;
        if self.odd_text != 0 && !is_not_text(name) {
            self.odd_n = self.odd_n.wrapping_add(1);
            let h = (((self.odd_text ^ self.odd_n.wrapping_mul(0x9E37_79B1))
                .wrapping_mul(0x85EB_CA6B))
                >> 8)
                % 100;
            if h < 60 {
                flip = !flip;
            } else if h < 85 {
                return if flip {
                    [u1, v1, u0, v0]
                } else {
                    [u0, v1, u1, v0]
                };
            }
        }
        if flip {
            [u1, v0, u0, v1]
        } else {
            [u0, v0, u1, v1]
        }
    }
}

fn build_prop_meshes(atlas: &dyn AtlasRects) -> (Vec<Vertex>, Vec<(usize, usize)>) {
    let mut verts = vec![Vertex::default(); PROP_V * PROP_TYPES];
    let mut meshes = Vec::with_capacity(PROP_TYPES);
    let mut uv = UvLookup::new(atlas, 0);

    for k in 0..3 {
        let first = k * PROP_V;
        let mut w = Writer::new(&mut verts[first..first + PROP_V], 0);
        let b_uv = uv.auv(bin_name(k), false);
        w.wbox([-0.21, 0.0, -0.21, 0.21, 0.88, 0.21], |_nx, ny, _nz| {
            if ny != 0 {
                Some(([mat::METAL, pal::FRAME, 0, 0], None))
            } else {
                Some(([mat::ATLAS, 0, 0, 0], Some(b_uv)))
            }
        });
        meshes.push((first, w.n));
    }

    // 3: wet floor caution board
    {
        let first = 3 * PROP_V;
        let mut w = Writer::new(&mut verts[first..first + PROP_V], 0);
        let w_uv = uv.auv("wet", false);
        let a = 0.62f32.hypot(0.18);
        let n = [0.62 / a, 0.18 / a];
        w.quad(
            [
                [0.2, 0.0, 0.17],
                [0.2, 0.0, -0.17],
                [0.02, 0.62, -0.17],
                [0.02, 0.62, 0.17],
            ],
            [n[0], n[1], 0.0],
            [mat::ATLAS, 0, 0, 0],
            Some(w_uv),
        );
        w.quad(
            [
                [-0.2, 0.0, -0.17],
                [-0.2, 0.0, 0.17],
                [-0.02, 0.62, 0.17],
                [-0.02, 0.62, -0.17],
            ],
            [-n[0], n[1], 0.0],
            [mat::ATLAS, 0, 0, 0],
            Some(w_uv),
        );
        w.wbox([-0.04, 0.6, -0.18, 0.04, 0.66, 0.18], |_, _, _| {
            Some(([mat::METAL, pal::NOSE, 0, 0], None))
        });
        meshes.push((first, w.n));
    }

    // 4: cardboard box
    {
        let first = 4 * PROP_V;
        let mut w = Writer::new(&mut verts[first..first + PROP_V], 0);
        w.wbox([-0.28, 0.0, -0.22, 0.28, 0.42, 0.22], |_, _, _| {
            Some(([mat::METAL, pal::LOCKER, 0, 0], None))
        });
        w.wbox([-0.29, 0.42, -0.05, 0.29, 0.425, 0.05], |_nx, ny, _nz| {
            if ny > 0 {
                Some(([mat::METAL, pal::WOOD, 0, 0], None))
            } else {
                None
            }
        });
        meshes.push((first, w.n));
    }

    // 5: desk chair
    {
        let first = 5 * PROP_V;
        let mut w = Writer::new(&mut verts[first..first + PROP_V], 0);
        let nv = [mat::METAL, pal::NAVY, 0, 0];
        let st = [mat::METAL, pal::STEEL, 0, 0];
        w.wbox([-0.21, 0.42, -0.21, 0.21, 0.47, 0.21], |_, _, _| {
            Some((nv, None))
        });
        w.wbox([-0.21, 0.47, -0.21, -0.16, 0.9, 0.21], |_, _, _| {
            Some((nv, None))
        });
        for [x, z] in [[-0.18, -0.18], [0.18, -0.18], [-0.18, 0.18], [0.18, 0.18]] {
            w.wbox(
                [x - 0.015, 0.0, z - 0.015, x + 0.015, 0.42, z + 0.015],
                |_nx, ny, _nz| if ny != 0 { None } else { Some((st, None)) },
            );
        }
        meshes.push((first, w.n));
    }

    (verts, meshes)
}

#[inline]
fn stat_idx(i: i32, j: i32, block: usize) -> usize {
    (((j & 31) as usize) + block * WIN) * WIN + ((i & 31) as usize)
}

#[inline]
fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

pub struct World {
    pub verts: Vec<Vertex>,
    pub slot_count: [usize; NSLOT],
    pub slot_cell: [Option<(i32, i32)>; NSLOT],
    free_slots: Vec<usize>,
    pub prop_verts: Vec<Vertex>,
    pub prop_meshes: Vec<(usize, usize)>,
    pub stat: Vec<[f32; 4]>,
    pub posters: [Option<PosterSlot>; 64],
    poster_free: Vec<usize>,
    pub cells: HashMap<(i32, i32), Cell>,
    pub path: Vec<PathSeg>,
    pub exit: [f32; 2],
    pub exit_s: f32,
    pub tail_dir: usize,
    pub seed: u32,
    pub rng: Mulberry32,
    srng: Mulberry32,
    pub next_id: u32,
    pub head_i: i32,
    pub head_j: i32,
    pub head_dir: usize,
    pub since_hall: i32,
    pub last_turn: i32,
    pub turn_run: i32,
    pub zone: u32,
    pub band: u8,
    pub station: u32,
    pub runs: u32,
    pub skin_cur: u8,
    pub skin_target: u8,
    pub skin_amt: f32,
    pub skin_lock: i32,
    pub skin_phase: [f32; 2],
    pub decay: i32,
    pub hue: [f32; 3],
    pub last_cam_s: f32,
    pub rebase_count: u32,
    pub last_rebase: (i32, i32),
}

const SKIN_VORONOI_CELL: f32 = 16.0;
const SKIN_BORDER_BAND: f32 = 4.5;

#[inline]
fn voronoi_hash(cx: i32, cz: i32, salt: u32, seed: u32) -> u32 {
    let mut h = (cx as u32).wrapping_mul(0x9E37_79B9)
        ^ (cz as u32).wrapping_mul(0x85EB_CA6B)
        ^ salt.wrapping_mul(0xC2B2_AE35)
        ^ seed;
    h ^= h >> 16;
    h = h.wrapping_mul(0x7FEB_352D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846C_A68B);
    h ^= h >> 16;
    h
}

impl World {
    /// Stateless 2D spatial Voronoi skin field at macro scale (~16 grid cells ≈ 64 m per region).
    /// Returns `(skin_id, skin_amt)` where `skin_id` is in `0..6` and `skin_amt` smoothly ramps
    /// down to `0.0` across a ~4.5-cell border band between regions of differing skins.
    pub fn sample_spatial_skin(
        seed: u32,
        gx: f32,
        gz: f32,
        phase_x: f32,
        phase_z: f32,
    ) -> (u8, f32) {
        let vx = (gx + phase_x) / SKIN_VORONOI_CELL;
        let vz = (gz + phase_z) / SKIN_VORONOI_CELL;
        let cx = vx.floor() as i32;
        let cz = vz.floor() as i32;

        let mut best_d2 = f32::MAX;
        let mut best_s = 0u8;
        let mut sites = [(f32::MAX, 0u8); 9];
        let mut idx = 0usize;

        for dz in -1..=1 {
            for dx in -1..=1 {
                let nx = cx + dx;
                let nz = cz + dz;
                let jx = 0.12
                    + 0.76 * ((voronoi_hash(nx, nz, 1, seed) >> 8) as f32 * (1.0 / 16_777_216.0));
                let jz = 0.12
                    + 0.76 * ((voronoi_hash(nx, nz, 2, seed) >> 8) as f32 * (1.0 / 16_777_216.0));
                let sx = nx as f32 + jx;
                let sz = nz as f32 + jz;
                let ddx = vx - sx;
                let ddz = vz - sz;
                let d2 = ddx * ddx + ddz * ddz;
                let sk = (voronoi_hash(nx, nz, 3, seed) % 6) as u8;
                sites[idx] = (d2, sk);
                idx += 1;
                if d2 < best_d2 {
                    best_d2 = d2;
                    best_s = sk;
                }
            }
        }

        if best_s == 0 {
            return (0, 0.0);
        }
        // Distance to the closest Voronoi site carrying a different skin guarantees
        // C0-continuous fading to 0.0 along every inter-skin border even when two
        // neighboring Voronoi cells share the same skin.
        let mut other_d2 = f32::MAX;
        for &(d2, sk) in &sites {
            if sk != best_s && d2 < other_d2 {
                other_d2 = d2;
            }
        }
        if other_d2 == f32::MAX {
            return (best_s, 1.0);
        }
        let edge_dist = (other_d2.sqrt() - best_d2.sqrt()) * SKIN_VORONOI_CELL;
        let amt = (edge_dist / SKIN_BORDER_BAND).clamp(0.0, 1.0);
        (best_s, amt)
    }

    #[allow(dead_code)]
    pub fn new(seed: u32, atlas: &dyn AtlasRects, decay: i32) -> Self {
        Self::new_with_phase(seed, atlas, decay, [0.0, 0.0])
    }

    pub fn new_with_phase(
        seed: u32,
        atlas: &dyn AtlasRects,
        decay: i32,
        skin_phase: [f32; 2],
    ) -> Self {
        let forced = if decay < 0 { -1 } else { decay };
        let rng = Mulberry32::new(seed);
        let mut srng = Mulberry32::new(seed ^ 0x2545_F491);
        let hue = HUES[srng.next_usize(3)];
        let head_i = 128i32;
        let head_j = 128i32;
        let (skin_cur, skin_target, skin_amt) = if forced >= 0 {
            (forced as u8, forced as u8, 1.0)
        } else {
            let (k, a) = Self::sample_spatial_skin(
                seed,
                head_i as f32,
                head_j as f32,
                skin_phase[0],
                skin_phase[1],
            );
            (k, k, a)
        };
        let (prop_verts, prop_meshes) = build_prop_meshes(atlas);

        let exit = [head_i as f32 * CS + 2.0, head_j as f32 * CS + 2.0];

        let mut world = Self {
            verts: vec![Vertex::default(); SLOT_V * NSLOT],
            slot_count: [0; NSLOT],
            slot_cell: [None; NSLOT],
            free_slots: (0..NSLOT).rev().collect(),
            prop_verts,
            prop_meshes,
            stat: vec![[0.0; 4]; WIN * WIN * 4],
            posters: [None; 64],
            poster_free: (0..64).rev().collect(),
            cells: HashMap::with_capacity(128),
            path: Vec::with_capacity(32),
            exit,
            exit_s: 0.0,
            tail_dir: 0,
            seed,
            rng,
            srng,
            next_id: 1,
            head_i,
            head_j,
            head_dir: 0,
            since_hall: 6,
            last_turn: 0,
            turn_run: 0,
            zone: 0,
            band: BANDS[0],
            station: 0,
            runs: 0,
            skin_cur,
            skin_target,
            skin_amt,
            skin_lock: forced,
            skin_phase,
            decay: forced,
            hue,
            last_cam_s: 0.0,
            rebase_count: 0,
            last_rebase: (0, 0),
        };

        let mut c = world.make_cell(head_i, head_j, CellKind::Corr);
        c.pd = 0.0;
        c.tin = 2;
        c.axis = 0;
        world.cells.insert((head_i, head_j), c);

        // Short lead-in behind the start so the first view is not a wall.
        let mut back = (head_i, head_j);
        for k in 1..=3 {
            let bi = head_i - k;
            let mut b = world.make_cell(bi, head_j, CellKind::Corr);
            b.pd = -(k as f32) * CS;
            b.axis = 0;
            b.tin = 2;
            b.tout = 0;
            world.cells.insert((bi, head_j), b);
            world.link_cells(back, (bi, head_j), 1, 0.0);
            back = (bi, head_j);
        }
        if let Some(last_back) = world.cells.get_mut(&back) {
            last_back.tin = -1;
        }

        world.update(0.0, [exit[0], 1.55, exit[1]], atlas);
        world
    }

    fn make_cell(&mut self, i: i32, j: i32, kind: CellKind) -> Cell {
        self.make_cell_with_skin(i, j, kind, None)
    }

    fn make_cell_with_skin(
        &mut self,
        i: i32,
        j: i32,
        kind: CellKind,
        override_skin: Option<(u8, f32)>,
    ) -> Cell {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let seed = hash32(self.seed as i32, (self.next_id as i32).wrapping_mul(7919));
        let mut r = Mulberry32::new(seed);
        let u = r.next_f32();
        let mut dead_light = false;
        let mut faulty_light = false;
        if u < 0.045 {
            dead_light = true;
        } else if u < 0.11 {
            faulty_light = true;
        }
        let lb = 0.9 + 0.2 * r.next_f32();
        let lcol = if r.next_f32() < 0.12 {
            [1.0, 0.88, 0.74]
        } else {
            [0.93, 1.0, 0.96]
        };

        let (skin, raw_amt) = if let Some((sk, amt)) = override_skin {
            (sk, amt)
        } else if self.skin_lock < 0 {
            let (sk, amt) = Self::sample_spatial_skin(
                self.seed,
                i as f32,
                j as f32,
                self.skin_phase[0],
                self.skin_phase[1],
            );
            self.skin_cur = sk;
            self.skin_target = sk;
            self.skin_amt = amt;
            (sk, amt)
        } else {
            if !matches!(
                kind,
                CellKind::Hall | CellKind::Plat | CellKind::Pit | CellKind::Gate
            ) {
                self.step_skin();
            }
            (self.skin_cur, self.skin_amt)
        };
        let skin_amt = (raw_amt * 31.0).round() / 31.0;
        let hue = self.hue;

        let mut c = Cell {
            id,
            seed,
            i,
            j,
            kind,
            ex: 0,
            ez: 0,
            dx: None,
            dz: None,
            ceil: if kind == CellKind::Hall { 3.4 } else { 3.0 },
            floor_y: 0.0,
            top_y: 0.0,
            axis: 0,
            pd: 0.0,
            light: true,
            lb,
            lcol,
            dead_light,
            faulty_light,
            base: (dead_light, faulty_light, lb, lcol),
            occ: None,
            has_sec: false,
            sec: [0.0; 4],
            built: false,
            dirty: false,
            written: false,
            slot: None,
            poster_slots: Vec::new(),
            band: self.band,
            station: self.station,
            tin: -1,
            tout: -1,
            skin,
            skin_amt,
            hue,
            pillar: false,
            desk: None,
            hall: None,
            stub: None,
            plat: None,
            side: [None; 4],
            props: Vec::new(),
        };
        if kind != CellKind::Plat {
            Self::apply_skin(&mut c);
        }
        c
    }

    pub fn step_skin(&mut self) {
        let st =
            if self.skin_lock >= 0 && (self.skin_cur != self.skin_target || self.skin_amt < 1.0) {
                SKIN_STEP * 2.0
            } else {
                SKIN_STEP
            };
        if self.skin_cur != self.skin_target || self.skin_target == 0 {
            self.skin_amt = (self.skin_amt - st).max(0.0);
            if self.skin_amt == 0.0 && self.skin_cur != self.skin_target {
                self.skin_cur = self.skin_target;
                if self.skin_cur == 3 {
                    self.hue = HUES[self.srng.next_usize(3)];
                }
            }
        } else {
            self.skin_amt = (self.skin_amt + st).min(1.0);
        }
    }

    pub fn next_skin(&mut self) {
        if self.skin_lock >= 0 {
            return;
        }
        if self.srng.next_f32() < 0.8 {
            let mut roam = [0u8; 6];
            let mut n = 0usize;
            for k in 0u8..6 {
                if k != self.skin_target {
                    roam[n] = k;
                    n += 1;
                }
            }
            self.skin_target = roam[self.srng.next_usize(n)];
        }
    }

    pub fn lock_skin(&mut self, skin: i32, atlas: &dyn AtlasRects) {
        self.lock_skin_at(skin, self.last_cam_s, atlas);
    }

    pub fn lock_skin_at(&mut self, k: i32, cam_s: f32, _atlas: &dyn AtlasRects) {
        self.skin_lock = k;
        self.decay = k;
        if k < 0 {
            return;
        }
        let ku = k as u8;
        self.skin_target = ku;
        if ku == 3 && self.skin_cur != 3 {
            self.hue = HUES[self.srng.next_usize(3)];
        }
        let hue = self.hue;
        for c in self.cells.values_mut() {
            let ahead = c.pd - cam_s;
            if ahead < 6.0 {
                continue;
            }
            let t = ((ahead - 6.0) / 14.0).min(1.0);
            let mut dk = c.skin;
            let mut di = c.skin_amt;
            if ku == 0 {
                di *= 1.0 - t;
            } else if dk == ku || di <= 0.001 {
                dk = ku;
                let same = dk == c.skin;
                let a0 = if same { di } else { 0.0 };
                let a1 = t * 2.0 - 1.0;
                let a2 = if same { t } else { 0.0 };
                di = a0.max(a1).max(a2);
            } else if t < 0.5 {
                di *= 1.0 - 2.0 * t;
            } else {
                dk = ku;
                di = t * 2.0 - 1.0;
            }
            di = ((di * 31.0).round() / 31.0).clamp(0.0, 1.0);
            if dk == c.skin && (di - c.skin_amt).abs() < 0.01 {
                continue;
            }
            c.skin = dk;
            c.skin_amt = di;
            if dk == 3 {
                c.hue = hue;
            }
            c.dead_light = c.base.0;
            c.faulty_light = c.base.1;
            c.lb = c.base.2;
            c.lcol = c.base.3;
            Self::apply_skin(c);
            if c.built {
                c.dirty = true;
            }
        }
        self.skin_cur = ku;
        self.skin_amt = 1.0;
    }

    pub fn apply_skin(c: &mut Cell) {
        let k = c.skin;
        let a = c.skin_amt;
        if k == 0 || a <= 0.0 {
            return;
        }
        let mut r = Mulberry32::new(c.seed ^ 0x3C6E_F372);
        let u = r.next_f32();
        match k {
            1 => {
                // Rusted: tired tubes, more out or stuttering, warmer sodium cast.
                if u < 0.14 * a {
                    c.dead_light = true;
                } else if u < 0.36 * a {
                    c.faulty_light = true;
                }
                c.lb *= 1.0 - 0.22 * a;
                let target = if r.next_f32() < 0.8 {
                    [1.0, 0.6, 0.26]
                } else {
                    [1.0, 0.74, 0.42]
                };
                c.lcol = mix3(c.lcol, target, a);
            }
            2 => {
                // Abandoned: most tubes are gone, the rest flicker over green.
                if u < 0.3 * a {
                    c.dead_light = true;
                } else if u < 0.55 * a {
                    c.faulty_light = true;
                }
                c.lb *= 1.0 - 0.38 * a;
                let target = if r.next_f32() < 0.5 {
                    [0.9, 1.0, 0.84]
                } else {
                    [1.0, 0.9, 0.72]
                };
                c.lcol = mix3(c.lcol, target, a);
            }
            5 => {
                // Old days: warm bulbs, nearly all working.
                if u < 0.03 * a {
                    c.dead_light = true;
                } else if u < 0.08 * a {
                    c.faulty_light = true;
                }
                c.lb *= 1.0 - 0.06 * a;
                let target = if r.next_f32() < 0.7 {
                    [1.0, 0.8, 0.56]
                } else {
                    [1.0, 0.88, 0.7]
                };
                c.lcol = mix3(c.lcol, target, a);
            }
            6 => {
                // Rainy night: dimmer, half amber and half cold blue.
                if u < 0.08 * a {
                    c.dead_light = true;
                } else if u < 0.16 * a {
                    c.faulty_light = true;
                }
                c.lb *= 1.0 - 0.22 * a;
                let target = if r.next_f32() < 0.5 {
                    [1.0, 0.7, 0.42]
                } else {
                    [0.72, 0.86, 1.0]
                };
                c.lcol = mix3(c.lcol, target, a);
            }
            4 => {
                // Void: wireframe tubes lighting only their own cell.
                c.lb *= 1.0 - 0.25 * a;
                c.lcol = mix3(c.lcol, [0.7, 0.85, 1.0], a);
            }
            _ => {
                // Otherworld: every tube burns one hue; a few pulse.
                if u < 0.06 * a {
                    c.dead_light = true;
                } else if u < 0.3 * a {
                    c.faulty_light = true;
                }
                c.lb *= 1.0 - 0.12 * a;
                c.lcol = mix3(c.lcol, c.hue, a);
            }
        }
    }

    #[inline]
    pub fn cell_at(&self, i: i32, j: i32) -> Option<&Cell> {
        self.cells.get(&(i, j))
    }

    #[inline]
    pub fn has_void_visible(&self) -> bool {
        self.cells
            .values()
            .any(|c| c.skin == 4 && c.skin_amt > 0.05)
    }

    #[inline]
    fn is_free(&self, i: i32, j: i32) -> bool {
        !self.cells.contains_key(&(i, j))
    }

    /// Open edge between two neighbouring cells (code 1) or put a door in it (code 2).
    fn link_cells(&mut self, a: (i32, i32), b: (i32, i32), code: u8, half: f32) {
        let (lo, ax) = if b.0 == a.0 + 1 && b.1 == a.1 {
            (a, 0)
        } else if b.0 == a.0 - 1 && b.1 == a.1 {
            (b, 0)
        } else if b.1 == a.1 + 1 && b.0 == a.0 {
            (a, 1)
        } else if b.1 == a.1 - 1 && b.0 == a.0 {
            (b, 1)
        } else {
            return;
        };
        if let Some(lc) = self.cells.get_mut(&lo) {
            if ax == 0 {
                lc.ex = code;
                if code == 2 {
                    lc.dx = Some([lc.j as f32 * CS + CS * 0.5, half]);
                }
            } else {
                lc.ez = code;
                if code == 2 {
                    lc.dz = Some([lc.i as f32 * CS + CS * 0.5, half]);
                }
            }
        }
        if let Some(ca) = self.cells.get_mut(&a) {
            ca.dirty = true;
        }
        if let Some(cb) = self.cells.get_mut(&b) {
            cb.dirty = true;
        }
    }

    /// Edge code on side `d` of cell `(i, j)`.
    fn edge_of(&self, i: i32, j: i32, d: usize) -> u8 {
        match d {
            0 => self.cells.get(&(i, j)).map(|c| c.ex).unwrap_or(0),
            1 => self.cells.get(&(i, j)).map(|c| c.ez).unwrap_or(0),
            2 => self.cells.get(&(i - 1, j)).map(|c| c.ex).unwrap_or(0),
            _ => self.cells.get(&(i, j - 1)).map(|c| c.ez).unwrap_or(0),
        }
    }

    fn door_of(&self, i: i32, j: i32, d: usize) -> Option<[f32; 2]> {
        match d {
            0 => self.cells.get(&(i, j)).and_then(|c| c.dx),
            1 => self.cells.get(&(i, j)).and_then(|c| c.dz),
            2 => self.cells.get(&(i - 1, j)).and_then(|c| c.dx),
            _ => self.cells.get(&(i, j - 1)).and_then(|c| c.dz),
        }
    }

    // ------------------------------------------------------------ path pieces
    fn add_corner(&mut self, ci: i32, cj: i32, din: usize, dout: usize) -> f32 {
        let r = 1.6f32;
        let k = [ci as f32 * CS + 2.0, cj as f32 * CS + 2.0];
        let a = [DIRS[din][0] as f32, DIRS[din][1] as f32];
        let b = [DIRS[dout][0] as f32, DIRS[dout][1] as f32];
        let s_pt = [k[0] - a[0] * r, k[1] - a[1] * r];
        let e_pt = [k[0] + b[0] * r, k[1] + b[1] * r];
        let line_len = (s_pt[0] - self.exit[0]).hypot(s_pt[1] - self.exit[1]);
        self.path.push(PathSeg::Line {
            s0: self.exit_s,
            len: line_len,
            px: self.exit[0],
            pz: self.exit[1],
            dx: a[0],
            dz: a[1],
        });
        let s1 = self.exit_s + line_len;
        let o = [s_pt[0] + b[0] * r, s_pt[1] + b[1] * r];
        let a0 = (s_pt[1] - o[1]).atan2(s_pt[0] - o[0]);
        let cross = a[0] * b[1] - a[1] * b[0];
        let arc_len = FRAC_PI_2 * r;
        self.path.push(PathSeg::Arc {
            s0: s1,
            len: arc_len,
            ox: o[0],
            oz: o[1],
            r,
            a0,
            sw: if cross > 0.0 { 1.0 } else { -1.0 },
        });
        self.exit = e_pt;
        self.exit_s = s1 + arc_len;
        s1 + FRAC_PI_4 * r
    }

    /// Camera position and tangent on the path at distance `s`.
    pub fn at(&self, s: f32) -> PathPose {
        let p = &self.path;
        let mut lo = 0i32;
        let mut hi = p.len() as i32 - 1;
        let mut k = -1i32;
        while lo <= hi {
            let m = (lo + hi) >> 1;
            if p[m as usize].s0() <= s {
                k = m;
                lo = m + 1;
            } else {
                hi = m - 1;
            }
        }
        if k >= 0 {
            let seg = p[k as usize];
            if s <= seg.s1() {
                return seg.eval(s);
            }
        }
        // Open tail: extrapolate straight on from the last exit along `tail_dir`.
        let d = [DIRS[self.tail_dir][0] as f32, DIRS[self.tail_dir][1] as f32];
        let u = s - self.exit_s;
        PathPose {
            x: self.exit[0] + d[0] * u,
            z: self.exit[1] + d[1] * u,
            hx: d[0],
            hz: d[1],
        }
    }

    #[inline]
    fn s_on_tail(&self, x: f32, z: f32) -> f32 {
        let d = [DIRS[self.tail_dir][0] as f32, DIRS[self.tail_dir][1] as f32];
        self.exit_s + (x - self.exit[0]) * d[0] + (z - self.exit[1]) * d[1]
    }

    #[inline]
    fn head_pd(&self) -> f32 {
        self.cells
            .get(&(self.head_i, self.head_j))
            .map(|c| c.pd)
            .unwrap_or(0.0)
    }

    // ------------------------------------------------------------ generation
    fn run_free(&self, i: i32, j: i32, d: usize, n: i32) -> i32 {
        let mut k = 0;
        while k < n {
            let a = i + DIRS[d][0] * (k + 1);
            let b = j + DIRS[d][1] * (k + 1);
            if !self.is_free(a, b) {
                break;
            }
            k += 1;
        }
        k
    }

    pub fn extend(&mut self) {
        let hi = self.head_i;
        let hj = self.head_j;
        self.runs = self.runs.wrapping_add(1);
        if self.since_hall > 16 && self.rng.next_f32() < 0.4 {
            let plat = self.rng.next_f32() < 0.5;
            #[allow(clippy::if_same_then_else)]
            let ok = if plat {
                self.try_platform() || self.try_hall()
            } else {
                self.try_hall() || self.try_platform()
            };
            if ok {
                return;
            }
        }
        let want = 3 + self.rng.next_i32(5);
        let mut n = self.run_free(hi, hj, self.head_dir, want);
        if n == 0 {
            // Boxed in: take any free side (rare).
            let sides = [(self.head_dir + 1) & 3, (self.head_dir + 3) & 3];
            for d in sides {
                if self.run_free(hi, hj, d, 1) > 0 {
                    let s = self.add_corner(hi, hj, self.head_dir, d);
                    if let Some(h) = self.cells.get_mut(&(hi, hj)) {
                        h.pd = s;
                        h.tout = d as i8;
                    }
                    self.head_dir = d;
                    self.tail_dir = d;
                    n = 1;
                    break;
                }
            }
            if n == 0 {
                return;
            }
            n = self.run_free(hi, hj, self.head_dir, want);
        }
        if let Some(h) = self.cells.get_mut(&(hi, hj))
            && h.tout < 0
        {
            h.tout = self.head_dir as i8;
        }
        let mut prev = (hi, hj);
        let mut run = Vec::with_capacity(n as usize);
        let hd = self.head_dir;
        for k in 1..=n {
            let ci = hi + DIRS[hd][0] * k;
            let cj = hj + DIRS[hd][1] * k;
            let mut c = self.make_cell(ci, cj, CellKind::Corr);
            c.axis = (hd & 1) as u8;
            c.tin = ((hd + 2) & 3) as i8;
            c.tout = hd as i8;
            self.cells.insert((ci, cj), c);
            self.link_cells(prev, (ci, cj), 1, 0.0);
            prev = (ci, cj);
            run.push((ci, cj));
        }
        if prev == (hi, hj) {
            return;
        }
        self.tail_dir = hd;
        for &(ci, cj) in &run {
            let pd = self.s_on_tail(ci as f32 * CS + 2.0, cj as f32 * CS + 2.0);
            if let Some(c) = self.cells.get_mut(&(ci, cj)) {
                c.pd = pd;
            }
        }
        self.since_hall += n;

        // Side rooms and passages along the run (not next to corners).
        if run.len() >= 3 {
            for &(ci, cj) in &run[1..run.len() - 1] {
                if self.rng.next_f32() < 0.2 {
                    let sd = if self.rng.next_f32() < 0.5 {
                        (hd + 1) & 3
                    } else {
                        (hd + 3) & 3
                    };
                    self.try_stub((ci, cj), sd, None, None);
                }
            }
        }

        // Decide the turn at the end of the run.
        let end = prev;
        self.head_i = end.0;
        self.head_j = end.1;
        let l_dir = (hd + 3) & 3;
        let r_dir = (hd + 1) & 3;
        let fl = self.run_free(end.0, end.1, l_dir, 6);
        let fr = self.run_free(end.0, end.1, r_dir, 6);
        let mut pref = if self.last_turn == 1 { l_dir } else { r_dir };
        if self.rng.next_f32() < 0.3 {
            pref = if pref == l_dir { r_dir } else { l_dir };
        }
        if self.turn_run >= 2 {
            pref = if self.last_turn == 1 { l_dir } else { r_dir };
        }
        let other = if pref == l_dir { r_dir } else { l_dir };
        let (fp, fo) = if pref == l_dir { (fl, fr) } else { (fr, fl) };
        let mut nd: i32 = -1;
        if fp >= 4 {
            nd = pref as i32;
        } else if fo >= 4
            && !(self.turn_run >= 2 && (if other == r_dir { 1 } else { -1 }) == self.last_turn)
        {
            nd = other as i32;
        } else if fp >= 2 {
            nd = pref as i32;
        } else if fo >= 2 {
            nd = other as i32;
        }

        if nd >= 0 {
            let ndu = nd as usize;
            let hd0 = hd;
            let s = self.add_corner(end.0, end.1, hd, ndu);
            if let Some(ec) = self.cells.get_mut(&end) {
                ec.pd = s;
                ec.tout = ndu as i8;
            }
            // Sometimes the corridor also carries on (or opens the other way): a fork the walk does not take.
            if self.rng.next_f32() < 0.45 {
                let opp_nd = (ndu + 2) & 3;
                if self.rng.next_f32() < 0.6 {
                    self.try_stub(end, hd0, Some(StubKind::Branch), Some(opp_nd));
                } else {
                    self.try_stub(end, opp_nd, Some(StubKind::Branch), Some(hd0));
                }
            }
            let t = if ndu == r_dir { 1 } else { -1 };
            self.turn_run = if t == self.last_turn {
                self.turn_run + 1
            } else {
                1
            };
            self.last_turn = t;
            self.head_dir = ndu;
            self.tail_dir = ndu;
        }
    }

    fn try_hall(&mut self) -> bool {
        let hi = self.head_i;
        let hj = self.head_j;
        let d = self.head_dir;
        let p = (d + 1) & 3;
        let dv = DIRS[d];
        let pv = DIRS[p];
        let at = |a: i32, b: i32| -> (i32, i32) {
            (
                hi + dv[0] * (1 + a) + pv[0] * b,
                hj + dv[1] * (1 + a) + pv[1] * b,
            )
        };
        for a in 0..=4 {
            for b in -2..=2 {
                let (i, j) = at(a, b);
                if !self.is_free(i, j) {
                    return false;
                }
            }
        }
        self.zone += 1;
        self.band = BANDS[(self.zone as usize) % BANDS.len()];
        self.station = self.zone;
        self.next_skin();

        let (ai, aj) = at(1, 0);
        let station_skin = if self.skin_lock < 0 {
            Some(Self::sample_spatial_skin(
                self.seed,
                ai as f32,
                aj as f32,
                self.skin_phase[0],
                self.skin_phase[1],
            ))
        } else {
            None
        };

        let mut g = [[(0i32, 0i32); 3]; 4];
        for (a, row) in g.iter_mut().enumerate() {
            for (bi, b) in (-1..=1).enumerate() {
                let (i, j) = at(a as i32, b);
                let mut c = self.make_cell_with_skin(i, j, CellKind::Hall, station_skin);
                c.axis = (d & 1) as u8;
                c.ceil = 3.4;
                c.hall = Some(HallMeta { a: a as i32, b });
                self.cells.insert((i, j), c);
                row[bi] = (i, j);
            }
        }
        for a in 0..4 {
            for b in 0..3 {
                if b < 2 {
                    self.link_cells(g[a][b], g[a][b + 1], 1, 0.0);
                }
                if a < 3 {
                    self.link_cells(g[a][b], g[a + 1][b], 1, 0.0);
                }
            }
        }
        self.link_cells((hi, hj), g[0][1], 1, 0.0);
        if let Some(h) = self.cells.get_mut(&(hi, hj))
            && h.tout < 0
        {
            h.tout = d as i8;
        }
        self.tail_dir = d;
        for row in &g {
            let center = row[1];
            let s = self.s_on_tail(center.0 as f32 * CS + 2.0, center.1 as f32 * CS + 2.0);
            for &coord in row {
                if let Some(c) = self.cells.get_mut(&coord) {
                    c.pd = s;
                }
            }
            if let Some(c) = self.cells.get_mut(&center) {
                c.tin = ((d + 2) & 3) as i8;
                c.tout = d as i8;
            }
        }
        for a in [1usize, 2] {
            for b in [0usize, 2] {
                if let Some(c) = self.cells.get_mut(&g[a][b]) {
                    c.pillar = true;
                    c.light = false;
                }
            }
        }
        if self.rng.next_f32() < 0.7 {
            let a = if self.rng.next_f32() < 0.5 { 0 } else { 3 };
            let b = if self.rng.next_f32() < 0.5 { 0 } else { 2 };
            if let Some(c) = self.cells.get_mut(&g[a][b]) {
                c.desk = Some(if b == 0 { (p + 2) & 3 } else { p });
            }
        }
        self.head_i = g[3][1].0;
        self.head_j = g[3][1].1;
        self.since_hall = 0;
        true
    }

    fn try_stub(
        &mut self,
        parent: (i32, i32),
        sd: usize,
        force: Option<StubKind>,
        td_force: Option<usize>,
    ) -> bool {
        let Some((ci, cj, c_pd, c_band, c_station)) = self
            .cells
            .get(&parent)
            .map(|c| (c.i, c.j, c.pd, c.band, c.station))
        else {
            return false;
        };
        let dv = DIRS[sd];
        let u = self.rng.next_f32();
        let kind = force.unwrap_or(if u < 0.22 {
            StubKind::Stairs
        } else if u < 0.42 {
            StubKind::Toilet
        } else if u < 0.58 {
            StubKind::Dead
        } else if u < 0.66 {
            StubKind::Shop
        } else {
            StubKind::Pass
        });
        let need: i32 = match kind {
            StubKind::Stairs => 2,
            StubKind::Toilet | StubKind::Shop => 1,
            StubKind::Dead => 1 + if self.rng.next_f32() < 0.5 { 1 } else { 0 },
            StubKind::Pass => 1 + self.rng.next_i32(3),
            StubKind::Branch => 2 + self.rng.next_i32(3),
        };
        let mut coords: Vec<(i32, i32)> = Vec::with_capacity((need + 1) as usize);
        for k in 1..=need {
            coords.push((ci + dv[0] * k, cj + dv[1] * k));
        }
        let mut turn_cell: Option<(i32, i32, usize)> = None;
        if matches!(kind, StubKind::Pass | StubKind::Branch) {
            let td = td_force.unwrap_or_else(|| {
                if self.rng.next_f32() < 0.5 {
                    (sd + 1) & 3
                } else {
                    (sd + 3) & 3
                }
            });
            let last = *coords.last().unwrap();
            let tc = (last.0 + DIRS[td][0], last.1 + DIRS[td][1], td);
            turn_cell = Some(tc);
            coords.push((tc.0, tc.1));
        }
        for &(i, j) in &coords {
            if !self.is_free(i, j) {
                return false;
            }
        }
        // Keep a free ring around side rooms so the main path can still pass.
        for &(i, j) in &coords {
            for dd in DIRS {
                let a = i + dd[0];
                let b = j + dd[1];
                if a == ci && b == cj {
                    continue;
                }
                if !self.is_free(a, b) && !coords.iter().any(|&(qi, qj)| qi == a && qj == b) {
                    return false;
                }
            }
        }

        let total = coords.len();
        let mut prev = parent;
        for (k, &(i, j)) in coords.iter().enumerate() {
            let kk = match kind {
                StubKind::Pass | StubKind::Branch => CellKind::Corr,
                StubKind::Stairs => CellKind::Stairs,
                StubKind::Toilet => CellKind::Toilet,
                StubKind::Shop => CellKind::Shop,
                StubKind::Dead => CellKind::Dead,
            };
            let mut s = self.make_cell(i, j, kk);
            s.stub = Some(StubMeta {
                kind,
                depth: k + 1,
                sd,
                last: k == total - 1,
            });
            s.axis = (sd & 1) as u8;
            s.pd = c_pd + (k + 1) as f32 * CS;
            s.band = c_band;
            s.station = c_station;
            match kind {
                StubKind::Toilet => {
                    s.ceil = 2.7;
                    s.lcol = [1.0, 0.93, 0.82];
                    s.lb = 0.8;
                    s.dead_light = false;
                    s.faulty_light = false;
                }
                StubKind::Shop => {
                    s.ceil = 2.8;
                    s.lcol = [1.0, 0.82, 0.6];
                    s.lb = 0.5;
                    s.dead_light = false;
                    s.faulty_light = self.rng.next_f32() < 0.6;
                }
                StubKind::Stairs => {
                    s.ceil = if k == 0 { 4.6 } else { 6.2 };
                    s.floor_y = if k == 0 { 1.02 } else { 2.6 };
                }
                StubKind::Dead => {
                    if self.rng.next_f32() < 0.6 {
                        s.faulty_light = true;
                    }
                    s.lb *= 0.8;
                }
                StubKind::Pass | StubKind::Branch => {}
            }
            if let Some((ti, tj, td)) = turn_cell
                && i == ti
                && j == tj
            {
                s.axis = (td & 1) as u8;
            }
            self.cells.insert((i, j), s);
            match kind {
                StubKind::Toilet => self.link_cells(prev, (i, j), 2, 0.6),
                StubKind::Shop => self.link_cells(prev, (i, j), 2, 1.4),
                _ => self.link_cells(prev, (i, j), 1, 0.0),
            }
            prev = (i, j);
        }
        if let Some(pc) = self.cells.get_mut(&parent) {
            pc.side[sd] = Some(kind);
        }
        true
    }

    fn try_platform(&mut self) -> bool {
        let hi = self.head_i;
        let hj = self.head_j;
        let d = self.head_dir;
        let p = (d + 1) & 3;
        let dv = DIRS[d];
        let pv = DIRS[p];
        let at = |a: i32, b: i32| -> (i32, i32) {
            (
                hi + dv[0] * (1 + a) + pv[0] * b,
                hj + dv[1] * (1 + a) + pv[1] * b,
            )
        };
        let side: i32 = if self.rng.next_f32() < 0.5 { 1 } else { -1 };
        let twin = self.rng.next_f32() < 0.45;
        let bs: Vec<i32> = if twin {
            vec![-2 * side, -side, 0, side]
        } else {
            vec![-side, 0, side]
        };
        let bmin = *bs.iter().min().unwrap();
        let bmax = *bs.iter().max().unwrap();
        for a in 0..=7 {
            for b in (bmin - 1)..=(bmax + 1) {
                let (i, j) = at(a, b);
                if !self.is_free(i, j) {
                    return false;
                }
            }
        }

        self.zone += 1;
        self.band = BANDS[(self.zone as usize) % BANDS.len()];
        self.station = self.zone;
        self.next_skin();

        let (gi, gj) = at(0, 0);
        let station_skin = if self.skin_lock < 0 {
            Some(Self::sample_spatial_skin(
                self.seed,
                gi as f32,
                gj as f32,
                self.skin_phase[0],
                self.skin_phase[1],
            ))
        } else {
            None
        };
        let mut gate = self.make_cell_with_skin(gi, gj, CellKind::Gate, station_skin);
        gate.axis = (d & 1) as u8;
        gate.ceil = 3.0;
        gate.tin = ((d + 2) & 3) as i8;
        gate.tout = d as i8;
        self.cells.insert((gi, gj), gate);
        self.link_cells((hi, hj), (gi, gj), 1, 0.0);
        if let Some(h) = self.cells.get_mut(&(hi, hj))
            && h.tout < 0
        {
            h.tout = d as i8;
        }

        let mut trains: HashMap<i32, bool> = HashMap::new();
        for &b in &bs {
            trains.insert(b, self.rng.next_f32() < 0.4);
        }

        let mut grid: HashMap<(i32, i32), (i32, i32)> = HashMap::new();
        for a in 1..=6 {
            for &b in &bs {
                let pit_cell = b == side || b == -2 * side;
                let (ci, cj) = at(a, b);
                let mut c = self.make_cell_with_skin(
                    ci,
                    cj,
                    if pit_cell {
                        CellKind::Pit
                    } else {
                        CellKind::Plat
                    },
                    station_skin,
                );
                c.axis = (d & 1) as u8;
                c.ceil = 4.2;
                if pit_cell {
                    c.floor_y = -1.1;
                    c.light = false;
                    let bp = if b == side { 0 } else { -side };
                    let toward = if (bp - b) > 0 { p } else { (p + 2) & 3 };
                    let mouth = if a == 1 {
                        ((d + 2) & 3) as i8
                    } else if a == 6 {
                        d as i8
                    } else {
                        -1
                    };
                    c.plat = Some(PlatMeta {
                        a,
                        b,
                        toward,
                        mouth,
                        train: trains[&b],
                    });
                } else {
                    c.plat = Some(PlatMeta {
                        a,
                        b,
                        toward: 0,
                        mouth: -1,
                        train: false,
                    });
                    c.lcol = [0.84, 0.93, 1.0];
                    c.lb = 0.85 + 0.1 * self.rng.next_f32();
                    c.base = (c.dead_light, c.faulty_light, c.lb, c.lcol);
                    Self::apply_skin(&mut c);
                    if b != 0 && (a == 2 || a == 5) {
                        c.pillar = true;
                        c.light = false;
                    }
                }
                self.cells.insert((ci, cj), c);
                grid.insert((a, b), (ci, cj));
            }
        }

        for a in 1..=6 {
            for &b in &bs {
                let c = grid[&(a, b)];
                if let Some(&nb) = grid.get(&(a, b + 1)) {
                    self.link_cells(c, nb, 1, 0.0);
                }
                if let Some(&na) = grid.get(&(a + 1, b)) {
                    self.link_cells(c, na, 1, 0.0);
                }
            }
        }
        self.link_cells((gi, gj), grid[&(1, 0)], 1, 0.0);
        self.tail_dir = d;
        let gate_pd = self.s_on_tail(gi as f32 * CS + 2.0, gj as f32 * CS + 2.0);
        if let Some(gc) = self.cells.get_mut(&(gi, gj)) {
            gc.pd = gate_pd;
        }
        for a in 1..=6 {
            let c0 = grid[&(a, 0)];
            let s = self.s_on_tail(c0.0 as f32 * CS + 2.0, c0.1 as f32 * CS + 2.0);
            for &b in &bs {
                if let Some(cc) = self.cells.get_mut(&grid[&(a, b)]) {
                    cc.pd = s;
                }
            }
            if let Some(cc0) = self.cells.get_mut(&c0) {
                cc0.tin = ((d + 2) & 3) as i8;
                cc0.tout = d as i8;
            }
        }
        let last = grid[&(6, 0)];
        self.head_i = last.0;
        self.head_j = last.1;
        self.since_hall = 0;
        true
    }

    // ------------------------------------------------------------ upkeep
    pub fn update(&mut self, cam_s: f32, eye: [f32; 3], atlas: &dyn AtlasRects) {
        self.last_cam_s = cam_s;
        let mut guard = 0;
        while self.head_pd() < cam_s + 46.0 && guard < 8 {
            guard += 1;
            self.extend();
        }
        // Drop cells far behind.
        let to_drop: Vec<(i32, i32)> = self
            .cells
            .values()
            .filter(|c| {
                if c.pd >= cam_s - 24.0 {
                    return false;
                }
                let dx = (c.i as f32 + 0.5) * CS - eye[0];
                let dz = (c.j as f32 + 0.5) * CS - eye[2];
                dx * dx + dz * dz > 22.0 * 22.0
            })
            .map(|c| (c.i, c.j))
            .collect();
        for (i, j) in to_drop {
            if (i, j) != (self.head_i, self.head_j) {
                self.drop_cell(i, j);
            }
        }

        // Trim path pieces walked past.
        while self.path.len() > 2 && self.path[1].s1() < cam_s - 30.0 {
            self.path.remove(0);
        }

        // Rebuild dirty cells and build unbuilt cells, skipping the active head cell.
        let head = (self.head_i, self.head_j);
        let dirty_keys: Vec<(i32, i32)> = self
            .cells
            .iter()
            .filter(|&(&k, c)| c.dirty && k != head)
            .map(|(&k, _)| k)
            .collect();
        for (i, j) in dirty_keys {
            self.build(i, j, atlas);
        }
        let unbuilt_keys: Vec<(i32, i32)> = self
            .cells
            .iter()
            .filter(|&(&k, c)| !c.built && k != head)
            .map(|(&k, _)| k)
            .collect();
        for (i, j) in unbuilt_keys {
            self.build(i, j, atlas);
        }

        // Head cell gets its static data now (lights), built once its exit is known.
        let need_head_stat = self.cells.get(&head).is_some_and(|c| c.dirty || !c.written);
        if need_head_stat {
            if let Some(hc) = self.cells.get(&head).cloned() {
                self.write_stat(&hc);
            }
            if let Some(hc) = self.cells.get_mut(&head) {
                hc.written = true;
            }
        }
    }

    pub fn drop_cell(&mut self, i: i32, j: i32) {
        let Some(c) = self.cells.remove(&(i, j)) else {
            return;
        };
        if let Some(slot) = c.slot {
            self.slot_count[slot] = 0;
            self.slot_cell[slot] = None;
            self.free_slots.push(slot);
        }
        for p in c.poster_slots {
            self.posters[p] = None;
            self.poster_free.push(p);
        }
        self.clear_stat(i, j);
    }

    pub fn rebase(&mut self, di: i32, dj: i32, atlas: &dyn AtlasRects) {
        if di == 0 && dj == 0 {
            return;
        }
        let x_off = di as f32 * CS;
        let z_off = dj as f32 * CS;

        let mut all: Vec<Cell> = self.cells.drain().map(|(_, c)| c).collect();
        self.stat.fill([0.0; 4]);
        for c in &mut all {
            c.i -= di;
            c.j -= dj;
            if let Some(ref mut dx) = c.dx {
                dx[0] -= z_off;
            }
            if let Some(ref mut dz) = c.dz {
                dz[0] -= x_off;
            }
            c.dirty = true;
            for p in &mut c.props {
                p.x -= x_off;
                p.z -= z_off;
            }
            if let Some(slot) = c.slot {
                self.slot_cell[slot] = Some((c.i, c.j));
            }
        }
        let keys: Vec<(i32, i32)> = all.iter().map(|c| (c.i, c.j)).collect();
        for c in all {
            self.cells.insert((c.i, c.j), c);
        }
        for seg in &mut self.path {
            seg.shift(x_off, z_off);
        }
        self.exit[0] -= x_off;
        self.exit[1] -= z_off;
        self.head_i -= di;
        self.head_j -= dj;
        self.skin_phase[0] += di as f32;
        self.skin_phase[1] += dj as f32;
        for ps in self.posters.iter_mut().flatten() {
            ps.x -= x_off;
            ps.z -= z_off;
        }
        self.rebase_count = self.rebase_count.wrapping_add(1);
        self.last_rebase = (di, dj);

        let head = (self.head_i, self.head_j);
        for key in keys {
            if key != head {
                self.build(key.0, key.1, atlas);
            } else if let Some(hc) = self.cells.get(&head).cloned() {
                self.write_stat(&hc);
            }
        }
    }

    // ------------------------------------------------------------ static data
    fn clear_stat(&mut self, i: i32, j: i32) {
        for b in 0..4 {
            self.stat[stat_idx(i, j, b)] = [0.0; 4];
        }
    }

    /// Pack static cell data 100% verbatim from `writeStatic` in `subway-loop-v12.html`.
    fn write_stat(&mut self, c: &Cell) {
        let fl = 1u32
            | if c.light { 2 } else { 0 }
            | if c.axis != 0 { 4 } else { 0 }
            | if c.has_sec { 8 } else { 0 };
        let edges = ((c.ex & 3) | ((c.ez & 3) << 2)) as f32;
        let occ_h = c.occ.map(|o| o[4]).unwrap_or(0.0);
        self.stat[stat_idx(c.i, c.j, 0)] = [fl as f32, edges, occ_h, c.ceil];
        self.stat[stat_idx(c.i, c.j, 1)] = match c.occ {
            Some(o) => [o[0], o[1], o[2], o[3]],
            None => [0.0; 4],
        };
        self.stat[stat_idx(c.i, c.j, 2)] = if c.has_sec { c.sec } else { [0.0; 4] };
        let (dx0, dx1) = c.dx.map(|d| (d[0], d[1])).unwrap_or((0.0, 0.0));
        let (dz0, dz1) = c.dz.map(|d| (d[0], d[1])).unwrap_or((0.0, 0.0));
        self.stat[stat_idx(c.i, c.j, 3)] = [dx0, dx1, dz0, dz1];
    }

    pub fn draw_list(&self, eye: [f32; 3], fwd: [f32; 3]) -> Vec<(f32, usize, usize)> {
        let mut list = Vec::with_capacity(NSLOT);
        for slot in 0..NSLOT {
            let count = self.slot_count[slot];
            if count == 0 {
                continue;
            }
            let Some((ci, cj)) = self.slot_cell[slot] else {
                continue;
            };
            let cx = (ci as f32 + 0.5) * CS;
            let cz = (cj as f32 + 0.5) * CS;
            let dx = cx - eye[0];
            let dz = cz - eye[2];
            let d2 = dx * dx + dz * dz;
            let dot = dx * fwd[0] + dz * fwd[2];
            if d2 > 36.0 && dot < -6.0 {
                continue;
            }
            if d2 > 68.0 * 68.0 {
                continue;
            }
            list.push((d2, slot, count));
        }
        list.sort_by(|a, b| a.0.total_cmp(&b.0));
        list
    }
}

#[derive(Clone, Copy)]
struct NbInfo {
    kind: CellKind,
    ceil: f32,
    floor_y: f32,
    seed: u32,
}

struct BuildCtx<'a> {
    edges: [u8; 4],
    doors: [Option<[f32; 2]>; 4],
    nbs: [Option<NbInfo>; 4],
    sign_pair: [&'static str; 2],
    posters: &'a mut [Option<PosterSlot>; 64],
    poster_free: &'a mut Vec<usize>,
    uv: UvLookup<'a>,
}

impl<'a> BuildCtx<'a> {
    fn poster(&mut self, c: &mut Cell, kind: u8, x: f32, z: f32) -> u8 {
        let Some(s) = self.poster_free.pop() else {
            return 0;
        };
        let k = c.poster_slots.len();
        self.posters[s] = Some(PosterSlot {
            cell_id: c.id,
            k,
            kind,
            pd: c.pd,
            x,
            z,
        });
        c.poster_slots.push(s);
        s as u8
    }

    fn prop(c: &mut Cell, prop_type: usize, x: f32, z: f32, yaw: f32) {
        let idx = prop_type.min(PROP_TYPES - 1);
        c.props.push(FloatProp {
            prop_type: idx,
            x,
            z,
            base_y: 0.0,
            yaw,
            h: PROP_H[idx],
            draft: PROP_DRAFT[idx],
        });
    }
}

impl World {
    /// What a hanging sign in cell `(i, j)` points at: the next side opening or turn on the path.
    fn sign_pick_for(&self, i: i32, j: i32) -> [&'static str; 2] {
        let Some(c) = self.cells.get(&(i, j)) else {
            return ["sign0U", "sign0U"];
        };
        if c.kind == CellKind::Gate || c.kind == CellKind::Plat {
            return ["platsign", "platsign"];
        }
        if c.tout < 0 {
            return ["sign0U", "sign0U"];
        }
        let hd = c.tout as usize;
        let rt = (hd + 1) & 3;
        let lt = (hd + 3) & 3;
        const BACK_LABS: [usize; 3] = [0, 3, 7];
        const DEF_LABS: [usize; 4] = [0, 3, 7, 5];
        const TURN_LABS: [usize; 4] = [1, 6, 8, 0];

        let mut cur_key = (i, j);
        for k in 0..3 {
            let Some(cur) = self.cells.get(&cur_key) else {
                break;
            };
            for sd in [rt, lt] {
                if let Some(kind) = cur.side[sd] {
                    if kind == StubKind::Dead {
                        continue;
                    }
                    let lab = match kind {
                        StubKind::Toilet => 4,
                        StubKind::Stairs => 5,
                        StubKind::Shop => 7,
                        _ => {
                            if (cur.id & 1) != 0 {
                                2
                            } else {
                                7
                            }
                        }
                    };
                    return [
                        sign_name(lab, if sd == rt { 'R' } else { 'L' }),
                        sign_name(BACK_LABS[(c.seed as usize) % 3], 'U'),
                    ];
                }
            }
            if k > 0
                && cur.tin >= 0
                && cur.tout >= 0
                && (((cur.tin as usize) + 2) & 3) != cur.tout as usize
            {
                let lab = TURN_LABS[(cur.id as usize) % 4];
                return [
                    sign_name(lab, if cur.tout as usize == rt { 'R' } else { 'L' }),
                    sign_name(BACK_LABS[(c.seed as usize) % 3], 'U'),
                ];
            }
            if cur.tout < 0 || (k > 0 && (((cur.tin as usize) + 2) & 3) != cur.tout as usize) {
                break;
            }
            let d = cur.tout as usize;
            let next_key = (cur.i + DIRS[d][0], cur.j + DIRS[d][1]);
            let Some(nx) = self.cells.get(&next_key) else {
                break;
            };
            if nx.tin < 0 {
                break;
            }
            cur_key = next_key;
        }
        [
            sign_name(DEF_LABS[(c.seed as usize) % 4], 'U'),
            sign_name(BACK_LABS[((c.seed >> 3) as usize) % 3], 'U'),
        ]
    }

    pub fn build(&mut self, i: i32, j: i32, atlas: &dyn AtlasRects) {
        if !self.cells.contains_key(&(i, j)) {
            return;
        }
        let slot = match self.cells.get(&(i, j)).and_then(|c| c.slot) {
            Some(s) => s,
            None => match self.free_slots.pop() {
                Some(s) => s,
                None => return,
            },
        };

        let mut edges = [0u8; 4];
        let mut doors = [None; 4];
        let mut nbs = [None; 4];
        for d in 0..4 {
            edges[d] = self.edge_of(i, j, d);
            doors[d] = self.door_of(i, j, d);
            let ni = i + DIRS[d][0];
            let nj = j + DIRS[d][1];
            if let Some(nc) = self.cells.get(&(ni, nj)) {
                nbs[d] = Some(NbInfo {
                    kind: nc.kind,
                    ceil: nc.ceil,
                    floor_y: nc.floor_y,
                    seed: nc.seed,
                });
            }
        }
        let sign_pair = self.sign_pick_for(i, j);

        let Some(mut c) = self.cells.remove(&(i, j)) else {
            return;
        };
        c.slot = Some(slot);
        for p in c.poster_slots.drain(..) {
            self.posters[p] = None;
            self.poster_free.push(p);
        }
        c.occ = None;
        c.has_sec = false;
        c.sec = [0.0; 4];
        c.props.clear();

        let tag = ((c.skin as i32) * 18 + (c.skin_amt * 17.0).round() as i32).clamp(0, 127) as i8;
        let odd_text = if c.skin == 3 && c.skin_amt > 0.3 {
            c.seed | 1
        } else {
            0
        };

        let base = slot * SLOT_V;
        let count = {
            let mut w = Writer::new(&mut self.verts[base..base + SLOT_V], tag);
            let mut ctx = BuildCtx {
                edges,
                doors,
                nbs,
                sign_pair,
                posters: &mut self.posters,
                poster_free: &mut self.poster_free,
                uv: UvLookup::new(atlas, odd_text),
            };
            let mut r = Mulberry32::new(c.seed);
            geom_cell(&mut w, &mut ctx, &mut c, &mut r);
            if c.skin_amt > 0.05 && (c.skin == 2 || c.skin == 3) {
                geom_plants(&mut w, &mut ctx, &mut c);
            }
            if c.skin_amt > 0.05 && c.skin == 1 {
                geom_rust(&mut w, &ctx, &c);
            }
            if c.skin_amt > 0.3 && c.skin == 5 {
                geom_old(&mut w, &mut ctx, &c);
            }
            w.n
        };

        self.slot_count[slot] = count;
        self.slot_cell[slot] = Some((c.i, c.j));
        c.built = true;
        c.dirty = false;
        c.written = true;
        self.write_stat(&c);
        self.cells.insert((i, j), c);
    }
}

#[allow(clippy::too_many_arguments)]
fn wall_rect(
    w: &mut Writer<'_>,
    f: &Frame,
    t0: f32,
    t1: f32,
    y0: f32,
    y1: f32,
    band: u8,
    c: &Cell,
    header: bool,
) {
    let p = [
        fp(f, t0, y0, 0.0),
        fp(f, t1, y0, 0.0),
        fp(f, t1, y1, 0.0),
        fp(f, t0, y1, 0.0),
    ];
    let p2 = if header {
        2
    } else if c.kind == CellKind::Toilet {
        3
    } else {
        0
    };
    w.quad(p, f.n, [mat::WALL, band, p2, 0], None);
}

fn geom_cell(w: &mut Writer<'_>, ctx: &mut BuildCtx<'_>, c: &mut Cell, r: &mut Mulberry32) {
    let x0 = c.i as f32 * CS;
    let x1 = x0 + CS;
    let z0 = c.j as f32 * CS;
    let z1 = z0 + CS;
    let cx = x0 + 2.0;
    let cz = z0 + 2.0;
    let h = c.ceil;
    let band = c.band;
    let stairs = c.kind == CellKind::Stairs;
    let pit = c.kind == CellKind::Pit;
    let fy = if pit { c.floor_y } else { 0.0 };

    // ---- floor
    if pit {
        geom_pit(w, ctx, c);
    } else if !stairs {
        let fkind = if matches!(c.kind, CellKind::Toilet | CellKind::Shop) {
            1
        } else {
            0
        };
        w.quad(
            [[x0, 0.0, z1], [x1, 0.0, z1], [x1, 0.0, z0], [x0, 0.0, z0]],
            [0.0, 1.0, 0.0],
            [mat::FLOOR, fkind, 0, 0],
            None,
        );
    } else {
        geom_stairs(w, c);
    }

    // ---- ceiling (slats run along the cell axis)
    let ckind = if matches!(c.kind, CellKind::Toilet | CellKind::Shop) {
        1
    } else {
        0
    };
    w.quad(
        [[x0, h, z0], [x1, h, z0], [x1, h, z1], [x0, h, z1]],
        [0.0, -1.0, 0.0],
        [mat::CEIL, c.axis, ckind, 0],
        None,
    );

    // ---- walls, doors, headers
    for d in 0..4 {
        let code = ctx.edges[d];
        let f = frame_of(c.i, c.j, d);
        let n = ctx.nbs[d];
        if code == 0 {
            if pit && c.plat.is_some_and(|pm| pm.mouth == d as i8) {
                geom_tunnel(w, ctx, c, &f);
                continue;
            }
            wall_rect(w, &f, 0.0, CS, fy, h, band, c, pit);
            if !pit {
                decor_wall(w, ctx, c, d, &f, r);
            } else {
                decor_pit_wall(w, ctx, c, d, &f, r);
            }
        } else if code == 2 {
            let door = ctx.doors[d].unwrap_or([0.0, 0.6]);
            let half = door[1];
            let shop_door =
                c.kind == CellKind::Shop || n.is_some_and(|nb| nb.kind == CellKind::Shop);
            let t0 = 2.0 - half;
            let t1 = 2.0 + half;
            let dh = if shop_door { 2.3 } else { 2.15 };
            wall_rect(w, &f, 0.0, t0, 0.0, h, band, c, false);
            wall_rect(w, &f, t1, CS, 0.0, h, band, c, false);
            wall_rect(w, &f, t0, t1, dh, h, band, c, false);
            // Jambs and lintel through the opening, drawn once by the cell that owns the edge.
            if d == 0 || d == 1 {
                let fr = [mat::METAL, pal::STEEL, 0, 0];
                w.wbox(
                    fbox(&f, t0 - 0.06, t0, 0.0, dh + 0.06, -0.08, 0.08),
                    |_, _, _| Some((fr, None)),
                );
                w.wbox(
                    fbox(&f, t1, t1 + 0.06, 0.0, dh + 0.06, -0.08, 0.08),
                    |_, _, _| Some((fr, None)),
                );
                w.wbox(fbox(&f, t0, t1, dh, dh + 0.06, -0.08, 0.08), |_, _, _| {
                    Some((fr, None))
                });
            }
            if let Some(nb) = n
                && matches!(nb.kind, CellKind::Toilet | CellKind::Shop)
                && c.kind != nb.kind
            {
                if nb.kind == CellKind::Toilet {
                    let t_uv = ctx.uv.auv("toilet", false);
                    w.fb(&f, 1.45, 2.55, 2.32, 2.68, 0.0, 0.07, |nx, ny, nz| {
                        if is_front(&f, nx, ny, nz) {
                            Some(([mat::ATLAS, 2, 0, 0], Some(t_uv)))
                        } else {
                            Some(([mat::METAL, pal::FRAME, 0, 0], None))
                        }
                    });
                } else {
                    let v = (nb.seed % 3) as usize;
                    let s_uv = ctx.uv.auv(shop_name(v), false);
                    w.fb(&f, 1.2, 2.8, dh + 0.1, dh + 0.42, 0.0, 0.1, |nx, ny, nz| {
                        if is_front(&f, nx, ny, nz) {
                            Some(([mat::ATLAS, 1, 0, 0], Some(s_uv)))
                        } else {
                            Some(([mat::METAL, pal::FRAME, 0, 0], None))
                        }
                    });
                    // Half-down shutter.
                    let sh = 0.55 + (nb.seed % 5) as f32 * 0.12;
                    let sh_uv = ctx.uv.auv("shutter", false);
                    w.fb(
                        &f,
                        t0 + 0.02,
                        t1 - 0.02,
                        dh - sh,
                        dh,
                        0.02,
                        0.07,
                        |nx, ny, nz| {
                            if ny != 0 {
                                Some(([mat::METAL, pal::STEEL, 0, 0], None))
                            } else if is_front(&f, nx, ny, nz) {
                                Some(([mat::ATLAS, 0, 0, 0], Some(sh_uv)))
                            } else {
                                Some(([mat::METAL, pal::STEEL, 0, 0], None))
                            }
                        },
                    );
                    w.fb(
                        &f,
                        t0 + 0.02,
                        t1 - 0.02,
                        dh - sh - 0.05,
                        dh - sh,
                        0.02,
                        0.09,
                        |_, _, _| Some(([mat::METAL, pal::FRAME, 0, 0], None)),
                    );
                }
            }
        } else if let Some(nb) = n
            && nb.ceil < h - 0.01
        {
            // Open to a lower neighbour: header strip from its ceiling up to ours.
            wall_rect(w, &f, 0.0, CS, nb.ceil, h, band, c, true);
        }

        // Platform edge: concrete face down into the track bed + warning strips.
        if code == 1
            && let Some(nb) = n
            && nb.kind == CellKind::Pit
            && c.kind == CellKind::Plat
        {
            let fnx = -(f.n[0] as i32);
            let fnz = -(f.n[2] as i32);
            w.wbox(
                fbox(&f, 0.0, CS, nb.floor_y, 0.0, 0.0, 0.1),
                |nx, ny, nz| {
                    if ny == 0 && nx == fnx && nz == fnz {
                        Some(([mat::WALL, band, 2, 0], None))
                    } else {
                        None
                    }
                },
            );
            w.wbox(fbox(&f, 0.0, CS, 0.0, 0.004, 0.62, 0.92), |_, ny, _| {
                if ny > 0 {
                    Some(([mat::TACT, 2, 0, 0], None))
                } else {
                    None
                }
            });
            w.wbox(fbox(&f, 0.0, CS, 0.0, 0.003, 0.30, 0.38), |_, ny, _| {
                if ny > 0 {
                    Some(([mat::METAL, pal::WHITE, 0, 0], None))
                } else {
                    None
                }
            });
            w.wbox(fbox(&f, 0.0, CS, 0.0, 0.002, 0.0, 0.18), |_, ny, _| {
                if ny > 0 {
                    Some(([mat::WALL, band, 2, 0], None))
                } else {
                    None
                }
            });
        }
    }

    // ---- tactile guide strip along the walked path
    if c.tin >= 0 || c.tout >= 0 {
        geom_tactile(w, c);
    }

    // ---- ceiling furniture
    geom_ceiling(w, ctx, c, r);

    // ---- hall/platform pillars
    if c.pillar {
        let p = 0.42;
        w.wbox([cx - p, 0.0, cz - p, cx + p, h, cz + p], |_nx, ny, _nz| {
            if ny != 0 {
                None
            } else {
                Some(([mat::WALL, band, 1, 0], None))
            }
        });
        let sr = pillar_name(c.station as usize);
        let p_uv = ctx.uv.auv(sr, false);
        w.wbox(
            [
                cx - p - 0.03,
                1.55,
                cz - p - 0.03,
                cx + p + 0.03,
                1.85,
                cz + p + 0.03,
            ],
            |_nx, ny, _nz| {
                if ny != 0 {
                    Some(([mat::METAL, pal::FRAME, 0, 0], None))
                } else {
                    Some(([mat::ATLAS, 0, 0, 0], Some(p_uv)))
                }
            },
        );
        c.occ = Some([cx - p, cz - p, cx + p, cz + p, h]);
    }

    if c.kind == CellKind::Toilet {
        geom_toilet(w, c);
    }
    if c.kind == CellKind::Shop {
        geom_shop(w, ctx, c, r);
    }
    if c.kind == CellKind::Gate {
        geom_gate(w, ctx, c);
    }
    if c.desk.is_some() {
        geom_desk(w, ctx, c, r);
    }

    // Stray bin or caution board standing out in the passage.
    if matches!(c.kind, CellKind::Corr | CellKind::Hall | CellKind::Plat)
        && c.occ.is_none()
        && r.next_f32() < 0.16
    {
        let side = if c.axis == 0 {
            if r.next_f32() < 0.5 { 1 } else { 3 }
        } else if r.next_f32() < 0.5 {
            0
        } else {
            2
        };
        if ctx.edges[side] == 0 {
            let f = frame_of(c.i, c.j, side);
            let t = 0.5 + r.next_f32() * 3.0;
            let p = fp(&f, t, 0.0, 0.32);
            let ty = if r.next_f32() < 0.8 {
                r.next_usize(3)
            } else {
                3
            };
            let yaw = f.n[2].atan2(f.n[0]) + (r.next_f32() - 0.5) * 0.3;
            BuildCtx::prop(c, ty, p[0], p[2], yaw);
        }
    }
}

fn geom_rust(w: &mut Writer<'_>, ctx: &BuildCtx<'_>, c: &Cell) {
    let mut r = Mulberry32::new(c.seed ^ 0x007A_3D11);
    let a = c.skin_amt;
    if !matches!(c.kind, CellKind::Corr | CellKind::Hall | CellKind::Plat) {
        return;
    }
    let h = c.ceil;
    let pipe = [mat::METAL, pal::STEEL, 3, 0];
    let brk = [mat::METAL, pal::FRAME, 3, 0];
    for (d, &edge) in ctx.edges.iter().enumerate() {
        if edge != 0 || r.next_f32() > 0.6 * a || w.n > SLOT_V - 120 {
            continue;
        }
        let f = frame_of(c.i, c.j, d);
        let y1 = h - 0.3;
        let y2 = h - 0.5;
        w.fb(&f, 0.0, CS, y1 - 0.1, y1, 0.05, 0.15, |nx, ny, nz| {
            if ny < 0 || is_front(&f, nx, ny, nz) || ny > 0 {
                Some((pipe, None))
            } else {
                None
            }
        });
        if r.next_f32() < 0.6 {
            w.fb(&f, 0.0, CS, y2 - 0.07, y2, 0.06, 0.13, |nx, ny, nz| {
                if ny < 0 || is_front(&f, nx, ny, nz) || ny > 0 {
                    Some((pipe, None))
                } else {
                    None
                }
            });
        }
        for t in [1.0f32, 3.0] {
            w.fb(
                &f,
                t - 0.03,
                t + 0.03,
                y2 - 0.1,
                y1 + 0.02,
                0.0,
                0.17,
                |_nx, ny, _nz| if ny == 0 { Some((brk, None)) } else { None },
            );
        }
    }
    // One ceiling panel came away and hangs from its far edge.
    if c.kind != CellKind::Plat && r.next_f32() < 0.3 * a && w.n < SLOT_V - 20 {
        let x0 = c.i as f32 * CS;
        let z0 = c.j as f32 * CS;
        let along = c.axis == 0;
        let s = if r.next_f32() < 0.5 { 0.35 } else { 2.85 };
        let drop = 0.45 + r.next_f32() * 0.35;
        let len = 0.8;
        let mt = [mat::CEIL, c.axis, 0, 0];
        let mut p = if along {
            let z = z0 + s;
            let xa = x0 + 0.6 + r.next_f32() * 2.0;
            [
                [xa, h - 0.01, z],
                [xa + len, h - 0.01, z],
                [xa + len, h - drop, z + 0.6],
                [xa, h - drop, z + 0.6],
            ]
        } else {
            let x = x0 + s;
            let za = z0 + 0.6 + r.next_f32() * 2.0;
            [
                [x, h - 0.01, za + len],
                [x, h - 0.01, za],
                [x + 0.6, h - drop, za],
                [x + 0.6, h - drop, za + len],
            ]
        };
        let e1 = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
        let e2 = [p[3][0] - p[0][0], p[3][1] - p[0][1], p[3][2] - p[0][2]];
        let mut n = [
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ];
        let nl = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-6);
        n = [n[0] / nl, n[1] / nl, n[2] / nl];
        if n[1] > 0.0 {
            p.reverse();
            n = [-n[0], -n[1], -n[2]];
        }
        w.quad(p, n, mt, None);
        w.quad([p[1], p[0], p[3], p[2]], [-n[0], -n[1], -n[2]], mt, None);
    }
}

fn geom_old(w: &mut Writer<'_>, ctx: &mut BuildCtx<'_>, c: &Cell) {
    let mut r = Mulberry32::new(c.seed ^ 0x002B_19F3);
    if c.kind != CellKind::Corr || r.next_f32() > 0.3 || w.n > SLOT_V - 40 {
        return;
    }
    let y1 = (c.ceil - 0.15).min(2.85);
    let y0 = y1 - 0.46;
    for d in 0..4 {
        if ctx.edges[d] != 0 {
            continue;
        }
        let f = frame_of(c.i, c.j, d);
        let c_uv = ctx.uv.auv("clock", false);
        w.fb(&f, 1.77, 2.23, y0, y1, 0.0, 0.06, |nx, ny, nz| {
            if is_front(&f, nx, ny, nz) {
                Some(([mat::ATLAS, 0, 0, 0], Some(c_uv)))
            } else {
                Some(([mat::METAL, pal::FRAME, 0, 0], None))
            }
        });
        return;
    }
}

#[allow(clippy::too_many_arguments)]
fn plant_x(
    w: &mut Writer<'_>,
    ctx: &mut BuildCtx<'_>,
    x: f32,
    y: f32,
    z: f32,
    wd: f32,
    ht: f32,
    name: &str,
    glow: bool,
) {
    if w.n > SLOT_V - 40 {
        return;
    }
    let uv = ctx.uv.auv(name, false);
    let uf = ctx.uv.auv(name, true);
    let h = wd * 0.5;
    let mt = [mat::PLANT, if glow { 1 } else { 0 }, 0, 0];
    w.quad(
        [
            [x - h, y, z],
            [x + h, y, z],
            [x + h, y + ht, z],
            [x - h, y + ht, z],
        ],
        [0.0, 0.0, 1.0],
        mt,
        Some(uv),
    );
    w.quad(
        [
            [x + h, y, z],
            [x - h, y, z],
            [x - h, y + ht, z],
            [x + h, y + ht, z],
        ],
        [0.0, 0.0, -1.0],
        mt,
        Some(uf),
    );
    w.quad(
        [
            [x, y, z + h],
            [x, y, z - h],
            [x, y + ht, z - h],
            [x, y + ht, z + h],
        ],
        [1.0, 0.0, 0.0],
        mt,
        Some(uv),
    );
    w.quad(
        [
            [x, y, z - h],
            [x, y, z + h],
            [x, y + ht, z + h],
            [x, y + ht, z - h],
        ],
        [-1.0, 0.0, 0.0],
        mt,
        Some(uf),
    );
}

fn geom_plants(w: &mut Writer<'_>, ctx: &mut BuildCtx<'_>, c: &mut Cell) {
    let mut r = Mulberry32::new(c.seed ^ 0x0051_ED27);
    let fy = if c.kind == CellKind::Pit {
        c.floor_y
    } else {
        0.0
    };
    let dark = c.skin == 3;
    let a = c.skin_amt;
    if c.kind == CellKind::Stairs {
        return;
    }
    let indoor = matches!(c.kind, CellKind::Shop | CellKind::Toilet);
    let mut walls = Vec::with_capacity(4);
    for (d, &edge) in ctx.edges.iter().enumerate() {
        if edge == 0 && !(c.kind == CellKind::Pit && c.plat.is_some_and(|pm| pm.mouth == d as i8)) {
            walls.push(d);
        }
    }

    let tuft =
        |w: &mut Writer<'_>, ctx: &mut BuildCtx<'_>, r: &mut Mulberry32, x: f32, z: f32, s: f32| {
            let fl = r.next_f32() < 0.28;
            if dark {
                let sz = 0.7 * s * (0.75 + r.next_f32() * 0.6);
                let nm = root_name(r.next_usize(3));
                plant_x(w, ctx, x, fy, z, sz, sz * 0.9, nm, false);
                return;
            }
            let nm = if fl {
                flower_name(r.next_usize(3))
            } else {
                grass_name(r.next_usize(3))
            };
            let sz = (if fl { 0.55 } else { 0.5 }) * s * (0.75 + r.next_f32() * 0.55);
            plant_x(
                w,
                ctx,
                x,
                fy,
                z,
                sz,
                sz * if fl { 1.14 } else { 1.0 },
                nm,
                false,
            );
        };

    // Tree first so it gets room in the vertex budget.
    let tree_prob = a
        * (if dark { 0.3 } else { 1.0 })
        * if matches!(c.kind, CellKind::Hall | CellKind::Plat | CellKind::Pit) {
            0.24
        } else {
            0.11
        };
    if !indoor && c.kind != CellKind::Gate && !walls.is_empty() && r.next_f32() < tree_prob {
        let d = walls[r.next_usize(walls.len())];
        let f = frame_of(c.i, c.j, d);
        let p = fp(&f, 0.9 + r.next_f32() * 2.2, 0.0, 0.55 + r.next_f32() * 0.2);
        let ht = (c.ceil - fy - 0.06).min(2.2 + r.next_f32() * 0.7);
        let tname = if dark {
            roottree_name(r.next_usize(2))
        } else {
            tree_name(r.next_usize(2))
        };
        plant_x(w, ctx, p[0], fy, p[2], ht * 0.75, ht, tname, false);
        for _ in 0..2 {
            let tx = p[0] + (r.next_f32() - 0.5) * 0.7;
            let tz = p[2] + (r.next_f32() - 0.5) * 0.7;
            tuft(w, ctx, &mut r, tx, tz, 1.0);
        }
    }

    for &d in &walls {
        let f = frame_of(c.i, c.j, d);
        let base_n = (if indoor { 0 } else { 1 }) + r.next_i32(3);
        let n = (base_n as f32 * a + if dark { a } else { 0.0 }).round() as i32;
        for _ in 0..n {
            let p = fp(&f, 0.3 + r.next_f32() * 3.4, 0.0, 0.1 + r.next_f32() * 0.18);
            tuft(w, ctx, &mut r, p[0], p[2], 1.0);
        }
        if r.next_f32() < (if dark { 0.7 } else { 0.38 }) * a && c.kind != CellKind::Pit {
            let t0 = r.next_f32() * 3.0;
            let t1 = (t0 + 0.6 + r.next_f32() * 0.6).min(4.0);
            let h = c.ceil - 0.02;
            let len = 0.9 + r.next_f32() * 1.3;
            let pa = fp(&f, t0, 0.0, 0.085);
            let pb = fp(&f, t1, 0.0, 0.085);
            if w.n < SLOT_V - 10 {
                let vname = if dark {
                    vein_name(r.next_usize(2))
                } else {
                    vine_name(r.next_usize(2))
                };
                let vuv = ctx.uv.auv(vname, false);
                w.quad(
                    [
                        [pa[0], h - len, pa[2]],
                        [pb[0], h - len, pb[2]],
                        [pb[0], h, pb[2]],
                        [pa[0], h, pa[2]],
                    ],
                    f.n,
                    [mat::PLANT, 0, 0, 0],
                    Some(vuv),
                );
            }
        }
    }

    if !dark {
        // Glowing mushrooms at the foot of a wall; the first cluster lights the cell faintly.
        for &d in &walls {
            if r.next_f32() > 0.32 * a || w.n > SLOT_V - 60 {
                continue;
            }
            let f = frame_of(c.i, c.j, d);
            let t = 0.4 + r.next_f32() * 3.2;
            let k = 1 + r.next_i32(3);
            for _ in 0..k {
                let p = fp(
                    &f,
                    t + (r.next_f32() - 0.5) * 0.6,
                    0.0,
                    0.1 + r.next_f32() * 0.18,
                );
                let sz = 0.26 + r.next_f32() * 0.2;
                let sname = shroom_name(r.next_usize(3));
                plant_x(w, ctx, p[0], fy, p[2], sz, sz * 0.88, sname, true);
            }
            if !c.has_sec {
                let p = fp(&f, t, 0.0, 0.3);
                c.has_sec = true;
                c.sec = [p[0], fy + 0.3, p[2], 5.0];
            }
        }
    } else if c.pillar && w.n < SLOT_V - 80 {
        let cx = c.i as f32 * CS + 2.0;
        let cz = c.j as f32 * CS + 2.0;
        let p = 0.435;
        let h = c.ceil;
        const FACES: [[f32; 2]; 4] = [[1.0, 0.0], [-1.0, 0.0], [0.0, 1.0], [0.0, -1.0]];
        for [nx, nz] in FACES {
            let fx = cx + nx * p;
            let fz = cz + nz * p;
            let tx = -nz * p;
            let tz = nx * p;
            let mt = [mat::PLANT, 0, 0, 0];
            let hb = 1.1 + r.next_f32() * 0.6;
            let ht = 0.9 + r.next_f32() * 0.5;
            let ruv = ctx.uv.auv(roottree_name(r.next_usize(2)), false);
            w.quad(
                [
                    [fx + tx, fy, fz + tz],
                    [fx - tx, fy, fz - tz],
                    [fx - tx, fy + hb, fz - tz],
                    [fx + tx, fy + hb, fz + tz],
                ],
                [nx, 0.0, nz],
                mt,
                Some(ruv),
            );
            let vuv = ctx.uv.auv(vein_name(r.next_usize(2)), false);
            w.quad(
                [
                    [fx + tx, h - ht, fz + tz],
                    [fx - tx, h - ht, fz - tz],
                    [fx - tx, h, fz - tz],
                    [fx + tx, h, fz + tz],
                ],
                [nx, 0.0, nz],
                mt,
                Some(vuv),
            );
        }
    }

    // Weeds pushing up through the floor, off the walked line.
    let nf_base = if c.kind == CellKind::Pit {
        3
    } else if r.next_f32() < 0.5 {
        1 + r.next_i32(2)
    } else {
        0
    };
    let nf = (nf_base as f32 * a).round() as i32;
    let x0 = c.i as f32 * CS;
    let z0 = c.j as f32 * CS;
    for _ in 0..nf {
        let x = x0 + 0.4 + r.next_f32() * 3.2;
        let z = z0 + 0.4 + r.next_f32() * 3.2;
        if (x - x0 - 2.0).hypot(z - z0 - 2.0) < 0.9 {
            continue;
        }
        tuft(w, ctx, &mut r, x, z, 0.8);
    }
}

fn geom_tactile(w: &mut Writer<'_>, c: &Cell) {
    let y = 0.004;
    let hw = 0.16;
    let cx = c.i as f32 * CS + 2.0;
    let cz = c.j as f32 * CS + 2.0;
    let turn = c.tin >= 0 && c.tout >= 0 && (((c.tin as usize) + 2) & 3) != c.tout as usize;
    let mut arms = [0usize; 2];
    let mut n_arms = 0usize;
    if c.tin >= 0 {
        arms[n_arms] = c.tin as usize;
        n_arms += 1;
    }
    if c.tout >= 0 {
        arms[n_arms] = c.tout as usize;
        n_arms += 1;
    }
    for &d in &arms[..n_arms] {
        let dv = DIRS[d];
        let s0 = if turn { 0.32 } else { 0.0 };
        let s1 = 2.0;
        let ax = dv[0] != 0;
        let (a0, a1, b0, b1) = if ax {
            (
                cx + dv[0] as f32 * s0,
                cx + dv[0] as f32 * s1,
                cz - hw,
                cz + hw,
            )
        } else {
            (
                cz + dv[1] as f32 * s0,
                cz + dv[1] as f32 * s1,
                cx - hw,
                cx + hw,
            )
        };
        let lo = a0.min(a1);
        let hi = a0.max(a1);
        if hi - lo < 1e-3 {
            continue;
        }
        if ax {
            w.quad(
                [[lo, y, b1], [hi, y, b1], [hi, y, b0], [lo, y, b0]],
                [0.0, 1.0, 0.0],
                [mat::TACT, 0, 0, 0],
                None,
            );
        } else {
            w.quad(
                [[b0, y, hi], [b1, y, hi], [b1, y, lo], [b0, y, lo]],
                [0.0, 1.0, 0.0],
                [mat::TACT, 1, 0, 0],
                None,
            );
        }
    }
    if turn {
        let q = 0.32;
        w.quad(
            [
                [cx - q, y, cz + q],
                [cx + q, y, cz + q],
                [cx + q, y, cz - q],
                [cx - q, y, cz - q],
            ],
            [0.0, 1.0, 0.0],
            [mat::TACT, 2, 0, 0],
            None,
        );
    }
}

fn geom_ceiling(w: &mut Writer<'_>, ctx: &mut BuildCtx<'_>, c: &Cell, r: &mut Mulberry32) {
    let h = c.ceil;
    let cx = c.i as f32 * CS + 2.0;
    let cz = c.j as f32 * CS + 2.0;
    let ax = c.axis == 0;
    let white = [mat::METAL, pal::WHITE, 0, 0];

    if c.light {
        let len = 0.66;
        let wd = 0.13;
        let fh = 0.085;
        let (bx0, bx1) = if ax {
            (cx - len, cx + len)
        } else {
            (cx - wd, cx + wd)
        };
        let (bz0, bz1) = if ax {
            (cz - wd, cz + wd)
        } else {
            (cz - len, cz + len)
        };
        w.wbox([bx0, h - fh, bz0, bx1, h, bz1], |_nx, ny, _nz| {
            if ny < 0 {
                Some(([mat::FIXT, c.axis, 0, 0], Some([0.0, 0.0, 1.0, 1.0])))
            } else if ny > 0 {
                None
            } else {
                Some((white, None))
            }
        });
    }

    let is_path = c.tin >= 0 && c.tout >= 0;
    let straight = is_path && (((c.tin as usize) + 2) & 3) == c.tout as usize;
    let want = c.kind == CellKind::Gate
        || (c.kind == CellKind::Plat && c.plat.is_some_and(|pm| pm.a == 2 || pm.a == 5))
        || (c.kind == CellKind::Corr && c.stub.is_none() && r.next_f32() < 0.34);

    if straight && want {
        let [front, back] = ctx.sign_pair;
        let fwd = DIRS[c.tout as usize];
        let off = if c.kind == CellKind::Gate { -0.9 } else { 1.25 };
        let sx = cx + fwd[0] as f32 * off;
        let sz = cz + fwd[1] as f32 * off;
        let half = 0.88;
        let th = 0.06;
        let y0 = h.min(3.0) - 0.78 + if h > 3.2 { 0.25 } else { 0.0 };
        let y1 = y0 + 0.38;
        let (x0, x1, z0, z1) = if ax {
            (sx - th, sx + th, sz - half, sz + half)
        } else {
            (sx - half, sx + half, sz - th, sz + th)
        };
        let fx = -fwd[0];
        let fz = -fwd[1];
        let f_uv = ctx.uv.auv(front, false);
        let b_uv = ctx.uv.auv(back, false);
        w.wbox([x0, y0, z0, x1, y1, z1], |nx, ny, nz| {
            if ny != 0 {
                Some(([mat::METAL, pal::FRAME, 0, 0], None))
            } else if nx == fx && nz == fz {
                Some(([mat::ATLAS, 3, 0, 0], Some(f_uv)))
            } else if nx == -fx && nz == -fz {
                Some(([mat::ATLAS, 3, 0, 0], Some(b_uv)))
            } else {
                Some(([mat::METAL, pal::FRAME, 0, 0], None))
            }
        });
        let rod = 0.015;
        for k in [-0.6f32, 0.6] {
            let rx = if ax { sx } else { sx + k };
            let rz = if ax { sz + k } else { sz };
            w.wbox(
                [rx - rod, y1, rz - rod, rx + rod, h, rz + rod],
                |_nx, ny, _nz| {
                    if ny != 0 {
                        None
                    } else {
                        Some(([mat::METAL, pal::STEEL, 0, 0], None))
                    }
                },
            );
        }
    }

    // Smoke detector / speaker.
    if r.next_f32() < 0.5 {
        let ox = (r.next_f32() - 0.5) * 2.4;
        let oz = (r.next_f32() - 0.5) * 2.4;
        let px = if ax {
            cx + ox
        } else {
            cx + if r.next_f32() < 0.5 { -1.2 } else { 1.2 }
        };
        let pz = if ax {
            cz + if r.next_f32() < 0.5 { -1.2 } else { 1.2 }
        } else {
            cz + oz
        };
        w.wbox(
            [px - 0.09, h - 0.04, pz - 0.09, px + 0.09, h, pz + 0.09],
            |_nx, ny, _nz| if ny > 0 { None } else { Some((white, None)) },
        );
    }

    // Corner green emergency exit sign pointing into the turn.
    if is_path && !straight {
        let m = ((c.tin as usize) + 2) & 3;
        let fwd = DIRS[m];
        let right = c.tout as usize == ((m + 1) & 3);
        let ax2 = fwd[0] != 0;
        let sx = cx + fwd[0] as f32 * 1.2;
        let sz = cz + fwd[1] as f32 * 1.2;
        let half = 0.28;
        let th = 0.03;
        let y0 = h - 0.36;
        let y1 = h - 0.16;
        let bx = if ax2 {
            [sx - th, y0, sz - half, sx + th, y1, sz + half]
        } else {
            [sx - half, y0, sz - th, sx + half, y1, sz + th]
        };
        let fx = -fwd[0];
        let fz = -fwd[1];
        let e_uv = ctx.uv.auv("exit", !right);
        w.wbox(bx, |nx, ny, nz| {
            if ny == 0 && nx == fx && nz == fz {
                Some(([mat::ATLAS, 3, 1, 0], Some(e_uv)))
            } else {
                Some((white, None))
            }
        });
        let rod = 0.012;
        for k in [-0.2f32, 0.2] {
            let rx = if ax2 { sx } else { sx + k };
            let rz = if ax2 { sz + k } else { sz };
            w.wbox(
                [rx - rod, y1, rz - rod, rx + rod, h, rz + rod],
                |_nx, ny, _nz| {
                    if ny != 0 {
                        None
                    } else {
                        Some(([mat::METAL, pal::STEEL, 0, 0], None))
                    }
                },
            );
        }
    }
}

fn geom_stairs(w: &mut Writer<'_>, c: &mut Cell) {
    let Some(st) = c.stub else {
        return;
    };
    let sd = st.sd;
    let dv = DIRS[sd];
    let ax = dv[0] != 0;
    let base = if ax {
        if dv[0] > 0 {
            c.i as f32 * CS
        } else {
            (c.i + 1) as f32 * CS
        }
    } else if dv[1] > 0 {
        c.j as f32 * CS
    } else {
        (c.j + 1) as f32 * CS
    };
    let sgn = if ax { dv[0] as f32 } else { dv[1] as f32 };
    let s0 = if ax { c.j as f32 * CS } else { c.i as f32 * CS };
    let s1 = s0 + CS;
    let rise = 0.17f32;
    let tread = 0.3f32;
    let y_start = if st.depth == 1 { 0.0 } else { 12.0 * rise };
    let a_start = if st.depth == 1 { 0.4 } else { 0.0 };
    let steps = if st.depth == 1 { 12 } else { 6 };

    let pt = |a: f32, y: f32, s: f32| -> [f32; 3] {
        if ax {
            [base + sgn * a, y, s]
        } else {
            [s, y, base + sgn * a]
        }
    };
    let up = |w: &mut Writer<'_>, a0: f32, a1: f32, y: f32, mt: [u8; 4]| {
        let lo = a0.min(a1);
        let hi = a0.max(a1);
        let mut p = [pt(lo, y, s0), pt(hi, y, s0), pt(hi, y, s1), pt(lo, y, s1)];
        let e1 = [p[1][0] - p[0][0], p[1][2] - p[0][2]];
        let e2 = [p[3][0] - p[0][0], p[3][2] - p[0][2]];
        if e1[0] * e2[1] - e1[1] * e2[0] > 0.0 {
            p.reverse();
        }
        w.quad(p, [0.0, 1.0, 0.0], mt, None);
    };
    let riser = |w: &mut Writer<'_>, a: f32, y0: f32, y1: f32| {
        let n = [-(dv[0] as f32), 0.0, -(dv[1] as f32)];
        let mut p = [pt(a, y0, s0), pt(a, y0, s1), pt(a, y1, s1), pt(a, y1, s0)];
        let e1 = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
        let e2 = [p[3][0] - p[0][0], p[3][1] - p[0][1], p[3][2] - p[0][2]];
        let cr = [
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ];
        if cr[0] * n[0] + cr[2] * n[2] < 0.0 {
            p.reverse();
        }
        w.quad(p, n, [mat::METAL, pal::STEEL, 0, 0], None);
    };

    if a_start > 0.0 {
        up(w, 0.0, a_start, y_start, [mat::FLOOR, 0, 0, 0]);
    }
    let mut a = a_start;
    let mut y = y_start;
    for _ in 0..steps {
        riser(w, a, y, y + rise);
        y += rise;
        up(w, a, a + 0.05, y, [mat::METAL, pal::NOSE, 0, 0]);
        up(w, a + 0.05, a + tread, y, [mat::FLOOR, 2, 0, 0]);
        a += tread;
    }
    if a < CS - 1e-3 {
        up(w, a, CS, y, [mat::FLOOR, 0, 0, 0]);
    }

    // Handrails on both side walls.
    let y_top0 = y_start + 0.9;
    let y_a = |aa: f32| y_start + (aa - a_start).max(0.0) / tread * rise + 0.9;
    let a_end = CS.min(a_start + steps as f32 * tread);
    for s_edge in [s0 + 0.06, s1 - 0.06] {
        w.bar(
            pt(a_start, y_top0, s_edge),
            pt(a_end, y_a(a_end), s_edge),
            0.05,
            [mat::METAL, pal::STEEL, 0, 0],
        );
        if a_end < CS - 0.05 {
            w.bar(
                pt(a_end, y_a(a_end), s_edge),
                pt(CS - 0.05, y_a(a_end), s_edge),
                0.05,
                [mat::METAL, pal::STEEL, 0, 0],
            );
        }
    }
    c.top_y = y;
}

fn geom_toilet(w: &mut Writer<'_>, c: &Cell) {
    let Some(st) = c.stub else {
        return;
    };
    let f = frame_of(c.i, c.j, st.sd);
    let white = [mat::METAL, pal::WHITE, 0, 0];
    for k in 0..3 {
        let t = 0.8 + k as f32 * 1.2;
        w.fb(&f, t - 0.28, t + 0.28, 0.72, 0.86, 0.0, 0.5, |_, _, _| {
            Some((white, None))
        });
        w.fb(&f, t - 0.1, t + 0.1, 0.0, 0.72, 0.0, 0.3, |_, _, _| {
            Some((white, None))
        });
    }
    w.fb(&f, 0.4, 3.6, 1.15, 1.95, 0.0, 0.02, |_, _, _| {
        Some(([mat::METAL, pal::STEEL, 1, 0], None))
    });
}

fn geom_pit(w: &mut Writer<'_>, ctx: &mut BuildCtx<'_>, c: &mut Cell) {
    let Some(pm) = c.plat else {
        return;
    };
    let y = c.floor_y;
    let x0 = c.i as f32 * CS;
    let z0 = c.j as f32 * CS;
    let x1 = x0 + CS;
    let z1 = z0 + CS;
    w.quad(
        [[x0, y, z1], [x1, y, z1], [x1, y, z0], [x0, y, z0]],
        [0.0, 1.0, 0.0],
        [mat::BALLAST, 0, 0, 0],
        None,
    );
    let f = frame_of(c.i, c.j, pm.toward);
    let mid = 2.05;
    let conc = [mat::WALL, c.band, 2, 0];
    let rail = [mat::METAL, pal::STEEL, 0, 0];
    for k in 0..7 {
        let t = 0.29 + k as f32 * 0.57;
        w.wbox(
            fbox(&f, t - 0.11, t + 0.11, y, y + 0.12, mid - 1.2, mid + 1.2),
            |_nx, ny, _nz| if ny < 0 { None } else { Some((conc, None)) },
        );
    }
    for s in [-0.72f32, 0.72] {
        w.wbox(
            fbox(
                &f,
                0.0,
                CS,
                y + 0.12,
                y + 0.27,
                mid + s - 0.035,
                mid + s + 0.035,
            ),
            |_nx, ny, _nz| if ny < 0 { None } else { Some((rail, None)) },
        );
    }
    // Dark gutter under the platform lip.
    w.wbox(fbox(&f, 0.0, CS, y, y + 0.02, 0.0, 0.32), |_, ny, _| {
        if ny > 0 {
            Some(([mat::METAL, pal::FRAME, 0, 0], None))
        } else {
            None
        }
    });

    if pm.train {
        let dm = pm.mouth;
        let t0 = 0.0;
        let t1 = CS;
        let ext = if dm >= 0 {
            let dmv = DIRS[dm as usize];
            if f.r[0] as i32 == dmv[0] && f.r[2] as i32 == dmv[1] {
                1
            } else {
                -1
            }
        } else {
            0
        };
        let dark = [mat::METAL, pal::FRAME, 0, 0];
        let roof = [mat::METAL, pal::STEEL, 0, 0];
        let tr_uv = ctx.uv.auv("train", false);
        let fnx = -(f.n[0] as i32);
        let fnz = -(f.n[2] as i32);
        w.wbox(fbox(&f, t0, t1, -0.28, 2.72, 0.4, 3.0), |nx, ny, nz| {
            if ny == 0 && nx == fnx && nz == fnz {
                Some(([mat::ATLAS, 3, 1, 0], Some(tr_uv)))
            } else if ny < 0 {
                None
            } else if ny > 0 {
                Some((roof, None))
            } else {
                Some((dark, None))
            }
        });
        w.wbox(fbox(&f, t0, t1, y + 0.45, -0.28, 0.5, 2.9), |_, ny, _| {
            if ny != 0 { None } else { Some((dark, None)) }
        });
        w.wbox(fbox(&f, t0, t1, 2.72, 2.9, 0.55, 2.85), |_, ny, _| {
            if ny < 0 { None } else { Some((dark, None)) }
        });
        if ext != 0 {
            let (a, b) = if ext > 0 { (CS, CS + 2.9) } else { (-2.9, 0.0) };
            w.wbox(fbox(&f, a, b, y + 0.45, 2.9, 0.45, 2.95), |_, ny, _| {
                if ny < 0 { None } else { Some((dark, None)) }
            });
        }
        let bb = fbox(&f, t0, t1, 0.0, 2.9, 0.4, 3.0);
        c.occ = Some([bb[0], bb[2], bb[3], bb[5], 2.9]);
        let l = fp(&f, 2.0, 1.5, -0.25);
        c.has_sec = true;
        c.sec = [l[0], 1.5, l[2], 4.0];
    }
}

fn geom_tunnel(w: &mut Writer<'_>, ctx: &mut BuildCtx<'_>, c: &mut Cell, f: &Frame) {
    let fy = c.floor_y;
    let h = c.ceil;
    let band = c.band;
    let a = 0.35;
    let b = 3.65;
    let top = 3.0;
    let deep = -4.0;
    wall_rect(w, f, 0.0, a, fy, h, band, c, true);
    wall_rect(w, f, b, CS, fy, h, band, c, true);
    wall_rect(w, f, a, b, top, h, band, c, true);
    let conc = [mat::WALL, band, 2, 0];
    let rx = f.r[0] as i32;
    let rz = f.r[2] as i32;
    let fnx = f.n[0] as i32;
    let fnz = f.n[2] as i32;
    w.wbox(fbox(f, a - 0.1, a, fy, top, deep, 0.0), |nx, ny, nz| {
        if ny == 0 && nx == rx && nz == rz {
            Some((conc, None))
        } else {
            None
        }
    });
    w.wbox(fbox(f, b, b + 0.1, fy, top, deep, 0.0), |nx, ny, nz| {
        if ny == 0 && nx == -rx && nz == -rz {
            Some((conc, None))
        } else {
            None
        }
    });
    w.wbox(fbox(f, a, b, top, top + 0.1, deep, 0.0), |_, ny, _| {
        if ny < 0 { Some((conc, None)) } else { None }
    });
    w.wbox(fbox(f, a, b, fy, top, deep - 0.1, deep), |nx, ny, nz| {
        if ny == 0 && nx == fnx && nz == fnz {
            Some(([mat::METAL, pal::FRAME, 0, 0], None))
        } else {
            None
        }
    });
    w.wbox(fbox(f, a, b, fy - 0.1, fy, deep, 0.0), |_, ny, _| {
        if ny > 0 {
            Some(([mat::BALLAST, 0, 0, 0], None))
        } else {
            None
        }
    });
    // Signal head on the wall beside the mouth.
    let s_uv = ctx.uv.auv("signal", false);
    w.fb(f, b + 0.05, b + 0.27, 1.6, 2.04, 0.0, 0.1, |nx, ny, nz| {
        if is_front(f, nx, ny, nz) {
            Some(([mat::ATLAS, 3, 1, 0], Some(s_uv)))
        } else {
            Some(([mat::METAL, pal::FRAME, 0, 0], None))
        }
    });
    if !c.has_sec {
        let l = fp(f, b + 0.16, 1.9, 0.35);
        c.has_sec = true;
        c.sec = [l[0], 1.9, l[2], 3.0];
    }
}

fn decor_pit_wall(
    w: &mut Writer<'_>,
    ctx: &mut BuildCtx<'_>,
    c: &mut Cell,
    d: usize,
    f: &Frame,
    r: &mut Mulberry32,
) {
    let Some(pm) = c.plat else {
        return;
    };
    if d != ((pm.toward + 2) & 3) {
        return;
    }
    let fy = c.floor_y;
    if r.next_f32() < 0.75 {
        let frame = [mat::METAL, pal::FRAME, 0, 0];
        for [t0, t1] in [[0.45f32, 1.9], [2.1, 3.55]] {
            let mid = fp(f, (t0 + t1) * 0.5, 0.0, 0.0);
            let s = ctx.poster(c, 0, mid[0], mid[2]);
            w.fb(f, t0 - 0.05, t1 + 0.05, 0.75, 2.3, 0.0, 0.04, |_, _, _| {
                Some((frame, None))
            });
            w.fb(f, t0, t1, 0.8, 2.25, 0.04, 0.06, |nx, ny, nz| {
                if is_front(f, nx, ny, nz) {
                    Some(([mat::POSTER, s, 0, 0], None))
                } else {
                    None
                }
            });
        }
    }
    w.fb(f, 0.0, CS, 3.25, 3.32, 0.0, 0.28, |_, _, _| {
        Some(([mat::METAL, pal::STEEL, 0, 0], None))
    });
    if (pm.a & 1) == 0 {
        w.fb(f, 0.0, 0.22, fy, c.ceil, 0.0, 0.16, |_, _, _| {
            Some(([mat::WALL, c.band, 2, 0], None))
        });
    }
}

fn geom_gate(w: &mut Writer<'_>, ctx: &mut BuildCtx<'_>, c: &Cell) {
    let cx = c.i as f32 * CS + 2.0;
    let cz = c.j as f32 * CS + 2.0;
    let x0 = c.i as f32 * CS;
    let z0 = c.j as f32 * CS;
    let g_uv = ctx.uv.auv("gate", false);
    let body = [mat::METAL, pal::VWHITE, 0, 0];
    let end = [mat::METAL, pal::FRAME, 0, 0];
    let len = 0.62;
    let wd = 0.11;
    let hh = 1.0;
    for s in [0.42f32, 1.18, 2.82, 3.58] {
        let (bx0, bx1, bz0, bz1) = if c.axis == 0 {
            (cx - len, cx + len, z0 + s - wd, z0 + s + wd)
        } else {
            (x0 + s - wd, x0 + s + wd, cz - len, cz + len)
        };
        w.wbox([bx0, 0.0, bz0, bx1, hh, bz1], |nx, ny, nz| {
            let is_end = if c.axis == 0 { nx != 0 } else { nz != 0 };
            if ny != 0 {
                None
            } else if is_end {
                Some((end, None))
            } else {
                Some((body, None))
            }
        });
        let pts = if c.axis == 0 {
            [
                [bx1, hh, bz1],
                [bx1, hh, bz0],
                [bx0, hh, bz0],
                [bx0, hh, bz1],
            ]
        } else {
            [
                [bx0, hh, bz1],
                [bx1, hh, bz1],
                [bx1, hh, bz0],
                [bx0, hh, bz0],
            ]
        };
        w.quad(pts, [0.0, 1.0, 0.0], [mat::ATLAS, 1, 0, 0], Some(g_uv));
    }
}

fn geom_shop(w: &mut Writer<'_>, ctx: &BuildCtx<'_>, c: &mut Cell, r: &mut Mulberry32) {
    let Some(st) = c.stub else {
        return;
    };
    let sd = st.sd;
    let white = [mat::METAL, pal::WHITE, 0, 0];
    let steel = [mat::METAL, pal::STEEL, 0, 0];
    const BOX_PALS: [u8; 4] = [pal::RED, pal::NAVY, pal::NOSE, pal::GREEN];
    for d in [sd, (sd + 1) & 3, (sd + 3) & 3] {
        if ctx.edges[d] != 0 {
            continue;
        }
        let f = frame_of(c.i, c.j, d);
        let t0 = 0.55;
        let t1 = 3.45;
        w.fb(&f, t0, t1, 0.0, 1.9, 0.0, 0.03, |nx, ny, nz| {
            if is_front(&f, nx, ny, nz) {
                Some((white, None))
            } else {
                None
            }
        });
        for t in [t0, t1 - 0.03] {
            w.fb(&f, t, t + 0.03, 0.0, 1.95, 0.03, 0.45, |_, ny, _| {
                if ny == 0 { Some((steel, None)) } else { None }
            });
        }
        for y in [0.12f32, 0.55, 0.98, 1.41, 1.84] {
            w.fb(
                &f,
                t0 + 0.03,
                t1 - 0.03,
                y,
                y + 0.03,
                0.03,
                0.45,
                |nx, ny, nz| {
                    if ny > 0 || is_front(&f, nx, ny, nz) {
                        Some((white, None))
                    } else {
                        None
                    }
                },
            );
            if r.next_f32() < 0.18 {
                let t = t0 + 0.2 + r.next_f32() * 2.2;
                let bw = 0.18 + r.next_f32() * 0.2;
                let bh = 0.2 + r.next_f32() * 0.12;
                let col = BOX_PALS[r.next_usize(4)];
                w.fb(&f, t, t + bw, y + 0.03, y + bh, 0.08, 0.32, |_, ny, _| {
                    if ny < 0 {
                        None
                    } else {
                        Some(([mat::METAL, col, 0, 0], None))
                    }
                });
            }
        }
    }
    let n = 1 + r.next_i32(3);
    for _ in 0..n {
        let x = c.i as f32 * CS + 1.0 + r.next_f32() * 2.0;
        let z = c.j as f32 * CS + 1.0 + r.next_f32() * 2.0;
        BuildCtx::prop(c, 4, x, z, r.next_f32() * TAU);
    }
    if r.next_f32() < 0.3 {
        let x = c.i as f32 * CS + 2.0 + (r.next_f32() - 0.5);
        let z = c.j as f32 * CS + 2.0 + (r.next_f32() - 0.5);
        BuildCtx::prop(c, 3, x, z, r.next_f32() * TAU);
    }
}

fn geom_desk(w: &mut Writer<'_>, ctx: &mut BuildCtx<'_>, c: &mut Cell, r: &mut Mulberry32) {
    let Some(desk_dir) = c.desk else {
        return;
    };
    let f = frame_of(c.i, c.j, desk_dir);
    let navy = [mat::METAL, pal::NAVY, 0, 0];
    let top = [mat::METAL, pal::WHITE, 0, 0];
    w.fb(&f, 0.8, 3.2, 0.0, 1.02, 1.2, 1.78, |_, ny, _| {
        if ny < 0 { None } else { Some((navy, None)) }
    });
    let info_uv = ctx.uv.auv("info", false);
    w.fb(&f, 0.85, 3.15, 0.42, 0.98, 1.78, 1.81, |nx, ny, nz| {
        if is_front(&f, nx, ny, nz) {
            Some(([mat::ATLAS, 1, 0, 0], Some(info_uv)))
        } else {
            None
        }
    });
    w.fb(&f, 0.72, 3.28, 1.02, 1.07, 1.12, 1.88, |_, ny, _| {
        if ny < 0 { None } else { Some((top, None)) }
    });
    // Low glass screen on the counter.
    w.fb(&f, 0.9, 3.1, 1.07, 1.45, 1.5, 1.52, |_, ny, _| {
        if ny != 0 {
            None
        } else {
            Some(([mat::METAL, pal::STEEL, 1, 0], None))
        }
    });
    let h = c.ceil;
    let sign_uv = ctx.uv.auv("infosign", false);
    w.fb(
        &f,
        1.36,
        2.64,
        h - 0.95,
        h - 0.63,
        1.62,
        1.68,
        |nx, ny, nz| {
            if is_front(&f, nx, ny, nz) {
                Some(([mat::ATLAS, 3, 0, 0], Some(sign_uv)))
            } else {
                Some(([mat::METAL, pal::FRAME, 0, 0], None))
            }
        },
    );
    for t in [1.6f32, 2.4] {
        let p = fp(&f, t, 0.0, 1.65);
        w.wbox(
            [
                p[0] - 0.012,
                h - 0.63,
                p[2] - 0.012,
                p[0] + 0.012,
                h,
                p[2] + 0.012,
            ],
            |_, ny, _| {
                if ny != 0 {
                    None
                } else {
                    Some(([mat::METAL, pal::STEEL, 0, 0], None))
                }
            },
        );
    }
    let ch = fp(&f, 1.6 + r.next_f32() * 0.8, 0.0, 0.62);
    let yaw = f.n[2].atan2(f.n[0]) + (r.next_f32() - 0.5) * 0.8;
    BuildCtx::prop(c, 5, ch[0], ch[2], yaw);
    let bb = fbox(&f, 0.72, 3.28, 0.0, 1.07, 1.12, 1.88);
    c.occ = Some([bb[0], bb[2], bb[3], bb[5], 1.07]);
    let l = fp(&f, 2.0, h - 0.8, 2.1);
    c.has_sec = true;
    c.sec = [l[0], h - 0.8, l[2], 0.0];
}

fn d_tickets(w: &mut Writer<'_>, ctx: &mut BuildCtx<'_>, c: &mut Cell, f: &Frame) {
    let t0 = 0.72;
    for k in 0..3 {
        let a = t0 + k as f32 * 0.86;
        let t_uv = ctx.uv.auv("ticket", false);
        w.fb(f, a, a + 0.8, 0.0, 1.6, 0.0, 0.62, |nx, ny, nz| {
            if is_front(f, nx, ny, nz) {
                Some(([mat::ATLAS, 1, 0, 0], Some(t_uv)))
            } else if ny < 0 {
                None
            } else {
                Some(([mat::METAL, pal::VWHITE, 0, 0], None))
            }
        });
    }
    let y1 = (c.ceil - 0.18).min(2.66);
    let m_uv = ctx.uv.auv(map_name(c.station as usize), false);
    w.fb(f, 1.2, 2.96, y1 - 0.88, y1, 0.0, 0.1, |nx, ny, nz| {
        if is_front(f, nx, ny, nz) {
            Some(([mat::ATLAS, 3, 0, 0], Some(m_uv)))
        } else {
            Some(([mat::METAL, pal::FRAME, 0, 0], None))
        }
    });
    let bb = fbox(f, t0, t0 + 2.52, 0.0, 1.6, 0.0, 0.62);
    c.occ = Some([bb[0], bb[2], bb[3], bb[5], 1.6]);
    let l = fp(f, 2.0, 1.2, 0.95);
    c.has_sec = true;
    c.sec = [l[0], 1.2, l[2], 1.0];
}

// ------------------------------------------------------------ wall decor
fn decor_wall(
    w: &mut Writer<'_>,
    ctx: &mut BuildCtx<'_>,
    c: &mut Cell,
    d: usize,
    f: &Frame,
    r: &mut Mulberry32,
) {
    let facing = c.tin >= 0 && c.tout >= 0 && d == (((c.tin as usize) + 2) & 3);
    let hall = c.kind == CellKind::Hall;
    let toilet = c.kind == CellKind::Toilet;
    let stairs = c.kind == CellKind::Stairs;
    if toilet || stairs || c.kind == CellKind::Shop {
        if stairs && c.stub.is_some_and(|st| st.last && d == st.sd) {
            let u_uv = ctx.uv.auv("up", false);
            w.fb(
                f,
                1.3,
                2.7,
                c.top_y + 1.6,
                c.top_y + 2.0,
                0.0,
                0.05,
                |nx, ny, nz| {
                    if is_front(f, nx, ny, nz) {
                        Some(([mat::ATLAS, 2, 0, 0], Some(u_uv)))
                    } else {
                        Some(([mat::METAL, pal::FRAME, 0, 0], None))
                    }
                },
            );
        }
        return;
    }
    if c.stub
        .is_some_and(|st| st.kind == StubKind::Dead && st.last && d == st.sd)
    {
        d_staff_door(w, ctx, f, r);
        return;
    }
    if c.desk == Some(d) {
        d_board(w, ctx, c, f);
        return;
    }

    let k = r.next_f32();
    let mut kind = if c.kind == CellKind::Gate {
        if d == (if c.axis == 0 { 1 } else { 0 }) {
            "tickets"
        } else {
            "map"
        }
    } else if c.kind == CellKind::Plat {
        if k < 0.4 {
            "posters"
        } else if k < 0.62 {
            "bench"
        } else if k < 0.78 {
            "board"
        } else if k < 0.88 {
            "vending"
        } else {
            "map"
        }
    } else if hall {
        if k < 0.32 {
            "posters"
        } else if k < 0.48 {
            "vending"
        } else if k < 0.6 {
            "bench"
        } else if k < 0.72 {
            "tickets"
        } else if k < 0.82 {
            "map"
        } else {
            "none"
        }
    } else {
        let mut kd = if k < 0.30 {
            "posters"
        } else if k < 0.39 {
            "vending"
        } else if k < 0.46 {
            "lockers"
        } else if k < 0.53 {
            "door"
        } else if k < 0.60 {
            "board"
        } else if k < 0.65 {
            "map"
        } else if k < 0.69 {
            "hydrant"
        } else if k < 0.72 {
            "tickets"
        } else {
            "none"
        };
        if facing && r.next_f32() < 0.6 {
            kd = if r.next_f32() < 0.6 {
                "posters"
            } else {
                "board"
            };
        }
        kd
    };

    if matches!(kind, "vending" | "lockers" | "bench" | "tickets") && c.occ.is_some() {
        kind = "posters";
    }
    match kind {
        "posters" => d_posters(w, ctx, c, f, r),
        "vending" => d_vending(w, ctx, c, f, r),
        "lockers" => d_lockers(w, ctx, c, f, r),
        "door" => d_staff_door(w, ctx, f, r),
        "board" => d_board(w, ctx, c, f),
        "map" => d_map(w, ctx, c, f),
        "hydrant" => d_hydrant(w, ctx, c, f, r),
        "bench" => d_bench(w, c, f),
        "tickets" => d_tickets(w, ctx, c, f),
        _ => {
            if r.next_f32() < 0.5 {
                let t = 0.8 + r.next_f32() * 2.0;
                let v_uv = ctx.uv.auv("vent", false);
                w.fb(
                    f,
                    t,
                    t + 0.6,
                    c.ceil - 0.55,
                    c.ceil - 0.25,
                    0.0,
                    0.02,
                    |nx, ny, nz| {
                        if is_front(f, nx, ny, nz) {
                            Some(([mat::ATLAS, 0, 0, 0], Some(v_uv)))
                        } else {
                            Some(([mat::METAL, pal::STEEL, 0, 0], None))
                        }
                    },
                );
            }
        }
    }
}

fn d_posters(
    w: &mut Writer<'_>,
    ctx: &mut BuildCtx<'_>,
    c: &mut Cell,
    f: &Frame,
    r: &mut Mulberry32,
) {
    let lay = r.next_f32();
    let frame = [mat::METAL, pal::FRAME, 0, 0];
    let mut put = |t0: f32, t1: f32, y0: f32, y1: f32, kind: u8, cap: u8| {
        let mid = fp(f, (t0 + t1) * 0.5, 0.0, 0.0);
        let s = ctx.poster(c, kind, mid[0], mid[2]);
        w.fb(
            f,
            t0 - 0.05,
            t1 + 0.05,
            y0 - 0.05,
            y1 + 0.05,
            0.0,
            0.04,
            |_, _, _| Some((frame, None)),
        );
        w.fb(f, t0, t1, y0, y1, 0.04, 0.06, |nx, ny, nz| {
            if is_front(f, nx, ny, nz) {
                Some(([mat::POSTER, s, cap, kind], None))
            } else {
                None
            }
        });
    };
    if lay < 0.45 {
        put(0.55, 1.65, 1.0, 2.1, 0, 0);
        put(2.35, 3.45, 1.0, 2.1, 0, 0);
    } else if lay < 0.75 {
        let cap = r.next_usize(4) as u8;
        put(1.48, 2.52, 0.62, 2.1, 1, cap);
    } else {
        put(0.35, 1.25, 1.1, 2.0, 0, 0);
        put(1.55, 2.45, 1.1, 2.0, 0, 0);
        put(2.75, 3.65, 1.1, 2.0, 0, 0);
    }
}

fn d_vending(
    w: &mut Writer<'_>,
    ctx: &mut BuildCtx<'_>,
    c: &mut Cell,
    f: &Frame,
    r: &mut Mulberry32,
) {
    const COLS: [u8; 3] = [pal::VRED, pal::VBLUE, pal::VWHITE];
    let n = if r.next_f32() < 0.7 { 2 } else { 1 };
    let t0 = if n == 2 { 0.75 } else { 1.45 };
    for k in 0..n {
        let v = r.next_usize(3);
        let a = t0 + k as f32 * 1.12;
        let b = a + 1.02;
        let v_uv = ctx.uv.auv(vend_name(v), false);
        let col = COLS[v];
        w.fb(f, a, b, 0.0, 1.83, 0.0, 0.78, |nx, ny, nz| {
            if is_front(f, nx, ny, nz) {
                Some(([mat::ATLAS, 2, 0, 0], Some(v_uv)))
            } else if ny < 0 {
                None
            } else {
                Some(([mat::METAL, col, 0, 0], None))
            }
        });
    }
    let end = t0 + n as f32 * 1.12 - 0.1;
    let bp = fp(f, end + 0.36, 0.0, 0.3);
    BuildCtx::prop(c, r.next_usize(3), bp[0], bp[2], f.n[2].atan2(f.n[0]));
    let bb = fbox(f, t0, end + 0.52, 0.0, 1.83, 0.0, 0.78);
    c.occ = Some([bb[0], bb[2], bb[3], bb[5], 1.83]);
    let l = fp(f, (t0 + end) * 0.5, 0.95, 1.05);
    c.has_sec = true;
    c.sec = [l[0], 0.95, l[2], 1.0];
}

fn d_lockers(
    w: &mut Writer<'_>,
    ctx: &mut BuildCtx<'_>,
    c: &mut Cell,
    f: &Frame,
    r: &mut Mulberry32,
) {
    let v = r.next_usize(2);
    let l_uv = ctx.uv.auv(locker_name(v), false);
    let side_pal = if v != 0 { pal::LOCKER } else { pal::DOOR };
    w.fb(f, 0.65, 3.35, 0.0, 1.92, 0.0, 0.55, |nx, ny, nz| {
        if is_front(f, nx, ny, nz) {
            Some(([mat::ATLAS, 0, 0, 0], Some(l_uv)))
        } else if ny < 0 {
            None
        } else {
            Some(([mat::METAL, side_pal, 0, 0], None))
        }
    });
    let bb = fbox(f, 0.65, 3.35, 0.0, 1.92, 0.0, 0.55);
    c.occ = Some([bb[0], bb[2], bb[3], bb[5], 1.92]);
}

fn d_staff_door(w: &mut Writer<'_>, ctx: &mut BuildCtx<'_>, f: &Frame, r: &mut Mulberry32) {
    let t = 1.2 + r.next_f32() * 1.6;
    w.fb(f, t - 0.55, t + 0.55, 0.0, 2.15, 0.0, 0.03, |_, _, _| {
        Some(([mat::METAL, pal::STEEL, 0, 0], None))
    });
    let d_uv = ctx.uv.auv("door", false);
    w.fb(
        f,
        t - 0.48,
        t + 0.48,
        0.0,
        2.08,
        0.0,
        0.045,
        |nx, ny, nz| {
            if is_front(f, nx, ny, nz) {
                Some(([mat::ATLAS, 0, 0, 0], Some(d_uv)))
            } else {
                None
            }
        },
    );
    let s_uv = ctx.uv.auv("staff", false);
    w.fb(f, t - 0.3, t + 0.3, 2.25, 2.4, 0.0, 0.02, |nx, ny, nz| {
        if is_front(f, nx, ny, nz) {
            Some(([mat::ATLAS, 0, 0, 0], Some(s_uv)))
        } else {
            Some(([mat::METAL, pal::WHITE, 0, 0], None))
        }
    });
}

fn d_board(w: &mut Writer<'_>, ctx: &mut BuildCtx<'_>, c: &Cell, f: &Frame) {
    let b_uv = ctx.uv.auv(board_name(c.station as usize), false);
    w.fb(f, 0.75, 3.25, 1.55, 2.2, 0.0, 0.05, |nx, ny, nz| {
        if is_front(f, nx, ny, nz) {
            Some(([mat::ATLAS, 1, 0, 0], Some(b_uv)))
        } else {
            Some(([mat::METAL, pal::FRAME, 0, 0], None))
        }
    });
}

fn d_map(w: &mut Writer<'_>, ctx: &mut BuildCtx<'_>, c: &Cell, f: &Frame) {
    let m_uv = ctx.uv.auv(map_name(c.station as usize), false);
    w.fb(f, 0.9, 3.1, 1.0, 2.1, 0.0, 0.08, |nx, ny, nz| {
        if is_front(f, nx, ny, nz) {
            Some(([mat::ATLAS, 3, 0, 0], Some(m_uv)))
        } else {
            Some(([mat::METAL, pal::FRAME, 0, 0], None))
        }
    });
}

fn d_hydrant(
    w: &mut Writer<'_>,
    ctx: &mut BuildCtx<'_>,
    c: &mut Cell,
    f: &Frame,
    r: &mut Mulberry32,
) {
    let t = 1.0 + r.next_f32() * 2.0;
    let h_uv = ctx.uv.auv("hydrant", false);
    w.fb(f, t - 0.3, t + 0.3, 0.55, 1.45, 0.0, 0.12, |nx, ny, nz| {
        if is_front(f, nx, ny, nz) {
            Some(([mat::ATLAS, 0, 0, 0], Some(h_uv)))
        } else {
            Some(([mat::METAL, pal::RED, 0, 0], None))
        }
    });
    w.fb(f, t - 0.06, t + 0.06, 1.55, 1.67, 0.0, 0.08, |_, _, _| {
        Some(([mat::LAMP, pal::RED, 0, 0], None))
    });
    if !c.has_sec {
        let l = fp(f, t, 1.6, 0.25);
        c.has_sec = true;
        c.sec = [l[0], 1.6, l[2], 3.0];
    }
}

fn d_bench(w: &mut Writer<'_>, c: &mut Cell, f: &Frame) {
    let wood = [mat::METAL, pal::WOOD, 0, 0];
    let st = [mat::METAL, pal::STEEL, 0, 0];
    w.fb(f, 0.6, 3.4, 0.4, 0.46, 0.05, 0.5, |_, _, _| {
        Some((wood, None))
    });
    for t in [0.8f32, 3.2] {
        w.fb(f, t - 0.04, t + 0.04, 0.0, 0.4, 0.12, 0.44, |_, _, _| {
            Some((st, None))
        });
    }
    let bb = fbox(f, 0.6, 3.4, 0.0, 0.46, 0.05, 0.5);
    c.occ = Some([bb[0], bb[2], bb[3], bb[5], 0.46]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::builtin_states::endless_subway::atlas::Atlas;

    #[test]
    fn all_atlas_sprite_names_exist_across_all_skins() {
        let atlas = Atlas::build();
        for skin in 0..=5 {
            let mut world = World::new(2025_0519 + skin as u32, &atlas, skin);
            for step in 0..40 {
                let s = step as f32 * 4.0;
                let pose = world.at(s);
                world.update(s, [pose.x, 1.55, pose.z], &atlas);
            }
            assert!(!world.cells.is_empty());
        }
    }

    #[test]
    fn stat_buffer_and_nrm_skin_tag_match_reference() {
        let atlas = Atlas::build();
        let world = World::new(42, &atlas, 2); // Abandoned skin
        let head = (world.head_i, world.head_j);
        let mut checked = 0usize;
        for (&(i, j), c) in &world.cells {
            if (i, j) == head {
                assert!(!c.built, "active head cell must not be built prematurely");
                continue;
            }
            let s0 = world.stat[stat_idx(i, j, 0)];
            let fl = s0[0].round() as u32;
            assert_eq!(fl & 1, 1);
            assert_eq!((fl & 2) != 0, c.light);
            assert_eq!((fl & 4) != 0, c.axis != 0);
            assert_eq!((fl & 8) != 0, c.has_sec);
            assert_eq!(s0[1].round() as u8, (c.ex & 3) | ((c.ez & 3) << 2));
            assert!((s0[3] - c.ceil).abs() < 1e-5);

            if let Some(slot) = c.slot {
                let expected_tag =
                    ((c.skin as i32) * 18 + (c.skin_amt * 17.0).round() as i32).clamp(0, 127) as i8;
                let base = slot * SLOT_V;
                let count = world.slot_count[slot];
                assert!(count > 0);
                for v in &world.verts[base..base + count] {
                    assert_eq!(v.nrm[3], expected_tag);
                }
                checked += 1;
            }
        }
        assert!(checked > 5);
    }

    #[test]
    fn path_clearance_dirty_rebuild_and_ccw_winding() {
        let atlas = Atlas::build();
        let mut world = World::new(777, &atlas, -1);

        // Walk 320m across turns, halls, platforms, and rebases.
        for step in 0..160 {
            let s = step as f32 * 2.0;
            let pose = world.at(s);
            assert!(pose.x.is_finite() && pose.z.is_finite());
            let ci = (pose.x / CS).floor() as i32;
            let cj = (pose.z / CS).floor() as i32;
            if (ci - 128).abs() > 40 || (cj - 128).abs() > 40 {
                let di = (((ci - 128) as f32 / 32.0).round() as i32) * 32;
                let dj = (((cj - 128) as f32 / 32.0).round() as i32) * 32;
                world.rebase(di, dj, &atlas);
            }
            let pose = world.at(s);
            world.update(s, [pose.x, 1.55, pose.z], &atlas);

            // Verify every built path cell has open edges along tin/tout.
            let ci = (pose.x / CS).floor() as i32;
            let cj = (pose.z / CS).floor() as i32;
            if let Some(c) = world.cell_at(ci, cj) {
                if c.tin >= 0 {
                    assert_ne!(
                        world.edge_of(ci, cj, c.tin as usize),
                        0,
                        "solid wall at tin of cell ({ci}, {cj})"
                    );
                }
                if c.tout >= 0 && (ci, cj) != (world.head_i, world.head_j) {
                    assert_ne!(
                        world.edge_of(ci, cj, c.tout as usize),
                        0,
                        "solid wall at tout of cell ({ci}, {cj})"
                    );
                }
            }
        }

        // Verify CCW triangle winding for all built cells and prop meshes.
        let check_slice = |verts: &[Vertex]| {
            for tri in verts.as_chunks::<3>().0 {
                let a = tri[0].pos;
                let b = tri[1].pos;
                let c = tri[2].pos;
                let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                let cr = [
                    e1[1] * e2[2] - e1[2] * e2[1],
                    e1[2] * e2[0] - e1[0] * e2[2],
                    e1[0] * e2[1] - e1[1] * e2[0],
                ];
                let n = [
                    tri[0].nrm[0] as f32,
                    tri[0].nrm[1] as f32,
                    tri[0].nrm[2] as f32,
                ];
                let dot = cr[0] * n[0] + cr[1] * n[1] + cr[2] * n[2];
                assert!(dot > 0.0, "inverted triangle winding: dot={dot}");
            }
        };
        for slot in 0..NSLOT {
            let cnt = world.slot_count[slot];
            if cnt > 0 {
                let base = slot * SLOT_V;
                check_slice(&world.verts[base..base + cnt]);
            }
        }
        for &(first, cnt) in &world.prop_meshes {
            check_slice(&world.prop_verts[first..first + cnt]);
        }
    }

    #[test]
    fn lock_skin_transitions_smoothly_ahead() {
        let atlas = Atlas::build();
        let mut world = World::new(999, &atlas, 0); // Kept
        world.lock_skin_at(1, 0.0, &atlas); // Lock Rusted at cam_s = 0
        for c in world.cells.values() {
            if c.pd < 6.0 {
                assert_eq!(c.skin, 0, "cells < 6m ahead must not pop instantly");
            } else if c.pd >= 20.0 {
                assert_eq!(c.skin, 1, "cells >= 20m ahead must complete transition");
                assert!(c.skin_amt > 0.95);
            }
        }
    }

    #[test]
    fn spatial_voronoi_skin_field_smooth_across_junctions_and_covers_all_skins() {
        let mut seen = [false; 6];
        let seed = 0x1357_9BDF;
        for gz in -64..=64 {
            for gx in -64..=64 {
                let (s, amt) = World::sample_spatial_skin(seed, gx as f32, gz as f32, 0.0, 0.0);
                assert!(s < 6, "skin id out of range: {s}");
                assert!((0.0..=1.0).contains(&amt));
                if s == 0 {
                    assert_eq!(amt, 0.0);
                }
                seen[s as usize] = true;

                // Neighboring grid cells with differing non-zero skins must both be in the
                // border fade band (never a hard 1.0-to-1.0 cut across a 1-cell step).
                let (sn, amtn) =
                    World::sample_spatial_skin(seed, (gx + 1) as f32, gz as f32, 0.0, 0.0);
                if s != sn && s != 0 && sn != 0 {
                    assert!(
                        amt < 0.5 && amtn < 0.5,
                        "hard cut between skin {s} (amt={amt}) and skin {sn} (amt={amtn}) at ({gx},{gz})"
                    );
                }
            }
        }
        assert!(
            seen.iter().all(|&v| v),
            "spatial Voronoi field must cover all 6 skins, seen={seen:?}"
        );

        // Verify Auto-mode World generates smooth stub junctions and cohesive stations.
        let atlas = Atlas::build();
        let mut world = World::new_with_phase(seed, &atlas, -1, [3.5, 7.25]);
        for step in 0..80 {
            let s = step as f32 * 4.0;
            let pose = world.at(s);
            world.update(s, [pose.x, 1.55, pose.z], &atlas);
        }
        let mut station_skins: HashMap<u32, (u8, f32)> = HashMap::new();
        for c in world.cells.values() {
            if matches!(
                c.kind,
                CellKind::Hall | CellKind::Plat | CellKind::Pit | CellKind::Gate
            ) {
                let entry = station_skins
                    .entry(c.station)
                    .or_insert((c.skin, c.skin_amt));
                assert_eq!(
                    entry.0, c.skin,
                    "station {} cells must share one skin",
                    c.station
                );
                assert!(
                    (entry.1 - c.skin_amt).abs() < 1e-5,
                    "station {} cells must share one skin_amt",
                    c.station
                );
            }
        }
    }

    #[test]
    fn lock_skin_at_evaluates_same_after_assigning_target_skin() {
        let atlas = Atlas::build();
        let mut world = World::new(777, &atlas, 0); // Kept (skin=0, skin_amt=0.0)
        // Pick a cell and place it at ahead = 9.5m -> t = (9.5 - 6.0) / 14.0 = 0.25 < 0.5.
        let key = (world.head_i, world.head_j);
        if let Some(c) = world.cells.get_mut(&key) {
            c.pd = 9.5;
            c.skin = 0;
            c.skin_amt = 0.0;
        }
        world.lock_skin_at(1, 0.0, &atlas);
        let c = world.cell_at(key.0, key.1).expect("target cell exists");
        // With `dk = ku` before `same = dk == c.skin`:
        // `c.skin` was 0, `ku` is 1, so `same` is false and `di = max(0, 2*0.25 - 1, 0) = 0.0`.
        assert_eq!(c.skin, 1);
        assert!(
            c.skin_amt <= 1e-5,
            "at t=0.25 switching from Kept(0) to Rusted(1), skin_amt must remain 0.0, got {}",
            c.skin_amt
        );
    }
}
