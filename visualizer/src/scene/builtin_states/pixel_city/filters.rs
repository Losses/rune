//! Separable filters over planar `f32` images. Pixels past the border repeat
//! the edge pixel.
//!
//! [`BoxBlur`]: a cascade of boxes approximates a Gaussian whose variance is
//! the sum of the boxes' variances (`(n² - 1) / 12` each), and every box costs
//! the same whatever its width. The blur works on whole multiples of
//! `1 / SCALE`: every pass rounds its averages to that grid, so every sum is
//! an exact integer. A pixel's result then depends only on the pixels its
//! kernel covers, never on where its row or column starts, and a picture moved
//! by whole pixels blurs to exactly the same picture moved by those pixels.
//!
//! [`max_across`] and [`max_weighted`]: the largest neighbour value times a
//! weight of its distance, one axis at a time. Products and maxima are exact,
//! so these move with the picture the same way.

use fearless_simd::{Level, dispatch, prelude::*};

/// Steps per unit. Sums of a box `n` wide stay below `2^24` (exact in `f32`)
/// for values up to `2^24 / (SCALE * n)`: 68 for the widest box used (15).
const SCALE: f32 = 16384.0;

/// Reusable working buffers for [`BoxBlur::blur`].
pub struct BoxBlur {
    level: Level,
    /// Rows of one group interleaved, one per vector lane, with padding.
    lanes: [Vec<f32>; 2],
    acc: Vec<f32>,
    out: Vec<f32>,
}

impl Default for BoxBlur {
    fn default() -> Self {
        Self::with_level(Level::new())
    }
}

impl BoxBlur {
    /// Use the vector instructions `level` allows (`Level::baseline()` for scalar code).
    pub fn with_level(level: Level) -> Self {
        Self {
            level,
            lanes: Default::default(),
            acc: Vec::new(),
            out: Vec::new(),
        }
    }

    /// Blur the `w * h` plane in place by each odd box width in `widths`,
    /// along both axes.
    pub fn blur(&mut self, plane: &mut [f32], w: usize, h: usize, widths: &[usize]) {
        assert_eq!(plane.len(), w * h);
        if w == 0 || h == 0 {
            return;
        }
        debug_assert!(widths.iter().all(|n| n % 2 == 1), "box widths must be odd");
        let level = self.level;
        dispatch!(level, simd => scale_round(simd, plane, SCALE));
        dispatch!(level, simd => self.horizontal(simd, plane, w, h, widths));
        for &n in widths {
            if n > 1 {
                self.vertical(plane, w, h, n);
            }
        }
        dispatch!(level, simd => scale(simd, plane, 1.0 / SCALE));
    }

    /// All horizontal passes, `LEN` rows at a time: lane `l` of the vector at
    /// column `x` holds row `y0 + l`, so a running window sum serves every
    /// row of the group at once.
    #[inline(always)]
    fn horizontal<S: Simd>(
        &mut self,
        simd: S,
        plane: &mut [f32],
        w: usize,
        h: usize,
        widths: &[usize],
    ) {
        let n_lanes = S::f32s::LEN;
        let pad = widths.iter().map(|n| n / 2).max().unwrap_or(0);
        let span = w + 2 * pad;
        for buf in &mut self.lanes {
            buf.resize(span * n_lanes, 0.0);
        }
        let half = S::f32s::splat(simd, 0.5);
        for y0 in (0..h).step_by(n_lanes) {
            // interleave the group's rows; a short last group repeats its last row
            let [cur, nxt] = &mut self.lanes;
            for l in 0..n_lanes {
                let y = (y0 + l).min(h - 1);
                let row = &plane[y * w..(y + 1) * w];
                for (x, &v) in row.iter().enumerate() {
                    cur[(pad + x) * n_lanes + l] = v;
                }
            }
            for &n in widths {
                if n <= 1 {
                    continue;
                }
                let r = n / 2;
                // repeat the edge columns into the padding
                let (first, last) = (pad * n_lanes, (pad + w - 1) * n_lanes);
                for k in 1..=r {
                    cur.copy_within(first..first + n_lanes, (pad - k) * n_lanes);
                    cur.copy_within(last..last + n_lanes, (pad + w - 1 + k) * n_lanes);
                }
                let at = |buf: &[f32], x: usize| {
                    S::f32s::from_slice(simd, &buf[x * n_lanes..(x + 1) * n_lanes])
                };
                let inv = S::f32s::splat(simd, 1.0 / n as f32);
                let mut acc = S::f32s::splat(simd, 0.0);
                for x in pad - r..=pad + r {
                    acc += at(cur, x);
                }
                for x in pad..pad + w {
                    (acc * inv + half)
                        .floor()
                        .store_slice(&mut nxt[x * n_lanes..(x + 1) * n_lanes]);
                    if x + 1 < pad + w {
                        acc += at(cur, x + r + 1) - at(cur, x - r);
                    }
                }
                std::mem::swap(cur, nxt);
            }
            let cur = &self.lanes[0];
            for l in 0..n_lanes.min(h - y0) {
                let y = y0 + l;
                let row = &mut plane[y * w..(y + 1) * w];
                for (x, v) in row.iter_mut().enumerate() {
                    *v = cur[(pad + x) * n_lanes + l];
                }
            }
        }
    }

    /// One vertical pass: a running window sum down every column at once.
    fn vertical(&mut self, plane: &mut [f32], w: usize, h: usize, n: usize) {
        let r = (n / 2) as isize;
        let inv = 1.0 / n as f32;
        let last = h as isize - 1;
        let row = |y: isize| {
            let y = y.clamp(0, last) as usize;
            y * w..(y + 1) * w
        };
        self.acc.clear();
        self.acc.resize(w, 0.0);
        self.out.resize(w * h, 0.0);
        for k in -r..=r {
            let src = &plane[row(k)];
            dispatch!(self.level, simd => add_assign(simd, &mut self.acc, src));
        }
        for y in 0..h as isize {
            let dst = &mut self.out[row(y)];
            dispatch!(self.level, simd => average_into(simd, dst, &self.acc, inv));
            if y < last {
                let (plus, minus) = (&plane[row(y + r + 1)], &plane[row(y - r)]);
                dispatch!(self.level, simd => slide(simd, &mut self.acc, plus, minus));
            }
        }
        plane.copy_from_slice(&self.out);
    }
}

/// `out[x] = max(out[x], max over k of src[x + k] * weights[k])`; `src` holds
/// `weights.len() - 1` more values than `out`.
pub fn max_across(level: Level, src: &[f32], weights: &[f32], out: &mut [f32]) {
    assert!(src.len() + 1 >= out.len() + weights.len());
    dispatch!(level, simd => max_across_kernel(simd, src, weights, out));
}

/// `out[i] = max(out[i], src[i] * wk)`
pub fn max_weighted(level: Level, out: &mut [f32], src: &[f32], wk: f32) {
    assert_eq!(out.len(), src.len());
    dispatch!(level, simd => max_weighted_kernel(simd, out, src, wk));
}

#[inline(always)]
fn max_across_kernel<S: Simd>(simd: S, src: &[f32], weights: &[f32], out: &mut [f32]) {
    let n = S::f32s::LEN;
    let end = out.len() / n * n;
    for i in (0..end).step_by(n) {
        let mut m = S::f32s::from_slice(simd, &out[i..i + n]);
        for (k, &wk) in weights.iter().enumerate() {
            m = m.max(S::f32s::from_slice(simd, &src[i + k..i + k + n]) * wk);
        }
        m.store_slice(&mut out[i..i + n]);
    }
    for (x, o) in out.iter_mut().enumerate().skip(end) {
        for (k, &wk) in weights.iter().enumerate() {
            *o = o.max(src[x + k] * wk);
        }
    }
}

#[inline(always)]
fn max_weighted_kernel<S: Simd>(simd: S, out: &mut [f32], src: &[f32], wk: f32) {
    let n = S::f32s::LEN;
    let end = out.len() / n * n;
    for i in (0..end).step_by(n) {
        let o = S::f32s::from_slice(simd, &out[i..i + n]);
        o.max(S::f32s::from_slice(simd, &src[i..i + n]) * wk)
            .store_slice(&mut out[i..i + n]);
    }
    for i in end..out.len() {
        out[i] = out[i].max(src[i] * wk);
    }
}

/// `v = floor(v * k + 0.5)`
#[inline(always)]
fn scale_round<S: Simd>(simd: S, plane: &mut [f32], k: f32) {
    let n = S::f32s::LEN;
    let end = plane.len() / n * n;
    let (kv, half) = (S::f32s::splat(simd, k), S::f32s::splat(simd, 0.5));
    for i in (0..end).step_by(n) {
        let v = S::f32s::from_slice(simd, &plane[i..i + n]);
        (v * kv + half).floor().store_slice(&mut plane[i..i + n]);
    }
    for v in &mut plane[end..] {
        *v = (*v * k + 0.5).floor();
    }
}

/// `v *= k`
#[inline(always)]
fn scale<S: Simd>(simd: S, plane: &mut [f32], k: f32) {
    let n = S::f32s::LEN;
    let end = plane.len() / n * n;
    let kv = S::f32s::splat(simd, k);
    for i in (0..end).step_by(n) {
        (S::f32s::from_slice(simd, &plane[i..i + n]) * kv).store_slice(&mut plane[i..i + n]);
    }
    for v in &mut plane[end..] {
        *v *= k;
    }
}

/// `acc[i] += src[i]`
#[inline(always)]
fn add_assign<S: Simd>(simd: S, acc: &mut [f32], src: &[f32]) {
    let n = S::f32s::LEN;
    let end = acc.len() / n * n;
    for i in (0..end).step_by(n) {
        let va = S::f32s::from_slice(simd, &acc[i..i + n]);
        let vs = S::f32s::from_slice(simd, &src[i..i + n]);
        (va + vs).store_slice(&mut acc[i..i + n]);
    }
    for i in end..acc.len() {
        acc[i] += src[i];
    }
}

/// `out[i] = floor(acc[i] * k + 0.5)`
#[inline(always)]
fn average_into<S: Simd>(simd: S, out: &mut [f32], acc: &[f32], k: f32) {
    let n = S::f32s::LEN;
    let end = out.len() / n * n;
    let (kv, half) = (S::f32s::splat(simd, k), S::f32s::splat(simd, 0.5));
    for i in (0..end).step_by(n) {
        (S::f32s::from_slice(simd, &acc[i..i + n]) * kv + half)
            .floor()
            .store_slice(&mut out[i..i + n]);
    }
    for i in end..out.len() {
        out[i] = (acc[i] * k + 0.5).floor();
    }
}

/// `acc[i] += plus[i] - minus[i]`
#[inline(always)]
fn slide<S: Simd>(simd: S, acc: &mut [f32], plus: &[f32], minus: &[f32]) {
    let n = S::f32s::LEN;
    let end = acc.len() / n * n;
    for i in (0..end).step_by(n) {
        let va = S::f32s::from_slice(simd, &acc[i..i + n]);
        let vp = S::f32s::from_slice(simd, &plus[i..i + n]);
        let vm = S::f32s::from_slice(simd, &minus[i..i + n]);
        (va + (vp - vm)).store_slice(&mut acc[i..i + n]);
    }
    for i in end..acc.len() {
        acc[i] += plus[i] - minus[i];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plain per-pixel reference: each pass averages `n` clamped neighbours.
    fn reference(plane: &[f32], w: usize, h: usize, widths: &[usize]) -> Vec<f32> {
        let mut cur = plane.to_vec();
        for &n in widths {
            let r = (n / 2) as isize;
            let mut next = vec![0.0; w * h];
            for y in 0..h {
                for x in 0..w {
                    let mut s = 0.0;
                    for k in -r..=r {
                        let xx = (x as isize + k).clamp(0, w as isize - 1) as usize;
                        s += cur[y * w + xx];
                    }
                    next[y * w + x] = s / n as f32;
                }
            }
            cur = next;
        }
        for &n in widths {
            let r = (n / 2) as isize;
            let mut next = vec![0.0; w * h];
            for y in 0..h {
                for x in 0..w {
                    let mut s = 0.0;
                    for k in -r..=r {
                        let yy = (y as isize + k).clamp(0, h as isize - 1) as usize;
                        s += cur[yy * w + x];
                    }
                    next[y * w + x] = s / n as f32;
                }
            }
            cur = next;
        }
        cur
    }

    fn test_plane(w: usize, h: usize, salt: u32) -> Vec<f32> {
        (0..w * h)
            .map(|i| {
                let v = (i as u32 ^ salt).wrapping_mul(2_654_435_761) >> 8;
                (v % 1000) as f32 / 1000.0
            })
            .collect()
    }

    #[test]
    fn box_cascade_matches_clamped_reference_at_every_level() {
        // Odd sizes so rows and columns leave partial vectors and lane groups.
        let (w, h) = (37, 23);
        let plane = test_plane(w, h, 0);
        for widths in [&[13, 13, 13][..], &[9, 3], &[3, 3, 3]] {
            let want = reference(&plane, w, h, widths);
            for level in [Level::baseline(), Level::new()] {
                let mut got = plane.clone();
                BoxBlur::with_level(level).blur(&mut got, w, h, widths);
                let err = got
                    .iter()
                    .zip(&want)
                    .map(|(a, b)| (a - b).abs())
                    .fold(0.0f32, f32::max);
                // each of the passes rounds to 1 / SCALE
                assert!(err < 8.0 / SCALE, "{widths:?}: max error {err}");
            }
        }
    }

    #[test]
    fn box_blur_keeps_a_flat_image_flat_and_moves_with_its_content() {
        let (w, h) = (40, 30);
        let mut flat = vec![0.25f32; w * h];
        BoxBlur::default().blur(&mut flat, w, h, &[3, 3, 3]);
        assert!(flat.iter().all(|&v| v == 0.25));

        // The same picture seen from a window moved by (3, 2) pixels blurs to
        // exactly the same values wherever no border is within reach.
        let (w, h) = (97, 71);
        let (big_w, big_h) = (120, 90);
        let world = test_plane(big_w, big_h, 7);
        let cut = |x0: usize, y0: usize| {
            let mut p = Vec::with_capacity(w * h);
            for y in y0..y0 + h {
                p.extend_from_slice(&world[y * big_w + x0..y * big_w + x0 + w]);
            }
            p
        };
        for level in [Level::baseline(), Level::new()] {
            let mut blur = BoxBlur::with_level(level);
            let (mut a, mut b) = (cut(10, 10), cut(13, 12));
            blur.blur(&mut a, w, h, &[13, 13, 13]);
            blur.blur(&mut b, w, h, &[13, 13, 13]);
            let reach = 18;
            let mut compared = 0;
            for y in reach + 2..h - reach {
                for x in reach + 3..w - reach {
                    assert_eq!(a[y * w + x], b[(y - 2) * w + x - 3], "({x}, {y})");
                    compared += 1;
                }
            }
            assert!(compared > 1000);
        }
    }

    #[test]
    fn max_across_matches_the_plain_loop_at_every_level() {
        let weights: Vec<f32> = (0..13).map(|k| 1.0 / (1.0 + k as f32)).collect();
        // odd lengths leave a partial vector
        let src = test_plane(45 + 12, 1, 5);
        let start = test_plane(45, 1, 6);
        let mut want = start.clone();
        for (x, o) in want.iter_mut().enumerate() {
            for (k, &wk) in weights.iter().enumerate() {
                *o = o.max(src[x + k] * wk);
            }
        }
        for level in [Level::baseline(), Level::new()] {
            let mut got = start.clone();
            max_across(level, &src, &weights, &mut got);
            assert_eq!(got, want);
            let mut got = start.clone();
            max_weighted(level, &mut got, &src[..45], 0.7);
            let plain: Vec<f32> = start
                .iter()
                .zip(&src)
                .map(|(o, s)| o.max(s * 0.7))
                .collect();
            assert_eq!(got, plain);
        }
    }
}
