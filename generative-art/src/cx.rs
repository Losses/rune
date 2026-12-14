//! The render context and the pixel operations every style shares: per-pixel shading, film
//! grain, float light buffers with Gaussian blur, and the key-light layout.

use std::f64::consts::TAU;

use fearless_simd::{Level, dispatch, prelude::*};
use rayon::prelude::*;
use tiny_skia::{FilterQuality, Pixmap, PixmapMut, PixmapPaint, Transform};

use crate::color::{Encoder, dither, to_u8};
use crate::noise::Noise;
use crate::params::LightPosition;
use crate::ramp::Palette;
use crate::random::Rng;

/// Everything a style draws with.
pub(crate) struct Ctx {
    pub w: usize,
    pub h: usize,
    pub wf: f64,
    pub hf: f64,
    pub pix: Pixmap,
    pub rng: Rng,
    pub noise: Noise,
    pub pal: Palette,
    pub enc: Encoder,
}

impl Ctx {
    /// Adds monochrome film grain of strength `amt`.
    pub(crate) fn grain(&mut self, amt: f64) {
        grain(&mut self.pix, &mut self.rng, amt);
    }
}

/// Fills a pixmap pixel by pixel, rows in parallel. `f` gets the pixel and its centre in 0..1
/// and returns sRGB values from 0 to 255; the result is dithered.
pub(crate) fn shade<F>(pix: &mut Pixmap, f: F)
where
    F: Fn(usize, usize, f32, f32) -> [f32; 3] + Sync + Send,
{
    let (w, h) = (pix.width() as usize, pix.height() as usize);
    let (wf, hf) = (w as f32, h as f32);
    pix.data_mut()
        .par_chunks_mut(w * 4)
        .enumerate()
        .for_each(|(y, row)| {
            let v = (y as f32 + 0.5) / hf;
            for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let c = f(x, y, (x as f32 + 0.5) / wf, v);
                let n = dither(x, y);
                px[0] = to_u8(c[0] + n);
                px[1] = to_u8(c[1] + n);
                px[2] = to_u8(c[2] + n);
                px[3] = 255;
            }
        });
}

/// Like [`shade`], but shades at a fraction `res` of the resolution and scales the result up
/// smoothly.
pub(crate) fn shade_scaled<F>(pix: &mut Pixmap, res: f64, f: F)
where
    F: Fn(usize, usize, f32, f32) -> [f32; 3] + Sync + Send,
{
    let (wf, hf) = (f64::from(pix.width()), f64::from(pix.height()));
    let w2 = ((wf * res).round() as u32).max(1);
    let h2 = ((hf * res).round() as u32).max(1);
    let mut small = Pixmap::new(w2, h2).expect("shading buffer");
    shade(&mut small, f);
    let paint = PixmapPaint {
        quality: FilterQuality::Bicubic,
        ..PixmapPaint::default()
    };
    let t = Transform::from_scale((wf / f64::from(w2)) as f32, (hf / f64::from(h2)) as f32);
    // the upscale runs in bands of rows, each band its own view of the cover
    let (w, band) = (pix.width(), 32u32);
    pix.data_mut()
        .par_chunks_mut((w * band * 4) as usize)
        .enumerate()
        .for_each(|(i, rows)| {
            let n = rows.len() as u32 / (w * 4);
            let mut view = PixmapMut::from_bytes(rows, w, n).expect("band view");
            let shift = t.post_translate(0.0, -((i as u32 * band) as f32));
            view.draw_pixmap(0, 0, small.as_ref(), &paint, shift, None);
        });
}

/// Adds monochrome film grain of strength `amt`, one random value per pixel.
pub(crate) fn grain(pix: &mut Pixmap, rng: &mut Rng, amt: f64) {
    let (w, h) = (pix.width() as usize, pix.height() as usize);
    let start = rng.clone();
    let scale = amt * 255.0;
    let level = Level::new();
    pix.data_mut()
        .par_chunks_mut(w * 4)
        .enumerate()
        .for_each_init(
            || vec![0.0f32; w],
            |noise, (y, row)| {
                start.ahead(y * w).centred_into(level, noise, scale);
                for (px, &n) in row.as_chunks_mut::<4>().0.iter_mut().zip(noise.iter()) {
                    for c in &mut px[..3] {
                        *c = to_u8(f32::from(*c) + n);
                    }
                }
            },
        );
    rng.skip(w * h);
}

/// Writes a linear-light buffer to the cover with a soft shoulder and grain of strength
/// `grain` (three random values per pixel).
pub(crate) fn emit(pix: &mut Pixmap, rng: &mut Rng, enc: &Encoder, f: &FloatBuf, grain: f64) {
    let (w, h) = (pix.width() as usize, pix.height() as usize);
    let start = rng.clone();
    let tm = |x: f32| {
        if x < 0.8 {
            x
        } else {
            1.0 - 0.2 * (-(x - 0.8) / 0.2).exp()
        }
    };
    pix.data_mut()
        .par_chunks_mut(w * 4)
        .enumerate()
        .for_each(|(y, row)| {
            let mut r = start.ahead(3 * y * w);
            let o = (y + f.pad) * f.w + f.pad;
            for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let i = o + x;
                let nz = ((r.next() + r.next() + r.next() - 1.5) * grain) as f32;
                px[0] = to_u8(enc.encode(tm(f.r[i])) + nz);
                px[1] = to_u8(enc.encode(tm(f.g[i])) + nz);
                px[2] = to_u8(enc.encode(tm(f.b[i])) + nz);
                px[3] = 255;
            }
        });
    rng.skip(3 * w * h);
}

/// A linear-light RGB buffer with a margin of `pad` pixels on every side, so blurs near the
/// cover edge see light from beyond it.
pub(crate) struct FloatBuf {
    pub w: usize,
    pub h: usize,
    pub pad: usize,
    pub r: Vec<f32>,
    pub g: Vec<f32>,
    pub b: Vec<f32>,
}

impl FloatBuf {
    pub(crate) fn new(cover_w: usize, cover_h: usize, pad: usize) -> Self {
        let (w, h) = (cover_w + 2 * pad, cover_h + 2 * pad);
        Self {
            w,
            h,
            pad,
            r: vec![0.0; w * h],
            g: vec![0.0; w * h],
            b: vec![0.0; w * h],
        }
    }
}

/// Approximates a Gaussian blur of standard deviation `sigma` with three box blurs, inside the
/// rectangle `x0..x1` by `y0..y1` of buffers `w` wide. Edges repeat the outermost pixels.
///
/// The result is the same however the work is split between threads: every row is summed from
/// its first pixel, and the column sums are exact (see [`box_columns`]). Where nothing bright
/// is within reach, the result is exactly zero.
pub(crate) fn blur(bufs: &mut [&mut [f32]], w: usize, rect: [usize; 4], sigma: f64) {
    let r = (((1.0 + 4.0 * sigma * sigma).sqrt() - 1.0) / 2.0).round() as usize;
    let [x0, y0, x1, y1] = rect;
    if r < 1 || x1 <= x0 || y1 <= y0 || bufs.is_empty() {
        return;
    }
    let level = Level::new();
    let band = [x0, 0, x1, y1 - y0];
    bufs.par_iter_mut().for_each(|a| {
        let a = &mut a[y0 * w..y1 * w];
        let mut tmp = vec![0.0f32; a.len()];
        for _ in 0..3 {
            box_rows(a, &mut tmp, w, band, r);
            box_columns(level, &tmp, a, w, band, r);
        }
    });
}

/// Rows per task of the row pass.
const ROW_TASK: usize = 16;

/// Rows summed side by side in the row pass, so their running sums hide each other's latency.
const ROW_GROUP: usize = 4;

/// One horizontal box of radius `r` from `s` into `d`, inside `rect`.
fn box_rows(s: &[f32], d: &mut [f32], w: usize, rect: [usize; 4], r: usize) {
    let [x0, y0, x1, y1] = rect;
    d[y0 * w..y1 * w]
        .par_chunks_mut(w * ROW_TASK)
        .enumerate()
        .for_each(|(i, out)| {
            let first = (y0 + i * ROW_TASK) * w;
            let src = &s[first..first + out.len()];
            for (sg, og) in src.chunks(w * ROW_GROUP).zip(out.chunks_mut(w * ROW_GROUP)) {
                box_row_group(sg, og, w, [x0, x1], r);
            }
        });
}

/// The row pass over up to [`ROW_GROUP`] whole rows `src` into `out`, their running sums
/// advanced together.
fn box_row_group(src: &[f32], out: &mut [f32], w: usize, cols: [usize; 2], r: usize) {
    let [x0, x1] = cols;
    let last = x1 - 1;
    let k = 1.0 / (2 * r + 1) as f64;
    let n = src.len() / w;
    let mut rows: [&[f32]; ROW_GROUP] = [&src[..w]; ROW_GROUP];
    for (l, row) in rows.iter_mut().enumerate().take(n) {
        *row = &src[l * w..(l + 1) * w];
    }
    let mut acc = [0.0f64; ROW_GROUP];
    for i in 0..=2 * r {
        let x = (x0 + i).saturating_sub(r).clamp(x0, last);
        for (a, row) in acc.iter_mut().zip(&rows) {
            *a += f64::from(row[x]);
        }
    }
    let mut res = [[0.0f32; ROW_GROUP]; 1];
    for x in x0..x1 {
        for (o, a) in res[0].iter_mut().zip(&acc) {
            *o = (a * k) as f32;
        }
        for (l, &v) in res[0].iter().enumerate().take(n) {
            out[l * w + x] = v;
        }
        if x < last {
            let (add, sub) = ((x + r + 1).min(last), x.saturating_sub(r).max(x0));
            for (a, row) in acc.iter_mut().zip(&rows) {
                *a += f64::from(row[add]) - f64::from(row[sub]);
            }
        }
    }
}

/// One vertical box of radius `r` from `s` into `d`, inside `rect`.
///
/// The column sums run on a grid of `1 / scale`: every value is rounded to it, with `scale`
/// the largest power of two that keeps each window's sum below `2^52`. The running sums are
/// then whole numbers in `f64` and exact, so a sum comes out the same whichever row it started
/// from. That lets the rows be split into blocks of any height, one per thread.
fn box_columns(level: Level, s: &[f32], d: &mut [f32], w: usize, rect: [usize; 4], r: usize) {
    let [x0, y0, x1, y1] = rect;
    let peak = s[y0 * w..y1 * w]
        .par_chunks(w)
        .map(|row| row[x0..x1].iter().fold(0.0f32, |m, v| m.max(v.abs())))
        .reduce(|| 0.0, f32::max);
    let n = (2 * r + 1) as f64;
    let room = (2f64.powi(52) / (n * f64::from(peak).max(f64::MIN_POSITIVE)))
        .log2()
        .floor();
    let scale = 2f64.powi(room.clamp(-1000.0, 1000.0) as i32);
    let rows = y1 - y0;
    let block = rows.div_ceil(rayon::current_num_threads().max(1)).max(16);
    d[y0 * w..y1 * w]
        .par_chunks_mut(w * block)
        .enumerate()
        .for_each(|(b, out)| {
            let first = y0 + b * block;
            dispatch!(level, simd => box_columns_in(simd, s, out, w, rect, first, r, scale));
        });
}

/// The column pass for the rows of `out`, the first of which is row `first`, summing on the
/// grid of `1 / scale`.
#[inline(always)]
#[expect(clippy::too_many_arguments, reason = "one pass of one blur")]
fn box_columns_in<S: Simd>(
    simd: S,
    s: &[f32],
    out: &mut [f32],
    w: usize,
    rect: [usize; 4],
    first: usize,
    r: usize,
    scale: f64,
) {
    let [x0, y0, x1, y1] = rect;
    let (last, ri) = ((y1 - 1) as isize, r as isize);
    let grid = S::f64s::splat(simd, scale);
    let k = S::f64s::splat(simd, 1.0 / (2 * r + 1) as f64 / scale);
    let row = |y: isize| {
        let y = y.clamp(y0 as isize, last) as usize;
        &s[y * w + x0..y * w + x1]
    };
    let mut acc = vec![0.0f64; x1 - x0];
    for i in -ri..=ri {
        add_on_grid(simd, &mut acc, row(first as isize + i), grid);
    }
    for (j, o) in out.chunks_exact_mut(w).enumerate() {
        let y = (first + j) as isize;
        scale_narrowed(simd, &mut o[x0..x1], &acc, k);
        if y < last {
            slide_on_grid(simd, &mut acc, row(y + ri + 1), row(y - ri), grid);
        }
    }
}

/// `v` rounded to the grid: a whole number of steps of `1 / scale`.
#[inline(always)]
fn on_grid(v: f32, scale: f64) -> f64 {
    (f64::from(v) * scale).round_ties_even()
}

/// `acc[i] += src[i]`, on the grid.
#[inline(always)]
fn add_on_grid<S: Simd>(simd: S, acc: &mut [f64], src: &[f32], grid: S::f64s) {
    let n = S::f32s::LEN;
    let h = n / 2;
    let end = src.len() / n * n;
    for i in (0..end).step_by(n) {
        let (lo, hi) = S::f32s::from_slice(simd, &src[i..i + n]).widen();
        let (lo, hi) = ((lo * grid).round_ties_even(), (hi * grid).round_ties_even());
        (S::f64s::from_slice(simd, &acc[i..i + h]) + lo).store_slice(&mut acc[i..i + h]);
        (S::f64s::from_slice(simd, &acc[i + h..i + n]) + hi).store_slice(&mut acc[i + h..i + n]);
    }
    let scale = grid.as_slice()[0];
    for i in end..src.len() {
        acc[i] += on_grid(src[i], scale);
    }
}

/// `acc[i] += plus[i] - minus[i]`, on the grid.
#[inline(always)]
fn slide_on_grid<S: Simd>(simd: S, acc: &mut [f64], plus: &[f32], minus: &[f32], grid: S::f64s) {
    let n = S::f32s::LEN;
    let h = n / 2;
    let end = acc.len() / n * n;
    for i in (0..end).step_by(n) {
        let (p0, p1) = S::f32s::from_slice(simd, &plus[i..i + n]).widen();
        let (m0, m1) = S::f32s::from_slice(simd, &minus[i..i + n]).widen();
        let d0 = (p0 * grid).round_ties_even() - (m0 * grid).round_ties_even();
        let d1 = (p1 * grid).round_ties_even() - (m1 * grid).round_ties_even();
        (S::f64s::from_slice(simd, &acc[i..i + h]) + d0).store_slice(&mut acc[i..i + h]);
        (S::f64s::from_slice(simd, &acc[i + h..i + n]) + d1).store_slice(&mut acc[i + h..i + n]);
    }
    let scale = grid.as_slice()[0];
    for i in end..acc.len() {
        acc[i] += on_grid(plus[i], scale) - on_grid(minus[i], scale);
    }
}

/// `out[i] = acc[i] * k`, rounded to `f32`.
#[inline(always)]
fn scale_narrowed<S: Simd>(simd: S, out: &mut [f32], acc: &[f64], k: S::f64s) {
    let n = S::f32s::LEN;
    let h = n / 2;
    let end = out.len() / n * n;
    for i in (0..end).step_by(n) {
        let lo = S::f64s::from_slice(simd, &acc[i..i + h]) * k;
        let hi = S::f64s::from_slice(simd, &acc[i + h..i + n]) * k;
        lo.narrow(hi).store_slice(&mut out[i..i + n]);
    }
    let k = k.as_slice()[0];
    for i in end..out.len() {
        out[i] = (acc[i] * k) as f32;
    }
}

/// Where a scene's key light sits, as a fraction of the cover, with the angle and length of
/// the light it throws.
pub(crate) struct Rig {
    pub x: f64,
    pub y: f64,
    pub ang: f64,
    pub len: f64,
}

pub(crate) fn light_rig(pos: LightPosition, r: &mut Rng) -> Rig {
    let (x, y, ang, len);
    match pos {
        LightPosition::LowLeft => {
            x = r.range(0.08, 0.25);
            y = r.range(0.82, 0.98);
            ang = r.range(-0.35, -0.15);
            len = 1.3;
        }
        LightPosition::High => {
            x = r.range(0.6, 0.85);
            y = r.range(0.02, 0.18);
            ang = r.range(0.3, 0.7);
            len = 1.0;
        }
        LightPosition::LowRight => {
            x = r.range(0.75, 0.95);
            y = r.range(0.75, 0.92);
            ang = r.range(0.1, 0.3);
            len = 1.35;
        }
        LightPosition::Below => {
            x = r.range(0.4, 0.6);
            y = r.range(1.0, 1.1);
            ang = 0.0;
            len = 1.6;
        }
        LightPosition::Top => {
            x = r.range(0.2, 0.4);
            y = r.range(-0.08, 0.05);
            ang = r.range(-0.3, 0.3);
            len = 1.1;
        }
        LightPosition::Anywhere => {
            let a = r.next() * TAU;
            let rr = r.range(0.18, 0.38);
            x = 0.5 + a.cos() * rr;
            y = 0.5 + a.sin() * rr;
            ang = r.range(-0.8, 0.8);
            len = r.range(1.0, 1.35);
        }
    }
    Rig { x, y, ang, len }
}

#[inline]
pub(crate) fn clamp01(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

#[inline]
pub(crate) fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
pub(crate) fn lerp64(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// Hermite step from `a` to `b`.
#[inline]
pub(crate) fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = clamp01((x - a) / (b - a));
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use rayon::ThreadPoolBuilder;

    use super::*;

    /// [`blur`] in plain loops: one running sum per row and per column, each from its start.
    fn reference(plane: &[f32], w: usize, rect: [usize; 4], sigma: f64) -> Vec<f32> {
        let r = (((1.0 + 4.0 * sigma * sigma).sqrt() - 1.0) / 2.0).round() as isize;
        let [x0, y0, x1, y1] = rect.map(|v| v as isize);
        let mut a = plane.to_vec();
        if r < 1 {
            return a;
        }
        let k = 1.0 / (2 * r + 1) as f64;
        let at =
            |y: isize, x: isize| (y.clamp(y0, y1 - 1) * w as isize + x.clamp(x0, x1 - 1)) as usize;
        let mut tmp = vec![0.0f32; a.len()];
        for _ in 0..3 {
            for y in y0..y1 {
                let mut acc = 0.0f64;
                for i in -r..=r {
                    acc += f64::from(a[at(y, x0 + i)]);
                }
                for x in x0..x1 {
                    tmp[at(y, x)] = (acc * k) as f32;
                    acc += f64::from(a[at(y, x + r + 1)]) - f64::from(a[at(y, x - r)]);
                }
            }
            let mut peak = 0.0f32;
            for y in y0..y1 {
                for x in x0..x1 {
                    peak = peak.max(tmp[at(y, x)].abs());
                }
            }
            let room = (2f64.powi(52)
                / ((2 * r + 1) as f64 * f64::from(peak).max(f64::MIN_POSITIVE)))
            .log2()
            .floor();
            let scale = 2f64.powi(room.clamp(-1000.0, 1000.0) as i32);
            let q = |v: f32| (f64::from(v) * scale).round_ties_even();
            for x in x0..x1 {
                let mut acc = 0.0f64;
                for i in -r..=r {
                    acc += q(tmp[at(y0 + i, x)]);
                }
                for y in y0..y1 {
                    a[at(y, x)] = (acc * (k / scale)) as f32;
                    acc += q(tmp[at(y + r + 1, x)]) - q(tmp[at(y - r, x)]);
                }
            }
        }
        a
    }

    /// A plane of values from 0 to `amp`, with every `gap`-th row and column dark and every fifth
    /// value a billion times fainter, as in the faint tails of a light.
    fn plane(w: usize, h: usize, amp: f32, gap: usize) -> Vec<f32> {
        let mut state = 0x9e37_79b9u32;
        (0..w * h)
            .map(|i| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let dark = (i % w).is_multiple_of(gap) || (i / w).is_multiple_of(gap);
                let faint = if i.is_multiple_of(5) { 1e-9 } else { 1.0 };
                if dark {
                    0.0
                } else {
                    (state >> 8) as f32 / 16_777_216.0 * amp * faint
                }
            })
            .collect()
    }

    #[test]
    fn blur_matches_plain_running_sums() {
        let (w, h) = (53, 41);
        for (rect, sigma) in [
            ([0, 0, 53, 41], 0.9),
            ([3, 2, 47, 39], 2.5),
            ([5, 7, 50, 20], 6.0),
            ([10, 4, 17, 40], 30.0),
            ([0, 0, 53, 41], 140.0),
        ] {
            let src = plane(w, h, 9.0, 7);
            let mut got = src.clone();
            blur(&mut [&mut got], w, rect, sigma);
            let want = reference(&src, w, rect, sigma);
            assert!(
                got.iter()
                    .zip(&want)
                    .all(|(a, b)| a.to_bits() == b.to_bits()),
                "rect {rect:?}, sigma {sigma}"
            );
        }
    }

    #[test]
    fn blur_gives_the_same_result_on_any_number_of_threads() {
        let (w, h) = (300, 230);
        let src = plane(w, h, 40.0, 13);
        let run = |threads: usize| {
            let pool = ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .expect("pool");
            let mut a = src.clone();
            let mut b = src.iter().map(|v| v * 0.5).collect::<Vec<_>>();
            pool.install(|| blur(&mut [&mut a, &mut b], w, [4, 3, 290, 225], 7.0));
            (a, b)
        };
        let one = run(1);
        for threads in [2, 5, 16] {
            assert!(run(threads) == one, "{threads} threads");
        }
    }

    #[test]
    fn blur_leaves_exact_zeros_out_of_reach() {
        let (w, h) = (160, 120);
        let mut a = vec![0.0f32; w * h];
        for (i, v) in plane(20, 20, 300.0, 50).into_iter().enumerate() {
            a[(10 + i / 20) * w + 10 + i % 20] = v;
        }
        let sigma = 3.0;
        blur(&mut [&mut a], w, [0, 0, w, h], sigma);
        // three boxes of radius 3 reach 9 pixels
        let reach = 30 + 9;
        assert!(a[15 * w + 15] > 0.0);
        for y in 0..h {
            for x in 0..w {
                if x >= reach || y >= reach {
                    assert_eq!(a[y * w + x].to_bits(), 0, "({x}, {y})");
                }
            }
        }
    }
}
