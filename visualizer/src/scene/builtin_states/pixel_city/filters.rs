//! Separable box blurs over planar `f32` images. Pixels past the border repeat
//! the edge pixel. A cascade of boxes approximates a Gaussian whose variance is
//! the sum of the boxes' variances (`(n² - 1) / 12` each), and every box costs
//! the same whatever its width.

use fearless_simd::{Level, dispatch, prelude::*};

/// Reusable working rows for [`BoxBlur::blur`].
pub struct BoxBlur {
    level: Level,
    padded: Vec<f32>,
    prefix: Vec<f32>,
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
            padded: Vec::new(),
            prefix: Vec::new(),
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
        for &n in widths {
            debug_assert!(n % 2 == 1, "box widths must be odd to stay centred");
            if n > 1 {
                self.horizontal(plane, w, n);
            }
        }
        for &n in widths {
            if n > 1 {
                self.vertical(plane, w, h, n);
            }
        }
    }

    fn horizontal(&mut self, plane: &mut [f32], w: usize, n: usize) {
        let r = n / 2;
        let inv = 1.0 / n as f32;
        self.padded.resize(w + 2 * r, 0.0);
        self.prefix.resize(w + 2 * r + 1, 0.0);
        for row in plane.chunks_exact_mut(w) {
            self.padded[..r].fill(row[0]);
            self.padded[r..r + w].copy_from_slice(row);
            self.padded[r + w..].fill(row[w - 1]);
            let mut sum = 0.0f32;
            self.prefix[0] = 0.0;
            for (k, &v) in self.padded.iter().enumerate() {
                sum += v;
                self.prefix[k + 1] = sum;
            }
            // row[x] = (prefix[x + n] - prefix[x]) / n
            let (lo, hi) = (&self.prefix[..w], &self.prefix[n..n + w]);
            dispatch!(self.level, simd => sub_scale(simd, row, hi, lo, inv));
        }
    }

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
            dispatch!(self.level, simd => scale_into(simd, dst, &self.acc, inv));
            if y < last {
                let (plus, minus) = (&plane[row(y + r + 1)], &plane[row(y - r)]);
                dispatch!(self.level, simd => slide(simd, &mut self.acc, plus, minus));
            }
        }
        plane.copy_from_slice(&self.out);
    }
}

/// `out[i] = (a[i] - b[i]) * k`
#[inline(always)]
fn sub_scale<S: Simd>(simd: S, out: &mut [f32], a: &[f32], b: &[f32], k: f32) {
    let n = S::f32s::LEN;
    let end = out.len() / n * n;
    let kv = S::f32s::splat(simd, k);
    for i in (0..end).step_by(n) {
        let va = S::f32s::from_slice(simd, &a[i..i + n]);
        let vb = S::f32s::from_slice(simd, &b[i..i + n]);
        ((va - vb) * kv).store_slice(&mut out[i..i + n]);
    }
    for i in end..out.len() {
        out[i] = (a[i] - b[i]) * k;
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

/// `out[i] = acc[i] * k`
#[inline(always)]
fn scale_into<S: Simd>(simd: S, out: &mut [f32], acc: &[f32], k: f32) {
    let n = S::f32s::LEN;
    let end = out.len() / n * n;
    let kv = S::f32s::splat(simd, k);
    for i in (0..end).step_by(n) {
        (S::f32s::from_slice(simd, &acc[i..i + n]) * kv).store_slice(&mut out[i..i + n]);
    }
    for i in end..out.len() {
        out[i] = acc[i] * k;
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

    fn test_plane(w: usize, h: usize) -> Vec<f32> {
        (0..w * h)
            .map(|i| {
                let v = (i as u32).wrapping_mul(2_654_435_761) >> 8;
                (v % 1000) as f32 / 1000.0
            })
            .collect()
    }

    #[test]
    fn box_cascade_matches_clamped_reference_at_every_level() {
        // Odd sizes so the vector loops leave scalar tails.
        let (w, h) = (37, 23);
        let plane = test_plane(w, h);
        let widths = [13, 13, 13];
        let want = reference(&plane, w, h, &widths);
        for level in [Level::baseline(), Level::new()] {
            let mut got = plane.clone();
            BoxBlur::with_level(level).blur(&mut got, w, h, &widths);
            let err = got
                .iter()
                .zip(&want)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max);
            assert!(err < 1e-5, "max error {err}");
        }
    }

    #[test]
    fn box_blur_keeps_a_flat_image_flat_and_moves_with_its_content() {
        let (w, h) = (40, 30);
        let mut flat = vec![0.25f32; w * h];
        BoxBlur::default().blur(&mut flat, w, h, &[3, 3, 3]);
        assert!(flat.iter().all(|&v| (v - 0.25).abs() < 1e-6));

        // A dot shifted by one pixel blurs to the same shape shifted by one pixel.
        let mut a = vec![0.0f32; w * h];
        let mut b = vec![0.0f32; w * h];
        a[15 * w + 20] = 1.0;
        b[15 * w + 21] = 1.0;
        let mut blur = BoxBlur::default();
        blur.blur(&mut a, w, h, &[13, 13, 13]);
        blur.blur(&mut b, w, h, &[13, 13, 13]);
        for y in 0..h {
            for x in 0..w - 1 {
                assert!((a[y * w + x] - b[y * w + x + 1]).abs() < 1e-6);
            }
        }
    }
}
