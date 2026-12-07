//! How the lights of the city light everything round them.
//!
//! The light map holds every light-emitting pixel in its own colour. Two
//! fields are spread from it:
//!
//! - the tail, a wide Gaussian blur: like bloom it grows with how much light
//!   there is, so it carries the haze over a lit business district;
//! - the halo, the strongest light within reach weighted by its distance: it
//!   does not grow with the number of lights, so a lone cottage window lights
//!   its wall as much as a window downtown. A maximum over Gaussian weights is
//!   separable: along the rows, then down the columns, gives the round falloff.
//!
//! Where lights are packed (a lit tower face) the tail already carries the
//! light and every wall pixel sits next to a window, so the halo eases off
//! there. The merged field gives the composite how strongly each surface is
//! lit and in what colour, and gives the finish the soft glow in the air.
//! Both tints are pale near a light and deeper and warmer (or cooler, for a
//! cool light) as it fades.
//!
//! Both fields are spread at half resolution. A texel covers the 2 x 2 art
//! pixels from an even world pixel, so the fields stay put as the camera
//! scrolls one pixel at a time. Each art pixel reads its own texel and the
//! next one toward its side, weighted 3 : 1 along each axis.

use std::f32::consts::LN_2;

use fearless_simd::{Level, dispatch, prelude::*};

use super::composite::Planes;
use super::filters::{BoxBlur, max_across, max_weighted};

/// Box widths of the tail in texels (σ ≈ 3.6 texels, 7.1 art px).
const TAIL_BOXES: [usize; 3] = [9, 7, 5];
/// `2 σ²` of the halo falloff, σ = 3.5 art px.
const HALO_2VAR: f32 = 2.0 * 3.5 * 3.5;
/// Reach of the halo along a row, in art px each way from a texel's centre.
const HALO_ACROSS: usize = 12;
/// Reach of the halo down a column, in texels each way.
const HALO_DOWN: usize = 6;
/// A window's halo against the tail.
const HALO: f32 = 0.36;

/// Reusable buffers and the per-pixel results of [`Glow::build`].
pub struct Glow {
    level: Level,
    blur: BoxBlur,
    /// Halo weights along a row for the even and the odd art columns in
    /// reach of a texel, and down a column of texels.
    across_even: Vec<f32>,
    across_odd: Vec<f32>,
    down: Vec<f32>,
    /// One texel row, per art column: the brighter of its two art rows, and
    /// their sum; padded by repeating the edge columns.
    pair: Vec<f32>,
    pair_even: Vec<f32>,
    pair_odd: Vec<f32>,
    sum: Vec<f32>,
    /// The halo after the row pass, one channel.
    across: Vec<f32>,
    halo: Planes,
    tail: Planes,
    /// The merged field and how packed the lights are, per texel.
    field: Planes,
    dens: Vec<f32>,
    /// The same at art resolution.
    up: Planes,
    up_dens: Vec<f32>,
    /// One texel row blended toward its neighbour row, then toward the
    /// neighbour column on the left and on the right.
    blend: Vec<f32>,
    left: Vec<f32>,
    right: Vec<f32>,
    /// Whether the last [`Glow::build`] had any light (night only).
    pub on: bool,
    /// How strongly nearby lights light each surface (`0..1`).
    pub lit: Vec<f32>,
    /// The colour nearby lights give each surface.
    pub tint: Planes,
    /// The soft glow in the air over each pixel.
    pub air: Planes,
}

impl Default for Glow {
    fn default() -> Self {
        let level = Level::new();
        let weight = |x: f32| (-x * x / HALO_2VAR).exp();
        let r = HALO_ACROSS as f32;
        // art offsets k = -12..=13 from a texel's left pixel, so k - 0.5 from its centre
        let across_even = (0..=HALO_ACROSS)
            .map(|j| weight(2.0 * j as f32 - r - 0.5))
            .collect();
        let across_odd = (0..=HALO_ACROSS)
            .map(|j| weight(2.0 * j as f32 - r + 0.5))
            .collect();
        let down = (0..=2 * HALO_DOWN)
            .map(|j| weight(2.0 * (j as f32 - HALO_DOWN as f32)))
            .collect();
        Self {
            level,
            blur: BoxBlur::with_level(level),
            across_even,
            across_odd,
            down,
            pair: Vec::new(),
            pair_even: Vec::new(),
            pair_odd: Vec::new(),
            sum: Vec::new(),
            across: Vec::new(),
            halo: Planes::default(),
            tail: Planes::default(),
            field: Planes::default(),
            dens: Vec::new(),
            up: Planes::default(),
            up_dens: Vec::new(),
            blend: Vec::new(),
            left: Vec::new(),
            right: Vec::new(),
            on: false,
            lit: Vec::new(),
            tint: Planes::default(),
            air: Planes::default(),
        }
    }
}

/// One row of [`shade_row`]: the merged field and its density at art resolution.
struct Row<'a> {
    field: [&'a [f32]; 3],
    dens: &'a [f32],
    strength: f32,
}

impl Glow {
    /// Spread the light map `light`, whose bottom-left pixel is world pixel
    /// `cam`, and derive the per-pixel results; `strength` (`0` = no glow)
    /// scales every light.
    pub fn build(&mut self, light: &Planes, cam: (i32, i32), strength: f32) {
        self.on = strength > 0.0;
        if !self.on {
            return;
        }
        let (w, h) = (light.w, light.h);
        let (ox, oy) = (cam.0.rem_euclid(2) as usize, cam.1.rem_euclid(2) as usize);
        let (hw, hh) = ((w + ox).div_ceil(2), (h + oy).div_ceil(2));
        let row = |y: isize| y.clamp(0, h as isize - 1) as usize;
        self.halo.resize(hw, hh);
        self.tail.resize(hw, hh);
        self.across.resize(hw * hh, 0.0);
        // texel tx starts at padded column 2 tx; the halo reaches HALO_ACROSS further each way
        let (sum_left, pair_left) = (ox, ox + HALO_ACROSS);
        self.sum.resize(2 * hw, 0.0);
        self.pair.resize(2 * (hw + HALO_ACROSS), 0.0);
        self.pair_even.resize(hw + HALO_ACROSS, 0.0);
        self.pair_odd.resize(hw + HALO_ACROSS, 0.0);
        for k in 0..3 {
            let src = &light.c[k];
            for ty in 0..hh {
                let y0 = row(2 * ty as isize - oy as isize);
                let y1 = row(2 * ty as isize - oy as isize + 1);
                let (r0, r1) = (&src[y0 * w..(y0 + 1) * w], &src[y1 * w..(y1 + 1) * w]);
                // the tail spreads the mean of each texel's four art pixels
                for ((o, a), b) in self.sum[sum_left..sum_left + w].iter_mut().zip(r0).zip(r1) {
                    *o = a + b;
                }
                pad_edges(&mut self.sum, sum_left, w);
                let mean = &mut self.tail.c[k][ty * hw..(ty + 1) * hw];
                for (m, p) in mean.iter_mut().zip(self.sum.as_chunks::<2>().0) {
                    *m = (p[0] + p[1]) * 0.25;
                }
                // the halo along the row reaches every art column, from the
                // brighter of the texel's two art rows
                for ((o, a), b) in self.pair[pair_left..pair_left + w]
                    .iter_mut()
                    .zip(r0)
                    .zip(r1)
                {
                    *o = a.max(*b);
                }
                pad_edges(&mut self.pair, pair_left, w);
                for ((e, o), p) in self
                    .pair_even
                    .iter_mut()
                    .zip(self.pair_odd.iter_mut())
                    .zip(self.pair.as_chunks::<2>().0)
                {
                    *e = p[0];
                    *o = p[1];
                }
                let out = &mut self.across[ty * hw..(ty + 1) * hw];
                out.fill(0.0);
                max_across(self.level, &self.pair_even, &self.across_even, out);
                max_across(self.level, &self.pair_odd, &self.across_odd, out);
            }
            for ty in 0..hh {
                let out = &mut self.halo.c[k][ty * hw..(ty + 1) * hw];
                out.fill(0.0);
                for (j, &wk) in self.down.iter().enumerate() {
                    let yy = (ty + j).saturating_sub(HALO_DOWN).min(hh - 1);
                    max_weighted(self.level, out, &self.across[yy * hw..(yy + 1) * hw], wk);
                }
            }
        }
        for ch in &mut self.tail.c {
            self.blur.blur(ch, hw, hh, &TAIL_BOXES);
        }

        self.field.resize(hw, hh);
        self.dens.resize(hw * hh, 0.0);
        {
            let [f0, f1, f2] = &mut self.field.c;
            let tail = [0, 1, 2].map(|k| &self.tail.c[k][..]);
            let halo = [0, 1, 2].map(|k| &self.halo.c[k][..]);
            dispatch!(self.level, simd => merge(simd, tail, halo, [f0, f1, f2], &mut self.dens));
        }

        // up to art resolution: 3 : 1 toward the neighbour on the pixel's side
        self.up.resize(w, h);
        self.up_dens.resize(w * h, 0.0);
        self.blend.resize(hw, 0.0);
        self.left.resize(hw, 0.0);
        self.right.resize(hw, 0.0);
        for y in 0..h {
            let ty = (y + oy) / 2;
            let tn = if (y + oy) % 2 == 1 {
                (ty + 1).min(hh - 1)
            } else {
                ty.saturating_sub(1)
            };
            let [u0, u1, u2] = &mut self.up.c;
            let planes = [
                (&self.field.c[0], u0),
                (&self.field.c[1], u1),
                (&self.field.c[2], u2),
                (&self.dens, &mut self.up_dens),
            ];
            for (src, dst) in planes {
                let (a, b) = (&src[ty * hw..(ty + 1) * hw], &src[tn * hw..(tn + 1) * hw]);
                for ((o, a), b) in self.blend.iter_mut().zip(a).zip(b) {
                    *o = a * 0.75 + b * 0.25;
                }
                let bl = &self.blend;
                // each texel's even world column leans left, its odd one right
                self.left[0] = bl[0] * 0.75 + bl[0] * 0.25;
                for ((o, own), next) in self.left[1..].iter_mut().zip(&bl[1..]).zip(bl) {
                    *o = own * 0.75 + next * 0.25;
                }
                for ((o, own), next) in self.right.iter_mut().zip(bl).zip(&bl[1..]) {
                    *o = own * 0.75 + next * 0.25;
                }
                self.right[hw - 1] = bl[hw - 1] * 0.75 + bl[hw - 1] * 0.25;
                let out = &mut dst[y * w..(y + 1) * w];
                let (first, rest) = if ox == 1 {
                    out[0] = self.right[0];
                    (1, &mut out[1..])
                } else {
                    (0, out)
                };
                for (tx, o) in rest.chunks_mut(2).enumerate() {
                    o[0] = self.left[first + tx];
                    if let Some(r) = o.get_mut(1) {
                        *r = self.right[first + tx];
                    }
                }
            }
        }

        self.lit.resize(w * h, 0.0);
        self.tint.resize(w, h);
        self.air.resize(w, h);
        for y in 0..h {
            let span = y * w..(y + 1) * w;
            let row = Row {
                field: [0, 1, 2].map(|k| &self.up.c[k][span.clone()]),
                dens: &self.up_dens[span.clone()],
                strength,
            };
            let lit = &mut self.lit[span.clone()];
            let [t0, t1, t2] = &mut self.tint.c;
            let tint = [t0, t1, t2].map(|c| &mut c[span.clone()]);
            let [a0, a1, a2] = &mut self.air.c;
            let air = [a0, a1, a2].map(|c| &mut c[span.clone()]);
            dispatch!(self.level, simd => shade_row(simd, &row, lit, tint, air));
        }
    }
}

/// Repeat `v[left]` into `v[..left]` and `v[left + n - 1]` into the rest.
fn pad_edges(v: &mut [f32], left: usize, n: usize) {
    let (first, last) = (v[left], v[left + n - 1]);
    v[..left].fill(first);
    v[left + n..].fill(last);
}

/// Merge tail and halo per texel: the field, and how packed the lights are.
/// The last vector overlaps the one before it instead of leaving a scalar
/// tail, so every texel goes through the same instructions.
#[inline(always)]
fn merge<S: Simd>(
    simd: S,
    tail: [&[f32]; 3],
    halo: [&[f32]; 3],
    field: [&mut Vec<f32>; 3],
    dens_out: &mut [f32],
) {
    let n = S::f32s::LEN;
    let len = dens_out.len();
    assert!(len >= n, "at least one vector of texels");
    let v = |x: f32| S::f32s::splat(simd, x);
    let (zero, one) = (v(0.0), v(1.0));
    let mut x = 0;
    loop {
        let i = x.min(len - n);
        let ld = |s: &[f32]| S::f32s::from_slice(simd, &s[i..i + n]);
        let t = rgb!(k => ld(tail[k]));
        let d = ((t[0].max(t[1]).max(t[2]) - v(0.04)) * v(1.0 / 0.12))
            .max(zero)
            .min(one);
        let dens = d * d * (v(3.0) - d * v(2.0));
        let halo_k = v(HALO) * (one - dens * v(0.45));
        for k in 0..3 {
            t[k].max(ld(halo[k]) * halo_k)
                .store_slice(&mut field[k][i..i + n]);
        }
        dens.store_slice(&mut dens_out[i..i + n]);
        if i + n >= len {
            break;
        }
        x += n;
    }
}

/// The per-pixel results of one row. The last vector overlaps the one before
/// it instead of leaving a scalar tail, so every pixel goes through the same
/// instructions wherever the row starts.
#[inline(always)]
fn shade_row<S: Simd>(
    simd: S,
    row: &Row<'_>,
    lit_out: &mut [f32],
    tint_out: [&mut [f32]; 3],
    air_out: [&mut [f32]; 3],
) {
    let n = S::f32s::LEN;
    let w = lit_out.len();
    assert!(w >= n, "rows are at least one vector wide");
    let v = |x: f32| S::f32s::splat(simd, x);
    let (zero, one) = (v(0.0), v(1.0));
    const WARM: [f32; 3] = [1.0, 0.96, 0.86];
    const TINT_FAR: [f32; 3] = [1.0, 0.90, 0.95];
    const AIR_FAR: [f32; 3] = [1.0, 0.92, 0.95];
    let mut x = 0;
    loop {
        let i = x.min(w - n);
        let ld = |s: &[f32]| S::f32s::from_slice(simd, &s[i..i + n]);
        let dens = ld(row.dens);
        let g = rgb!(k => ld(row.field[k]) * v(row.strength));
        let gm = g[0].max(g[1]).max(g[2]);
        let i_air = one - exp_neg(simd, gm.min(v(2.5)) * v(5.0));
        // a tower face packed with windows keeps its contrast
        let lit = i_air * (one - dens * v(0.45));
        let inv = one / gm.max(v(1e-30));
        let ch = rgb!(k => g[k] * inv);
        let far = rgb!(k => pow_2_2(simd, ch[k]));
        let (lit2, air2) = (lit * lit, i_air * i_air);
        let some = gm.simd_gt(v(1e-4));
        lit.store_slice(&mut lit_out[i..i + n]);
        for k in 0..3 {
            let tf = far[k] * v(TINT_FAR[k]);
            let near = ch[k] + (v(WARM[k]) - ch[k]) * v(0.55);
            (tf + (near - tf) * lit2).store_slice(&mut tint_out[k][i..i + n]);
            let af = far[k] * v(AIR_FAR[k]);
            let near = ch[k] + (v(WARM[k]) - ch[k]) * v(0.5);
            let air = (af + (near - af) * air2) * i_air;
            some.select(air, zero)
                .store_slice(&mut air_out[k][i..i + n]);
        }
        if i + n >= w {
            break;
        }
        x += n;
    }
}

/// `exp(-x)` for `0 <= x <= 12.5`: `exp(-x / 32)` (a 6th-order series, error
/// under `3e-7` there) raised to the 32nd power.
#[inline(always)]
fn exp_neg<S: Simd>(simd: S, x: S::f32s) -> S::f32s {
    let v = |c: f32| S::f32s::splat(simd, c);
    let y = x * v(1.0 / 32.0);
    let mut p = v(1.0 / 720.0);
    for c in [-1.0 / 120.0, 1.0 / 24.0, -1.0 / 6.0, 0.5, -1.0, 1.0] {
        p = p * y + v(c);
    }
    for _ in 0..5 {
        p = p * p;
    }
    p
}

/// `x^2.2` for `0 <= x <= 1` as `2^(2.2 log2 x)`, relative error under `1e-4`.
/// `log2` splits off the exponent and takes the mantissa `m` in `[1, 2)`
/// through `log2 m = 2 atanh(s) / ln 2` with `s = (m - 1) / (m + 1)`; `2^y`
/// puts the whole part of `y` in the exponent and takes the rest by series.
#[inline(always)]
fn pow_2_2<S: Simd>(simd: S, x: S::f32s) -> S::f32s {
    let v = |c: f32| S::f32s::splat(simd, c);
    let bits: S::i32s = x.max(v(1e-30)).bitcast();
    let e: S::f32s = (bits >> 23).to_float::<S::f32s>() - v(127.0);
    let m: S::f32s = ((bits & 0x007f_ffff) | 0x3f80_0000).bitcast();
    let s = (m - v(1.0)) / (m + v(1.0));
    let s2 = s * s;
    let mut series = v(1.0 / 9.0);
    for c in [1.0 / 7.0, 1.0 / 5.0, 1.0 / 3.0, 1.0] {
        series = series * s2 + v(c);
    }
    let log2 = e + s * series * v(2.0 / LN_2);
    let y = (log2 * v(2.2)).max(v(-126.0));
    let whole = y.floor();
    let f = (y - whole) * v(LN_2);
    let mut frac = v(1.0 / 5040.0);
    for c in [
        1.0 / 720.0,
        1.0 / 120.0,
        1.0 / 24.0,
        1.0 / 6.0,
        0.5,
        1.0,
        1.0,
    ] {
        frac = frac * f + v(c);
    }
    let scale: S::f32s = ((whole + v(127.0)).to_int::<S::i32s>() << 23).bitcast();
    scale * frac
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(i: usize, salt: u32) -> f32 {
        let v = (i as u32 ^ salt).wrapping_mul(2_654_435_761) >> 8;
        (v % 1000) as f32 / 1000.0
    }

    /// A sparse light map: a few lit pixels in their own colours.
    fn lights(w: usize, h: usize, salt: u32) -> Planes {
        let mut p = Planes::default();
        p.resize(w, h);
        for i in 0..w * h {
            if noise(i, salt) > 0.95 {
                for k in 0..3 {
                    p.c[k][i] = noise(i, salt + 1 + k as u32);
                }
            }
        }
        p
    }

    /// The halo follows its two-pass definition: along each texel row, the
    /// brighter of its two art rows at every art column in reach, weighted by
    /// the distance to the texel's centre; then down the texel columns.
    #[test]
    fn halo_follows_its_two_pass_definition() {
        let (w, h) = (53, 41);
        let light = lights(w, h, 3);
        for cam in [(0, 0), (1, 0), (-3, 7)] {
            let mut glow = Glow::default();
            glow.build(&light, cam, 1.0);
            let (ox, oy) = (cam.0.rem_euclid(2) as isize, cam.1.rem_euclid(2) as isize);
            let (hw, hh) = (glow.halo.w, glow.halo.h);
            let wt = |x: f32| (-x * x / HALO_2VAR).exp();
            let at = |k: usize, x: isize, y: isize| {
                let x = x.clamp(0, w as isize - 1) as usize;
                let y = y.clamp(0, h as isize - 1) as usize;
                light.c[k][y * w + x]
            };
            for k in 0..3 {
                let mut rows = vec![0.0f32; hw * hh];
                for ty in 0..hh as isize {
                    for tx in 0..hw as isize {
                        let (ax, ay) = (2 * tx - ox, 2 * ty - oy);
                        let mut m = 0.0f32;
                        for d in -12..=13isize {
                            let v = at(k, ax + d, ay).max(at(k, ax + d, ay + 1));
                            m = m.max(v * wt(d as f32 - 0.5));
                        }
                        rows[ty as usize * hw + tx as usize] = m;
                    }
                }
                for ty in 0..hh as isize {
                    for tx in 0..hw {
                        let mut m = 0.0f32;
                        for d in -6..=6isize {
                            let yy = (ty + d).clamp(0, hh as isize - 1) as usize;
                            m = m.max(rows[yy * hw + tx] * wt(2.0 * d as f32));
                        }
                        let got = glow.halo.c[k][ty as usize * hw + tx];
                        assert_eq!(got, m, "cam {cam:?} channel {k} texel ({tx}, {ty})");
                    }
                }
            }
        }
    }

    /// Seen from a camera moved by whole pixels (either parity), every result
    /// is the same at the same world pixel, away from the borders.
    #[test]
    fn glow_moves_with_its_light() {
        let (big_w, big_h) = (160, 120);
        let world = lights(big_w, big_h, 9);
        let (w, h) = (117, 83);
        let cut = |x0: usize, y0: usize| {
            let mut p = Planes::default();
            p.resize(w, h);
            for k in 0..3 {
                for y in 0..h {
                    let src = &world.c[k][(y0 + y) * big_w + x0..][..w];
                    p.c[k][y * w..(y + 1) * w].copy_from_slice(src);
                }
            }
            p
        };
        let base = (20usize, 18usize);
        let mut a = Glow::default();
        a.build(&cut(base.0, base.1), (base.0 as i32, base.1 as i32), 0.8);
        for d in [(1usize, 0usize), (0, 1), (3, 2), (5, 5)] {
            let (x0, y0) = (base.0 + d.0, base.1 + d.1);
            let mut b = Glow::default();
            b.build(&cut(x0, y0), (x0 as i32, y0 as i32), 0.8);
            let reach = 26;
            let mut lit = 0;
            for y in reach + d.1..h - reach {
                for x in reach + d.0..w - reach {
                    let ia = y * w + x;
                    let ib = (y - d.1) * w + x - d.0;
                    assert_eq!(a.lit[ia], b.lit[ib], "{d:?} lit at ({x}, {y})");
                    for k in 0..3 {
                        assert_eq!(a.tint.c[k][ia], b.tint.c[k][ib], "{d:?} tint at ({x}, {y})");
                        assert_eq!(a.air.c[k][ia], b.air.c[k][ib], "{d:?} air at ({x}, {y})");
                    }
                    lit += usize::from(a.lit[ia] > 0.02);
                }
            }
            assert!(lit > 500, "{d:?}: only {lit} lit pixels compared");
        }
    }

    /// The per-pixel results follow the formulas evaluated in `f64`.
    #[test]
    fn glow_results_match_the_plain_formulas() {
        let (w, h) = (45, 3);
        let mut field = Planes::default();
        field.resize(w, h);
        let dens: Vec<f32> = (0..w * h).map(|i| noise(i, 77)).collect();
        for i in 0..w * h {
            for k in 0..3 {
                let f = noise(i, k as u32 * 3 + 1);
                field.c[k][i] = if i % 7 == 0 { 0.0 } else { f * f * 0.5 };
            }
        }
        for i in (0..w * h).step_by(11) {
            for k in 0..3 {
                field.c[k][i] = 0.0;
            }
        }
        for level in [Level::baseline(), Level::new()] {
            for strength in [0.3f32, 1.0] {
                let mut lit = vec![0.0; w * h];
                let mut tint = Planes::default();
                let mut air = Planes::default();
                tint.resize(w, h);
                air.resize(w, h);
                for y in 0..h {
                    let span = y * w..(y + 1) * w;
                    let row = Row {
                        field: [0, 1, 2].map(|k| &field.c[k][span.clone()]),
                        dens: &dens[span.clone()],
                        strength,
                    };
                    let [t0, t1, t2] = &mut tint.c;
                    let [a0, a1, a2] = &mut air.c;
                    dispatch!(level, simd => shade_row(
                        simd,
                        &row,
                        &mut lit[span.clone()],
                        [t0, t1, t2].map(|c| &mut c[span.clone()]),
                        [a0, a1, a2].map(|c| &mut c[span.clone()]),
                    ));
                }
                for i in 0..w * h {
                    let g = [0, 1, 2].map(|k| field.c[k][i] as f64 * strength as f64);
                    let gm = g[0].max(g[1]).max(g[2]);
                    let ia = 1.0 - (-gm * 5.0).exp();
                    let want_lit = ia * (1.0 - 0.45 * dens[i] as f64);
                    assert!((lit[i] as f64 - want_lit).abs() < 1e-5, "lit at {i}");
                    if gm <= 0.0 {
                        continue;
                    }
                    let warm = [1.0, 0.96, 0.86];
                    for k in 0..3 {
                        let ch = g[k] / gm;
                        let far = ch.powf(2.2);
                        let near = ch + (warm[k] - ch) * 0.55;
                        let tf = far * [1.0, 0.90, 0.95][k];
                        let want = tf + (near - tf) * want_lit * want_lit;
                        let got = tint.c[k][i] as f64;
                        assert!(
                            (got - want).abs() < 2e-4,
                            "tint {k} at {i}: {got} vs {want}"
                        );
                        let near = ch + (warm[k] - ch) * 0.5;
                        let af = far * [1.0, 0.92, 0.95][k];
                        let want = if gm > 1e-4 {
                            (af + (near - af) * ia * ia) * ia
                        } else {
                            0.0
                        };
                        let got = air.c[k][i] as f64;
                        assert!((got - want).abs() < 2e-4, "air {k} at {i}: {got} vs {want}");
                    }
                }
            }
        }
    }

    fn pow_of<S: Simd>(simd: S, x: f32) -> f32 {
        pow_2_2(simd, S::f32s::splat(simd, x))[0]
    }

    #[test]
    fn pow_2_2_is_close_over_the_unit_interval() {
        for level in [Level::baseline(), Level::new()] {
            for x in (0..=4096).map(|i| i as f32 / 4096.0) {
                let g = dispatch!(level, simd => pow_of(simd, x));
                let want = (x as f64).powf(2.2);
                assert!(
                    (g as f64 - want).abs() <= 1e-4 * want + 1e-9,
                    "{x}: {g} vs {want}"
                );
            }
        }
    }
}
