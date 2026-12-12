//! OKLab colour, the sRGB encoder and the ordered dither shared by every style.

use std::sync::OnceLock;

use tiny_skia::Color;

use crate::math::FastFloor;

/// A colour in OKLab (lightness, a, b) for per-pixel work.
pub(crate) type Lab = [f32; 3];
/// A colour in OKLab at full precision, for set-up work whose results feed comparisons.
pub(crate) type Lab64 = [f64; 3];

// OKLab to LMS (cube roots) and LMS to linear sRGB.
const TO_LMS: [[f64; 2]; 3] = [
    [0.396_337_777_4, 0.215_803_757_3],
    [-0.105_561_345_8, -0.063_854_172_8],
    [-0.089_484_177_5, -1.291_485_548],
];
const TO_RGB: [[f64; 3]; 3] = [
    [4.076_741_662_1, -3.307_711_591_3, 0.230_969_929_2],
    [-1.268_438_004_6, 2.609_757_401_1, -0.341_319_396_5],
    [-0.004_196_086_3, -0.703_418_614_7, 1.707_614_701],
];

const fn narrow<const N: usize, const M: usize>(m: [[f64; M]; N]) -> [[f32; M]; N] {
    let mut o = [[0.0; M]; N];
    let mut i = 0;
    while i < N {
        let mut j = 0;
        while j < M {
            o[i][j] = m[i][j] as f32;
            j += 1;
        }
        i += 1;
    }
    o
}
const TO_LMS32: [[f32; 2]; 3] = narrow(TO_LMS);
const TO_RGB32: [[f32; 3]; 3] = narrow(TO_RGB);

/// OKLab to linear sRGB.
pub(crate) fn lab_to_linear(l: f64, a: f64, b: f64) -> [f64; 3] {
    let q = TO_LMS.map(|k| (l + k[0] * a + k[1] * b).powi(3));
    TO_RGB.map(|k| k[0] * q[0] + k[1] * q[1] + k[2] * q[2])
}

/// OKLab to linear sRGB in single precision, for per-pixel work.
#[inline]
pub(crate) fn lab_to_linear32(c: Lab) -> [f32; 3] {
    let [l, a, b] = c;
    let k = TO_LMS32;
    let x = l + k[0][0] * a + k[0][1] * b;
    let y = l + k[1][0] * a + k[1][1] * b;
    let z = l + k[2][0] * a + k[2][1] * b;
    let (x, y, z) = (x * x * x, y * y * y, z * z * z);
    let m = TO_RGB32;
    [
        m[0][0] * x + m[0][1] * y + m[0][2] * z,
        m[1][0] * x + m[1][1] * y + m[1][2] * z,
        m[2][0] * x + m[2][1] * y + m[2][2] * z,
    ]
}

/// An OKLCH colour whose chroma shrinks towards grey until it fits the sRGB gamut.
pub(crate) fn oklch(l: f64, c: f64, h_deg: f64) -> Lab64 {
    let l = l.clamp(0.02, 0.99);
    let r = h_deg.to_radians();
    let mut c = c.max(0.0);
    for _ in 0..30 {
        let v = lab_to_linear(l, c * r.cos(), c * r.sin());
        if v.iter().all(|&x| x > -0.001 && x < 1.001) {
            break;
        }
        c *= 0.9;
    }
    [l, c * r.cos(), c * r.sin()]
}

pub(crate) fn mix64(p: Lab64, q: Lab64, t: f64) -> Lab64 {
    [
        p[0] + (q[0] - p[0]) * t,
        p[1] + (q[1] - p[1]) * t,
        p[2] + (q[2] - p[2]) * t,
    ]
}

#[inline]
pub(crate) fn mix(p: Lab, q: Lab, t: f32) -> Lab {
    [
        p[0] + (q[0] - p[0]) * t,
        p[1] + (q[1] - p[1]) * t,
        p[2] + (q[2] - p[2]) * t,
    ]
}

pub(crate) fn lab32(c: Lab64) -> Lab {
    [c[0] as f32, c[1] as f32, c[2] as f32]
}

/// Linear light of a colour with negative channels cut to zero.
pub(crate) fn linear_light(c: Lab64) -> [f32; 3] {
    let v = lab_to_linear(c[0], c[1], c[2]);
    [
        v[0].max(0.0) as f32,
        v[1].max(0.0) as f32,
        v[2].max(0.0) as f32,
    ]
}

static SRGB_TABLE: OnceLock<[f32; 4097]> = OnceLock::new();

/// Encodes linear light to 8-bit sRGB through a 4097-entry table.
pub(crate) struct Encoder {
    table: &'static [f32; 4097],
}

impl Encoder {
    pub(crate) fn new() -> Self {
        let table = SRGB_TABLE.get_or_init(|| {
            std::array::from_fn(|i| {
                let x = i as f64 / 4096.0;
                let v = if x <= 0.003_130_8 {
                    12.92 * x
                } else {
                    1.055 * x.powf(1.0 / 2.4) - 0.055
                };
                (255.0 * v) as f32
            })
        });
        Self { table }
    }

    /// Linear light (0 to 1) to an sRGB value from 0 to 255, unrounded.
    #[inline]
    pub(crate) fn encode(&self, x: f32) -> f32 {
        let i = if x <= 0.0 {
            0
        } else if x >= 1.0 {
            4096
        } else {
            (x * 4096.0 + 0.5) as usize
        };
        self.table[i]
    }

    /// An OKLab colour as unrounded sRGB values from 0 to 255.
    #[inline]
    pub(crate) fn lab8(&self, c: Lab) -> [f32; 3] {
        let v = lab_to_linear32(c);
        [self.encode(v[0]), self.encode(v[1]), self.encode(v[2])]
    }

    /// A paint colour as a canvas would get it from `rgba(r, g, b, alpha)`.
    pub(crate) fn color(&self, c: Lab64, alpha: f64) -> Color {
        let v = lab_to_linear(c[0], c[1], c[2]);
        let ch = |x: f64| (self.encode(x as f32).round() / 255.0).clamp(0.0, 1.0);
        Color::from_rgba(ch(v[0]), ch(v[1]), ch(v[2]), alpha.clamp(0.0, 1.0) as f32)
            .unwrap_or(Color::BLACK)
    }

    /// The 8-bit sRGB channels of a colour.
    pub(crate) fn rgb8(&self, c: Lab64) -> [u8; 3] {
        let v = lab_to_linear(c[0], c[1], c[2]);
        [
            to_u8(self.encode(v[0] as f32)),
            to_u8(self.encode(v[1] as f32)),
            to_u8(self.encode(v[2] as f32)),
        ]
    }
}

/// A 256-entry lookup of 8-bit sRGB colours along piecewise-linear OKLab stops at positions
/// from 0 to 1.
pub(crate) fn ramp_lut(enc: &Encoder, stops: &[(f64, Lab64)]) -> Vec<[f32; 3]> {
    (0..256)
        .map(|i| {
            let t = f64::from(i) / 255.0;
            let mut k = 0;
            while k < stops.len() - 2 && t > stops[k + 1].0 {
                k += 1;
            }
            let (a, b) = (stops[k], stops[k + 1]);
            let q = mix64(a.1, b.1, ((t - a.0) / (b.0 - a.0)).clamp(0.0, 1.0));
            enc.rgb8(q).map(f32::from)
        })
        .collect()
}

/// Triangular dither in [-1, 1] from two interleaved-gradient-noise samples, so smooth
/// gradients never show 8-bit steps.
#[inline]
pub(crate) fn dither(x: usize, y: usize) -> f32 {
    let ign = |x: f64, y: f64| {
        let f = 0.067_110_56 * x + 0.005_837_15 * y;
        let g = 52.982_918_9 * (f - f.fast_floor());
        g - g.fast_floor()
    };
    let (x, y) = (x as f64, y as f64);
    (ign(x, y) + ign(x + 5.588, y + 5.588) - 1.0) as f32
}

/// Stores a channel in 8 bits: clamps it and rounds half to even.
#[inline]
pub(crate) fn to_u8(v: f32) -> u8 {
    if v.is_nan() {
        return 0;
    }
    // adding 2^23 leaves no bits below the point, so the sum is rounded half to even; this
    // is cheaper than `round_ties_even`, which baseline x86-64 has no instruction for
    ((v.clamp(0.0, 255.0) + 8_388_608.0) - 8_388_608.0) as u8
}
