//! Faithful Rust port of WGSL `stdlib.wgsl` (`rv_*`) and WGSL vector math primitives used by
//! the 1:1 CPU translations of each built-in scene's `state.wgsl` + `update.wgsl`.

#![allow(dead_code)]

use std::f32::consts::{PI, TAU};
use std::ops::{Add, AddAssign, Div, DivAssign, Mul, MulAssign, Neg, Sub, SubAssign};

pub const RV_PI: f32 = PI;
pub const RV_TAU: f32 = TAU;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct V2(pub f32, pub f32);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct V3(pub f32, pub f32, pub f32);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct V4(pub f32, pub f32, pub f32, pub f32);

#[inline]
pub const fn v2(x: f32, y: f32) -> V2 {
    V2(x, y)
}

#[inline]
pub const fn v3(x: f32, y: f32, z: f32) -> V3 {
    V3(x, y, z)
}

#[inline]
pub const fn v4(x: f32, y: f32, z: f32, w: f32) -> V4 {
    V4(x, y, z, w)
}

impl V2 {
    pub const ZERO: Self = Self(0.0, 0.0);
    #[inline]
    pub fn splat(s: f32) -> Self {
        Self(s, s)
    }
    #[inline]
    pub fn dot(self, o: Self) -> f32 {
        self.0 * o.0 + self.1 * o.1
    }
    #[inline]
    pub fn length(self) -> f32 {
        self.dot(self).sqrt()
    }
    #[inline]
    pub fn normalize(self) -> Self {
        let len = self.length();
        if len > 0.0 { self / len } else { Self::ZERO }
    }
    #[inline]
    pub fn abs(self) -> Self {
        Self(self.0.abs(), self.1.abs())
    }
    #[inline]
    pub fn floor(self) -> Self {
        Self(self.0.floor(), self.1.floor())
    }
    #[inline]
    pub fn fract(self) -> Self {
        Self(self.0 - self.0.floor(), self.1 - self.1.floor())
    }
    #[inline]
    pub fn min(self, o: Self) -> Self {
        Self(self.0.min(o.0), self.1.min(o.1))
    }
    #[inline]
    pub fn max(self, o: Self) -> Self {
        Self(self.0.max(o.0), self.1.max(o.1))
    }
    #[inline]
    pub fn extend(self, z: f32) -> V3 {
        V3(self.0, self.1, z)
    }
}

impl V3 {
    pub const ZERO: Self = Self(0.0, 0.0, 0.0);
    #[inline]
    pub fn splat(s: f32) -> Self {
        Self(s, s, s)
    }
    #[inline]
    pub fn xy(self) -> V2 {
        V2(self.0, self.1)
    }
    #[inline]
    pub fn yz(self) -> V2 {
        V2(self.1, self.2)
    }
    #[inline]
    pub fn xz(self) -> V2 {
        V2(self.0, self.2)
    }
    #[inline]
    pub fn extend(self, w: f32) -> V4 {
        V4(self.0, self.1, self.2, w)
    }
    #[inline]
    pub fn dot(self, o: Self) -> f32 {
        self.0 * o.0 + self.1 * o.1 + self.2 * o.2
    }
    #[inline]
    pub fn cross(self, o: Self) -> Self {
        Self(
            self.1 * o.2 - self.2 * o.1,
            self.2 * o.0 - self.0 * o.2,
            self.0 * o.1 - self.1 * o.0,
        )
    }
    #[inline]
    pub fn length(self) -> f32 {
        self.dot(self).sqrt()
    }
    #[inline]
    pub fn normalize(self) -> Self {
        let len = self.length();
        if len > 0.0 { self / len } else { Self::ZERO }
    }
    #[inline]
    pub fn abs(self) -> Self {
        Self(self.0.abs(), self.1.abs(), self.2.abs())
    }
    #[inline]
    pub fn min(self, o: Self) -> Self {
        Self(self.0.min(o.0), self.1.min(o.1), self.2.min(o.2))
    }
    #[inline]
    pub fn max(self, o: Self) -> Self {
        Self(self.0.max(o.0), self.1.max(o.1), self.2.max(o.2))
    }
    #[inline]
    pub fn clamp(self, lo: Self, hi: Self) -> Self {
        self.max(lo).min(hi)
    }
    #[inline]
    pub fn to_array(self) -> [f32; 3] {
        [self.0, self.1, self.2]
    }
}

impl V4 {
    pub const ZERO: Self = Self(0.0, 0.0, 0.0, 0.0);
    #[inline]
    pub fn splat(s: f32) -> Self {
        Self(s, s, s, s)
    }
    #[inline]
    pub fn xyz(self) -> V3 {
        V3(self.0, self.1, self.2)
    }
    #[inline]
    pub fn xy(self) -> V2 {
        V2(self.0, self.1)
    }
    #[inline]
    pub fn push_to(self, out: &mut Vec<f32>) {
        out.extend_from_slice(&[self.0, self.1, self.2, self.3]);
    }
}

macro_rules! impl_vec_ops {
    ($T:ident : $($idx:tt),+) => {
        impl Add for $T {
            type Output = Self;
            #[inline] fn add(self, o: Self) -> Self { Self($(self.$idx + o.$idx),+) }
        }
        impl Add<f32> for $T {
            type Output = Self;
            #[inline] fn add(self, s: f32) -> Self { Self($(self.$idx + s),+) }
        }
        impl AddAssign for $T {
            #[inline] fn add_assign(&mut self, o: Self) { $(self.$idx += o.$idx;)+ }
        }
        impl Sub for $T {
            type Output = Self;
            #[inline] fn sub(self, o: Self) -> Self { Self($(self.$idx - o.$idx),+) }
        }
        impl Sub<f32> for $T {
            type Output = Self;
            #[inline] fn sub(self, s: f32) -> Self { Self($(self.$idx - s),+) }
        }
        impl SubAssign for $T {
            #[inline] fn sub_assign(&mut self, o: Self) { $(self.$idx -= o.$idx;)+ }
        }
        impl Mul for $T {
            type Output = Self;
            #[inline] fn mul(self, o: Self) -> Self { Self($(self.$idx * o.$idx),+) }
        }
        impl Mul<f32> for $T {
            type Output = Self;
            #[inline] fn mul(self, s: f32) -> Self { Self($(self.$idx * s),+) }
        }
        impl Mul<$T> for f32 {
            type Output = $T;
            #[inline] fn mul(self, v: $T) -> $T { $T($(self * v.$idx),+) }
        }
        impl MulAssign<f32> for $T {
            #[inline] fn mul_assign(&mut self, s: f32) { $(self.$idx *= s;)+ }
        }
        impl Div for $T {
            type Output = Self;
            #[inline] fn div(self, o: Self) -> Self { Self($(self.$idx / o.$idx),+) }
        }
        impl Div<f32> for $T {
            type Output = Self;
            #[inline] fn div(self, s: f32) -> Self { Self($(self.$idx / s),+) }
        }
        impl DivAssign<f32> for $T {
            #[inline] fn div_assign(&mut self, s: f32) { $(self.$idx /= s;)+ }
        }
        impl Neg for $T {
            type Output = Self;
            #[inline] fn neg(self) -> Self { Self($(-self.$idx),+) }
        }
    };
}

impl_vec_ops!(V2 : 0, 1);
impl_vec_ops!(V3 : 0, 1, 2);
impl_vec_ops!(V4 : 0, 1, 2, 3);

#[inline]
pub fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
pub fn mix2(a: V2, b: V2, t: f32) -> V2 {
    a + (b - a) * t
}

#[inline]
pub fn mix3(a: V3, b: V3, t: f32) -> V3 {
    a + (b - a) * t
}

#[inline]
pub fn mix4(a: V4, b: V4, t: f32) -> V4 {
    a + (b - a) * t
}

#[inline]
pub fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
pub fn fract(x: f32) -> f32 {
    x - x.floor()
}

#[inline]
pub fn step(edge: f32, x: f32) -> f32 {
    if x < edge { 0.0 } else { 1.0 }
}

// ---- stdlib.wgsl 1:1 port ----

#[inline]
pub fn rv_hash(v: u32) -> u32 {
    let state = v.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let word = ((state >> ((state >> 28) + 4)) ^ state).wrapping_mul(277_803_737);
    (word >> 22) ^ word
}

#[inline]
pub fn rv_hash2(x: u32, y: u32) -> u32 {
    rv_hash(x ^ rv_hash(y))
}

#[inline]
pub fn rv_unit(v: u32) -> f32 {
    (rv_hash(v) >> 8) as f32 / 16_777_216.0
}

#[inline]
pub fn rv_rand2(p: V2) -> f32 {
    let ix = (p.0.floor() as i32) as u32;
    let iy = (p.1.floor() as i32) as u32;
    (rv_hash2(ix, iy) >> 8) as f32 / 16_777_216.0
}

#[inline]
pub fn rv_rand1(x: f32) -> f32 {
    rv_unit(x.to_bits())
}

#[inline]
pub fn rv_value_noise(p: V2) -> f32 {
    let i = p.floor();
    let f = p.fract();
    let u = f * f * (V2::splat(3.0) - f * 2.0);
    let a = rv_rand2(i);
    let b = rv_rand2(i + v2(1.0, 0.0));
    let c = rv_rand2(i + v2(0.0, 1.0));
    let d = rv_rand2(i + v2(1.0, 1.0));
    mix(mix(a, b, u.0), mix(c, d, u.0), u.1)
}

#[inline]
fn rv_gradient(i: V2) -> V2 {
    let a = rv_rand2(i) * RV_TAU;
    v2(a.cos(), a.sin())
}

pub fn rv_noise(p: V2) -> f32 {
    let i = p.floor();
    let f = p.fract();
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let a = rv_gradient(i).dot(f);
    let b = rv_gradient(i + v2(1.0, 0.0)).dot(f - v2(1.0, 0.0));
    let c = rv_gradient(i + v2(0.0, 1.0)).dot(f - v2(0.0, 1.0));
    let d = rv_gradient(i + v2(1.0, 1.0)).dot(f - v2(1.0, 1.0));
    mix(mix(a, b, u.0), mix(c, d, u.0), u.1)
}

pub fn rv_fbm(p: V2, octaves: i32) -> f32 {
    let mut sum = 0.0;
    let mut amp = 0.5;
    let mut q = p;
    for _ in 0..octaves {
        sum += amp * rv_noise(q);
        q = q * 2.03 + v2(17.1, 9.3);
        amp *= 0.5;
    }
    sum
}

#[inline]
pub fn rv_sd_circle(p: V2, r: f32) -> f32 {
    p.length() - r
}

#[inline]
pub fn rv_sd_box(p: V2, half_size: V2) -> f32 {
    let q = p.abs() - half_size;
    q.max(V2::ZERO).length() + q.0.max(q.1).min(0.0)
}

#[inline]
pub fn rv_sd_round_box(p: V2, half_size: V2, r: f32) -> f32 {
    rv_sd_box(p, half_size - V2::splat(r)) - r
}

#[inline]
pub fn rv_sd_segment(p: V2, a: V2, b: V2) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let h = (pa.dot(ba) / ba.dot(ba)).clamp(0.0, 1.0);
    (pa - ba * h).length()
}

#[inline]
pub fn rv_band(x: f32, a: f32, b: f32, aa: f32) -> f32 {
    if aa == 0.0 {
        if x >= a && x <= b { 1.0 } else { 0.0 }
    } else {
        smoothstep(a - aa, a + aa, x) * smoothstep(b + aa, b - aa, x)
    }
}

#[inline]
pub fn rv_rotate(p: V2, a: f32) -> V2 {
    let c = a.cos();
    let s = a.sin();
    v2(c * p.0 - s * p.1, s * p.0 + c * p.1)
}

#[inline]
pub fn rv_srgb_to_linear(c: V3) -> V3 {
    let conv = |x: f32| {
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    };
    v3(conv(c.0), conv(c.1), conv(c.2))
}

#[inline]
pub fn rv_linear_to_srgb(c: V3) -> V3 {
    let conv = |x: f32| {
        if x <= 0.0031308 {
            x * 12.92
        } else {
            1.055 * x.max(0.0).powf(1.0 / 2.4) - 0.055
        }
    };
    v3(conv(c.0), conv(c.1), conv(c.2))
}

#[inline]
pub fn rv_luma(c: V3) -> f32 {
    c.dot(v3(0.2126, 0.7152, 0.0722))
}

pub fn rv_linear_to_oklab(c: V3) -> V3 {
    let l = 0.41222147 * c.0 + 0.53633255 * c.1 + 0.05144599 * c.2;
    let m = 0.2119035 * c.0 + 0.6806995 * c.1 + 0.10739696 * c.2;
    let s = 0.08830246 * c.0 + 0.28171884 * c.1 + 0.6299787 * c.2;
    let l_ = l.max(0.0).cbrt();
    let m_ = m.max(0.0).cbrt();
    let s_ = s.max(0.0).cbrt();
    v3(
        0.21045426 * l_ + 0.7936178 * m_ - 0.004072047 * s_,
        1.9779985 * l_ - 2.4285922 * m_ + 0.4505937 * s_,
        0.025904037 * l_ + 0.78277177 * m_ - 0.80867577 * s_,
    )
}

pub fn rv_oklab_to_linear(c: V3) -> V3 {
    let l_ = c.0 + 0.39633778 * c.1 + 0.21580376 * c.2;
    let m_ = c.0 - 0.10556135 * c.1 - 0.06385417 * c.2;
    let s_ = c.0 - 0.08948418 * c.1 - 1.2914855 * c.2;
    let l = l_ * l_ * l_;
    let m = m_ * m_ * m_;
    let s = s_ * s_ * s_;
    v3(
        4.0767417 * l - 3.3077116 * m + 0.23096993 * s,
        -1.268438 * l + 2.6097574 * m - 0.3413194 * s,
        -0.004196086 * l - 0.7034186 * m + 1.7076147 * s,
    )
}

pub fn rv_hue_rotate(c: V3, a: f32) -> V3 {
    let lab = rv_linear_to_oklab(c);
    let rot = rv_rotate(v2(lab.1, lab.2), a);
    rv_oklab_to_linear(v3(lab.0, rot.0, rot.1)).max(V3::ZERO)
}

/// The value state float `v` reads back as from the state texture: the
/// Float24 cell that `StatePacker.packCell` writes (16-bit mantissa rounded
/// half up, exponents -62..63, smaller magnitudes as 0), decoded as
/// `rvUnpackFloat24` does. State that a shader reads both from the texture and
/// from the `uHead` uniforms is written this way, so the two copies are equal.
pub fn rv_float24(v: f32) -> f32 {
    let x = f64::from(v);
    let tiny = 2f64.powi(-62);
    if !x.is_finite() || x.abs() < tiny {
        return 0.0;
    }
    let a = x.abs();
    let mut exp = a.log2().floor() as i32;
    let mut pow2 = 2f64.powi(exp);
    if a < pow2 {
        exp -= 1;
        pow2 *= 0.5;
    } else if a >= pow2 * 2.0 {
        exp += 1;
        pow2 *= 2.0;
    }
    if exp < -62 {
        return 0.0;
    }
    let (exp, q) = if exp > 63 {
        (63, 65_535.0)
    } else {
        let q = ((a / pow2 - 1.0) * 65_536.0 + 0.5).floor();
        if q >= 65_536.0 {
            if exp + 1 > 63 {
                (63, 65_535.0)
            } else {
                (exp + 1, 0.0)
            }
        } else {
            (exp, q.max(0.0))
        }
    };
    let decoded = (1.0 + q / 65_536.0) * 2f64.powi(exp);
    (if x < 0.0 { -decoded } else { decoded }) as f32
}

#[inline]
pub fn rv_dt(dt: f32) -> f32 {
    dt.min(0.05)
}

#[inline]
pub fn rv_approach(x: f32, goal: f32, dt: f32, tau: f32) -> f32 {
    x + (goal - x) * (1.0 - (-dt / tau.max(1e-4)).exp())
}

#[inline]
pub fn rv_env(prev: f32, input: f32, dt: f32, tau: f32) -> f32 {
    (prev * (-dt / tau.max(1e-4)).exp()).max(input)
}

#[inline]
pub fn rv_pulse(phase: f32, sharpness: f32) -> f32 {
    (-fract(phase) * sharpness).exp()
}

#[inline]
pub fn rv_decay(t: f32, half_life: f32) -> f32 {
    (-t.max(0.0) / half_life.max(1e-4)).exp2()
}

#[inline]
pub fn rv_beat_pulse(clock: f32, sharpness: f32) -> f32 {
    rv_pulse(clock, sharpness)
}

#[inline]
pub fn rv_label_hash(label: f32, k: u32) -> f32 {
    let m = k % 3;
    let multiplier = if m == 0 {
        0.6180339
    } else if m == 1 {
        0.7548777
    } else {
        0.5698403
    };
    fract((label + 1.0) * multiplier + (k / 3) as f32 * 0.3141593)
}

/// The device performance tier the app runs the visualizer in, as the app's
/// `VisualizerTier` (`T0..T3`). Distinct from the music section [`super::Tier`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceTier {
    /// Embedded GPUs (weak mobile, SBCs): 30 fps.
    T0,
    /// Low-end mobile or integrated laptop GPU: 30 fps.
    T1,
    /// Mid-range mobile or mainstream desktop GPU: 60 fps.
    T2,
    /// High-end discrete desktop GPU: 60 fps.
    #[default]
    T3,
}

impl DeviceTier {
    /// Frames per second the engine draws in this tier. The rates divide 60
    /// so a 60 Hz screen changes the picture evenly.
    pub fn target_fps(self) -> u32 {
        match self {
            Self::T0 => 30,
            Self::T1 => 30,
            Self::T2 | Self::T3 => 60,
        }
    }

    /// The tier's number (`0..=3`), as the app's `GpuInfo` tier.
    pub fn index(self) -> u32 {
        match self {
            Self::T0 => 0,
            Self::T1 => 1,
            Self::T2 => 2,
            Self::T3 => 3,
        }
    }

    /// The tier of a number (`0..=3`); anything above is `T3`.
    pub fn from_index(index: u32) -> Self {
        match index {
            0 => Self::T0,
            1 => Self::T1,
            2 => Self::T2,
            _ => Self::T3,
        }
    }
}

/// Frame metadata matching `struct Frame` in `wgsl.rs`.
#[derive(Clone, Copy, Debug)]
pub struct FrameInfo {
    pub time: f32,
    pub dt: f32,
    pub index: u32,
    pub first: bool,
    pub resolution: V2,
    pub aspect: f32,
    pub seed: u32,
    pub accent: V4,
    pub covers: u32,
    pub quality: f32,
    pub tier: DeviceTier,
    pub song: f32,
    pub song_seed: u32,
}

/// Camera director snapshot matching `struct Shot` in `wgsl.rs`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ShotInfo {
    pub index: u32,
    pub cuts: u32,
    pub size: u32,
    pub roll: f32,
    pub seed: f32,
    pub age: f32,
    pub length: f32,
    pub fill: u32,
    pub hard: u32,
}

impl ShotInfo {
    pub fn from_floats(v: &[f32]) -> Self {
        let g = |i: usize| v.get(i).copied().unwrap_or(0.0);
        Self {
            index: g(0).max(0.0) as u32,
            cuts: g(1).max(0.0) as u32,
            size: g(2).max(0.0) as u32,
            roll: g(3),
            seed: g(4),
            age: g(5),
            length: g(6),
            fill: g(7).max(0.0) as u32,
            hard: g(8).max(0.0) as u32,
        }
    }
}

/// Look snapshot matching `struct Look` in `wgsl.rs`.
#[derive(Clone, Copy, Debug, Default)]
pub struct LookInfo {
    pub prev: u32,
    pub to: u32,
    pub mix: f32,
    pub changes: u32,
}

impl LookInfo {
    pub fn from_floats(v: &[f32]) -> Self {
        let g = |i: usize| v.get(i).copied().unwrap_or(0.0);
        Self {
            prev: g(0).max(0.0) as u32,
            to: g(1).max(0.0) as u32,
            mix: g(2),
            changes: g(3).max(0.0) as u32,
        }
    }
}

/// Optional CPU-rasterized RGBA8 texture emitted by a built-in scene for GPU
/// post-processing (`PassInput.cpuSurface()` in Flutter).
///
/// The `rgba` buffer must contain `width * height * 4` bytes with `A = 255` on
/// any data texels so Skia's premultiplication does not alter RGB payload bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CpuSurface {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Encoded album cover bytes forwarded from the visualizer engine to CPU scenes.
#[derive(Clone, Debug, Default)]
pub struct CoverBytes {
    pub version: u64,
    pub playing: Option<std::sync::Arc<Vec<u8>>>,
    pub random: std::sync::Arc<[std::sync::Arc<Vec<u8>>]>,
}

/// Shared CPU update context passed to each built-in scene's 1:1 `update()`.
pub struct UpdateContext<'a> {
    pub frame: FrameInfo,
    pub music: &'a super::inputs::MusicValues,
    pub inputs: &'a [f32],
    pub params: &'a [f32],
    pub shot: ShotInfo,
    pub look: LookInfo,
    pub spectrum: &'a [f32],
    pub waveform: &'a [[f32; 2]],
    pub post: &'a mut [f32],
    /// Offline song chart for lookahead event queries, when available.
    pub chart: Option<&'a crate::chart::Chart>,
    /// Optional CPU-rendered RGBA8 surface emitted by the scene for this frame.
    pub surface: Option<CpuSurface>,
    /// Optional encoded album cover bytes for CPU scenes that decode covers directly.
    pub cover_bytes: Option<&'a CoverBytes>,
    /// The lyrics of the song that plays, for scenes that draw them.
    pub lyrics: Option<&'a std::sync::Arc<crate::lyrics::SongLyrics>>,
}

impl UpdateContext<'_> {
    /// Clamped frame delta (`min(frame.dt, 0.05)`) matching `rv_dt()`.
    #[inline]
    pub fn dt(&self) -> f32 {
        self.frame.dt.min(0.05)
    }
}

#[cfg(test)]
mod tests {
    use super::rv_float24;

    #[test]
    fn device_tiers_pace_at_rates_that_divide_60() {
        use super::DeviceTier;
        for (tier, fps) in [
            (DeviceTier::T0, 30),
            (DeviceTier::T1, 30),
            (DeviceTier::T2, 60),
            (DeviceTier::T3, 60),
        ] {
            assert_eq!(tier.target_fps(), fps);
            assert_eq!(60 % tier.target_fps(), 0);
            assert_eq!(DeviceTier::from_index(tier.index()), tier);
        }
        assert_eq!(DeviceTier::default(), DeviceTier::T3);
        assert_eq!(DeviceTier::from_index(99), DeviceTier::T3);
    }

    #[test]
    fn float24_keeps_values_it_can_hold() {
        for v in [0.0, 1.0, -1.0, 4.5, 0.25, 3.2, 1.5 + 1.0 / 65_536.0, 1e6] {
            let held = rv_float24(v);
            assert_eq!(rv_float24(held), held, "{v} is not stable");
        }
        assert_eq!(rv_float24(1.0), 1.0);
        assert_eq!(rv_float24(-4.5), -4.5);
        assert_eq!(rv_float24(1.5 + 1.0 / 65_536.0), 1.5 + 1.0 / 65_536.0);
    }

    #[test]
    fn float24_rounds_the_mantissa_to_sixteen_bits() {
        // 1 + 1/2^17 is half way between two Float24 values and rounds up.
        assert_eq!(rv_float24(1.0 + 1.0 / 131_072.0), 1.0 + 1.0 / 65_536.0);
        assert_eq!(rv_float24(1.0 + 1.0 / 262_144.0), 1.0);
        // A mantissa that rounds past 2 carries into the exponent.
        assert_eq!(rv_float24(2.0 - 1.0 / 262_144.0), 2.0);
        let third = rv_float24(1.0 / 3.0);
        assert!((f64::from(third) - 1.0 / 3.0).abs() <= 0.5 / 65_536.0 / 2.0);
        assert_ne!(third, 1.0 / 3.0);
    }

    #[test]
    fn float24_drops_what_the_texture_cannot_hold() {
        assert_eq!(rv_float24(f32::NAN), 0.0);
        assert_eq!(rv_float24(f32::INFINITY), 0.0);
        assert_eq!(rv_float24(1e-20), 0.0);
        assert_eq!(
            rv_float24(1e30),
            (1.0 + 65_535.0 / 65_536.0) * 2f32.powi(63)
        );
    }
}
