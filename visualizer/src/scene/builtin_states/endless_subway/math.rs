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

/// Display-space sRGB `[0..1]` palette corresponding verbatim to `PAL_HEX` / `uPal`
/// in `subway-loop-v12.html` (`render.js:hex2lin` outputs sRGB `[0..1]` because
/// `scene_fs` squares `o.alb *= o.alb`).
#[allow(dead_code)]
pub const PAL_SRGB: [[f32; 3]; 16] = [
    [0.913725, 0.913725, 0.894118], // 0  WHITE  #e9e9e4
    [0.168627, 0.176471, 0.192157], // 1  FRAME  #2b2d31
    [0.654902, 0.670588, 0.682353], // 2  STEEL  #a7abae
    [0.788235, 0.725490, 0.560784], // 3  LOCKER #c9b98f
    [0.498039, 0.560784, 0.627451], // 4  DOOR   #7f8fa0
    [0.784314, 0.188235, 0.172549], // 5  RED    #c8302c
    [0.890196, 0.698039, 0.109804], // 6  NOSE   #e3b21c
    [0.768627, 0.149020, 0.180392], // 7  VRED   #c4262e
    [0.176471, 0.372549, 0.658824], // 8  VBLUE  #2d5fa8
    [0.862745, 0.862745, 0.839216], // 9  VWHITE #dcdcd6
    [0.164706, 0.639216, 0.603922], // 10 TEAL   #2aa39a
    [0.909804, 0.509804, 0.227451], // 11 ORANGE #e8823a
    [0.309804, 0.603922, 0.239216], // 12 GREEN  #4f9a3d
    [0.541176, 0.356863, 0.709804], // 13 PURPLE #8a5bb5
    [0.184314, 0.309804, 0.560784], // 14 NAVY   #2f4f8f
    [0.603922, 0.415686, 0.235294], // 15 WOOD   #9a6a3c
];

/// Squared linear RGB palette (`PAL_SRGB[i] * PAL_SRGB[i]`), matching `scene_fs`'s
/// `o.alb *= o.alb` so `shade.rs` gets exact linear values for `METAL`/`LAMP` and
/// recovers exact `PAL_SRGB` via `sqrt(PAL_LIN[i])` for wall bands.
#[allow(dead_code)]
pub const PAL_LIN: [[f32; 3]; 16] = [
    [0.834894, 0.834894, 0.799446], // 0  WHITE  #e9e9e4
    [0.028435, 0.031142, 0.036924], // 1  FRAME  #2b2d31
    [0.428897, 0.449689, 0.465606], // 2  STEEL  #a7abae
    [0.621315, 0.526336, 0.314479], // 3  LOCKER #c9b98f
    [0.248043, 0.314479, 0.393695], // 4  DOOR   #7f8fa0
    [0.615148, 0.035433, 0.029773], // 5  RED    #c8302c
    [0.792449, 0.487259, 0.012057], // 6  NOSE   #e3b21c
    [0.590788, 0.022207, 0.032541], // 7  VRED   #c4262e
    [0.031142, 0.138793, 0.434048], // 8  VBLUE  #2d5fa8
    [0.744329, 0.744329, 0.704283], // 9  VWHITE #dcdcd6
    [0.027128, 0.408597, 0.364721], // 10 TEAL   #2aa39a
    [0.827743, 0.259900, 0.051734], // 11 ORANGE #e8823a
    [0.095978, 0.364721, 0.057224], // 12 GREEN  #4f9a3d
    [0.292872, 0.127351, 0.503822], // 13 PURPLE #8a5bb5
    [0.033972, 0.095978, 0.314479], // 14 NAVY   #2f4f8f
    [0.364721, 0.172795, 0.055363], // 15 WOOD   #9a6a3c
];

/// Convert a `#RRGGBB` (or `RRGGBB`) hex string into display-space `[0..1]` RGB,
/// matching `render.js:hex2lin` in `subway-loop-v12.html` verbatim.
#[allow(dead_code)]
pub fn hex2lin(hex: &str) -> [f32; 3] {
    let s = hex.trim().trim_start_matches('#');
    let v = u32::from_str_radix(s, 16).unwrap_or(0);
    [
        ((v >> 16) & 0xFF) as f32 / 255.0,
        ((v >> 8) & 0xFF) as f32 / 255.0,
        (v & 0xFF) as f32 / 255.0,
    ]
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

    #[allow(dead_code)]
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

/// 2D integer hash returning a 32-bit unsigned integer, matching `world.js:hash32` verbatim.
#[inline]
pub fn hash32(a: i32, b: i32) -> u32 {
    let mut h = ((a as u32) ^ 0x9E37_79B9).wrapping_mul(0x85EB_CA6B)
        ^ (b as u32)
            .wrapping_add(0x632B_E5AB)
            .wrapping_mul(0xC2B2_AE35);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h
}

/// 2D integer hash mapped to `[0.0, 1.0)`.
#[allow(dead_code)]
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

/// Rotation around the Y axis (column-major), matching `rotY(a)` in `subway-loop-v12.html`.
#[inline]
pub fn rot_y(a: f32) -> M4 {
    let (s, c) = a.sin_cos();
    [
        c, 0.0, s, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        -s, 0.0, c, 0.0, //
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
