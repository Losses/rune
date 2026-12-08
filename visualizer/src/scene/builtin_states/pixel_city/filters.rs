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
    band: Vec<f32>,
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
            band: Vec::new(),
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
        self.acc.resize(w, 0.0);
        self.out.resize(w * h, 0.0);
        // Ping-pong between the plane and `out` so the passes never copy a
        // whole frame; only a result left in `out` needs one copy at the end.
        let mut in_out = false;
        dispatch!(level, simd => {
            for &n in widths {
                if n <= 1 {
                    continue;
                }
                if in_out {
                    vertical_pass(simd, &self.out, plane, &mut self.acc, w, h, n);
                } else {
                    vertical_pass(simd, plane, &mut self.out, &mut self.acc, w, h, n);
                }
                in_out = !in_out;
            }
        });
        if in_out {
            plane.copy_from_slice(&self.out);
        }
        dispatch!(level, simd => scale(simd, plane, 1.0 / SCALE));
    }

    /// Blur `rows` of the `w * h` plane `src` into the same rows of `dst`,
    /// bit-identical to [`blur`](Self::blur) over the whole plane: the
    /// cascade reads at most `sum(n / 2)` rows away, so a band padded by that
    /// reach sees exactly the pixels the full blur would. The image's own
    /// edges clamp identically; the padded cuts lie beyond the kept rows'
    /// reach and are never read by them.
    pub fn blur_rows(
        &mut self,
        dst: &mut [f32],
        src: &[f32],
        w: usize,
        h: usize,
        widths: &[usize],
        rows: std::ops::Range<usize>,
    ) {
        let (y0, y1) = (rows.start, rows.end);
        assert_eq!(src.len(), w * h);
        assert_eq!(dst.len(), w * h);
        if y0 >= y1 {
            return;
        }
        let reach: usize = widths.iter().map(|n| n / 2).sum();
        let lo = y0.saturating_sub(reach);
        let hi = (y1 + reach).min(h);
        if lo == 0 && hi == h {
            dst.copy_from_slice(src);
            self.blur(dst, w, h, widths);
            return;
        }
        let mut band = std::mem::take(&mut self.band);
        band.resize(w * (hi - lo), 0.0);
        band.copy_from_slice(&src[lo * w..hi * w]);
        self.blur(&mut band, w, hi - lo, widths);
        let off = (y0 - lo) * w;
        dst[y0 * w..y1 * w].copy_from_slice(&band[off..off + (y1 - y0) * w]);
        self.band = band;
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
}

/// One vertical pass from `src` into `dst`: a running window sum down every
/// column at once. `acc` holds `w` running sums.
#[inline(always)]
fn vertical_pass<S: Simd>(
    simd: S,
    src: &[f32],
    dst: &mut [f32],
    acc: &mut [f32],
    w: usize,
    h: usize,
    n: usize,
) {
    let r = (n / 2) as isize;
    let inv = 1.0 / n as f32;
    let last = h as isize - 1;
    let row = |y: isize| {
        let y = y.clamp(0, last) as usize;
        y * w..(y + 1) * w
    };
    acc.fill(0.0);
    for k in -r..=r {
        add_assign(simd, acc, &src[row(k)]);
    }
    for y in 0..h as isize {
        average_into(simd, &mut dst[row(y)], acc, inv);
        if y < last {
            slide(simd, acc, &src[row(y + r + 1)], &src[row(y - r)]);
        }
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
    fn blur_rows_matches_the_whole_plane_bit_for_bit() {
        // Odd sizes leave partial vectors and lane groups; bands touch both
        // image edges and cut through the middle.
        let (w, h) = (41, 67);
        let plane = test_plane(w, h, 3);
        for widths in [&[3, 3, 3][..], &[9, 3], &[13, 13, 13]] {
            for level in [Level::baseline(), Level::new()] {
                let mut blur = BoxBlur::with_level(level);
                let mut want = plane.clone();
                blur.blur(&mut want, w, h, widths);
                for (y0, y1) in [(0, 10), (10, 40), (50, h), (0, h), (3, 4), (7, 7)] {
                    let mut got = vec![0.0; w * h];
                    blur.blur_rows(&mut got, &plane, w, h, widths, y0..y1);
                    assert_eq!(
                        got[y0 * w..y1 * w],
                        want[y0 * w..y1 * w],
                        "{widths:?} rows {y0}..{y1}"
                    );
                    assert!(got[..y0 * w].iter().all(|&v| v == 0.0));
                    assert!(got[y1 * w..].iter().all(|&v| v == 0.0));
                }
            }
        }
    }
}
