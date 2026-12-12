//! Shared math primitives, PRNG, palette, material constants, and vertex/instance
//! layouts for the Endless Subway scene.

pub const CS: f32 = 4.0;
pub const WIN: usize = 32;
pub const SLOT_V: usize = 1024;
pub const NSLOT: usize = 120;
pub const PART_MAX: usize = 900;

pub const EV_KICK: u8 = 0;
pub const EV_SNARE: u8 = 1;
pub const EV_HAT: u8 = 2;
pub const EV_ACCENT: u8 = 3;

pub mod mat {
    pub const WALL: u8 = 1;
    pub const FLOOR: u8 = 2;
    pub const TACT: u8 = 3;
    pub const CEIL: u8 = 4;
    pub const FIXT: u8 = 5;
    pub const METAL: u8 = 6;
    pub const ATLAS: u8 = 7;
    pub const POSTER: u8 = 8;
    pub const LAMP: u8 = 9;
    pub const BALLAST: u8 = 10;
    pub const PLANT: u8 = 11;
}

pub mod pal {
    pub const WHITE: u8 = 0;
    pub const FRAME: u8 = 1;
    pub const STEEL: u8 = 2;
    pub const LOCKER: u8 = 3;
    pub const DOOR: u8 = 4;
    pub const RED: u8 = 5;
    pub const NOSE: u8 = 6;
    pub const VRED: u8 = 7;
    pub const VBLUE: u8 = 8;
    pub const VWHITE: u8 = 9;
    pub const TEAL: u8 = 10;
    pub const ORANGE: u8 = 11;
    pub const GREEN: u8 = 12;
    pub const PURPLE: u8 = 13;
    pub const NAVY: u8 = 14;
    pub const WOOD: u8 = 15;
}

/// Linear RGB palette corresponding to `PAL_HEX`:
/// `['#e9e9e4', '#2b2d31', '#a7abae', '#c9b98f', '#7f8fa0', '#c8302c',
///   '#e3b21c', '#c4262e', '#2d5fa8', '#dcdcd6', '#2aa39a', '#e8823a',
///   '#4f9a3d', '#8a5bb5', '#2f4f8f', '#9a6a3c']`
pub const PAL_LIN: [[f32; 3]; 16] = [
    [0.8148, 0.8148, 0.7758], // 0  WHITE  #e9e9e4
    [0.0242, 0.0262, 0.0307], // 1  FRAME  #2b2d31
    [0.3864, 0.4072, 0.4233], // 2  STEEL  #a7abae
    [0.5841, 0.4851, 0.2747], // 3  LOCKER #c9b98f
    [0.2122, 0.2747, 0.3515], // 4  DOOR   #7f8fa0
    [0.5776, 0.0296, 0.0252], // 5  RED    #c8302c
    [0.7682, 0.4452, 0.0116], // 6  NOSE   #e3b21c
    [0.5520, 0.0194, 0.0273], // 7  VRED   #c4262e
    [0.0262, 0.1144, 0.3916], // 8  VBLUE  #2d5fa8
    [0.7157, 0.7157, 0.6724], // 9  VWHITE #dcdcd6
    [0.0232, 0.3663, 0.3231], // 10 TEAL   #2aa39a
    [0.8070, 0.2232, 0.0423], // 11 ORANGE #e8823a
    [0.0782, 0.3231, 0.0467], // 12 GREEN  #4f9a3d
    [0.2542, 0.1046, 0.4621], // 13 PURPLE #8a5bb5
    [0.0284, 0.0782, 0.2747], // 14 NAVY   #2f4f8f
    [0.3231, 0.1441, 0.0452], // 15 WOOD   #9a6a3c
];

/// Convert a `#RRGGBB` (or `RRGGBB`) hex string into linear RGB.
#[allow(dead_code)]
pub fn hex2lin(hex: &str) -> [f32; 3] {
    let s = hex.trim().trim_start_matches('#');
    let v = u32::from_str_radix(s, 16).unwrap_or(0);
    let ch = |shift: u32| -> f32 {
        let c = ((v >> shift) & 0xFF) as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    [ch(16), ch(8), ch(0)]
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Vertex {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    pub nrm: [i8; 4],
    pub mat: [u8; 4],
}

#[derive(Clone, Copy, Debug)]
pub struct PropInstance {
    pub prop_type: usize,
    pub model: [f32; 16],
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ParticlePacked {
    pub pos_size: [f32; 4],
    pub col_kind: [f32; 4],
}

/// Deterministic Mulberry32 PRNG matching the reference JS `mulberry(a)`.
#[derive(Clone, Copy, Debug)]
pub struct Mulberry32 {
    state: u32,
}

impl Mulberry32 {
    #[inline]
    pub const fn new(seed: u32) -> Self {
        Self { state: seed }
    }

    #[inline]
    pub fn next_f32(&mut self) -> f32 {
        self.state = self.state.wrapping_add(0x6D2B_79F5);
        let mut t = (self.state ^ (self.state >> 15)).wrapping_mul(1 | self.state);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
        ((t ^ (t >> 14)) as f64 / 4_294_967_296.0) as f32
    }

    #[inline]
    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next_f32()
    }

    #[inline]
    pub fn next_usize(&mut self, n: usize) -> usize {
        if n == 0 {
            return 0;
        }
        ((self.next_f32() * n as f32) as usize).min(n - 1)
    }

    #[inline]
    pub fn next_i32(&mut self, n: i32) -> i32 {
        if n <= 0 {
            return 0;
        }
        ((self.next_f32() * n as f32) as i32).min(n - 1)
    }
}

/// 2D integer hash returning a 32-bit unsigned integer.
#[inline]
pub fn hash32(a: i32, b: i32) -> u32 {
    let mut h = (a as u32)
        .wrapping_mul(374_761_393)
        .wrapping_add((b as u32).wrapping_mul(668_265_263));
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^ (h >> 16)
}

/// 2D integer hash mapped to `[0.0, 1.0)`.
#[inline]
pub fn hashf(a: i32, b: i32) -> f32 {
    (hash32(a, b) as f64 / 4_294_967_296.0) as f32
}

/// Column-major 4x4 matrix.
pub type M4 = [f32; 16];

#[allow(dead_code)]
pub const IDENT: M4 = [
    1.0, 0.0, 0.0, 0.0, //
    0.0, 1.0, 0.0, 0.0, //
    0.0, 0.0, 1.0, 0.0, //
    0.0, 0.0, 0.0, 1.0,
];

pub const MIRROR_Y: M4 = [
    1.0, 0.0, 0.0, 0.0, //
    0.0, -1.0, 0.0, 0.0, //
    0.0, 0.0, 1.0, 0.0, //
    0.0, 0.0, 0.0, 1.0,
];

/// Right-handed perspective projection matrix (column-major, OpenGL clip Z in `[-1, 1]`).
pub fn persp(fovy: f32, asp: f32, near: f32, far: f32) -> M4 {
    let f = 1.0 / (fovy * 0.5).tan();
    let nf = 1.0 / (near - far);
    [
        f / asp,
        0.0,
        0.0,
        0.0,
        0.0,
        f,
        0.0,
        0.0,
        0.0,
        0.0,
        (far + near) * nf,
        -1.0,
        0.0,
        0.0,
        2.0 * far * near * nf,
        0.0,
    ]
}

/// Right-handed look-at view matrix (column-major).
pub fn look(eye: [f32; 3], center: [f32; 3], up: [f32; 3]) -> M4 {
    let mut fx = center[0] - eye[0];
    let mut fy = center[1] - eye[1];
    let mut fz = center[2] - eye[2];
    let fl = (fx * fx + fy * fy + fz * fz).sqrt().max(1e-8);
    fx /= fl;
    fy /= fl;
    fz /= fl;

    let mut sx = fy * up[2] - fz * up[1];
    let mut sy = fz * up[0] - fx * up[2];
    let mut sz = fx * up[1] - fy * up[0];
    let sl = (sx * sx + sy * sy + sz * sz).sqrt().max(1e-8);
    sx /= sl;
    sy /= sl;
    sz /= sl;

    let ux = sy * fz - sz * fy;
    let uy = sz * fx - sx * fz;
    let uz = sx * fy - sy * fx;

    [
        sx,
        ux,
        -fx,
        0.0,
        sy,
        uy,
        -fy,
        0.0,
        sz,
        uz,
        -fz,
        0.0,
        -(sx * eye[0] + sy * eye[1] + sz * eye[2]),
        -(ux * eye[0] + uy * eye[1] + uz * eye[2]),
        fx * eye[0] + fy * eye[1] + fz * eye[2],
        1.0,
    ]
}

/// Multiply two column-major 4x4 matrices (`a * b`).
#[inline]
pub fn mul(a: M4, b: M4) -> M4 {
    let mut out = [0.0f32; 16];
    for c in 0..4 {
        let b0 = b[c * 4];
        let b1 = b[c * 4 + 1];
        let b2 = b[c * 4 + 2];
        let b3 = b[c * 4 + 3];
        for r in 0..4 {
            out[c * 4 + r] = a[r] * b0 + a[4 + r] * b1 + a[8 + r] * b2 + a[12 + r] * b3;
        }
    }
    out
}

/// Multiply three column-major 4x4 matrices (`a * b * c`).
#[inline]
pub fn mul3(a: M4, b: M4, c: M4) -> M4 {
    mul(mul(a, b), c)
}

/// Transform a 4D vector by a column-major 4x4 matrix.
#[inline]
pub fn mul_vec4(m: M4, v: [f32; 4]) -> [f32; 4] {
    [
        m[0] * v[0] + m[4] * v[1] + m[8] * v[2] + m[12] * v[3],
        m[1] * v[0] + m[5] * v[1] + m[9] * v[2] + m[13] * v[3],
        m[2] * v[0] + m[6] * v[1] + m[10] * v[2] + m[14] * v[3],
        m[3] * v[0] + m[7] * v[1] + m[11] * v[2] + m[15] * v[3],
    ]
}

/// Rotation around the Y axis (column-major).
#[inline]
pub fn rot_y(a: f32) -> M4 {
    let (s, c) = a.sin_cos();
    [
        c, 0.0, -s, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        s, 0.0, c, 0.0, //
        0.0, 0.0, 0.0, 1.0,
    ]
}

/// Combined X/Z tilt matrix (`rot_z(rz) * rot_x(rx)`).
#[inline]
pub fn tilt(rx: f32, rz: f32) -> M4 {
    let (sx, cx) = rx.sin_cos();
    let (sz, cz) = rz.sin_cos();
    let mx = [
        1.0, 0.0, 0.0, 0.0, //
        0.0, cx, sx, 0.0, //
        0.0, -sx, cx, 0.0, //
        0.0, 0.0, 0.0, 1.0,
    ];
    let mz = [
        cz, sz, 0.0, 0.0, //
        -sz, cz, 0.0, 0.0, //
        0.0, 0.0, 1.0, 0.0, //
        0.0, 0.0, 0.0, 1.0,
    ];
    mul(mz, mx)
}

/// Translation matrix (column-major).
#[inline]
pub fn translate(x: f32, y: f32, z: f32) -> M4 {
    [
        1.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        0.0, 0.0, 1.0, 0.0, //
        x, y, z, 1.0,
    ]
}
