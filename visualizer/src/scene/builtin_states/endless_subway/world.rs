//! Procedural Endless Subway world generator, room/skin architecture, geometry
//! builder, static light/cell lookup table, poster slots, and prop meshes.

use std::collections::HashMap;
use std::f32::consts::{FRAC_1_SQRT_2, FRAC_PI_2, PI};

use super::math::{CS, Mulberry32, NSLOT, SLOT_V, Vertex, WIN, mat, pal};

pub const DIRS: [[i32; 2]; 4] = [[1, 0], [0, 1], [-1, 0], [0, -1]];
pub const BANDS: [u8; 5] = [pal::TEAL, pal::ORANGE, pal::GREEN, pal::PURPLE, pal::NAVY];
pub const HUES: [[f32; 3]; 3] = [[1.0, 0.13, 0.1], [0.32, 1.0, 0.3], [0.62, 0.22, 1.0]];
pub const SKIN_STEP: f32 = 0.2;

pub const FACE_PX: u8 = 1 << 0;
pub const FACE_NX: u8 = 1 << 1;
pub const FACE_PY: u8 = 1 << 2;
pub const FACE_NY: u8 = 1 << 3;
pub const FACE_PZ: u8 = 1 << 4;
pub const FACE_NZ: u8 = 1 << 5;
pub const FACE_ALL: u8 = 0x3F;

#[inline]
pub const fn opp(d: usize) -> usize {
    (d + 2) & 3
}

/// Texture atlas lookup contract provided by the renderer/atlas builder.
pub trait AtlasRects {
    fn rect(&self, name: &str) -> Option<[u32; 4]>;
    fn size(&self) -> (u32, u32);
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PathPose {
    pub x: f32,
    pub z: f32,
    #[allow(dead_code)]
    pub hx: f32,
    #[allow(dead_code)]
    pub hz: f32,
}

#[derive(Clone, Copy, Debug)]
pub enum PathSeg {
    Line {
        s0: f32,
        s1: f32,
        x0: f32,
        z0: f32,
        x1: f32,
        z1: f32,
        hx: f32,
        hz: f32,
    },
    Arc {
        s0: f32,
        s1: f32,
        cx: f32,
        cz: f32,
        r: f32,
        a0: f32,
        a1: f32,
    },
}

impl PathSeg {
    #[inline]
    #[allow(dead_code)]
    pub fn s0(&self) -> f32 {
        match *self {
            Self::Line { s0, .. } | Self::Arc { s0, .. } => s0,
        }
    }

    #[inline]
    pub fn s1(&self) -> f32 {
        match *self {
            Self::Line { s1, .. } | Self::Arc { s1, .. } => s1,
        }
    }

    pub fn eval(&self, s: f32) -> PathPose {
        match *self {
            Self::Line {
                s0,
                s1,
                x0,
                z0,
                x1,
                z1,
                hx,
                hz,
            } => {
                let u = ((s - s0) / (s1 - s0).max(1e-5)).clamp(0.0, 1.0);
                PathPose {
                    x: x0 + (x1 - x0) * u,
                    z: z0 + (z1 - z0) * u,
                    hx,
                    hz,
                }
            }
            Self::Arc {
                s0,
                s1,
                cx,
                cz,
                r,
                a0,
                a1,
            } => {
                let u = ((s - s0) / (s1 - s0).max(1e-5)).clamp(0.0, 1.0);
                let a = a0 + (a1 - a0) * u;
                let dir = if a1 >= a0 { 1.0 } else { -1.0 };
                let (sa, ca) = a.sin_cos();
                PathPose {
                    x: cx + r * ca,
                    z: cz + r * sa,
                    hx: -sa * dir,
                    hz: ca * dir,
                }
            }
        }
    }

    fn shift(&mut self, dx: f32, dz: f32) {
        match self {
            Self::Line { x0, z0, x1, z1, .. } => {
                *x0 += dx;
                *z0 += dz;
                *x1 += dx;
                *z1 += dz;
            }
            Self::Arc { cx, cz, .. } => {
                *cx += dx;
                *cz += dz;
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PosterSlot {
    pub cell_id: u32,
    pub k: usize,
    pub kind: u8,
    pub pd: f32,
    #[allow(dead_code)]
    pub x: f32,
    #[allow(dead_code)]
    pub z: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellKind {
    Corr,
    Hall,
    Gate,
    Plat,
    Pit,
    Stairs,
    Toilet,
    Shop,
    Dead,
    Pass,
    Branch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DoorKind {
    Toilet,
    Shop,
    Gate,
}

#[derive(Clone, Copy, Debug)]
pub struct DoorSpec {
    pub half: f32,
    pub h: f32,
    #[allow(dead_code)]
    pub kind: DoorKind,
}

#[derive(Clone, Copy, Debug)]
pub struct PlatMeta {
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
    pub i: i32,
    pub j: i32,
    pub kind: CellKind,
    pub pd: f32,
    pub axis: u8,
    pub tin: i8,
    pub tout: i8,
    pub open: [bool; 4],
    pub door: [Option<DoorSpec>; 4],
    pub ceil: f32,
    pub floor_y: f32,
    #[allow(dead_code)]
    pub zone: u32,
    pub band: u8,
    pub station: u32,
    pub skin: u8,
    pub skin_amt: f32,
    pub hue: [f32; 3],
    pub pillar: bool,
    pub desk: bool,
    pub light: bool,
    pub dead_light: bool,
    pub faulty_light: bool,
    pub lcol: [f32; 3],
    pub lb: f32,
    pub sec: [f32; 4],
    pub stair_step: u8,
    pub stair_dir: usize,
    pub plat: Option<PlatMeta>,
    pub slot: Option<usize>,
    pub poster_slots: Vec<usize>,
    pub props: Vec<FloatProp>,
    pub is_path: bool,
}

impl Cell {
    fn new(id: u32, i: i32, j: i32, kind: CellKind, pd: f32, zone: u32, band: u8) -> Self {
        Self {
            id,
            i,
            j,
            kind,
            pd,
            axis: 0,
            tin: -1,
            tout: -1,
            open: [false; 4],
            door: [None; 4],
            ceil: 2.9,
            floor_y: 0.0,
            zone,
            band,
            station: zone,
            skin: 0,
            skin_amt: 0.0,
            hue: HUES[0],
            pillar: false,
            desk: false,
            light: true,
            dead_light: false,
            faulty_light: false,
            lcol: [0.95, 0.98, 1.0],
            lb: 0.92,
            sec: [0.0; 4],
            stair_step: 0,
            stair_dir: 0,
            plat: None,
            slot: None,
            poster_slots: Vec::new(),
            props: Vec::new(),
            is_path: false,
        }
    }

    #[inline]
    pub fn cx(&self) -> f32 {
        (self.i as f32 + 0.5) * CS
    }

    #[inline]
    pub fn cz(&self) -> f32 {
        (self.j as f32 + 0.5) * CS
    }
}

/// Wall-local coordinate frame: `u` along wall tangent, `v` up (+Y), `w` inward from wall.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub ox: f32,
    pub oz: f32,
    pub rx: f32,
    pub rz: f32,
    pub nx: f32,
    pub nz: f32,
}

#[inline]
pub fn frame_of(cx: f32, cz: f32, dir: usize) -> Frame {
    let dx = DIRS[dir][0] as f32;
    let dz = DIRS[dir][1] as f32;
    let nx = -dx;
    let nz = -dz;
    // Right tangent such that (r, up, n) is right-handed: r = up x n = (nz, 0, -nx).
    let rx = nz;
    let rz = -nx;
    Frame {
        ox: cx + dx * (CS * 0.5),
        oz: cz + dz * (CS * 0.5),
        rx,
        rz,
        nx,
        nz,
    }
}

impl Frame {
    #[inline]
    pub fn pt(&self, u: f32, v: f32, w: f32) -> [f32; 3] {
        [
            self.ox + self.rx * u + self.nx * w,
            v,
            self.oz + self.rz * u + self.nz * w,
        ]
    }
}

#[inline]
fn pack_nrm(n: [f32; 3]) -> [i8; 4] {
    let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-6);
    let q = |v: f32| -> i8 { ((v / len) * 127.0).round().clamp(-127.0, 127.0) as i8 };
    [q(n[0]), q(n[1]), q(n[2]), 0]
}

fn is_not_text(name: &str) -> bool {
    const PREFIXES: [&str; 19] = [
        "train", "bin", "locker", "door", "vent", "hydrant", "shutter", "vend", "signal", "root",
        "vein", "shroom", "grass", "weed", "tree", "vine", "flower", "clock", "adblank",
    ];
    PREFIXES.iter().any(|p| name.starts_with(p))
}

fn auv(atlas: &dyn AtlasRects, name: &str, skin: u8, rng: Option<&mut Mulberry32>) -> [f32; 4] {
    let (aw, ah) = atlas.size();
    let aw = aw.max(1) as f32;
    let ah = ah.max(1) as f32;
    let [x, y, w, h] = atlas.rect(name).unwrap_or([0, 0, 16, 16]);
    let mut u0 = (x as f32 + 0.5) / aw;
    let mut v0 = (y as f32 + 0.5) / ah;
    let mut u1 = ((x + w) as f32 - 0.5) / aw;
    let mut v1 = ((y + h) as f32 - 0.5) / ah;
    if skin == 3
        && !is_not_text(name)
        && let Some(r) = rng
    {
        let u = r.next_f32();
        if u < 0.60 {
            std::mem::swap(&mut u0, &mut u1);
        } else if u < 0.85 {
            std::mem::swap(&mut v0, &mut v1);
        }
    }
    [u0, v0, u1, v1]
}

/// Geometry emitter writing into either a fixed slot slice or a dynamic buffer.
pub struct Writer<'a> {
    dst: &'a mut [Vertex],
    pub count: usize,
}

impl<'a> Writer<'a> {
    pub fn new(dst: &'a mut [Vertex]) -> Self {
        Self { dst, count: 0 }
    }

    #[inline]
    pub fn remaining(&self) -> usize {
        self.dst.len().saturating_sub(self.count)
    }

    #[inline]
    pub fn push(&mut self, v: Vertex) {
        if self.count < self.dst.len() {
            self.dst[self.count] = v;
            self.count += 1;
        }
    }

    /// Emit a quad (`p0, p1, p2, p3` in CCW order) as two triangles.
    #[allow(clippy::too_many_arguments)]
    pub fn quad(
        &mut self,
        p0: [f32; 3],
        p1: [f32; 3],
        p2: [f32; 3],
        p3: [f32; 3],
        n: [f32; 3],
        uv: [f32; 4],
        m: [u8; 4],
    ) {
        if self.remaining() < 6 {
            return;
        }
        let nrm = pack_nrm(n);
        let [u0, v0, u1, v1] = uv;
        let a = Vertex {
            pos: p0,
            uv: [u0, v1],
            nrm,
            mat: m,
        };
        let b = Vertex {
            pos: p1,
            uv: [u1, v1],
            nrm,
            mat: m,
        };
        let c = Vertex {
            pos: p2,
            uv: [u1, v0],
            nrm,
            mat: m,
        };
        let d = Vertex {
            pos: p3,
            uv: [u0, v0],
            nrm,
            mat: m,
        };
        self.push(a);
        self.push(b);
        self.push(c);
        self.push(a);
        self.push(c);
        self.push(d);
    }

    /// Emit a wall-frame quad at depth `w` from the wall.
    #[allow(clippy::too_many_arguments)]
    pub fn fquad(
        &mut self,
        fr: &Frame,
        u0: f32,
        v0: f32,
        u1: f32,
        v1: f32,
        w: f32,
        uv: [f32; 4],
        m: [u8; 4],
    ) {
        let p0 = fr.pt(u0, v0, w);
        let p1 = fr.pt(u1, v0, w);
        let p2 = fr.pt(u1, v1, w);
        let p3 = fr.pt(u0, v1, w);
        self.quad(p0, p1, p2, p3, [fr.nx, 0.0, fr.nz], uv, m);
    }

    /// Emit an axis-aligned world box with face bitmask.
    #[allow(clippy::too_many_arguments)]
    pub fn wbox(
        &mut self,
        x0: f32,
        y0: f32,
        z0: f32,
        x1: f32,
        y1: f32,
        z1: f32,
        m: [u8; 4],
        mask: u8,
    ) {
        let uv = [0.0, 0.0, 1.0, 1.0];
        if (mask & FACE_PX) != 0 {
            self.quad(
                [x1, y0, z1],
                [x1, y0, z0],
                [x1, y1, z0],
                [x1, y1, z1],
                [1.0, 0.0, 0.0],
                uv,
                m,
            );
        }
        if (mask & FACE_NX) != 0 {
            self.quad(
                [x0, y0, z0],
                [x0, y0, z1],
                [x0, y1, z1],
                [x0, y1, z0],
                [-1.0, 0.0, 0.0],
                uv,
                m,
            );
        }
        if (mask & FACE_PY) != 0 {
            self.quad(
                [x0, y1, z1],
                [x1, y1, z1],
                [x1, y1, z0],
                [x0, y1, z0],
                [0.0, 1.0, 0.0],
                uv,
                m,
            );
        }
        if (mask & FACE_NY) != 0 {
            self.quad(
                [x0, y0, z0],
                [x1, y0, z0],
                [x1, y0, z1],
                [x0, y0, z1],
                [0.0, -1.0, 0.0],
                uv,
                m,
            );
        }
        if (mask & FACE_PZ) != 0 {
            self.quad(
                [x0, y0, z1],
                [x1, y0, z1],
                [x1, y1, z1],
                [x0, y1, z1],
                [0.0, 0.0, 1.0],
                uv,
                m,
            );
        }
        if (mask & FACE_NZ) != 0 {
            self.quad(
                [x1, y0, z0],
                [x0, y0, z0],
                [x0, y1, z0],
                [x1, y1, z0],
                [0.0, 0.0, -1.0],
                uv,
                m,
            );
        }
    }

    /// Emit a box in wall-local `Frame` coordinates (`u0..u1`, `v0..v1`, `w0..w1`).
    #[allow(clippy::too_many_arguments)]
    pub fn fbox(
        &mut self,
        fr: &Frame,
        u0: f32,
        v0: f32,
        w0: f32,
        u1: f32,
        v1: f32,
        w1: f32,
        m: [u8; 4],
        mask: u8,
    ) {
        let uv = [0.0, 0.0, 1.0, 1.0];
        let p000 = fr.pt(u0, v0, w0);
        let p100 = fr.pt(u1, v0, w0);
        let p110 = fr.pt(u1, v1, w0);
        let p010 = fr.pt(u0, v1, w0);
        let p001 = fr.pt(u0, v0, w1);
        let p101 = fr.pt(u1, v0, w1);
        let p111 = fr.pt(u1, v1, w1);
        let p011 = fr.pt(u0, v1, w1);

        // +w (front facing inward)
        if (mask & FACE_PZ) != 0 {
            self.quad(p001, p101, p111, p011, [fr.nx, 0.0, fr.nz], uv, m);
        }
        // -w (back against wall)
        if (mask & FACE_NZ) != 0 {
            self.quad(p100, p000, p010, p110, [-fr.nx, 0.0, -fr.nz], uv, m);
        }
        // +u (right)
        if (mask & FACE_PX) != 0 {
            self.quad(p101, p100, p110, p111, [fr.rx, 0.0, fr.rz], uv, m);
        }
        // -u (left)
        if (mask & FACE_NX) != 0 {
            self.quad(p000, p001, p011, p010, [-fr.rx, 0.0, -fr.rz], uv, m);
        }
        // +v (top)
        if (mask & FACE_PY) != 0 {
            self.quad(p011, p111, p110, p010, [0.0, 1.0, 0.0], uv, m);
        }
        // -v (bottom)
        if (mask & FACE_NY) != 0 {
            self.quad(p000, p100, p101, p001, [0.0, -1.0, 0.0], uv, m);
        }
    }
}

/// Build the 6 reusable prop meshes (3 litter bins, caution A-frame, cardboard box, office chair).
fn build_prop_meshes(atlas: &dyn AtlasRects) -> (Vec<Vertex>, Vec<(usize, usize)>) {
    let mut all = Vec::with_capacity(6 * 128);
    let mut ranges = Vec::with_capacity(6);
    let mut buf = vec![Vertex::default(); 256];

    // Prop 0..2: Litter bins (bin0..bin2, 0.42 x 0.88 x 0.42)
    for idx in 0..3 {
        let mut w = Writer::new(&mut buf);
        let name = match idx {
            0 => "bin0",
            1 => "bin1",
            _ => "bin2",
        };
        let uv = auv(atlas, name, 0, None);
        let hw = 0.21;
        let h = 0.88;
        let hd = 0.21;
        let body_col = match idx {
            0 => pal::STEEL,
            1 => pal::VBLUE,
            _ => pal::VRED,
        };
        w.wbox(
            -hw,
            0.0,
            -hd,
            hw,
            h,
            hd,
            [mat::METAL, body_col, 0, 0],
            FACE_ALL ^ FACE_NY,
        );
        // Front decal
        w.quad(
            [-hw + 0.02, 0.08, hd + 0.004],
            [hw - 0.02, 0.08, hd + 0.004],
            [hw - 0.02, h - 0.06, hd + 0.004],
            [-hw + 0.02, h - 0.06, hd + 0.004],
            [0.0, 0.0, 1.0],
            uv,
            [mat::ATLAS, 0, 0, 0],
        );
        // Top rim cap
        w.wbox(
            -hw - 0.01,
            h,
            -hd - 0.01,
            hw + 0.01,
            h + 0.04,
            hd + 0.01,
            [mat::METAL, pal::FRAME, 0, 0],
            FACE_ALL,
        );
        let n = w.count;
        let start = all.len();
        all.extend_from_slice(&buf[..n]);
        ranges.push((start, n));
    }

    // Prop 3: Caution A-frame ("wet", 0.40 x 0.66 x 0.34)
    {
        let mut w = Writer::new(&mut buf);
        let uv = auv(atlas, "wet", 0, None);
        let hw = 0.20;
        let h = 0.66;
        let hd = 0.17;
        // Front sloped panel
        w.quad(
            [-hw, 0.0, hd],
            [hw, 0.0, hd],
            [hw, h, 0.02],
            [-hw, h, 0.02],
            [0.0, 0.24, 0.97],
            uv,
            [mat::ATLAS, 0, 0, 0],
        );
        // Back sloped panel
        w.quad(
            [hw, 0.0, -hd],
            [-hw, 0.0, -hd],
            [-hw, h, -0.02],
            [hw, h, -0.02],
            [0.0, 0.24, -0.97],
            uv,
            [mat::ATLAS, 0, 0, 0],
        );
        // Top hinge bar
        w.wbox(
            -hw,
            h - 0.03,
            -0.025,
            hw,
            h + 0.01,
            0.025,
            [mat::FIXT, pal::NOSE, 0, 0],
            FACE_ALL,
        );
        let n = w.count;
        let start = all.len();
        all.extend_from_slice(&buf[..n]);
        ranges.push((start, n));
    }

    // Prop 4: Cardboard box (0.56 x 0.42 x 0.44 + tape strip)
    {
        let mut w = Writer::new(&mut buf);
        let hw = 0.28;
        let h = 0.42;
        let hd = 0.22;
        w.wbox(
            -hw,
            0.0,
            -hd,
            hw,
            h,
            hd,
            [mat::FIXT, pal::WOOD, 0, 0],
            FACE_ALL,
        );
        // Packing tape strip on top and sides
        w.wbox(
            -hw - 0.003,
            h - 0.04,
            -0.035,
            hw + 0.003,
            h + 0.004,
            0.035,
            [mat::FIXT, pal::LOCKER, 0, 0],
            FACE_ALL ^ FACE_NY,
        );
        let n = w.count;
        let start = all.len();
        all.extend_from_slice(&buf[..n]);
        ranges.push((start, n));
    }

    // Prop 5: Office chair (0.42 x 0.90 x 0.42, navy seat/back + 4 steel legs)
    {
        let mut w = Writer::new(&mut buf);
        let hw = 0.21;
        let hd = 0.21;
        let seat_y = 0.44;
        // Seat cushion
        w.wbox(
            -hw,
            seat_y,
            -hd,
            hw,
            seat_y + 0.06,
            hd,
            [mat::FIXT, pal::NAVY, 0, 0],
            FACE_ALL,
        );
        // Backrest
        w.wbox(
            -hw,
            seat_y + 0.06,
            -hd,
            hw,
            0.90,
            -hd + 0.05,
            [mat::FIXT, pal::NAVY, 0, 0],
            FACE_ALL,
        );
        // 4 steel legs
        let r = 0.02;
        for &(lx, lz) in &[
            (-hw + 0.03, -hd + 0.03),
            (hw - 0.03, -hd + 0.03),
            (-hw + 0.03, hd - 0.03),
            (hw - 0.03, hd - 0.03),
        ] {
            w.wbox(
                lx - r,
                0.0,
                lz - r,
                lx + r,
                seat_y,
                lz + r,
                [mat::METAL, pal::STEEL, 0, 0],
                FACE_ALL ^ FACE_NY,
            );
        }
        let n = w.count;
        let start = all.len();
        all.extend_from_slice(&buf[..n]);
        ranges.push((start, n));
    }

    (all, ranges)
}

pub struct World {
    pub verts: Vec<Vertex>,
    pub slot_count: [usize; NSLOT],
    pub slot_cell: [Option<(i32, i32)>; NSLOT],
    pub prop_verts: Vec<Vertex>,
    pub prop_meshes: Vec<(usize, usize)>,
    pub stat: Vec<[f32; 4]>,
    pub posters: [Option<PosterSlot>; 64],
    pub cells: HashMap<(i32, i32), Cell>,
    pub path: Vec<PathSeg>,
    pub path_len: f32,
    pub rng: Mulberry32,
    pub next_id: u32,
    pub head_i: i32,
    pub head_j: i32,
    pub head_dir: usize,
    pub head_pd: f32,
    pub since_hall: i32,
    pub last_turn: i32,
    pub turn_run: i32,
    pub zone: u32,
    pub band: u8,
    pub station: u32,
    pub skin_cur: u8,
    pub skin_target: u8,
    pub skin_amt: f32,
    pub skin_lock: i32,
    #[allow(dead_code)]
    pub decay: i32,
    pub rebase_count: u32,
    pub last_rebase: (i32, i32),
}

#[inline]
fn stat_idx(i: i32, j: i32, block: usize) -> usize {
    let wi = (i & 31) as usize;
    let wj = (j & 31) as usize;
    (wj + block * WIN) * WIN + wi
}

#[inline]
fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

impl World {
    pub fn new(seed: u32, atlas: &dyn AtlasRects, decay: i32) -> Self {
        let (prop_verts, prop_meshes) = build_prop_meshes(atlas);
        let rng = Mulberry32::new(seed);
        let skin_lock = if decay >= 0 { decay.min(5) } else { -1 };
        let initial_skin = if skin_lock >= 0 { skin_lock as u8 } else { 0 };
        let initial_amt = if skin_lock > 0 { 1.0 } else { 0.0 };

        let mut world = Self {
            verts: vec![Vertex::default(); NSLOT * SLOT_V],
            slot_count: [0; NSLOT],
            slot_cell: [None; NSLOT],
            prop_verts,
            prop_meshes,
            stat: vec![[0.0; 4]; WIN * WIN * 4],
            posters: [None; 64],
            cells: HashMap::with_capacity(256),
            path: Vec::with_capacity(256),
            path_len: 0.0,
            rng,
            next_id: 1,
            head_i: 128,
            head_j: 128,
            head_dir: 0,
            head_pd: 0.0,
            since_hall: 0,
            last_turn: 0,
            turn_run: 0,
            zone: 0,
            band: BANDS[0],
            station: 0,
            skin_cur: initial_skin,
            skin_target: initial_skin,
            skin_amt: initial_amt,
            skin_lock,
            decay,
            rebase_count: 0,
            last_rebase: (0, 0),
        };

        // Lead-in: head at (128, 128) corr, pd = 0, tin = 2, axis = 0;
        // 3 lead-in cells behind at 127, 126, 125 with pd = -4, -8, -12.
        for k in 0..4 {
            let ci = 125 + k;
            let cj = 128;
            let pd = (k - 3) as f32 * CS;
            let mut c = world.make_cell(ci, cj, CellKind::Corr, pd);
            c.axis = 0;
            c.is_path = true;
            c.tin = if k == 0 { -1 } else { 2 };
            c.tout = if k < 3 { 0 } else { -1 };
            if k > 0 {
                c.open[2] = true;
            }
            if k < 3 {
                c.open[0] = true;
            }
            world.cells.insert((ci, cj), c);
        }

        // Initial path segment leading into head center (128.5 * CS, 128.5 * CS)
        let x0 = (125.5) * CS;
        let x1 = (128.5) * CS;
        let z0 = (128.5) * CS;
        world.path.push(PathSeg::Line {
            s0: -12.0,
            s1: 0.0,
            x0,
            z0,
            x1,
            z1: z0,
            hx: 1.0,
            hz: 0.0,
        });
        world.path_len = 0.0;

        // Extend initial corridor ahead and build all initial cells.
        while world.path_len < 64.0 {
            world.extend();
        }
        world.build_pending(atlas);
        world
    }

    fn make_cell(&mut self, i: i32, j: i32, kind: CellKind, pd: f32) -> Cell {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let mut c = Cell::new(id, i, j, kind, pd, self.zone, self.band);
        c.station = self.station;
        let h_idx = (self.zone as usize + (id as usize / 17)) % HUES.len();
        c.hue = HUES[h_idx];
        self.apply_skin(&mut c);
        c
    }

    pub fn lock_skin(&mut self, skin: i32, atlas: &dyn AtlasRects) {
        self.skin_lock = if skin >= 0 { skin.min(5) } else { -1 };
        if self.skin_lock >= 0 {
            self.skin_cur = self.skin_lock as u8;
            self.skin_target = self.skin_lock as u8;
            self.skin_amt = if self.skin_lock > 0 { 1.0 } else { 0.0 };
            let keys: Vec<(i32, i32)> = self.cells.keys().copied().collect();
            for (ci, cj) in &keys {
                if let Some(c) = self.cells.get_mut(&(*ci, *cj)) {
                    let mut tmp = c.clone();
                    self.apply_skin(&mut tmp);
                    if let Some(cell) = self.cells.get_mut(&(*ci, *cj)) {
                        cell.skin = tmp.skin;
                        cell.skin_amt = tmp.skin_amt;
                        cell.dead_light = tmp.dead_light;
                        cell.faulty_light = tmp.faulty_light;
                        cell.lcol = tmp.lcol;
                        cell.lb = tmp.lb;
                        cell.slot = None;
                    }
                }
            }
            self.slot_count = [0; NSLOT];
            self.slot_cell = [None; NSLOT];
            self.posters = [None; 64];
            self.build_pending(atlas);
        }
    }

    pub fn next_skin(&mut self) {
        if self.skin_lock >= 0 {
            self.skin_cur = self.skin_lock as u8;
            self.skin_target = self.skin_lock as u8;
            self.skin_amt = if self.skin_lock > 0 { 1.0 } else { 0.0 };
            return;
        }
        if self.skin_cur != 0 && self.rng.next_f32() < 0.45 {
            self.skin_target = 0;
        } else {
            let mut next = 1 + self.rng.next_usize(5) as u8;
            if next == self.skin_cur {
                next = 1 + (next % 5);
            }
            self.skin_target = next;
        }
    }

    pub fn step_skin(&mut self) {
        if self.skin_lock >= 0 {
            self.skin_cur = self.skin_lock as u8;
            self.skin_target = self.skin_lock as u8;
            self.skin_amt = if self.skin_lock > 0 { 1.0 } else { 0.0 };
            return;
        }
        if self.skin_cur != self.skin_target {
            if self.skin_cur == 0 {
                self.skin_cur = self.skin_target;
                self.skin_amt = SKIN_STEP;
            } else {
                self.skin_amt -= SKIN_STEP;
                if self.skin_amt <= 0.01 {
                    self.skin_cur = self.skin_target;
                    self.skin_amt = if self.skin_cur == 0 { 0.0 } else { SKIN_STEP };
                }
            }
        } else if self.skin_cur != 0 && self.skin_amt < 1.0 {
            self.skin_amt = (self.skin_amt + SKIN_STEP).min(1.0);
        }
    }

    pub fn apply_skin(&mut self, c: &mut Cell) {
        let skin = self.skin_cur;
        let a = if skin == 0 {
            0.0
        } else {
            self.skin_amt.clamp(0.0, 1.0)
        };
        c.skin = skin;
        c.skin_amt = a;
        if skin == 0 || a <= 0.001 {
            return;
        }
        let u = self.rng.next_f32();
        let u2 = self.rng.next_f32();
        match skin {
            1 => {
                // Rusted
                if u < 0.14 * a {
                    c.dead_light = true;
                } else if u < 0.36 * a {
                    c.faulty_light = true;
                }
                c.lb *= 1.0 - 0.22 * a;
                let tint = if u2 < 0.8 {
                    [1.0, 0.6, 0.26]
                } else {
                    [1.0, 0.74, 0.42]
                };
                c.lcol = mix3(c.lcol, tint, a);
            }
            2 => {
                // Abandoned
                if u < 0.30 * a {
                    c.dead_light = true;
                } else if u < 0.55 * a {
                    c.faulty_light = true;
                }
                c.lb *= 1.0 - 0.38 * a;
                let tint = if u2 < 0.6 {
                    [0.9, 1.0, 0.84]
                } else {
                    [1.0, 0.9, 0.72]
                };
                c.lcol = mix3(c.lcol, tint, a);
            }
            3 => {
                // Otherworld
                if u < 0.06 * a {
                    c.dead_light = true;
                } else if u < 0.30 * a {
                    c.faulty_light = true;
                }
                c.lb *= 1.0 - 0.12 * a;
                c.lcol = mix3(c.lcol, c.hue, a * 0.85);
            }
            4 => {
                // Void
                c.lb *= 1.0 - 0.25 * a;
                c.lcol = mix3(c.lcol, [0.7, 0.85, 1.0], a * 0.7);
            }
            5 => {
                // Old Days
                if u < 0.03 * a {
                    c.dead_light = true;
                } else if u < 0.08 * a {
                    c.faulty_light = true;
                }
                c.lb *= 1.0 - 0.06 * a;
                let tint = if u2 < 0.65 {
                    [1.0, 0.8, 0.56]
                } else {
                    [1.0, 0.88, 0.7]
                };
                c.lcol = mix3(c.lcol, tint, a);
            }
            _ => {}
        }
    }

    #[inline]
    pub fn cell_at(&self, i: i32, j: i32) -> Option<&Cell> {
        self.cells.get(&(i, j))
    }

    pub fn has_void_visible(&self) -> bool {
        self.cells
            .values()
            .any(|c| c.slot.is_some() && c.skin == 4 && c.skin_amt > 0.05)
    }

    pub fn at(&self, s: f32) -> PathPose {
        if self.path.is_empty() {
            return PathPose {
                x: 128.5 * CS,
                z: 128.5 * CS,
                hx: 1.0,
                hz: 0.0,
            };
        }
        let idx = self.path.partition_point(|seg| seg.s1() < s);
        let seg = if idx < self.path.len() {
            &self.path[idx]
        } else {
            self.path.last().unwrap()
        };
        seg.eval(s)
    }

    fn add_line(&mut self, x0: f32, z0: f32, x1: f32, z1: f32) {
        let dx = x1 - x0;
        let dz = z1 - z0;
        let len = (dx * dx + dz * dz).sqrt();
        if len < 1e-4 {
            return;
        }
        let s0 = self.path_len;
        let s1 = s0 + len;
        self.path.push(PathSeg::Line {
            s0,
            s1,
            x0,
            z0,
            x1,
            z1,
            hx: dx / len,
            hz: dz / len,
        });
        self.path_len = s1;
    }

    fn add_corner(&mut self, ci: i32, cj: i32, d_in: usize, d_out: usize) {
        let cx_cell = (ci as f32 + 0.5) * CS;
        let cz_cell = (cj as f32 + 0.5) * CS;
        let r = 1.6f32;
        let dx0 = DIRS[d_in][0] as f32;
        let dz0 = DIRS[d_in][1] as f32;
        let dx1 = DIRS[d_out][0] as f32;
        let dz1 = DIRS[d_out][1] as f32;

        // Entry point before corner, exit point after corner
        let ex0 = cx_cell - dx0 * r;
        let ez0 = cz_cell - dz0 * r;
        let ex1 = cx_cell + dx1 * r;
        let ez1 = cz_cell + dz1 * r;

        // Connect previous path end to arc start
        let prev = self.at(self.path_len);
        self.add_line(prev.x, prev.z, ex0, ez0);

        // Arc center is offset by r along d_out from entry point
        let acx = ex0 + dx1 * r;
        let acz = ez0 + dz1 * r;
        let a0 = (ez0 - acz).atan2(ex0 - acx);
        let mut a1 = (ez1 - acz).atan2(ex1 - acx);
        // Pick shortest 90-degree turn
        let mut da = a1 - a0;
        while da > PI {
            da -= 2.0 * PI;
        }
        while da < -PI {
            da += 2.0 * PI;
        }
        a1 = a0 + da;

        let arc_len = r * da.abs().max(FRAC_PI_2 * 0.5);
        let s0 = self.path_len;
        let s1 = s0 + arc_len;
        self.path.push(PathSeg::Arc {
            s0,
            s1,
            cx: acx,
            cz: acz,
            r,
            a0,
            a1,
        });
        self.path_len = s1;
    }

    fn is_free(&self, i: i32, j: i32) -> bool {
        !self.cells.contains_key(&(i, j))
    }

    fn run_free(&self, si: i32, sj: i32, dir: usize, want: i32) -> i32 {
        let [dx, dz] = DIRS[dir];
        let mut n = 0;
        for step in 1..=want {
            let ni = si + dx * step;
            let nj = sj + dz * step;
            if !self.is_free(ni, nj) {
                break;
            }
            // Keep at least 1 cell clearance ahead/sideways from unrelated cells
            let mut blocked = false;
            for (d, &[ddx, ddz]) in DIRS.iter().enumerate() {
                if d == opp(dir) {
                    continue;
                }
                let ai = ni + ddx;
                let aj = nj + ddz;
                if self.cells.contains_key(&(ai, aj)) {
                    blocked = true;
                    break;
                }
            }
            if blocked {
                break;
            }
            n = step;
        }
        n
    }

    fn link_cells(&mut self, a: (i32, i32), b: (i32, i32), dir: usize) {
        if let Some(ca) = self.cells.get_mut(&a) {
            ca.open[dir] = true;
        }
        if let Some(cb) = self.cells.get_mut(&b) {
            cb.open[opp(dir)] = true;
        }
    }

    pub fn extend(&mut self) {
        if self.since_hall > 16 && self.rng.next_f32() < 0.4 {
            let plat_first = self.rng.next_f32() < 0.5;
            #[allow(clippy::if_same_then_else)]
            let ok = if plat_first {
                self.try_platform() || self.try_hall()
            } else {
                self.try_hall() || self.try_platform()
            };
            if ok {
                self.since_hall = 0;
                return;
            }
        }

        let hd = self.head_dir;
        let want = 3 + self.rng.next_i32(5);
        let n = self.run_free(self.head_i, self.head_j, hd, want);

        if n > 0 {
            let [dx, dz] = DIRS[hd];
            let mut run_coords = Vec::with_capacity(n as usize);
            for step in 1..=n {
                self.step_skin();
                let ni = self.head_i + dx * step;
                let nj = self.head_j + dz * step;
                let pd = self.head_pd + step as f32 * CS;
                let mut c = self.make_cell(ni, nj, CellKind::Corr, pd);
                c.axis = (hd & 1) as u8;
                c.is_path = true;
                c.tin = opp(hd) as i8;
                c.tout = hd as i8;
                self.cells.insert((ni, nj), c);
                let prev = (ni - dx, nj - dz);
                if let Some(pc) = self.cells.get_mut(&prev) {
                    pc.tout = hd as i8;
                }
                self.link_cells(prev, (ni, nj), hd);
                run_coords.push((ni, nj));
            }
            self.head_i += dx * n;
            self.head_j += dz * n;
            self.head_pd += n as f32 * CS;
            self.since_hall += n;

            // Connect straight path to the cell just before corner (or end)
            let end_x = (self.head_i as f32 + 0.5) * CS;
            let end_z = (self.head_j as f32 + 0.5) * CS;
            let prev = self.at(self.path_len);
            let target_x = end_x - dx as f32 * 1.6;
            let target_z = end_z - dz as f32 * 1.6;
            self.add_line(prev.x, prev.z, target_x, target_z);

            // Side stubs along intermediate corridor cells
            if run_coords.len() > 2 {
                for &(ci, cj) in &run_coords[1..run_coords.len() - 1] {
                    if self.rng.next_f32() < 0.2 {
                        let side_dir = if self.rng.next_f32() < 0.5 {
                            (hd + 1) & 3
                        } else {
                            (hd + 3) & 3
                        };
                        self.try_stub(ci, cj, side_dir, false);
                    }
                }
            }
        }

        // Choose turn direction with zigzag preference (forbid 3 consecutive turns same way)
        let left = (hd + 3) & 3;
        let right = (hd + 1) & 3;
        let fl = self.run_free(self.head_i, self.head_j, left, 4);
        let fr = self.run_free(self.head_i, self.head_j, right, 4);

        let mut cand = Vec::with_capacity(2);
        if fl >= 2 {
            cand.push((left, -1i32));
        }
        if fr >= 2 {
            cand.push((right, 1i32));
        }
        if cand.is_empty() {
            if fl > 0 {
                cand.push((left, -1));
            }
            if fr > 0 {
                cand.push((right, 1));
            }
        }

        let chosen = if cand.len() == 2 {
            if self.turn_run >= 2 {
                // Must turn opposite to last_turn
                if self.last_turn == 1 {
                    (left, -1)
                } else {
                    (right, 1)
                }
            } else if self.last_turn != 0 && self.rng.next_f32() < 0.65 {
                if self.last_turn == 1 {
                    (left, -1)
                } else {
                    (right, 1)
                }
            } else if self.rng.next_f32() < 0.5 {
                cand[0]
            } else {
                cand[1]
            }
        } else if cand.len() == 1 {
            cand[0]
        } else {
            // Emergency straight fallback
            let [dx, dz] = DIRS[hd];
            let ni = self.head_i + dx;
            let nj = self.head_j + dz;
            if self.is_free(ni, nj) {
                let mut c = self.make_cell(ni, nj, CellKind::Corr, self.head_pd + CS);
                c.axis = (hd & 1) as u8;
                c.is_path = true;
                c.tin = opp(hd) as i8;
                c.tout = hd as i8;
                self.cells.insert((ni, nj), c);
                self.link_cells((self.head_i, self.head_j), (ni, nj), hd);
                self.head_i = ni;
                self.head_j = nj;
                self.head_pd += CS;
                let p = self.at(self.path_len);
                self.add_line(p.x, p.z, (ni as f32 + 0.5) * CS, (nj as f32 + 0.5) * CS);
            }
            return;
        };

        let (nd, turn_sign) = chosen;
        if turn_sign == self.last_turn {
            self.turn_run += 1;
        } else {
            self.last_turn = turn_sign;
            self.turn_run = 1;
        }

        if let Some(end_c) = self.cells.get_mut(&(self.head_i, self.head_j)) {
            end_c.tout = nd as i8;
        }
        self.add_corner(self.head_i, self.head_j, hd, nd);

        // 45% chance of branch stub at corner continuing straight (60%) or opposite (40%)
        if self.rng.next_f32() < 0.45 {
            let bdir = if self.rng.next_f32() < 0.6 {
                hd
            } else {
                opp(nd)
            };
            self.try_stub(self.head_i, self.head_j, bdir, true);
        }

        self.head_dir = nd;
    }

    fn try_hall(&mut self) -> bool {
        let d = self.head_dir;
        let [dx, dz] = DIRS[d];
        let [sx, sz] = DIRS[(d + 1) & 3];

        // Check 4 along x 3 across (a = 1..=4, b = -1..=1) plus 1-cell border
        for a in 1..=5 {
            for b in -2..=2 {
                let ci = self.head_i + dx * a + sx * b;
                let cj = self.head_j + dz * a + sz * b;
                if !self.is_free(ci, cj) {
                    return false;
                }
            }
        }

        self.zone += 1;
        self.band = BANDS[(self.zone as usize) % BANDS.len()];
        self.station = self.zone;
        self.next_skin();

        let has_desk = self.rng.next_f32() < 0.7;
        let desk_a = if self.rng.next_f32() < 0.5 { 0 } else { 3 };
        let desk_b = if self.rng.next_f32() < 0.5 { -1 } else { 1 };

        for a in 0..4 {
            self.step_skin();
            for b in -1..=1 {
                let ci = self.head_i + dx * (a + 1) + sx * b;
                let cj = self.head_j + dz * (a + 1) + sz * b;
                let pd = self.head_pd + (a + 1) as f32 * CS;
                let mut c = self.make_cell(ci, cj, CellKind::Hall, pd);
                c.ceil = 3.4;
                c.axis = (d & 1) as u8;
                if b == 0 {
                    c.is_path = true;
                    c.tin = opp(d) as i8;
                    c.tout = d as i8;
                }
                if (a == 1 || a == 2) && (b == -1 || b == 1) {
                    c.pillar = true;
                    c.light = false;
                }
                if has_desk && a == desk_a && b == desk_b {
                    c.desk = true;
                }
                self.cells.insert((ci, cj), c);
            }
        }

        // Open internal hall edges and entry from head
        self.link_cells(
            (self.head_i, self.head_j),
            (self.head_i + dx, self.head_j + dz),
            d,
        );
        if let Some(hc) = self.cells.get_mut(&(self.head_i, self.head_j)) {
            hc.tout = d as i8;
        }
        for a in 0..4 {
            for b in -1..=1 {
                let ci = self.head_i + dx * (a + 1) + sx * b;
                let cj = self.head_j + dz * (a + 1) + sz * b;
                if a < 3 {
                    self.link_cells((ci, cj), (ci + dx, cj + dz), d);
                }
                if b < 1 {
                    self.link_cells((ci, cj), (ci + sx, cj + sz), (d + 1) & 3);
                }
            }
        }

        self.head_i += dx * 4;
        self.head_j += dz * 4;
        self.head_pd += 4.0 * CS;
        let prev = self.at(self.path_len);
        self.add_line(
            prev.x,
            prev.z,
            (self.head_i as f32 + 0.5) * CS,
            (self.head_j as f32 + 0.5) * CS,
        );
        true
    }

    fn try_platform(&mut self) -> bool {
        let d = self.head_dir;
        let [dx, dz] = DIRS[d];
        let side: i32 = if self.rng.next_f32() < 0.5 { 1 } else { -1 };
        let side_dir = if side == 1 { (d + 1) & 3 } else { (d + 3) & 3 };
        let [sx, sz] = DIRS[side_dir];
        let twin = self.rng.next_f32() < 0.45;
        let bs: &[i32] = if twin { &[-2, -1, 0, 1] } else { &[-1, 0, 1] };

        // Check gate cell at a=1, b=0 and platform/pit grid at a=2..=7
        if !self.is_free(self.head_i + dx, self.head_j + dz) {
            return false;
        }
        let b_min = if twin { -3 } else { -2 };
        let b_max = 2;
        for a in 2..=8 {
            for b in b_min..=b_max {
                let ci = self.head_i + dx * a + sx * b;
                let cj = self.head_j + dz * a + sz * b;
                if !self.is_free(ci, cj) {
                    return false;
                }
            }
        }

        self.zone += 1;
        self.band = BANDS[(self.zone as usize) % BANDS.len()];
        self.station = self.zone;
        self.next_skin();

        // Gate cell at a = 1
        let gi = self.head_i + dx;
        let gj = self.head_j + dz;
        let mut gc = self.make_cell(gi, gj, CellKind::Gate, self.head_pd + CS);
        gc.ceil = 3.2;
        gc.axis = (d & 1) as u8;
        gc.is_path = true;
        gc.tin = opp(d) as i8;
        gc.tout = d as i8;
        self.cells.insert((gi, gj), gc);
        self.link_cells((self.head_i, self.head_j), (gi, gj), d);
        if let Some(hc) = self.cells.get_mut(&(self.head_i, self.head_j)) {
            hc.tout = d as i8;
        }

        let train_pos = self.rng.next_f32() < 0.4;
        let train_neg = twin && self.rng.next_f32() < 0.4;

        for a in 1..=6 {
            self.step_skin();
            for &b in bs {
                let ci = gi + dx * a + sx * b;
                let cj = gj + dz * a + sz * b;
                let pd = self.head_pd + (a + 1) as f32 * CS;
                let is_pit = b == 1 || (twin && b == -2);
                let kind = if is_pit {
                    CellKind::Pit
                } else {
                    CellKind::Plat
                };
                let mut c = self.make_cell(ci, cj, kind, pd);
                c.ceil = 4.2;
                c.axis = (d & 1) as u8;

                if is_pit {
                    c.floor_y = -1.1;
                    c.light = false;
                    let toward = if b == 1 { opp(side_dir) } else { side_dir };
                    let mouth = if a == 1 {
                        opp(d) as i8
                    } else if a == 6 {
                        d as i8
                    } else {
                        -1
                    };
                    let has_train = if b == 1 { train_pos } else { train_neg };
                    c.plat = Some(PlatMeta {
                        toward,
                        mouth,
                        train: has_train,
                    });
                } else {
                    c.lcol = [0.84, 0.93, 1.0];
                    c.lb = 0.85 + 0.1 * self.rng.next_f32();
                    self.apply_skin(&mut c);
                    if b == 0 {
                        c.is_path = true;
                        c.tin = opp(d) as i8;
                        c.tout = d as i8;
                    }
                    if b != 0 && (a == 2 || a == 5) {
                        c.pillar = true;
                        c.light = false;
                    }
                }
                self.cells.insert((ci, cj), c);
            }
        }

        // Link gate -> platform entry
        self.link_cells((gi, gj), (gi + dx, gj + dz), d);
        if let Some(g) = self.cells.get_mut(&(gi, gj)) {
            g.door[d] = Some(DoorSpec {
                half: 1.6,
                h: 2.5,
                kind: DoorKind::Gate,
            });
        }

        // Open internal platform/pit grid edges
        for a in 1..=6 {
            for (idx, &b) in bs.iter().enumerate() {
                let ci = gi + dx * a + sx * b;
                let cj = gj + dz * a + sz * b;
                if a < 6 {
                    self.link_cells((ci, cj), (ci + dx, cj + dz), d);
                }
                if idx + 1 < bs.len() {
                    self.link_cells((ci, cj), (ci + sx, cj + sz), side_dir);
                }
            }
        }

        self.head_i = gi + dx * 6;
        self.head_j = gj + dz * 6;
        self.head_pd += 7.0 * CS;
        let prev = self.at(self.path_len);
        self.add_line(
            prev.x,
            prev.z,
            (self.head_i as f32 + 0.5) * CS,
            (self.head_j as f32 + 0.5) * CS,
        );
        true
    }

    fn stub_ring_free(&self, coords: &[(i32, i32)], parent: (i32, i32)) -> bool {
        for &(ci, cj) in coords {
            if !self.is_free(ci, cj) {
                return false;
            }
            for [dx, dz] in DIRS {
                let ni = ci + dx;
                let nj = cj + dz;
                if (ni, nj) == parent || coords.contains(&(ni, nj)) {
                    continue;
                }
                if !self.is_free(ni, nj) {
                    return false;
                }
            }
        }
        true
    }

    fn try_stub(&mut self, pi: i32, pj: i32, dir: usize, force_branch: bool) -> bool {
        let [dx, dz] = DIRS[dir];
        let parent_pd = self
            .cells
            .get(&(pi, pj))
            .map(|c| c.pd)
            .unwrap_or(self.head_pd);
        let u = if force_branch {
            0.9
        } else {
            self.rng.next_f32()
        };

        if u < 0.22 {
            // Stairs: 2 cells, ceil 4.6 / 6.2, floor_y 1.02 / 2.6
            let c1 = (pi + dx, pj + dz);
            let c2 = (pi + dx * 2, pj + dz * 2);
            if !self.stub_ring_free(&[c1, c2], (pi, pj)) {
                return false;
            }
            for (idx, &(ci, cj)) in [c1, c2].iter().enumerate() {
                let mut c =
                    self.make_cell(ci, cj, CellKind::Stairs, parent_pd + (idx + 1) as f32 * CS);
                c.axis = (dir & 1) as u8;
                c.stair_step = (idx + 1) as u8;
                c.stair_dir = dir;
                c.ceil = if idx == 0 { 4.6 } else { 6.2 };
                c.floor_y = if idx == 0 { 1.02 } else { 2.6 };
                self.cells.insert((ci, cj), c);
            }
            self.link_cells((pi, pj), c1, dir);
            self.link_cells(c1, c2, dir);
            true
        } else if u < 0.42 {
            // Toilet: 1 cell, door half = 0.6, ceil 2.7, warm light
            let c1 = (pi + dx, pj + dz);
            if !self.stub_ring_free(&[c1], (pi, pj)) {
                return false;
            }
            let mut c = self.make_cell(c1.0, c1.1, CellKind::Toilet, parent_pd + CS);
            c.ceil = 2.7;
            c.lcol = [1.0, 0.88, 0.72];
            c.lb = 0.88;
            self.apply_skin(&mut c);
            c.door[opp(dir)] = Some(DoorSpec {
                half: 0.6,
                h: 2.2,
                kind: DoorKind::Toilet,
            });
            self.cells.insert(c1, c);
            self.link_cells((pi, pj), c1, dir);
            if let Some(pc) = self.cells.get_mut(&(pi, pj)) {
                pc.door[dir] = Some(DoorSpec {
                    half: 0.6,
                    h: 2.2,
                    kind: DoorKind::Toilet,
                });
            }
            true
        } else if u < 0.58 {
            // Dead end: 1-2 cells
            let len = 1 + self.rng.next_i32(2);
            let mut coords = Vec::with_capacity(len as usize);
            for k in 1..=len {
                coords.push((pi + dx * k, pj + dz * k));
            }
            if !self.stub_ring_free(&coords, (pi, pj)) {
                return false;
            }
            let mut prev = (pi, pj);
            for (idx, &co) in coords.iter().enumerate() {
                let mut c = self.make_cell(
                    co.0,
                    co.1,
                    CellKind::Dead,
                    parent_pd + (idx + 1) as f32 * CS,
                );
                c.axis = (dir & 1) as u8;
                self.cells.insert(co, c);
                self.link_cells(prev, co, dir);
                prev = co;
            }
            true
        } else if u < 0.66 {
            // Shop: 1 cell, door half = 1.4, ceil 2.8, shutter half-down
            let c1 = (pi + dx, pj + dz);
            if !self.stub_ring_free(&[c1], (pi, pj)) {
                return false;
            }
            let mut c = self.make_cell(c1.0, c1.1, CellKind::Shop, parent_pd + CS);
            c.ceil = 2.8;
            c.lcol = [1.0, 0.94, 0.82];
            c.lb = 0.72;
            self.apply_skin(&mut c);
            c.door[opp(dir)] = Some(DoorSpec {
                half: 1.4,
                h: 2.35,
                kind: DoorKind::Shop,
            });
            self.cells.insert(c1, c);
            self.link_cells((pi, pj), c1, dir);
            if let Some(pc) = self.cells.get_mut(&(pi, pj)) {
                pc.door[dir] = Some(DoorSpec {
                    half: 1.4,
                    h: 2.35,
                    kind: DoorKind::Shop,
                });
            }
            true
        } else {
            // Pass (1-3 + 1 turn) or Branch (2-4 + 1 turn)
            let is_branch = force_branch || self.rng.next_f32() < 0.4;
            let len = if is_branch {
                2 + self.rng.next_i32(3)
            } else {
                1 + self.rng.next_i32(3)
            };
            let turn_dir = if self.rng.next_f32() < 0.5 {
                (dir + 1) & 3
            } else {
                (dir + 3) & 3
            };
            let [tx, tz] = DIRS[turn_dir];
            let mut coords = Vec::with_capacity((len + 1) as usize);
            for k in 1..=len {
                coords.push((pi + dx * k, pj + dz * k));
            }
            let last = *coords.last().unwrap();
            coords.push((last.0 + tx, last.1 + tz));

            if !self.stub_ring_free(&coords, (pi, pj)) {
                return false;
            }
            let kind = if is_branch {
                CellKind::Branch
            } else {
                CellKind::Pass
            };
            let mut prev = (pi, pj);
            for (idx, &co) in coords.iter().enumerate() {
                let is_turn = idx == coords.len() - 1;
                let step_dir = if is_turn { turn_dir } else { dir };
                let mut c = self.make_cell(co.0, co.1, kind, parent_pd + (idx + 1) as f32 * CS);
                c.axis = (step_dir & 1) as u8;
                self.cells.insert(co, c);
                self.link_cells(prev, co, step_dir);
                prev = co;
            }
            true
        }
    }

    pub fn update(&mut self, cam_s: f32, _eye: [f32; 3], atlas: &dyn AtlasRects) {
        while self.path_len < cam_s + 56.0 {
            self.extend();
        }

        // Drop cells well behind camera
        let drop_keys: Vec<(i32, i32)> = self
            .cells
            .iter()
            .filter(|(_, c)| c.pd < cam_s - 28.0)
            .map(|(&k, _)| k)
            .collect();
        for key in drop_keys {
            self.drop_cell(key.0, key.1);
        }

        // Trim old path segments
        let keep_s = cam_s - 32.0;
        let drop_n = self.path.partition_point(|seg| seg.s1() < keep_s);
        if drop_n > 16 {
            self.path.drain(0..drop_n);
        }

        self.build_pending(atlas);
    }

    pub fn drop_cell(&mut self, i: i32, j: i32) {
        if let Some(c) = self.cells.remove(&(i, j)) {
            if let Some(slot) = c.slot {
                self.slot_count[slot] = 0;
                self.slot_cell[slot] = None;
            }
            for ps in c.poster_slots {
                if ps < self.posters.len() {
                    self.posters[ps] = None;
                }
            }
            for b in 0..4 {
                self.stat[stat_idx(i, j, b)] = [0.0; 4];
            }
        }
    }

    pub fn rebase(&mut self, di: i32, dj: i32, atlas: &dyn AtlasRects) {
        if di == 0 && dj == 0 {
            return;
        }
        let dx = -(di as f32) * CS;
        let dz = -(dj as f32) * CS;

        let mut moved = HashMap::with_capacity(self.cells.len());
        for ((ci, cj), mut c) in self.cells.drain() {
            c.i = ci - di;
            c.j = cj - dj;
            if c.sec[3] > 0.0 {
                c.sec[0] += dx;
                c.sec[2] += dz;
            }
            for p in &mut c.props {
                p.x += dx;
                p.z += dz;
            }
            c.slot = None;
            c.poster_slots.clear();
            moved.insert((c.i, c.j), c);
        }
        self.cells = moved;
        self.head_i -= di;
        self.head_j -= dj;
        for seg in &mut self.path {
            seg.shift(dx, dz);
        }
        self.slot_count = [0; NSLOT];
        self.slot_cell = [None; NSLOT];
        self.posters = [None; 64];
        self.stat.fill([0.0; 4]);
        self.rebase_count = self.rebase_count.wrapping_add(1);
        self.last_rebase = (di, dj);
        self.build_pending(atlas);
    }

    fn alloc_slot(&mut self, key: (i32, i32)) -> Option<usize> {
        for s in 0..NSLOT {
            if self.slot_cell[s].is_none() {
                self.slot_cell[s] = Some(key);
                return Some(s);
            }
        }
        // Evict furthest-behind slot
        let mut worst: Option<(usize, f32)> = None;
        for s in 0..NSLOT {
            if let Some(ck) = self.slot_cell[s]
                && let Some(c) = self.cells.get(&ck)
                && worst.is_none_or(|(_, pd)| c.pd < pd)
            {
                worst = Some((s, c.pd));
            }
        }
        if let Some((s, _)) = worst {
            if let Some(old_k) = self.slot_cell[s] {
                self.drop_cell(old_k.0, old_k.1);
            }
            self.slot_cell[s] = Some(key);
            return Some(s);
        }
        None
    }

    fn write_stat(&mut self, c: &Cell) {
        let i = c.i;
        let j = c.j;
        let b0 = if c.light && !c.dead_light {
            [
                c.lcol[0] * c.lb,
                c.lcol[1] * c.lb,
                c.lcol[2] * c.lb,
                c.ceil - 0.08,
            ]
        } else {
            [0.0, 0.0, 0.0, 0.0]
        };
        self.stat[stat_idx(i, j, 0)] = b0;
        self.stat[stat_idx(i, j, 1)] = c.sec;
        self.stat[stat_idx(i, j, 2)] = [c.skin as f32, c.skin_amt, c.floor_y, c.ceil];
        self.stat[stat_idx(i, j, 3)] = [c.hue[0], c.hue[1], c.hue[2], c.band as f32];
    }

    fn build_pending(&mut self, atlas: &dyn AtlasRects) {
        let keys: Vec<(i32, i32)> = self
            .cells
            .iter()
            .filter(|(_, c)| c.slot.is_none())
            .map(|(&k, _)| k)
            .collect();
        for key in keys {
            self.build(key.0, key.1, atlas);
        }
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
            // Frustum / behind-camera cull with generous radius for 4m cells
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

struct NeighborInfo {
    kind: CellKind,
    ceil: f32,
    floor_y: f32,
}

impl World {
    pub fn build(&mut self, i: i32, j: i32, atlas: &dyn AtlasRects) {
        if !self.cells.contains_key(&(i, j)) {
            return;
        }
        let Some(slot) = self.alloc_slot((i, j)) else {
            return;
        };

        let mut neighbors: [Option<NeighborInfo>; 4] = [None, None, None, None];
        for d in 0..4 {
            let ni = i + DIRS[d][0];
            let nj = j + DIRS[d][1];
            if let Some(nc) = self.cells.get(&(ni, nj)) {
                neighbors[d] = Some(NeighborInfo {
                    kind: nc.kind,
                    ceil: nc.ceil,
                    floor_y: nc.floor_y,
                });
            }
        }

        let Some(mut c) = self.cells.remove(&(i, j)) else {
            return;
        };
        c.slot = Some(slot);
        c.poster_slots.clear();
        c.props.clear();

        // Pre-allocate up to 6 poster slot indices that this cell might claim.
        let mut free_posters = Vec::with_capacity(6);
        for idx in 0..self.posters.len() {
            if self.posters[idx].is_none() {
                free_posters.push(idx);
                if free_posters.len() >= 6 {
                    break;
                }
            }
        }
        let mut claimed_posters: Vec<(usize, PosterSlot)> = Vec::new();
        let mut rng = Mulberry32::new(c.id.wrapping_mul(2_654_435_761) ^ 0x9E37_79B9);

        let base = slot * SLOT_V;
        let v_count = {
            let mut w = Writer::new(&mut self.verts[base..base + SLOT_V]);
            Self::geom_cell(
                &mut w,
                &mut c,
                &neighbors,
                atlas,
                &mut rng,
                &mut free_posters,
                &mut claimed_posters,
            );
            w.count
        };

        for (ps_idx, ps) in claimed_posters {
            self.posters[ps_idx] = Some(ps);
            c.poster_slots.push(ps_idx);
        }

        self.slot_count[slot] = v_count;
        self.write_stat(&c);
        self.cells.insert((i, j), c);
    }

    fn geom_cell(
        w: &mut Writer<'_>,
        c: &mut Cell,
        neighbors: &[Option<NeighborInfo>; 4],
        atlas: &dyn AtlasRects,
        rng: &mut Mulberry32,
        free_posters: &mut Vec<usize>,
        claimed_posters: &mut Vec<(usize, PosterSlot)>,
    ) {
        let cx = c.cx();
        let cz = c.cz();
        let h = CS * 0.5;
        let x0 = cx - h;
        let x1 = cx + h;
        let z0 = cz - h;
        let z1 = cz + h;
        let fy = c.floor_y;
        let cy = c.ceil;
        let sk = c.skin;

        // Floor (non-pit, non-stairs)
        if c.kind != CellKind::Pit && c.kind != CellKind::Stairs {
            w.quad(
                [x0, fy, z1],
                [x1, fy, z1],
                [x1, fy, z0],
                [x0, fy, z0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 2.0, 2.0],
                [mat::FLOOR, pal::WHITE, 0, sk],
            );
        }

        // Ceiling & lighting fixture
        Self::geom_ceiling(w, c, atlas, rng);

        // Tactile paving
        Self::geom_tactile(w, c, neighbors);

        // Walls / doorways / height transitions
        let mut poster_k = 0usize;
        for (d, neighbor) in neighbors.iter().enumerate() {
            let fr = frame_of(cx, cz, d);
            if c.open[d] {
                // Transom wall if neighbor ceiling is lower
                if let Some(nb) = neighbor {
                    if nb.ceil < cy - 0.05 {
                        w.fquad(
                            &fr,
                            -h,
                            nb.ceil,
                            h,
                            cy,
                            0.0,
                            [0.0, 0.0, 2.0, (cy - nb.ceil) * 0.5],
                            [mat::WALL, c.band, 0, sk],
                        );
                    }
                    // Step riser if neighbor floor is lower (e.g., platform edge to pit)
                    if nb.floor_y < fy - 0.05
                        && c.kind == CellKind::Plat
                        && nb.kind == CellKind::Pit
                    {
                        // Platform overhang lip & warning yellow nose
                        w.fbox(
                            &fr,
                            -h,
                            fy - 0.14,
                            -0.06,
                            h,
                            fy,
                            0.12,
                            [mat::FIXT, pal::NOSE, 0, sk],
                            FACE_ALL,
                        );
                        w.fquad(
                            &fr,
                            -h,
                            nb.floor_y,
                            h,
                            fy - 0.14,
                            0.0,
                            [0.0, 0.0, 2.0, 1.0],
                            [mat::WALL, pal::FRAME, 0, sk],
                        );
                    }
                }
                // Partial doorway frame (toilet / shop / gate)
                if let Some(door) = c.door[d] {
                    let dh = door.half.min(h - 0.15);
                    let top = door.h.min(cy);
                    // Left & right jamb walls
                    w.fquad(
                        &fr,
                        -h,
                        fy,
                        -dh,
                        cy,
                        0.0,
                        [0.0, 0.0, 1.0, 1.5],
                        [mat::WALL, c.band, 0, sk],
                    );
                    w.fquad(
                        &fr,
                        dh,
                        fy,
                        h,
                        cy,
                        0.0,
                        [0.0, 0.0, 1.0, 1.5],
                        [mat::WALL, c.band, 0, sk],
                    );
                    // Header above opening
                    if top < cy {
                        w.fquad(
                            &fr,
                            -dh,
                            top,
                            dh,
                            cy,
                            0.0,
                            [0.0, 0.0, 1.0, 0.5],
                            [mat::WALL, c.band, 0, sk],
                        );
                    }
                    // Metal doorframe trim
                    w.fbox(
                        &fr,
                        -dh - 0.06,
                        fy,
                        0.0,
                        -dh,
                        top,
                        0.08,
                        [mat::METAL, pal::FRAME, 0, sk],
                        FACE_ALL,
                    );
                    w.fbox(
                        &fr,
                        dh,
                        fy,
                        0.0,
                        dh + 0.06,
                        top,
                        0.08,
                        [mat::METAL, pal::FRAME, 0, sk],
                        FACE_ALL,
                    );
                    w.fbox(
                        &fr,
                        -dh - 0.06,
                        top,
                        0.0,
                        dh + 0.06,
                        top + 0.08,
                        0.08,
                        [mat::METAL, pal::FRAME, 0, sk],
                        FACE_ALL,
                    );
                }
            } else {
                // Solid wall
                w.fquad(
                    &fr,
                    -h,
                    fy,
                    h,
                    cy,
                    0.0,
                    [0.0, 0.0, 2.0, (cy - fy) * 0.5],
                    [mat::WALL, c.band, 0, sk],
                );
                // Baseboard
                w.fbox(
                    &fr,
                    -h,
                    fy,
                    0.0,
                    h,
                    fy + 0.12,
                    0.04,
                    [mat::METAL, pal::FRAME, 0, sk],
                    FACE_PZ | FACE_PY,
                );
                // Colored station line stripe
                if c.kind != CellKind::Pit && c.kind != CellKind::Toilet && c.kind != CellKind::Shop
                {
                    w.fquad(
                        &fr,
                        -h,
                        fy + 1.15,
                        h,
                        fy + 1.29,
                        0.012,
                        [0.0, 0.0, 1.0, 1.0],
                        [mat::FIXT, c.band, 0, sk],
                    );
                }

                // Wall decoration
                if c.kind == CellKind::Pit {
                    Self::decor_pit_wall(
                        w,
                        c,
                        &fr,
                        d,
                        atlas,
                        rng,
                        free_posters,
                        claimed_posters,
                        &mut poster_k,
                    );
                } else if c.kind != CellKind::Toilet && c.kind != CellKind::Shop {
                    Self::decor_wall(
                        w,
                        c,
                        &fr,
                        d,
                        atlas,
                        rng,
                        free_posters,
                        claimed_posters,
                        &mut poster_k,
                    );
                }
            }
        }

        // Structural pillar
        if c.pillar {
            let pr = 0.34;
            w.wbox(
                cx - pr,
                fy,
                cz - pr,
                cx + pr,
                cy,
                cz + pr,
                [mat::WALL, c.band, 0, sk],
                FACE_ALL ^ FACE_PY ^ FACE_NY,
            );
            // Pillar base & band trim
            w.wbox(
                cx - pr - 0.03,
                fy,
                cz - pr - 0.03,
                cx + pr + 0.03,
                fy + 0.18,
                cz + pr + 0.03,
                [mat::METAL, pal::FRAME, 0, sk],
                FACE_ALL ^ FACE_NY,
            );
            w.wbox(
                cx - pr - 0.01,
                fy + 1.15,
                cz - pr - 0.01,
                cx + pr + 0.01,
                fy + 1.29,
                cz + pr + 0.01,
                [mat::FIXT, c.band, 0, sk],
                FACE_ALL ^ FACE_PY ^ FACE_NY,
            );
        }

        // Specialized room geometry
        match c.kind {
            CellKind::Stairs => Self::geom_stairs(w, c),
            CellKind::Toilet => Self::geom_toilet(w, c, atlas, rng),
            CellKind::Pit => Self::geom_pit(w, c, atlas, rng),
            CellKind::Gate => Self::geom_gate(w, c, atlas, rng),
            CellKind::Shop => Self::geom_shop(w, c, atlas, rng),
            CellKind::Hall if c.desk => Self::geom_desk(w, c, rng),
            _ => {}
        }

        // Skin-specific geometry overlays
        if c.skin_amt > 0.05 {
            match c.skin {
                1 => Self::geom_rust(w, c, rng),
                2 => Self::geom_plants(w, c, atlas, rng, false),
                3 => Self::geom_plants(w, c, atlas, rng, true),
                5 => Self::geom_old(w, c, atlas, rng),
                _ => {}
            }
        }
    }

    fn sign_pick(c: &Cell, rng: &mut Mulberry32) -> &'static str {
        match c.kind {
            CellKind::Plat => {
                if rng.next_f32() < 0.5 {
                    "sign_plat"
                } else {
                    "sign_line"
                }
            }
            CellKind::Hall | CellKind::Gate => {
                if rng.next_f32() < 0.5 {
                    "sign_exit"
                } else {
                    "sign_transfer"
                }
            }
            CellKind::Toilet => "sign_wc",
            _ => {
                let u = rng.next_f32();
                if u < 0.34 {
                    "sign_exit"
                } else if u < 0.67 {
                    "sign_line"
                } else {
                    "sign_transfer"
                }
            }
        }
    }

    fn geom_ceiling(w: &mut Writer<'_>, c: &Cell, atlas: &dyn AtlasRects, rng: &mut Mulberry32) {
        let cx = c.cx();
        let cz = c.cz();
        let h = CS * 0.5;
        let cy = c.ceil;
        let sk = c.skin;

        // Ceiling slab (skip in full Void skin for open dark sky above)
        if !(sk == 4 && c.skin_amt > 0.65) {
            w.quad(
                [cx - h, cy, cz - h],
                [cx + h, cy, cz - h],
                [cx + h, cy, cz + h],
                [cx - h, cy, cz + h],
                [0.0, -1.0, 0.0],
                [0.0, 0.0, 2.0, 2.0],
                [mat::CEIL, pal::WHITE, 0, sk],
            );
        }

        // Fluorescent ceiling lamp fixture
        if c.light {
            let (lx, lz) = if c.axis == 0 {
                (0.72, 0.14)
            } else {
                (0.14, 0.72)
            };
            // Housing box
            w.wbox(
                cx - lx,
                cy - 0.07,
                cz - lz,
                cx + lx,
                cy,
                cz + lz,
                [mat::METAL, pal::FRAME, 0, sk],
                FACE_ALL ^ FACE_PY,
            );
            // Glowing diffuser strip (dim/dark if dead_light)
            let lamp_flag = if c.dead_light { 0 } else { 1 };
            w.quad(
                [cx - lx + 0.04, cy - 0.075, cz - lz + 0.03],
                [cx + lx - 0.04, cy - 0.075, cz - lz + 0.03],
                [cx + lx - 0.04, cy - 0.075, cz + lz - 0.03],
                [cx - lx + 0.04, cy - 0.075, cz + lz - 0.03],
                [0.0, -1.0, 0.0],
                [0.0, 0.0, 1.0, 1.0],
                [mat::LAMP, pal::WHITE, lamp_flag, sk],
            );
        }

        // Occasional overhead hanging station sign on path cells
        if c.is_path
            && matches!(c.kind, CellKind::Corr | CellKind::Hall | CellKind::Plat)
            && rng.next_f32() < 0.22
        {
            let sign_name = Self::sign_pick(c, rng);
            let uv = auv(atlas, sign_name, sk, Some(rng));
            let sy0 = cy - 0.56;
            let sy1 = cy - 0.18;
            let sw = 0.78;
            if c.axis == 0 {
                // Sign facing along X
                w.wbox(
                    cx - 0.03,
                    sy0,
                    cz - sw,
                    cx + 0.03,
                    sy1,
                    cz + sw,
                    [mat::METAL, pal::FRAME, 0, sk],
                    FACE_ALL,
                );
                w.quad(
                    [cx - 0.035, sy0 + 0.02, cz - sw + 0.02],
                    [cx - 0.035, sy0 + 0.02, cz + sw - 0.02],
                    [cx - 0.035, sy1 - 0.02, cz + sw - 0.02],
                    [cx - 0.035, sy1 - 0.02, cz - sw + 0.02],
                    [-1.0, 0.0, 0.0],
                    uv,
                    [mat::ATLAS, 0, 1, sk],
                );
                w.quad(
                    [cx + 0.035, sy0 + 0.02, cz + sw - 0.02],
                    [cx + 0.035, sy0 + 0.02, cz - sw + 0.02],
                    [cx + 0.035, sy1 - 0.02, cz - sw + 0.02],
                    [cx + 0.035, sy1 - 0.02, cz + sw - 0.02],
                    [1.0, 0.0, 0.0],
                    uv,
                    [mat::ATLAS, 0, 1, sk],
                );
                // Hanging rods
                for &sz in &[cz - sw * 0.7, cz + sw * 0.7] {
                    w.wbox(
                        cx - 0.015,
                        sy1,
                        sz - 0.015,
                        cx + 0.015,
                        cy,
                        sz + 0.015,
                        [mat::METAL, pal::STEEL, 0, sk],
                        FACE_ALL ^ FACE_PY ^ FACE_NY,
                    );
                }
            } else {
                // Sign facing along Z
                w.wbox(
                    cx - sw,
                    sy0,
                    cz - 0.03,
                    cx + sw,
                    sy1,
                    cz + 0.03,
                    [mat::METAL, pal::FRAME, 0, sk],
                    FACE_ALL,
                );
                w.quad(
                    [cx - sw + 0.02, sy0 + 0.02, cz + 0.035],
                    [cx + sw - 0.02, sy0 + 0.02, cz + 0.035],
                    [cx + sw - 0.02, sy1 - 0.02, cz + 0.035],
                    [cx - sw + 0.02, sy1 - 0.02, cz + 0.035],
                    [0.0, 0.0, 1.0],
                    uv,
                    [mat::ATLAS, 0, 1, sk],
                );
                w.quad(
                    [cx + sw - 0.02, sy0 + 0.02, cz - 0.035],
                    [cx - sw + 0.02, sy0 + 0.02, cz - 0.035],
                    [cx - sw + 0.02, sy1 - 0.02, cz - 0.035],
                    [cx + sw - 0.02, sy1 - 0.02, cz - 0.035],
                    [0.0, 0.0, -1.0],
                    uv,
                    [mat::ATLAS, 0, 1, sk],
                );
                for &sx in &[cx - sw * 0.7, cx + sw * 0.7] {
                    w.wbox(
                        sx - 0.015,
                        sy1,
                        cz - 0.015,
                        sx + 0.015,
                        cy,
                        cz + 0.015,
                        [mat::METAL, pal::STEEL, 0, sk],
                        FACE_ALL ^ FACE_PY ^ FACE_NY,
                    );
                }
            }
        }
    }

    fn geom_tactile(w: &mut Writer<'_>, c: &Cell, neighbors: &[Option<NeighborInfo>; 4]) {
        if c.kind == CellKind::Pit || c.kind == CellKind::Stairs || c.kind == CellKind::Toilet {
            return;
        }
        let cx = c.cx();
        let cz = c.cz();
        let h = CS * 0.5;
        let ty = c.floor_y + 0.008;
        let sk = c.skin;

        // Platform edge tactile warning strip
        if c.kind == CellKind::Plat {
            for (d, neighbor) in neighbors.iter().enumerate() {
                if let Some(nb) = neighbor
                    && nb.kind == CellKind::Pit
                {
                    let fr = frame_of(cx, cz, d);
                    let p0 = fr.pt(-h, ty, 0.35);
                    let p1 = fr.pt(h, ty, 0.35);
                    let p2 = fr.pt(h, ty, 0.72);
                    let p3 = fr.pt(-h, ty, 0.72);
                    w.quad(
                        p0,
                        p1,
                        p2,
                        p3,
                        [0.0, 1.0, 0.0],
                        [0.0, 0.0, 4.0, 1.0],
                        [mat::TACT, pal::NOSE, 0, sk],
                    );
                }
            }
        }

        // Guiding tactile strip along main path
        if c.is_path {
            let tw = 0.16;
            if c.axis == 0 {
                w.quad(
                    [cx - h, ty, cz - tw],
                    [cx + h, ty, cz - tw],
                    [cx + h, ty, cz + tw],
                    [cx - h, ty, cz + tw],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 4.0, 1.0],
                    [mat::TACT, pal::NOSE, 0, sk],
                );
            } else {
                w.quad(
                    [cx - tw, ty, cz + h],
                    [cx + tw, ty, cz + h],
                    [cx + tw, ty, cz - h],
                    [cx - tw, ty, cz - h],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0, 4.0],
                    [mat::TACT, pal::NOSE, 0, sk],
                );
            }
        }
    }

    fn geom_stairs(w: &mut Writer<'_>, c: &Cell) {
        let cx = c.cx();
        let cz = c.cz();
        let h = CS * 0.5;
        let fr = frame_of(cx, cz, opp(c.stair_dir));
        let sk = c.skin;
        let base_y = if c.stair_step <= 1 { 0.0 } else { 1.56 };
        let steps = 8;
        let step_h = 0.195;
        let step_d = CS / steps as f32;

        for s in 0..steps {
            let y0 = base_y + s as f32 * step_h;
            let y1 = y0 + step_h;
            let w0 = s as f32 * step_d;
            let w1 = w0 + step_d;
            w.fbox(
                &fr,
                -h + 0.04,
                y0,
                w0,
                h - 0.04,
                y1,
                w1,
                [mat::FLOOR, pal::STEEL, 0, sk],
                FACE_PY | FACE_NZ | FACE_PZ,
            );
            // Yellow anti-slip nosing
            w.fbox(
                &fr,
                -h + 0.05,
                y1 - 0.02,
                w0,
                h - 0.05,
                y1 + 0.005,
                w0 + 0.06,
                [mat::FIXT, pal::NOSE, 0, sk],
                FACE_PY | FACE_NZ,
            );
        }

        // Side handrails
        for &su in &[-h + 0.12, h - 0.12] {
            let y_start = base_y + 0.92;
            let y_end = base_y + steps as f32 * step_h + 0.92;
            let p0 = fr.pt(su - 0.03, y_start, 0.0);
            let p1 = fr.pt(su + 0.03, y_start, 0.0);
            let p2 = fr.pt(su + 0.03, y_end, CS);
            let p3 = fr.pt(su - 0.03, y_end, CS);
            w.quad(
                p0,
                p1,
                p2,
                p3,
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0, 1.0],
                [mat::METAL, pal::STEEL, 0, sk],
            );
        }
    }

    fn geom_toilet(w: &mut Writer<'_>, c: &Cell, atlas: &dyn AtlasRects, rng: &mut Mulberry32) {
        let cx = c.cx();
        let cz = c.cz();
        let sk = c.skin;
        // Find entry direction
        let entry = (0..4).find(|&d| c.open[d]).unwrap_or(0);
        let back = opp(entry);
        let fr = frame_of(cx, cz, back);

        // Two stall partition dividers on the back wall
        for &u in &[-0.65, 0.65] {
            w.fbox(
                &fr,
                u - 0.04,
                0.18,
                0.0,
                u + 0.04,
                2.05,
                1.35,
                [mat::FIXT, pal::DOOR, 0, sk],
                FACE_ALL,
            );
        }
        // Stall front doors
        let door_uv = auv(atlas, "door", sk, Some(rng));
        for &(u0, u1) in &[(-1.85, -0.72), (-0.58, 0.58), (0.72, 1.85)] {
            w.fbox(
                &fr,
                u0,
                0.18,
                1.30,
                u1,
                2.0,
                1.36,
                [mat::FIXT, pal::LOCKER, 0, sk],
                FACE_ALL,
            );
            w.fquad(
                &fr,
                u0 + 0.05,
                0.24,
                u1 - 0.05,
                1.94,
                1.37,
                door_uv,
                [mat::ATLAS, 0, 0, sk],
            );
        }

        // Sink counter along side wall
        let side = (entry + 1) & 3;
        let sfr = frame_of(cx, cz, side);
        w.fbox(
            &sfr,
            -1.2,
            0.78,
            0.0,
            1.2,
            0.86,
            0.52,
            [mat::FIXT, pal::WHITE, 0, sk],
            FACE_ALL,
        );
        // Mirror above sink
        w.fbox(
            &sfr,
            -1.05,
            1.05,
            0.0,
            1.05,
            1.88,
            0.04,
            [mat::METAL, pal::STEEL, 0, sk],
            FACE_PZ | FACE_PY | FACE_NY,
        );
    }

    fn geom_pit(w: &mut Writer<'_>, c: &mut Cell, atlas: &dyn AtlasRects, rng: &mut Mulberry32) {
        let cx = c.cx();
        let cz = c.cz();
        let h = CS * 0.5;
        let fy = c.floor_y;
        let sk = c.skin;

        // Gravel ballast bed
        w.quad(
            [cx - h, fy, cz + h],
            [cx + h, fy, cz + h],
            [cx + h, fy, cz - h],
            [cx - h, fy, cz - h],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 2.0, 2.0],
            [mat::BALLAST, pal::FRAME, 0, sk],
        );

        // Sleepers (ties) & steel rails along track axis
        let rail_off = 0.72;
        if c.axis == 0 {
            for k in 0..6 {
                let tx = cx - h + (k as f32 + 0.5) * (CS / 6.0);
                w.wbox(
                    tx - 0.1,
                    fy,
                    cz - 1.15,
                    tx + 0.1,
                    fy + 0.07,
                    cz + 1.15,
                    [mat::FIXT, pal::WOOD, 0, sk],
                    FACE_PY | FACE_PX | FACE_NX,
                );
            }
            for &rz in &[cz - rail_off, cz + rail_off] {
                w.wbox(
                    cx - h,
                    fy + 0.07,
                    rz - 0.045,
                    cx + h,
                    fy + 0.18,
                    rz + 0.045,
                    [mat::METAL, pal::STEEL, 0, sk],
                    FACE_PY | FACE_PZ | FACE_NZ,
                );
            }
        } else {
            for k in 0..6 {
                let tz = cz - h + (k as f32 + 0.5) * (CS / 6.0);
                w.wbox(
                    cx - 1.15,
                    fy,
                    tz - 0.1,
                    cx + 1.15,
                    fy + 0.07,
                    tz + 0.1,
                    [mat::FIXT, pal::WOOD, 0, sk],
                    FACE_PY | FACE_PZ | FACE_NZ,
                );
            }
            for &rx in &[cx - rail_off, cx + rail_off] {
                w.wbox(
                    rx - 0.045,
                    fy + 0.07,
                    cz - h,
                    rx + 0.045,
                    fy + 0.18,
                    cz + h,
                    [mat::METAL, pal::STEEL, 0, sk],
                    FACE_PY | FACE_PX | FACE_NX,
                );
            }
        }

        // Parked train car if enabled on this track
        if let Some(pm) = c.plat {
            if pm.train {
                let uv = auv(atlas, "train", sk, Some(rng));
                let ty0 = fy + 0.25;
                let ty1 = fy + 3.25;
                let tw = 1.38;
                if c.axis == 0 {
                    w.wbox(
                        cx - h + 0.02,
                        ty0,
                        cz - tw,
                        cx + h - 0.02,
                        ty1,
                        cz + tw,
                        [mat::METAL, pal::STEEL, 0, sk],
                        FACE_ALL ^ FACE_NY,
                    );
                    // Side train texture facing platform
                    let face_z = if DIRS[pm.toward][1] > 0 {
                        cz + tw + 0.01
                    } else {
                        cz - tw - 0.01
                    };
                    let nz = if DIRS[pm.toward][1] > 0 { 1.0 } else { -1.0 };
                    if nz > 0.0 {
                        w.quad(
                            [cx - h + 0.05, ty0 + 0.1, face_z],
                            [cx + h - 0.05, ty0 + 0.1, face_z],
                            [cx + h - 0.05, ty1 - 0.1, face_z],
                            [cx - h + 0.05, ty1 - 0.1, face_z],
                            [0.0, 0.0, 1.0],
                            uv,
                            [mat::ATLAS, 0, 1, sk],
                        );
                    } else {
                        w.quad(
                            [cx + h - 0.05, ty0 + 0.1, face_z],
                            [cx - h + 0.05, ty0 + 0.1, face_z],
                            [cx - h + 0.05, ty1 - 0.1, face_z],
                            [cx + h - 0.05, ty1 - 0.1, face_z],
                            [0.0, 0.0, -1.0],
                            uv,
                            [mat::ATLAS, 0, 1, sk],
                        );
                    }
                } else {
                    w.wbox(
                        cx - tw,
                        ty0,
                        cz - h + 0.02,
                        cx + tw,
                        ty1,
                        cz + h - 0.02,
                        [mat::METAL, pal::STEEL, 0, sk],
                        FACE_ALL ^ FACE_NY,
                    );
                    let face_x = if DIRS[pm.toward][0] > 0 {
                        cx + tw + 0.01
                    } else {
                        cx - tw - 0.01
                    };
                    let nx = if DIRS[pm.toward][0] > 0 { 1.0 } else { -1.0 };
                    if nx > 0.0 {
                        w.quad(
                            [face_x, ty0 + 0.1, cz + h - 0.05],
                            [face_x, ty0 + 0.1, cz - h + 0.05],
                            [face_x, ty1 - 0.1, cz - h + 0.05],
                            [face_x, ty1 - 0.1, cz + h - 0.05],
                            [1.0, 0.0, 0.0],
                            uv,
                            [mat::ATLAS, 0, 1, sk],
                        );
                    } else {
                        w.quad(
                            [face_x, ty0 + 0.1, cz - h + 0.05],
                            [face_x, ty0 + 0.1, cz + h - 0.05],
                            [face_x, ty1 - 0.1, cz + h - 0.05],
                            [face_x, ty1 - 0.1, cz - h + 0.05],
                            [-1.0, 0.0, 0.0],
                            uv,
                            [mat::ATLAS, 0, 1, sk],
                        );
                    }
                }
                // Warm interior glow from parked train windows (secondary light kind 4)
                c.sec = [cx, fy + 1.8, cz, 4.0];
            }

            if pm.mouth >= 0 {
                Self::geom_tunnel(w, c, pm.mouth as usize, atlas, rng);
            }
        }
    }

    fn geom_tunnel(
        w: &mut Writer<'_>,
        c: &Cell,
        mouth_dir: usize,
        atlas: &dyn AtlasRects,
        rng: &mut Mulberry32,
    ) {
        let fr = frame_of(c.cx(), c.cz(), mouth_dir);
        let h = CS * 0.5;
        let fy = c.floor_y;
        let cy = c.ceil;
        let sk = c.skin;

        // Dark tunnel portal surround
        w.fbox(
            &fr,
            -h,
            fy,
            0.0,
            -1.55,
            cy,
            0.35,
            [mat::WALL, pal::FRAME, 0, sk],
            FACE_ALL,
        );
        w.fbox(
            &fr,
            1.55,
            fy,
            0.0,
            h,
            cy,
            0.35,
            [mat::WALL, pal::FRAME, 0, sk],
            FACE_ALL,
        );
        w.fbox(
            &fr,
            -1.55,
            fy + 3.45,
            0.0,
            1.55,
            cy,
            0.35,
            [mat::WALL, pal::FRAME, 0, sk],
            FACE_ALL,
        );
        // Deep black portal backing
        w.fquad(
            &fr,
            -1.55,
            fy,
            1.55,
            fy + 3.45,
            0.03,
            [0.0, 0.0, 1.0, 1.0],
            [mat::FIXT, pal::FRAME, 0, sk],
        );

        // Trackside railway signal box + emissive atlas
        let sig_uv = auv(atlas, "signal", sk, Some(rng));
        w.fbox(
            &fr,
            1.35,
            fy + 1.8,
            0.35,
            1.65,
            fy + 2.55,
            0.55,
            [mat::METAL, pal::FRAME, 0, sk],
            FACE_ALL,
        );
        w.fquad(
            &fr,
            1.37,
            fy + 1.84,
            1.63,
            fy + 2.51,
            0.56,
            sig_uv,
            [mat::ATLAS, 0, 1, sk],
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn decor_pit_wall(
        w: &mut Writer<'_>,
        c: &Cell,
        fr: &Frame,
        dir: usize,
        _atlas: &dyn AtlasRects,
        rng: &mut Mulberry32,
        free_posters: &mut Vec<usize>,
        claimed_posters: &mut Vec<(usize, PosterSlot)>,
        poster_k: &mut usize,
    ) {
        let Some(pm) = c.plat else {
            return;
        };
        // Only decorate the far track wall opposite the platform
        if dir != opp(pm.toward) {
            return;
        }
        if rng.next_f32() < 0.72
            && let Some(ps_idx) = free_posters.pop()
        {
            let k = *poster_k;
            *poster_k += 1;
            let pt = fr.pt(0.0, 1.4, 0.05);
            claimed_posters.push((
                ps_idx,
                PosterSlot {
                    cell_id: c.id,
                    k,
                    kind: 1,
                    pd: c.pd,
                    x: pt[0],
                    z: pt[2],
                },
            ));
            // Large cross-track backlit billboard
            w.fbox(
                fr,
                -1.45,
                0.35,
                0.0,
                1.45,
                2.45,
                0.07,
                [mat::METAL, pal::FRAME, 0, c.skin],
                FACE_ALL ^ FACE_NZ,
            );
            w.fquad(
                fr,
                -1.36,
                0.44,
                1.36,
                2.36,
                0.08,
                [0.0, 0.0, 1.0, 1.0],
                [mat::POSTER, ps_idx as u8, 1, c.skin],
            );
        }
    }

    fn geom_gate(w: &mut Writer<'_>, c: &mut Cell, atlas: &dyn AtlasRects, rng: &mut Mulberry32) {
        let cx = c.cx();
        let cz = c.cz();
        let sk = c.skin;
        let dir = if c.tout >= 0 { c.tout as usize } else { 0 };
        let fr = frame_of(cx, cz, dir);

        // Two ticket gate consoles flanking the central aisle
        for &u in &[-1.35, -0.58, 0.58, 1.35] {
            w.fbox(
                &fr,
                u - 0.14,
                0.0,
                1.35,
                u + 0.14,
                0.96,
                2.65,
                [mat::METAL, pal::STEEL, 0, sk],
                FACE_ALL ^ FACE_NY,
            );
            // Dark card reader top plate
            w.fbox(
                &fr,
                u - 0.12,
                0.96,
                1.42,
                u + 0.12,
                1.0,
                1.78,
                [mat::FIXT, pal::TEAL, 0, sk],
                FACE_PY | FACE_PZ | FACE_NZ,
            );
        }
        // Ticket machine on one side wall
        let side = (dir + 1) & 3;
        if !c.open[side] {
            let sfr = frame_of(cx, cz, side);
            Self::d_tickets(w, c, &sfr, atlas, rng);
        }
    }

    fn geom_shop(w: &mut Writer<'_>, c: &Cell, atlas: &dyn AtlasRects, rng: &mut Mulberry32) {
        let cx = c.cx();
        let cz = c.cz();
        let sk = c.skin;
        let entry = (0..4).find(|&d| c.open[d]).unwrap_or(0);
        let fr = frame_of(cx, cz, entry);
        let sh_uv = auv(atlas, "shutter", sk, Some(rng));

        // Half-down corrugated metal shutter across the shop opening
        w.fbox(
            &fr,
            -1.38,
            1.15,
            0.04,
            1.38,
            2.34,
            0.10,
            [mat::METAL, pal::STEEL, 0, sk],
            FACE_ALL,
        );
        w.fquad(
            &fr,
            -1.36,
            1.17,
            1.36,
            2.32,
            0.11,
            sh_uv,
            [mat::ATLAS, 0, 0, sk],
        );

        // Interior counter & back shelving
        let bfr = frame_of(cx, cz, opp(entry));
        w.fbox(
            &bfr,
            -1.6,
            0.0,
            0.0,
            1.6,
            0.92,
            0.55,
            [mat::FIXT, pal::WOOD, 0, sk],
            FACE_ALL ^ FACE_NY,
        );
        w.fbox(
            &bfr,
            -1.5,
            1.15,
            0.0,
            1.5,
            1.22,
            0.35,
            [mat::FIXT, pal::LOCKER, 0, sk],
            FACE_ALL,
        );
        w.fbox(
            &bfr,
            -1.5,
            1.65,
            0.0,
            1.5,
            1.72,
            0.35,
            [mat::FIXT, pal::LOCKER, 0, sk],
            FACE_ALL,
        );
    }

    fn geom_desk(w: &mut Writer<'_>, c: &mut Cell, rng: &mut Mulberry32) {
        let cx = c.cx();
        let cz = c.cz();
        let sk = c.skin;
        // L-shaped station attendant counter
        w.wbox(
            cx - 1.1,
            0.0,
            cz - 0.9,
            cx + 1.1,
            1.02,
            cz - 0.35,
            [mat::FIXT, pal::WOOD, 0, sk],
            FACE_ALL ^ FACE_NY,
        );
        w.wbox(
            cx - 1.1,
            0.0,
            cz - 0.35,
            cx - 0.55,
            1.02,
            cz + 0.85,
            [mat::FIXT, pal::WOOD, 0, sk],
            FACE_ALL ^ FACE_NY,
        );
        // Dark countertop lip
        w.wbox(
            cx - 1.14,
            1.02,
            cz - 0.94,
            cx + 1.14,
            1.08,
            cz - 0.31,
            [mat::METAL, pal::FRAME, 0, sk],
            FACE_ALL,
        );
        // Spawn an office chair prop behind the desk
        c.props.push(FloatProp {
            prop_type: 5,
            x: cx + 0.15,
            z: cz + 0.35,
            base_y: c.floor_y,
            yaw: rng.range(-0.6, 0.6),
            h: 0.90,
            draft: 0.22,
        });
    }

    fn d_tickets(
        w: &mut Writer<'_>,
        c: &mut Cell,
        fr: &Frame,
        atlas: &dyn AtlasRects,
        rng: &mut Mulberry32,
    ) {
        let sk = c.skin;
        let uv = auv(atlas, "ticket", sk, Some(rng));
        w.fbox(
            fr,
            -0.95,
            0.0,
            0.0,
            0.95,
            1.92,
            0.48,
            [mat::METAL, pal::STEEL, 0, sk],
            FACE_ALL ^ FACE_NY ^ FACE_NZ,
        );
        w.fquad(
            fr,
            -0.86,
            0.52,
            0.86,
            1.78,
            0.49,
            uv,
            [mat::ATLAS, 0, 1, sk],
        );
        let pt = fr.pt(0.0, 1.35, 0.65);
        c.sec = [pt[0], pt[1], pt[2], 2.0];
    }

    #[allow(clippy::too_many_arguments)]
    fn decor_wall(
        w: &mut Writer<'_>,
        c: &mut Cell,
        fr: &Frame,
        _dir: usize,
        atlas: &dyn AtlasRects,
        rng: &mut Mulberry32,
        free_posters: &mut Vec<usize>,
        claimed_posters: &mut Vec<(usize, PosterSlot)>,
        poster_k: &mut usize,
    ) {
        let u = rng.next_f32();
        if u < 0.28 {
            Self::d_posters(w, c, fr, rng, free_posters, claimed_posters, poster_k);
        } else if u < 0.40 {
            Self::d_vending(w, c, fr, atlas, rng);
        } else if u < 0.50 {
            Self::d_lockers(w, c, fr, atlas, rng);
        } else if u < 0.58 {
            Self::d_staff_door(w, c, fr, atlas, rng);
        } else if u < 0.66 {
            Self::d_board(w, c, fr, atlas, rng);
        } else if u < 0.74 {
            Self::d_map(w, c, fr, atlas, rng);
        } else if u < 0.80 {
            Self::d_hydrant(w, c, fr, atlas, rng);
        } else if u < 0.90 && matches!(c.kind, CellKind::Hall | CellKind::Plat | CellKind::Corr) {
            Self::d_bench(w, c, fr);
        }

        // Occasional loose floor prop next to wall (litter bin, caution sign, cardboard box)
        if c.props.len() < 2 && rng.next_f32() < 0.24 {
            let pu = rng.range(-1.25, 1.25);
            let pt = fr.pt(pu, c.floor_y, 0.42);
            let roll = rng.next_f32();
            let (prop_type, h, draft) = if roll < 0.50 {
                (rng.next_usize(3), 0.88, 0.26)
            } else if roll < 0.78 {
                (3, 0.66, 0.16)
            } else {
                (4, 0.42, 0.12)
            };
            let yaw = fr.nx.atan2(fr.nz) + rng.range(-0.25, 0.25);
            c.props.push(FloatProp {
                prop_type,
                x: pt[0],
                z: pt[2],
                base_y: c.floor_y,
                yaw,
                h,
                draft,
            });
        }
    }

    fn d_posters(
        w: &mut Writer<'_>,
        c: &Cell,
        fr: &Frame,
        rng: &mut Mulberry32,
        free_posters: &mut Vec<usize>,
        claimed_posters: &mut Vec<(usize, PosterSlot)>,
        poster_k: &mut usize,
    ) {
        let count = if rng.next_f32() < 0.55 { 2 } else { 1 };
        let offsets: &[f32] = if count == 2 { &[-0.86, 0.86] } else { &[0.0] };
        let pw = 0.58;
        let py0 = c.floor_y + 0.92;
        let py1 = c.floor_y + 2.38;

        for &ou in offsets {
            let Some(ps_idx) = free_posters.pop() else {
                break;
            };
            let k = *poster_k;
            *poster_k += 1;
            let pt = fr.pt(ou, (py0 + py1) * 0.5, 0.06);
            claimed_posters.push((
                ps_idx,
                PosterSlot {
                    cell_id: c.id,
                    k,
                    kind: 0,
                    pd: c.pd,
                    x: pt[0],
                    z: pt[2],
                },
            ));
            w.fbox(
                fr,
                ou - pw - 0.05,
                py0 - 0.05,
                0.0,
                ou + pw + 0.05,
                py1 + 0.05,
                0.05,
                [mat::METAL, pal::FRAME, 0, c.skin],
                FACE_ALL ^ FACE_NZ,
            );
            w.fquad(
                fr,
                ou - pw,
                py0,
                ou + pw,
                py1,
                0.056,
                [0.0, 0.0, 1.0, 1.0],
                [mat::POSTER, ps_idx as u8, 0, c.skin],
            );
        }
    }

    fn d_vending(
        w: &mut Writer<'_>,
        c: &mut Cell,
        fr: &Frame,
        atlas: &dyn AtlasRects,
        rng: &mut Mulberry32,
    ) {
        let sk = c.skin;
        let col = match rng.next_usize(3) {
            0 => pal::VRED,
            1 => pal::VBLUE,
            _ => pal::VWHITE,
        };
        let tex = if rng.next_f32() < 0.5 {
            "vend0"
        } else {
            "vend1"
        };
        let uv = auv(atlas, tex, sk, Some(rng));
        let fy = c.floor_y;
        w.fbox(
            fr,
            -0.55,
            fy,
            0.0,
            0.55,
            fy + 1.88,
            0.62,
            [mat::METAL, col, 0, sk],
            FACE_ALL ^ FACE_NY ^ FACE_NZ,
        );
        w.fquad(
            fr,
            -0.49,
            fy + 0.14,
            0.49,
            fy + 1.78,
            0.63,
            uv,
            [mat::ATLAS, 0, 1, sk],
        );
        let pt = fr.pt(0.0, fy + 1.25, 0.78);
        c.sec = [pt[0], pt[1], pt[2], 1.0];
    }

    fn d_lockers(
        w: &mut Writer<'_>,
        c: &Cell,
        fr: &Frame,
        atlas: &dyn AtlasRects,
        rng: &mut Mulberry32,
    ) {
        let sk = c.skin;
        let fy = c.floor_y;
        let uv = auv(atlas, "locker", sk, Some(rng));
        w.fbox(
            fr,
            -1.32,
            fy,
            0.0,
            1.32,
            fy + 1.92,
            0.46,
            [mat::METAL, pal::LOCKER, 0, sk],
            FACE_ALL ^ FACE_NY ^ FACE_NZ,
        );
        w.fquad(
            fr,
            -1.28,
            fy + 0.06,
            1.28,
            fy + 1.86,
            0.47,
            uv,
            [mat::ATLAS, 0, 0, sk],
        );
    }

    fn d_staff_door(
        w: &mut Writer<'_>,
        c: &Cell,
        fr: &Frame,
        atlas: &dyn AtlasRects,
        rng: &mut Mulberry32,
    ) {
        let sk = c.skin;
        let fy = c.floor_y;
        let uv = auv(atlas, "door", sk, Some(rng));
        w.fbox(
            fr,
            -0.52,
            fy,
            0.0,
            0.52,
            fy + 2.12,
            0.08,
            [mat::METAL, pal::FRAME, 0, sk],
            FACE_ALL ^ FACE_NY ^ FACE_NZ,
        );
        w.fquad(
            fr,
            -0.46,
            fy + 0.02,
            0.46,
            fy + 2.06,
            0.086,
            uv,
            [mat::ATLAS, 0, 0, sk],
        );
        // Metal handle
        w.fbox(
            fr,
            0.30,
            fy + 0.96,
            0.08,
            0.40,
            fy + 1.02,
            0.14,
            [mat::METAL, pal::STEEL, 0, sk],
            FACE_ALL,
        );
    }

    fn d_board(
        w: &mut Writer<'_>,
        c: &Cell,
        fr: &Frame,
        atlas: &dyn AtlasRects,
        rng: &mut Mulberry32,
    ) {
        let sk = c.skin;
        let fy = c.floor_y;
        let uv = auv(atlas, "board", sk, Some(rng));
        w.fbox(
            fr,
            -1.15,
            fy + 1.02,
            0.0,
            1.15,
            fy + 2.12,
            0.06,
            [mat::METAL, pal::FRAME, 0, sk],
            FACE_ALL ^ FACE_NZ,
        );
        w.fquad(
            fr,
            -1.09,
            fy + 1.08,
            1.09,
            fy + 2.06,
            0.068,
            uv,
            [mat::ATLAS, 0, 0, sk],
        );
    }

    fn d_map(
        w: &mut Writer<'_>,
        c: &Cell,
        fr: &Frame,
        atlas: &dyn AtlasRects,
        rng: &mut Mulberry32,
    ) {
        let sk = c.skin;
        let fy = c.floor_y;
        let uv = auv(atlas, "map", sk, Some(rng));
        w.fbox(
            fr,
            -1.08,
            fy + 1.06,
            0.0,
            1.08,
            fy + 2.22,
            0.05,
            [mat::METAL, pal::FRAME, 0, sk],
            FACE_ALL ^ FACE_NZ,
        );
        w.fquad(
            fr,
            -1.02,
            fy + 1.12,
            1.02,
            fy + 2.16,
            0.058,
            uv,
            [mat::ATLAS, 0, 1, sk],
        );
    }

    fn d_hydrant(
        w: &mut Writer<'_>,
        c: &mut Cell,
        fr: &Frame,
        atlas: &dyn AtlasRects,
        rng: &mut Mulberry32,
    ) {
        let sk = c.skin;
        let fy = c.floor_y;
        let uv = auv(atlas, "hydrant", sk, Some(rng));
        w.fbox(
            fr,
            -0.38,
            fy + 0.55,
            0.0,
            0.38,
            fy + 1.65,
            0.16,
            [mat::METAL, pal::RED, 0, sk],
            FACE_ALL ^ FACE_NZ,
        );
        w.fquad(
            fr,
            -0.34,
            fy + 0.60,
            0.34,
            fy + 1.60,
            0.168,
            uv,
            [mat::ATLAS, 0, 0, sk],
        );
        // Red alarm lamp above hydrant cabinet (secondary light kind 3)
        w.fbox(
            fr,
            -0.07,
            fy + 1.72,
            0.0,
            0.07,
            fy + 1.86,
            0.14,
            [mat::LAMP, pal::RED, 1, sk],
            FACE_ALL ^ FACE_NZ,
        );
        let pt = fr.pt(0.0, fy + 1.80, 0.24);
        c.sec = [pt[0], pt[1], pt[2], 3.0];
    }

    fn d_bench(w: &mut Writer<'_>, c: &Cell, fr: &Frame) {
        let sk = c.skin;
        let fy = c.floor_y;
        // Bench seat
        w.fbox(
            fr,
            -1.05,
            fy + 0.42,
            0.08,
            1.05,
            fy + 0.48,
            0.52,
            [mat::FIXT, pal::WOOD, 0, sk],
            FACE_ALL,
        );
        // Backrest
        w.fbox(
            fr,
            -1.05,
            fy + 0.54,
            0.04,
            1.05,
            fy + 0.88,
            0.10,
            [mat::FIXT, pal::WOOD, 0, sk],
            FACE_ALL,
        );
        // Steel legs
        for &lu in &[-0.86, 0.0, 0.86] {
            w.fbox(
                fr,
                lu - 0.03,
                fy,
                0.12,
                lu + 0.03,
                fy + 0.42,
                0.48,
                [mat::METAL, pal::STEEL, 0, sk],
                FACE_ALL ^ FACE_NY,
            );
        }
    }

    fn geom_rust(w: &mut Writer<'_>, c: &Cell, rng: &mut Mulberry32) {
        let cx = c.cx();
        let cz = c.cz();
        let h = CS * 0.5;
        let cy = c.ceil;
        let a = c.skin_amt;

        // Rusted pipes running along the top of solid walls (`mat[2] = 3`) + brackets
        for d in 0..4 {
            if c.open[d] {
                continue;
            }
            if rng.next_f32() > 0.45 + 0.45 * a {
                continue;
            }
            let fr = frame_of(cx, cz, d);
            let py = cy - 0.24;
            w.fbox(
                &fr,
                -h,
                py - 0.05,
                0.06,
                h,
                py + 0.05,
                0.16,
                [mat::METAL, pal::FRAME, 3, 1],
                FACE_ALL,
            );
            // Second thinner conduit below
            w.fbox(
                &fr,
                -h,
                py - 0.16,
                0.04,
                h,
                py - 0.11,
                0.10,
                [mat::METAL, pal::FRAME, 3, 1],
                FACE_ALL,
            );
            // Mounting brackets
            for &bu in &[-1.1, 0.0, 1.1] {
                w.fbox(
                    &fr,
                    bu - 0.03,
                    py - 0.19,
                    0.0,
                    bu + 0.03,
                    py + 0.09,
                    0.18,
                    [mat::METAL, pal::FRAME, 3, 1],
                    FACE_ALL,
                );
            }
        }

        // 30% chance of a hanging loose ceiling panel
        if rng.next_f32() < 0.30 * a {
            let ox = cx + rng.range(-0.9, 0.9);
            let oz = cz + rng.range(-0.9, 0.9);
            let drop = rng.range(0.28, 0.55);
            let p0 = [ox - 0.36, cy - 0.03, oz - 0.28];
            let p1 = [ox + 0.36, cy - 0.03, oz - 0.28];
            let p2 = [ox + 0.36, cy - drop, oz + 0.28];
            let p3 = [ox - 0.36, cy - drop, oz + 0.28];
            w.quad(
                p0,
                p1,
                p2,
                p3,
                [0.0, -0.85, -0.52],
                [0.0, 0.0, 1.0, 1.0],
                [mat::CEIL, pal::STEEL, 3, 1],
            );
            w.quad(
                p3,
                p2,
                p1,
                p0,
                [0.0, 0.85, 0.52],
                [0.0, 0.0, 1.0, 1.0],
                [mat::CEIL, pal::STEEL, 3, 1],
            );
        }
    }

    fn geom_old(w: &mut Writer<'_>, c: &Cell, atlas: &dyn AtlasRects, rng: &mut Mulberry32) {
        if rng.next_f32() >= 0.30 * c.skin_amt {
            return;
        }
        // Place a stopped wall clock on the first available solid wall
        let solid_dir = (0..4).find(|&d| !c.open[d]);
        let Some(d) = solid_dir else {
            return;
        };
        let fr = frame_of(c.cx(), c.cz(), d);
        let uv = auv(atlas, "clock", 5, Some(rng));
        let cy_clk = (c.ceil - 0.55).min(c.floor_y + 2.35);
        let r = 0.24;
        w.fbox(
            &fr,
            -r - 0.02,
            cy_clk - r - 0.02,
            0.0,
            r + 0.02,
            cy_clk + r + 0.02,
            0.07,
            [mat::METAL, pal::FRAME, 0, 5],
            FACE_ALL ^ FACE_NZ,
        );
        w.fquad(
            &fr,
            -r,
            cy_clk - r,
            r,
            cy_clk + r,
            0.078,
            uv,
            [mat::ATLAS, 0, 0, 5],
        );
    }

    fn geom_plants(
        w: &mut Writer<'_>,
        c: &mut Cell,
        atlas: &dyn AtlasRects,
        rng: &mut Mulberry32,
        dark: bool,
    ) {
        let cx = c.cx();
        let cz = c.cz();
        let fy = c.floor_y;
        let cy = c.ceil;
        let a = c.skin_amt;
        let sk = c.skin;
        let dark_flag = if dark { 1 } else { 0 };

        // Helper for crossed billboard plant quad at (px, py, pz)
        let emit_cross = |w: &mut Writer<'_>,
                          px: f32,
                          py: f32,
                          pz: f32,
                          rw: f32,
                          rh: f32,
                          uv: [f32; 4],
                          m: [u8; 4]| {
            let d = rw * FRAC_1_SQRT_2;
            w.quad(
                [px - d, py, pz - d],
                [px + d, py, pz + d],
                [px + d, py + rh, pz + d],
                [px - d, py + rh, pz - d],
                [-FRAC_1_SQRT_2, 0.0, FRAC_1_SQRT_2],
                uv,
                m,
            );
            w.quad(
                [px - d, py, pz + d],
                [px + d, py, pz - d],
                [px + d, py + rh, pz - d],
                [px - d, py + rh, pz + d],
                [FRAC_1_SQRT_2, 0.0, FRAC_1_SQRT_2],
                uv,
                m,
            );
        };

        if !dark {
            // Abandoned skin: grass, flowers, floor weeds, trees, hanging vines, bioluminescent mushrooms
            let n_tufts = (2.0 + 4.0 * a) as usize;
            for _ in 0..n_tufts {
                let px = cx + rng.range(-1.65, 1.65);
                let pz = cz + rng.range(-1.65, 1.65);
                let roll = rng.next_f32();
                let (tex, rw, rh) = if roll < 0.45 {
                    ("grass0", rng.range(0.24, 0.44), rng.range(0.28, 0.58))
                } else if roll < 0.72 {
                    ("weed0", rng.range(0.22, 0.38), rng.range(0.22, 0.46))
                } else {
                    ("flower0", rng.range(0.20, 0.34), rng.range(0.32, 0.56))
                };
                let uv = auv(atlas, tex, sk, None);
                emit_cross(w, px, fy, pz, rw, rh, uv, [mat::PLANT, 0, 0, sk]);
            }

            // Occasional sapling / tree in wide rooms or corners
            if rng.next_f32() < 0.28 * a && !c.is_path {
                let px = cx + rng.range(-1.1, 1.1);
                let pz = cz + rng.range(-1.1, 1.1);
                let uv = auv(atlas, "tree0", sk, None);
                emit_cross(
                    w,
                    px,
                    fy,
                    pz,
                    0.72,
                    (cy - fy - 0.35).clamp(1.2, 2.4),
                    uv,
                    [mat::PLANT, 0, 0, sk],
                );
            }

            // Hanging vines from ceiling edges
            for d in 0..4 {
                if !c.open[d] && rng.next_f32() < 0.55 * a {
                    let fr = frame_of(cx, cz, d);
                    let vu = rng.range(-1.4, 1.4);
                    let vh = rng.range(0.65, 1.55);
                    let uv = auv(atlas, "vine0", sk, None);
                    w.fquad(
                        &fr,
                        vu - 0.38,
                        cy - vh,
                        vu + 0.38,
                        cy,
                        0.08,
                        uv,
                        [mat::PLANT, 0, 0, sk],
                    );
                }
            }

            // Bioluminescent mushrooms (`mat::PLANT, 1`, `sec = [p.x, fy+0.3, p.z, 5]`)
            if rng.next_f32() < 0.42 * a {
                let px = cx + rng.range(-1.45, 1.45);
                let pz = cz + rng.range(-1.45, 1.45);
                let uv = auv(atlas, "shroom0", sk, None);
                emit_cross(w, px, fy, pz, 0.24, 0.32, uv, [mat::PLANT, 1, 0, sk]);
                c.sec = [px, fy + 0.3, pz, 5.0];
            }
        } else {
            // Otherworld skin (`dark = true`): black roots (`root0..2`), `roottree0..1`, `vein0..1`
            let n_roots = (2.0 + 3.0 * a) as usize;
            for _ in 0..n_roots {
                let px = cx + rng.range(-1.55, 1.55);
                let pz = cz + rng.range(-1.55, 1.55);
                let name = match rng.next_usize(3) {
                    0 => "root0",
                    1 => "root1",
                    _ => "root2",
                };
                let uv = auv(atlas, name, sk, None);
                emit_cross(
                    w,
                    px,
                    fy,
                    pz,
                    rng.range(0.28, 0.52),
                    rng.range(0.35, 0.78),
                    uv,
                    [mat::PLANT, 0, dark_flag, sk],
                );
            }

            if rng.next_f32() < 0.32 * a && !c.is_path {
                let px = cx + rng.range(-1.1, 1.1);
                let pz = cz + rng.range(-1.1, 1.1);
                let name = if rng.next_f32() < 0.5 {
                    "roottree0"
                } else {
                    "roottree1"
                };
                let uv = auv(atlas, name, sk, None);
                emit_cross(
                    w,
                    px,
                    fy,
                    pz,
                    0.75,
                    (cy - fy - 0.3).clamp(1.3, 2.5),
                    uv,
                    [mat::PLANT, 0, dark_flag, sk],
                );
            }

            // Crawling veins on solid walls
            for d in 0..4 {
                if !c.open[d] && rng.next_f32() < 0.65 * a {
                    let fr = frame_of(cx, cz, d);
                    let name = if rng.next_f32() < 0.5 {
                        "vein0"
                    } else {
                        "vein1"
                    };
                    let uv = auv(atlas, name, sk, None);
                    let vu = rng.range(-1.1, 1.1);
                    w.fquad(
                        &fr,
                        vu - 0.75,
                        fy + 0.1,
                        vu + 0.75,
                        (cy - 0.2).min(fy + 2.4),
                        0.03,
                        uv,
                        [mat::PLANT, 0, dark_flag, sk],
                    );
                }
            }

            // Veins wrapping around structural pillar
            if c.pillar {
                let pr = 0.36;
                let uv = auv(atlas, "vein0", sk, None);
                let py1 = (cy - 0.2).min(fy + 2.6);
                w.quad(
                    [cx - pr, fy, cz + pr],
                    [cx + pr, fy, cz + pr],
                    [cx + pr, py1, cz + pr],
                    [cx - pr, py1, cz + pr],
                    [0.0, 0.0, 1.0],
                    uv,
                    [mat::PLANT, 0, dark_flag, sk],
                );
                w.quad(
                    [cx + pr, fy, cz - pr],
                    [cx - pr, fy, cz - pr],
                    [cx - pr, py1, cz - pr],
                    [cx + pr, py1, cz - pr],
                    [0.0, 0.0, -1.0],
                    uv,
                    [mat::PLANT, 0, dark_flag, sk],
                );
            }
        }
    }
}
