//! How the lights of the city light everything round them.
//!
//! The light map holds every light-emitting pixel in its own colour. Two
//! fields are spread from it:
//!
//! - the tail, a wide Gaussian blur: like bloom it grows with how much light
//!   there is, so it carries the haze over a lit business district;
//! - the halo, the strongest light within reach weighted by its distance with
//!   a falloff set by the light's own size: it does not grow with the number of
//!   lights, so a lone cottage window lights its wall as much as a window
//!   downtown. A maximum over Gaussian weights is separable: along the rows,
//!   then down the columns, gives the round falloff. The winning light carries
//!   its size (sigma) from the row pass into the column pass.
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

use std::f32::consts::SQRT_2;

use fearless_simd::{Level, dispatch, prelude::*};

use super::composite::Planes;
use super::filters::BoxBlur;
use super::parallel::ThreadPool;

/// Box widths of the tail in texels (σ ≈ 3.6 texels, 7.1 art px).
const TAIL_BOXES: [usize; 3] = [9, 7, 5];
/// Reach of the halo along a row, in art px each way from a texel's centre.
const HALO_ACROSS: usize = 12;
/// Reach of the halo down a column, in texels each way.
const HALO_DOWN: usize = 6;
/// A window's halo against the tail.
const HALO: f32 = 0.36;

/// The discrete halo sizes (sigma in art px), indexed by a `u8` per light
/// pixel: `0` a flyer's light or no light (`1.0`), `1` a pinpoint (`1.5`),
/// `2` a ghost (`2.5`), `3..=10` a window or lit panel with `n = 2..=9` lit
/// emissive pixels in its 3×3 (`2.9 + 0.6 √((n - 2) / 7)`).
pub const SIGMA_GHOST: u8 = 2;

/// The sigma index of a lit scene pixel with `n` lit emissive pixels in its
/// 3×3 neighbourhood: a pinpoint gets a rim, a window lights its wall, a sign
/// a patch.
#[inline]
pub fn sigma_index(n: u32) -> u8 {
    if n <= 1 { 1 } else { n as u8 + 1 }
}

/// The sigma of one discrete size index.
pub fn sigma_value(i: u8) -> f32 {
    match i {
        0 => 1.0,
        1 => 1.5,
        2 => 2.5,
        _ => 2.9 + 0.6 * ((i - 3) as f32 / 7.0).sqrt(),
    }
}

/// Reusable buffers and the per-pixel results of [`Glow::build`].
pub struct Glow {
    level: Level,
    /// One blur scratch per colour channel, so the tail's three channels
    /// blur in parallel without sharing a buffer.
    blurs: [BoxBlur; 3],
    /// Gaussian weights of every discrete sigma, along a row (art offsets
    /// `k = -12..=13`, `x = k - 0.5` from the texel's centre) and down a
    /// column of texels (`y = 2k`), so the hot loops never call `exp`.
    across_w: [[f32; 2 * HALO_ACROSS + 2]; 11],
    down_w: [[f32; 2 * HALO_DOWN + 1]; 11],
    /// One texel-row sum scratch per pool worker for the tail downsample: the
    /// sum of a texel's two art rows, padded by repeating the edge columns.
    sums: Vec<Vec<f32>>,
    /// The halo after the row pass: the winning light's strength, colour and
    /// sigma per texel, and its `(k, j)` read order key so a tie keeps the
    /// first read, exactly as the prototype's strict `>` does.
    hmax: Vec<f32>,
    hrgb: Planes,
    hsig: Vec<u8>,
    hkey: Vec<u8>,
    /// The column pass's running winner and its `k` key.
    vmax: Vec<f32>,
    vkey: Vec<u8>,
    halo: Planes,
    tail: Planes,
    /// The merged field and how packed the lights are, per texel.
    field: Planes,
    dens: Vec<f32>,
    /// The merged field at art resolution.
    up: Planes,
    /// One row scratch per pool worker for the fused upsample + shade pass.
    workers: Vec<GlowRowScratch>,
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
        Self::with_level(Level::new())
    }
}

/// One worker's scratch for the fused upsample + shade pass: one texel row
/// blended toward its neighbour row, padded by one texel on each side so the
/// horizontal leans read a neighbour without clamping.
#[derive(Default)]
struct GlowRowScratch {
    blend: Vec<f32>,
    left: Vec<f32>,
    right: Vec<f32>,
}

/// One worker's row-band outputs of the fused upsample + shade pass.
struct GlowRowOut<'a> {
    up: [&'a mut [f32]; 3],
    lit: &'a mut [f32],
    tint: [&'a mut [f32]; 3],
    air: [&'a mut [f32]; 3],
}

/// One row of [`shade_row`]: the merged field at art resolution.
struct Row<'a> {
    field: [&'a [f32]; 3],
    strength: f32,
}

impl Glow {
    /// Use the vector instructions `level` allows (`Level::baseline()` for scalar code).
    pub fn with_level(level: Level) -> Self {
        let across_w = std::array::from_fn(|s| {
            let sig = sigma_value(s as u8);
            std::array::from_fn(|i| {
                let x = i as f32 - HALO_ACROSS as f32 - 0.5;
                (-x * x / (2.0 * sig * sig)).exp()
            })
        });
        let down_w = std::array::from_fn(|s| {
            let sig = sigma_value(s as u8);
            std::array::from_fn(|i| {
                let y = 2.0 * (i as f32 - HALO_DOWN as f32);
                (-y * y / (2.0 * sig * sig)).exp()
            })
        });
        Self {
            level,
            blurs: std::array::from_fn(|_| BoxBlur::with_level(level)),
            across_w,
            down_w,
            sums: Vec::new(),
            hmax: Vec::new(),
            hrgb: Planes::default(),
            hsig: Vec::new(),
            hkey: Vec::new(),
            vmax: Vec::new(),
            vkey: Vec::new(),
            halo: Planes::default(),
            tail: Planes::default(),
            field: Planes::default(),
            dens: Vec::new(),
            up: Planes::default(),
            workers: Vec::new(),
            on: false,
            lit: Vec::new(),
            tint: Planes::default(),
            air: Planes::default(),
        }
    }

    /// Spread the light map `light`, whose bottom-left pixel is world pixel
    /// `cam`, and derive the per-pixel results; `sigma` holds each light
    /// pixel's discrete halo size index and `strength` (`0` = no glow) scales
    /// every light. The tail blur, the merge and the upsample + shade pass
    /// spread over `pool`'s channels and row bands.
    pub fn build(
        &mut self,
        light: &Planes,
        sigma: &[u8],
        cam: (i32, i32),
        strength: f32,
        pool: &ThreadPool,
    ) {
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
        // texel tx starts at padded column 2 tx; the tail reads one texel each way
        let sum_left = ox;
        // Each texel row is independent; spread the downsample over row bands,
        // each worker padding its own sum scratch.
        let (bands, chunk) = pool.row_bands(hh);
        let mut sums = std::mem::take(&mut self.sums);
        sums.resize_with(bands, Vec::new);
        let light_c = [&light.c[0][..], &light.c[1][..], &light.c[2][..]];
        let mut work: Vec<_> = sums.iter_mut().zip(self.tail.bands_mut(chunk)).collect();
        pool.par_rows(&mut work, hh, |_, (sum, out), ty0, ty1| {
            sum.resize(2 * hw, 0.0);
            for ty in ty0..ty1 {
                let y0 = row(2 * ty as isize - oy as isize);
                let y1 = row(2 * ty as isize - oy as isize + 1);
                let mean_row = (ty - ty0) * hw;
                for k in 0..3 {
                    let src = light_c[k];
                    let (r0, r1) = (&src[y0 * w..(y0 + 1) * w], &src[y1 * w..(y1 + 1) * w]);
                    // the tail spreads the mean of each texel's four art pixels
                    for ((o, a), b) in sum[sum_left..sum_left + w].iter_mut().zip(r0).zip(r1) {
                        *o = a + b;
                    }
                    pad_edges(sum, sum_left, w);
                    let mean = &mut out[k][mean_row..mean_row + hw];
                    for (m, p) in mean.iter_mut().zip(sum.as_chunks::<2>().0) {
                        *m = (p[0] + p[1]) * 0.25;
                    }
                }
            }
        });
        self.sums = sums;
        let mut blurs = std::mem::take(&mut self.blurs);
        let tail = &mut self.tail;
        let mut work: Vec<_> = blurs.iter_mut().zip(tail.c.each_mut()).collect();
        pool.par_channels(&mut work, |_, (blur, ch)| {
            blur.blur(ch, hw, hh, &TAIL_BOXES);
        });
        self.blurs = blurs;

        // Halo pass 1: every lit art pixel stamps its own weighted colour into
        // the texels whose row window reaches it (most pixels are dark, so the
        // work follows the lights, not the frame). The strongest read wins and
        // carries its sigma on; a tie keeps the first read in the prototype's
        // (k, j) order. A clamped edge column is read at several k; only its
        // strongest read can win, so stamping that one alone is exact.
        let nt = hw * hh;
        self.hmax.resize(nt, 0.0);
        self.hkey.resize(nt, 0);
        self.hsig.resize(nt, 0);
        self.hrgb.resize(hw, hh);
        self.hmax.fill(0.0);
        self.hkey.fill(u8::MAX);
        let across_w = &self.across_w;
        let light_c = [&light.c[0][..], &light.c[1][..], &light.c[2][..]];
        let (_, chunk) = pool.row_bands(hh);
        let mut work: Vec<_> = self
            .hmax
            .chunks_mut(chunk * hw)
            .zip(self.hkey.chunks_mut(chunk * hw))
            .zip(self.hsig.chunks_mut(chunk * hw))
            .zip(self.hrgb.bands_mut(chunk))
            .map(|(((hmax, hkey), hsig), hrgb)| (hmax, hkey, hsig, hrgb))
            .collect();
        pool.par_rows(&mut work, hh, |_, (hmax, hkey, hsig, hrgb), ty0, ty1| {
            for ty in ty0..ty1 {
                let y0 = row(2 * ty as isize - oy as isize);
                let y1 = row(2 * ty as isize - oy as isize + 1);
                let trow = (ty - ty0) * hw;
                for (j, yy) in [y0, y1].into_iter().enumerate() {
                    let base = yy * w;
                    let [r0, r1, r2] = [
                        &light_c[0][base..base + w],
                        &light_c[1][base..base + w],
                        &light_c[2][base..base + w],
                    ];
                    let sig = &sigma[base..base + w];
                    for ax in 0..w {
                        let mc = r0[ax].max(r1[ax]).max(r2[ax]);
                        if mc <= 0.0 {
                            continue;
                        }
                        let sg = sig[ax];
                        let weights = &across_w[sg as usize];
                        let (tx0, tx1) = if w == 1 {
                            (0, hw - 1)
                        } else if ax == 0 {
                            (0, ((HALO_ACROSS + ox) / 2).min(hw - 1))
                        } else if ax == w - 1 {
                            (
                                ((w as i32 - HALO_ACROSS as i32 - 1 + ox as i32) / 2).max(0)
                                    as usize,
                                hw - 1,
                            )
                        } else {
                            let lo = (ax as i32 - HALO_ACROSS as i32 + ox as i32) / 2;
                            let hi = (ax + HALO_ACROSS + ox) / 2;
                            (lo.max(0) as usize, hi.min(hw - 1))
                        };
                        for tx in tx0..=tx1 {
                            let a = 2 * tx as i32 - ox as i32;
                            let d = ax as i32 - a;
                            let (k_lo, k_hi) = if w == 1 {
                                (-(HALO_ACROSS as i32), HALO_ACROSS as i32 + 1)
                            } else if ax == 0 {
                                (-(HALO_ACROSS as i32), d.min(HALO_ACROSS as i32 + 1))
                            } else if ax == w - 1 {
                                (d.max(-(HALO_ACROSS as i32)), HALO_ACROSS as i32 + 1)
                            } else {
                                (d, d)
                            };
                            // the read of this pixel with the largest weight,
                            // smallest k on the equal-weight tie at k = 0 and 1
                            let k = if k_lo <= 0 && 0 <= k_hi {
                                0
                            } else if k_lo <= 1 && 1 <= k_hi {
                                1
                            } else if k_hi < 0 {
                                k_hi
                            } else {
                                k_lo
                            };
                            let wt = weights[(k + HALO_ACROSS as i32) as usize];
                            let cm = mc * wt;
                            let key = ((k + HALO_ACROSS as i32) * 2 + j as i32) as u8;
                            let ti = trow + tx;
                            if cm > hmax[ti] || (cm == hmax[ti] && key < hkey[ti]) {
                                hmax[ti] = cm;
                                hkey[ti] = key;
                                hsig[ti] = sg;
                                hrgb[0][ti] = r0[ax] * wt;
                                hrgb[1][ti] = r1[ax] * wt;
                                hrgb[2][ti] = r2[ax] * wt;
                            }
                        }
                    }
                }
            }
        });

        // Halo pass 2: each texel row gathers the row-pass winners within
        // reach down its columns, weighted by the sigma they carry; the
        // strongest read wins, ties keep the first k. An edge row clamped
        // into several reads only ever wins at its true offset (the weight
        // falls strictly with |k|), so one read per row is exact.
        self.vmax.resize(nt, 0.0);
        self.vkey.resize(nt, 0);
        self.vmax.fill(0.0);
        self.vkey.fill(u8::MAX);
        for ch in &mut self.halo.c {
            ch.fill(0.0);
        }
        let hmax = &self.hmax[..];
        let hsig = &self.hsig[..];
        let hrgb = [
            &self.hrgb.c[0][..],
            &self.hrgb.c[1][..],
            &self.hrgb.c[2][..],
        ];
        let down_w = &self.down_w;
        let (_, chunk) = pool.row_bands(hh);
        let mut work: Vec<_> = self
            .vmax
            .chunks_mut(chunk * hw)
            .zip(self.vkey.chunks_mut(chunk * hw))
            .zip(self.halo.bands_mut(chunk))
            .map(|((vmax, vkey), halo)| (vmax, vkey, halo))
            .collect();
        pool.par_rows(&mut work, hh, |_, (vmax, vkey, halo), ty0, ty1| {
            for ty in ty0..ty1 {
                let t0 = ty.saturating_sub(HALO_DOWN);
                let t1 = (ty + HALO_DOWN).min(hh - 1);
                let drow = (ty - ty0) * hw;
                for t in t0..=t1 {
                    let k = t as i32 - ty as i32;
                    let key = (k + HALO_DOWN as i32) as u8;
                    let wi = (k + HALO_DOWN as i32) as usize;
                    let si = t * hw;
                    for tx in 0..hw {
                        let mc = hmax[si + tx];
                        if mc <= 0.0 {
                            continue;
                        }
                        let wt = down_w[hsig[si + tx] as usize][wi];
                        let cm = mc * wt;
                        let d = drow + tx;
                        if cm > vmax[d] || (cm == vmax[d] && key < vkey[d]) {
                            vmax[d] = cm;
                            vkey[d] = key;
                            halo[0][d] = hrgb[0][si + tx] * wt;
                            halo[1][d] = hrgb[1][si + tx] * wt;
                            halo[2][d] = hrgb[2][si + tx] * wt;
                        }
                    }
                }
            }
        });

        self.field.resize(hw, hh);
        self.dens.resize(hw * hh, 0.0);
        {
            let level = self.level;
            let tail = [0, 1, 2].map(|k| &self.tail.c[k][..]);
            let halo = [0, 1, 2].map(|k| &self.halo.c[k][..]);
            let (_, chunk) = pool.row_bands(hh);
            let mut work: Vec<_> = self
                .field
                .bands_mut(chunk)
                .into_iter()
                .zip(self.dens.chunks_mut(chunk * hw))
                .collect();
            pool.par_rows(&mut work, hh, |_, (f, d), y0, y1| {
                let span = y0 * hw..y1 * hw;
                let t = rgb!(k => &tail[k][span.clone()]);
                let hl = rgb!(k => &halo[k][span.clone()]);
                let [f0, f1, f2] = f;
                let fm = [&mut f0[..], &mut f1[..], &mut f2[..]];
                dispatch!(level, simd => merge(simd, t, hl, fm, d));
            });
        }

        // Up to art resolution (3 : 1 toward the neighbour on the pixel's
        // side), then shade each row: a row's shade reads only its own
        // upsampled row, so both passes fuse into one over the row bands.
        self.up.resize(w, h);
        self.lit.resize(w * h, 0.0);
        self.tint.resize(w, h);
        self.air.resize(w, h);
        let level = self.level;
        let field = [0, 1, 2].map(|k| &self.field.c[k][..]);
        let (bands, chunk) = pool.row_bands(h);
        let mut workers = std::mem::take(&mut self.workers);
        workers.resize_with(bands, GlowRowScratch::default);
        let stride = chunk * w;
        let mut work: Vec<_> = workers
            .iter_mut()
            .zip(self.up.bands_mut(chunk))
            .zip(self.tint.bands_mut(chunk))
            .zip(self.air.bands_mut(chunk))
            .zip(self.lit.chunks_mut(stride))
            .map(|((((s, up), tint), air), lit)| (s, GlowRowOut { up, lit, tint, air }))
            .collect();
        pool.par_rows(&mut work, h, |_, (s, out), y0, y1| {
            s.blend.resize(hw + 2, 0.0);
            s.left.resize(hw, 0.0);
            s.right.resize(hw, 0.0);
            for y in y0..y1 {
                let ty = (y + oy) / 2;
                let tn = if (y + oy) % 2 == 1 {
                    (ty + 1).min(hh - 1)
                } else {
                    ty.saturating_sub(1)
                };
                let span = (y - y0) * w..(y - y0 + 1) * w;
                for (k, src) in field.iter().enumerate() {
                    let (a, b) = (&src[ty * hw..(ty + 1) * hw], &src[tn * hw..(tn + 1) * hw]);
                    dispatch!(level, simd => up_plane(
                        simd, a, b, &mut s.blend, &mut s.left, &mut s.right,
                        &mut out.up[k][span.clone()], ox,
                    ));
                }
                let row = Row {
                    field: [0, 1, 2].map(|k| &out.up[k][span.clone()]),
                    strength,
                };
                let [t0, t1, t2] = &mut out.tint;
                let tint = [
                    &mut t0[span.clone()],
                    &mut t1[span.clone()],
                    &mut t2[span.clone()],
                ];
                let [a0, a1, a2] = &mut out.air;
                let air = [
                    &mut a0[span.clone()],
                    &mut a1[span.clone()],
                    &mut a2[span.clone()],
                ];
                dispatch!(level, simd => shade_row(
                    simd, &row, &mut out.lit[span.clone()], tint, air,
                ));
            }
        });
        self.workers = workers;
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
    field: [&mut [f32]; 3],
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

/// Upsample one plane's texel row to an art row: blend toward the neighbour
/// texel row (`0.75 a + 0.25 b`), then toward the neighbour column on each
/// pixel's side, and interleave the two leans into the art row. The blend and
/// lean passes overlap their last vector so every texel goes through the same
/// instructions; the interleave only moves values, so its tail is exact.
#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn up_plane<S: Simd>(
    simd: S,
    a: &[f32],
    b: &[f32],
    blend: &mut [f32],
    left: &mut [f32],
    right: &mut [f32],
    out: &mut [f32],
    ox: usize,
) {
    let n = S::f32s::LEN;
    let hw = left.len();
    assert!(hw >= n, "at least one vector of texels");
    let v = |c: f32| S::f32s::splat(simd, c);
    let (c3, c1) = (v(0.75), v(0.25));
    // vertical blend into blend[1..=hw], edges repeated into the padding
    let mut x = 0;
    loop {
        let i = x.min(hw - n);
        let va = S::f32s::from_slice(simd, &a[i..i + n]);
        let vb = S::f32s::from_slice(simd, &b[i..i + n]);
        (va * c3 + vb * c1).store_slice(&mut blend[i + 1..i + 1 + n]);
        if i + n >= hw {
            break;
        }
        x += n;
    }
    blend[0] = blend[1];
    blend[hw + 1] = blend[hw];
    // each texel's even world column leans left, its odd one right
    x = 0;
    loop {
        let i = x.min(hw - n);
        let own = S::f32s::from_slice(simd, &blend[i + 1..i + 1 + n]);
        let prev = S::f32s::from_slice(simd, &blend[i..i + n]);
        let next = S::f32s::from_slice(simd, &blend[i + 2..i + 2 + n]);
        (own * c3 + prev * c1).store_slice(&mut left[i..i + n]);
        (own * c3 + next * c1).store_slice(&mut right[i..i + n]);
        if i + n >= hw {
            break;
        }
        x += n;
    }
    // interleave the leans into the art row; ox == 1 shifts the row by one
    let w = out.len();
    if ox == 1 {
        out[0] = right[0];
    }
    let (mut tx, mut o) = (ox, ox);
    while o + 2 * n <= w && tx + n <= hw {
        let l = S::f32s::from_slice(simd, &left[tx..tx + n]);
        let r = S::f32s::from_slice(simd, &right[tx..tx + n]);
        let (lo, hi) = l.interleave(r);
        lo.store_slice(&mut out[o..o + n]);
        hi.store_slice(&mut out[o + n..o + 2 * n]);
        tx += n;
        o += 2 * n;
    }
    while tx < hw {
        if o < w {
            out[o] = left[tx];
            o += 1;
        }
        if o < w {
            out[o] = right[tx];
            o += 1;
        }
        tx += 1;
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
        let g = rgb!(k => ld(row.field[k]) * v(row.strength));
        let gm = g[0].max(g[1]).max(g[2]);
        // `merge` already eases the halo where lights pack, so the field carries
        // the contrast; a second damping here starved dense tower faces of spill.
        let i_air = one - exp_neg(simd, gm.min(v(2.5)) * v(5.0));
        let inv = one / gm.max(v(1e-30));
        let ch = rgb!(k => g[k] * inv);
        let far = rgb!(k => pow_2_2(simd, ch[k]));
        let i2 = i_air * i_air;
        let some = gm.simd_gt(v(1e-4));
        i_air.store_slice(&mut lit_out[i..i + n]);
        for k in 0..3 {
            let tf = far[k] * v(TINT_FAR[k]);
            let near = ch[k] + (v(WARM[k]) - ch[k]) * v(0.55);
            (tf + (near - tf) * i2).store_slice(&mut tint_out[k][i..i + n]);
            let af = far[k] * v(AIR_FAR[k]);
            let near = ch[k] + (v(WARM[k]) - ch[k]) * v(0.5);
            let air = (af + (near - af) * i2) * i_air;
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

/// `x^2.2` for `0 <= x <= 1`, relative error under `2e-5`. Writes
/// `x = 2^e m` with the mantissa `m` folded into `[√0.5, √2)`, so
/// `x^2.2 = 2^(2.2 e) · m^2.2`. The exponent `2.2 e` splits into a whole part
/// `q` (put in the exponent) and a fraction `f`; `m^2.2 = m² · m^0.2`. Both
/// `m^0.2` and `2^f` are degree-4 minimax polynomials, far cheaper than the
/// log/exp series they replace.
#[inline(always)]
fn pow_2_2<S: Simd>(simd: S, x: S::f32s) -> S::f32s {
    let v = |c: f32| S::f32s::splat(simd, c);
    let bits: S::i32s = x.max(v(1e-30)).bitcast();
    let e_i = (bits >> 23) - 127;
    let m: S::f32s = ((bits & 0x007f_ffff) | 0x3f80_0000).bitcast();
    // fold m into [√0.5, √2): halve it and bump e when it sits in [√2, 2)
    let big = m.simd_ge(v(SQRT_2));
    let m = big.select(m * v(0.5), m);
    let e = (e_i - big.to_vector()).to_float::<S::f32s>();
    let y = (e * v(2.2)).max(v(-126.0));
    let q = y.floor();
    let f = y - q;
    // m^0.2 on [√0.5, √2), minimax in t = m - 1
    let t = m - v(1.0);
    let mut p = v(-0.029323967);
    for c in [0.0510658, -0.080520734, 0.19992374, 1.0000058] {
        p = p * t + v(c);
    }
    // 2^f on [0, 1), minimax
    let mut g = v(0.013670309);
    for c in [0.051744998, 0.24160436, 0.6929729, 1.0000035] {
        g = g * f + v(c);
    }
    let mant = (m * m) * p;
    let scale: S::f32s = ((q + v(127.0)).to_int::<S::i32s>() << 23).bitcast();
    scale * (g * mant)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(i: usize, salt: u32) -> f32 {
        let v = (i as u32 ^ salt).wrapping_mul(2_654_435_761) >> 8;
        (v % 1000) as f32 / 1000.0
    }

    /// A sparse light map: a few lit pixels in their own colours, each with
    /// its own discrete halo size.
    fn lights(w: usize, h: usize, salt: u32) -> (Planes, Vec<u8>) {
        let mut p = Planes::default();
        p.resize(w, h);
        let mut sigma = vec![0u8; w * h];
        for (i, s) in sigma.iter_mut().enumerate() {
            if noise(i, salt) > 0.95 {
                for k in 0..3 {
                    p.c[k][i] = noise(i, salt + 1 + k as u32);
                }
                *s = (noise(i, salt + 9) * 11.0) as u8;
            }
        }
        (p, sigma)
    }

    /// The prototype's two-pass halo, evaluated plainly: pass 1 keeps the
    /// strongest weighted read along each texel row (the first read wins a
    /// tie) and its sigma; pass 2 spreads that winner down the texel columns
    /// with the sigma it carries.
    fn plain_halo(light: &Planes, sigma: &[u8], cam: (i32, i32)) -> Planes {
        let (w, h) = (light.w as isize, light.h as isize);
        let (ox, oy) = (cam.0.rem_euclid(2) as isize, cam.1.rem_euclid(2) as isize);
        let (hw, hh) = ((w + ox + 1) / 2, (h + oy + 1) / 2);
        let at = |x: isize, y: isize| {
            let x = x.clamp(0, w - 1) as usize;
            let y = y.clamp(0, h - 1) as usize;
            let i = y * w as usize + x;
            (light.get(i), sigma_value(sigma[i]))
        };
        let mut rows = vec![([0.0f32; 3], 1.0f32); (hw * hh) as usize];
        for ty in 0..hh {
            for tx in 0..hw {
                let (ax, ay) = (2 * tx - ox, 2 * ty - oy);
                let (mut mm, mut m, mut sg) = (0.0f32, [0.0f32; 3], 1.0f32);
                for k in -(HALO_ACROSS as isize)..=HALO_ACROSS as isize + 1 {
                    for j in 0..2isize {
                        let (rgb, sig) = at(ax + k, ay + j);
                        let x = k as f32 - 0.5;
                        let wt = (-x * x / (2.0 * sig * sig)).exp();
                        let cc = [rgb[0] * wt, rgb[1] * wt, rgb[2] * wt];
                        let cm = cc[0].max(cc[1]).max(cc[2]);
                        if cm > mm {
                            (mm, m, sg) = (cm, cc, sig);
                        }
                    }
                }
                rows[(ty * hw + tx) as usize] = (m, sg);
            }
        }
        let mut halo = Planes::default();
        halo.resize(hw as usize, hh as usize);
        for ty in 0..hh {
            for tx in 0..hw {
                let (mut mm, mut m) = (0.0f32, [0.0f32; 3]);
                for k in -(HALO_DOWN as isize)..=HALO_DOWN as isize {
                    let yy = (ty + k).clamp(0, hh - 1) as usize;
                    let (rgb, sig) = rows[yy * hw as usize + tx as usize];
                    let y = 2.0 * k as f32;
                    let wt = (-y * y / (2.0 * sig * sig)).exp();
                    let cc = [rgb[0] * wt, rgb[1] * wt, rgb[2] * wt];
                    let cm = cc[0].max(cc[1]).max(cc[2]);
                    if cm > mm {
                        (mm, m) = (cm, cc);
                    }
                }
                halo.set((ty * hw + tx) as usize, m);
            }
        }
        halo
    }

    /// The halo follows its two-pass definition, including the prototype's
    /// first-read-wins ties: equal strengths at `x = ±0.5`, at both art rows
    /// of a texel, and at `y = ±2` keep the earlier read's full colour.
    #[test]
    fn halo_follows_its_two_pass_definition() {
        let (w, h) = (53, 41);
        let (light, sigma) = lights(w, h, 3);
        let mut tied = Planes::default();
        tied.resize(w, h);
        let mut tsig = vec![0u8; w * h];
        let mut put = |x: usize, y: usize, c: [f32; 3], s: u8| {
            tied.set(y * w + x, c);
            tsig[y * w + x] = s;
        };
        let (red, blue) = ([0.8, 0.2, 0.1], [0.1, 0.2, 0.8]);
        // equal strengths straddling a texel centre tie at x = ±0.5
        put(10, 10, red, 4);
        put(11, 10, blue, 4);
        // the same column in both art rows of a texel ties at equal k
        put(20, 12, red, 1);
        put(20, 13, blue, 1);
        // symmetric texel rows tie at y = ±2
        put(30, 16, red, 7);
        put(31, 16, red, 7);
        put(30, 20, blue, 7);
        put(31, 20, blue, 7);
        for (light, sigma) in [(&light, &sigma), (&tied, &tsig)] {
            for cam in [(0, 0), (1, 0), (-3, 7), (2, 3)] {
                let mut glow = Glow::default();
                glow.build(light, sigma, cam, 1.0, &ThreadPool::new(1));
                let want = plain_halo(light, sigma, cam);
                for k in 0..3 {
                    assert_eq!(glow.halo.c[k], want.c[k], "cam {cam:?} channel {k}");
                }
            }
        }
        // the ties above really fire at cam (0, 0): the earlier read's colour
        // must survive, not the later one's
        let mut glow = Glow::default();
        glow.build(&tied, &tsig, (0, 0), 1.0, &ThreadPool::new(1));
        let sig4 = sigma_value(4);
        let w05 = (-0.25f32 / (2.0 * sig4 * sig4)).exp();
        assert_eq!(glow.halo.get(5 * glow.halo.w + 5), scale3(red, w05));
        let sig1 = sigma_value(1);
        let w05 = (-0.25f32 / (2.0 * sig1 * sig1)).exp();
        assert_eq!(glow.halo.get(6 * glow.halo.w + 10), scale3(red, w05));
        let sig7 = sigma_value(7);
        let w05 = (-0.25f32 / (2.0 * sig7 * sig7)).exp();
        let w2 = (-4.0f32 / (2.0 * sig7 * sig7)).exp();
        assert_eq!(glow.halo.get(9 * glow.halo.w + 15), scale3(red, w05 * w2));
    }

    fn scale3(c: [f32; 3], k: f32) -> [f32; 3] {
        [c[0] * k, c[1] * k, c[2] * k]
    }

    /// Seen from a camera moved by whole pixels (either parity), every result
    /// is the same at the same world pixel, away from the borders.
    #[test]
    fn glow_moves_with_its_light() {
        let (big_w, big_h) = (160, 120);
        let (world, wsig) = lights(big_w, big_h, 9);
        let (w, h) = (117, 83);
        let cut = |x0: usize, y0: usize| {
            let mut p = Planes::default();
            p.resize(w, h);
            let mut s = vec![0u8; w * h];
            for k in 0..3 {
                for y in 0..h {
                    let src = &world.c[k][(y0 + y) * big_w + x0..][..w];
                    p.c[k][y * w..(y + 1) * w].copy_from_slice(src);
                }
            }
            for y in 0..h {
                s[y * w..(y + 1) * w].copy_from_slice(&wsig[(y0 + y) * big_w + x0..][..w]);
            }
            (p, s)
        };
        let base = (20usize, 18usize);
        let (light_a, sig_a) = cut(base.0, base.1);
        let mut a = Glow::default();
        a.build(
            &light_a,
            &sig_a,
            (base.0 as i32, base.1 as i32),
            0.8,
            &ThreadPool::new(1),
        );
        for d in [(1usize, 0usize), (0, 1), (3, 2), (5, 5)] {
            let (x0, y0) = (base.0 + d.0, base.1 + d.1);
            let (light_b, sig_b) = cut(x0, y0);
            let mut b = Glow::default();
            b.build(
                &light_b,
                &sig_b,
                (x0 as i32, y0 as i32),
                0.8,
                &ThreadPool::new(1),
            );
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
                for (i, &got_lit) in lit.iter().enumerate() {
                    let g = [0, 1, 2].map(|k| field.c[k][i] as f64 * strength as f64);
                    let gm = g[0].max(g[1]).max(g[2]);
                    let ia = 1.0 - (-gm * 5.0).exp();
                    assert!((got_lit as f64 - ia).abs() < 1e-5, "lit at {i}");
                    if gm <= 0.0 {
                        continue;
                    }
                    let warm = [1.0, 0.96, 0.86];
                    for k in 0..3 {
                        let ch = g[k] / gm;
                        let far = ch.powf(2.2);
                        let near = ch + (warm[k] - ch) * 0.55;
                        let tf = far * [1.0, 0.90, 0.95][k];
                        let want = tf + (near - tf) * ia * ia;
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
