//! The finished frame at art resolution: tilt-shift depth of field, a little
//! more colour and contrast, the vignette, and the soft glow of the lights in
//! the air, packed as one RGBA8 texel per art pixel.
//!
//! Every effect is computed per art pixel, so the GPU only scales the art up.
//! The blurs run on the art grid, which is anchored to world pixels; effects
//! tied to the screen (the sharp band, the vignette) are evaluated where the
//! art pixel's centre lands on screen this frame, so they follow a scrolling
//! pixel smoothly.

use fearless_simd::{Level, dispatch, prelude::*};

use crate::scene::rv::CpuSurface;

use super::composite::Planes;
use super::filters::BoxBlur;
use super::glow::Glow;
use super::parallel::ThreadPool;
use super::world::smoothstep;

/// [`Finish::focus`] of the city, and while lyrics are to be read across more of the picture.
pub const FOCUS: (f32, f32) = (0.12, 0.47);
pub const FOCUS_LYRICS: (f32, f32) = (0.27, 0.62);
/// Box widths of the first tilt-shift level (σ ≈ 1.4 art px).
const NEAR_BOXES: [usize; 3] = [3, 3, 3];
/// Further boxes from the first level to the second (σ ≈ 3.1 art px).
const FAR_BOXES: [usize; 2] = [9, 3];

/// Where the art lands on screen this frame.
#[derive(Clone, Copy, Debug)]
pub struct Placement {
    /// Screen size in pixels.
    pub screen: (f32, f32),
    /// Screen pixels per art pixel.
    pub px_scale: f32,
    /// Whole screen pixels the art is shifted by (`floor(frac * px_scale)`).
    pub offset: (f32, f32),
}

impl Placement {
    /// Screen position (`0..1`, left to right) of art column `x`'s centre.
    #[inline]
    pub fn col_x(&self, x: usize) -> f32 {
        ((x as f32 + 0.5) * self.px_scale - self.offset.0) / self.screen.0.max(1.0)
    }

    /// Screen height (`0` = bottom edge, `1` = top edge) of art row `y`'s centre.
    #[inline]
    pub fn row_up(&self, y: usize) -> f32 {
        ((y as f32 + 0.5) * self.px_scale - self.offset.1) / self.screen.1.max(1.0)
    }
}

/// Per-frame switches of [`Picture::finish`].
#[derive(Clone, Copy, Debug)]
pub struct Finish {
    pub night: f32,
    /// Tilt-shift, contrast and vignette (T2 and T3).
    pub tilt_shift: bool,
    /// Where the picture begins to blur and where it is blurred most, from its middle.
    pub focus: (f32, f32),
}

/// Reusable buffers of the finishing stage.
pub struct Picture {
    level: Level,
    /// One blur scratch per colour channel, so the tilt-shift's three
    /// channels blur in parallel without sharing a buffer.
    blurs: [BoxBlur; 3],
    near: Planes,
    far: Planes,
    vignette_x: Vec<f32>,
    /// Finished channels of one row per pool worker, scaled to `0..=255`.
    outs: Vec<[Vec<f32>; 3]>,
}

impl Default for Picture {
    fn default() -> Self {
        Self::with_level(Level::new())
    }
}

/// One row of [`finish_row`]: the colour is `a + (b - a) * mix`.
struct Row<'a> {
    a: [&'a [f32]; 3],
    b: [&'a [f32]; 3],
    mix: f32,
    /// Contrast and vignette.
    grade: bool,
    vignette_x: &'a [f32],
    vignette_y: f32,
    /// The glow in the air, if any.
    air: Option<[&'a [f32]; 3]>,
}

impl Picture {
    /// Use the vector instructions `level` allows (`Level::baseline()` for scalar code).
    pub fn with_level(level: Level) -> Self {
        Self {
            level,
            blurs: std::array::from_fn(|_| BoxBlur::with_level(level)),
            near: Planes::default(),
            far: Planes::default(),
            vignette_x: Vec::new(),
            outs: Vec::new(),
        }
    }

    /// Finish `rgb`, light the air with `glow`, and pack it. The tilt-shift
    /// blurs spread over `pool`'s channels, the finish and pack over its row
    /// bands.
    pub fn finish(
        &mut self,
        rgb: &Planes,
        glow: &Glow,
        place: &Placement,
        fin: &Finish,
        pool: &ThreadPool,
    ) -> CpuSurface {
        let (w, h) = (rgb.w, rgb.h);
        let vig = 0.30 * (1.0 + 0.4 * fin.night);
        if fin.tilt_shift {
            // The sharp middle band reads no blur and `far` only blends in
            // near the top and bottom, so blur just those rows. `t` falls to
            // zero across the middle and rises again, so each set of rows is
            // a prefix and a suffix; `far` also reads `near` within its
            // vertical reach.
            let t = |y: usize| smoothstep(fin.focus.0, fin.focus.1, (place.row_up(y) - 0.52).abs());
            let (mut near_hi, mut near_lo) = (0, h);
            while near_hi < h && t(near_hi) > 0.0 {
                near_hi += 1;
            }
            while near_lo > 0 && t(near_lo - 1) > 0.0 {
                near_lo -= 1;
            }
            let (mut far_hi, mut far_lo) = (0, h);
            while far_hi < h && t(far_hi) >= 0.5 {
                far_hi += 1;
            }
            while far_lo > 0 && t(far_lo - 1) >= 0.5 {
                far_lo -= 1;
            }
            let reach: usize = FAR_BOXES.iter().map(|n| n / 2).sum();
            if far_hi > 0 {
                near_hi = near_hi.max((far_hi + reach).min(h));
            }
            if far_lo < h {
                near_lo = near_lo.min(far_lo.saturating_sub(reach));
            }
            self.near.resize(w, h);
            self.far.resize(w, h);
            let near_bands: &[(usize, usize)] = if near_hi >= near_lo {
                &[(0, h)]
            } else {
                &[(0, near_hi), (near_lo, h)]
            };
            let mut blurs = std::mem::take(&mut self.blurs);
            {
                let near = &mut self.near;
                let mut work: Vec<_> = blurs.iter_mut().zip(near.c.each_mut()).collect();
                pool.par_channels(&mut work, |k, (blur, ch)| {
                    for &(y0, y1) in near_bands {
                        blur.blur_rows(ch, &rgb.c[k], w, h, &NEAR_BOXES, y0..y1);
                    }
                });
            }
            let far_bands: &[(usize, usize)] = if far_hi >= far_lo {
                &[(0, h)]
            } else {
                &[(0, far_hi), (far_lo, h)]
            };
            // `far` reads `near`, so its channels wait for the near pass
            {
                let far = &mut self.far;
                let near = &self.near;
                let mut work: Vec<_> = blurs.iter_mut().zip(far.c.each_mut()).collect();
                pool.par_channels(&mut work, |k, (blur, ch)| {
                    for &(y0, y1) in far_bands {
                        blur.blur_rows(ch, &near.c[k], w, h, &FAR_BOXES, y0..y1);
                    }
                });
            }
            self.blurs = blurs;
            self.vignette_x.clear();
            self.vignette_x
                .extend((0..w).map(|x| (place.col_x(x) - 0.5).powi(2) * vig));
        }

        let (bands, chunk) = pool.row_bands(h);
        let mut outs = std::mem::take(&mut self.outs);
        outs.resize_with(bands, Default::default);
        let level = self.level;
        let near = &self.near;
        let far = &self.far;
        let vignette_x = &self.vignette_x;
        let mut rgba = vec![255u8; w * h * 4];
        let mut work: Vec<_> = outs
            .iter_mut()
            .zip(rgba.chunks_mut(chunk * w * 4))
            .collect();
        pool.par_rows(&mut work, h, |_, (out, dst), y0, y1| {
            for ch in out.iter_mut() {
                ch.resize(w, 0.0);
            }
            for y in y0..y1 {
                let span = y * w..(y + 1) * w;
                let up = place.row_up(y);
                // sharp band across the middle, softening toward the top and bottom;
                // rows at t == 0 never read the blurred planes
                let t = smoothstep(fin.focus.0, fin.focus.1, (up - 0.52).abs());
                let (a, b, mix) = if !fin.tilt_shift || t == 0.0 {
                    (rows(rgb, &span), rows(rgb, &span), 0.0)
                } else if t < 0.5 {
                    (rows(rgb, &span), rows(near, &span), t * 2.0)
                } else {
                    (rows(near, &span), rows(far, &span), t * 2.0 - 1.0)
                };
                let row = Row {
                    a,
                    b,
                    mix,
                    grade: fin.tilt_shift,
                    vignette_x,
                    vignette_y: (up - 0.5).powi(2) * vig,
                    air: glow.on.then(|| rows(&glow.air, &span)),
                };
                dispatch!(level, simd => finish_row(simd, &row, out));
                let dst = &mut dst[(y - y0) * w * 4..(y - y0 + 1) * w * 4];
                for (x, px) in dst.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    px[0] = out[0][x] as u8;
                    px[1] = out[1][x] as u8;
                    px[2] = out[2][x] as u8;
                }
            }
        });
        self.outs = outs;
        CpuSurface {
            width: w as u32,
            height: h as u32,
            rgba,
        }
    }
}

/// Row `span` of each channel of `p`.
fn rows<'a>(p: &'a Planes, span: &std::ops::Range<usize>) -> [&'a [f32]; 3] {
    [0, 1, 2].map(|k| &p.c[k][span.clone()])
}

/// Finish one row into `out` (each channel scaled to `0..=255` and floored).
/// The last vector overlaps the one before it instead of leaving a scalar
/// tail, so every pixel goes through the same instructions wherever the row
/// starts.
#[inline(always)]
fn finish_row<S: Simd>(simd: S, row: &Row<'_>, out: &mut [Vec<f32>; 3]) {
    let n = S::f32s::LEN;
    let w = out[0].len();
    assert!(w >= n, "rows are at least one vector wide");
    let v = |x: f32| S::f32s::splat(simd, x);
    let (zero, one) = (v(0.0), v(1.0));
    let mix = v(row.mix);
    let mut x = 0;
    loop {
        let i = x.min(w - n);
        let ld = |s: &[f32]| S::f32s::from_slice(simd, &s[i..i + n]);
        let mut c = rgb!(k => {
            let a = ld(row.a[k]);
            a + (ld(row.b[k]) - a) * mix
        });
        if row.grade {
            let lum = c[0] * v(0.299) + c[1] * v(0.587) + c[2] * v(0.114);
            let fade = one - (ld(row.vignette_x) + v(row.vignette_y));
            c = rgb!(k => {
                ((lum + (c[k] - lum) * v(1.12)) * v(1.03) - v(0.015))
                    .max(zero)
                    .min(one)
                    * fade
            });
        }
        if let Some(air) = row.air {
            // light the surfaces (multiply keeps their texture) plus a little air glow
            c = rgb!(k => {
                let g = ld(air[k]);
                c[k] * (one + g * v(0.30)) + g * v(0.16)
            });
        }
        for k in 0..3 {
            let q = (c[k].max(zero).min(one) * v(255.0) + v(0.5)).floor();
            q.store_slice(&mut out[k][i..i + n]);
        }
        if i + n >= w {
            break;
        }
        x += n;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planes(w: usize, h: usize, salt: u32, scale: f32) -> Planes {
        let mut p = Planes::default();
        p.resize(w, h);
        for (k, ch) in p.c.iter_mut().enumerate() {
            for (i, v) in ch.iter_mut().enumerate() {
                let r = (i as u32 ^ (k as u32 * 7919 + salt)).wrapping_mul(2_654_435_761) >> 8;
                *v = (r % 1000) as f32 / 1000.0 * scale;
            }
        }
        p
    }

    /// The vector kernel matches the plain formulas to within one 8-bit step,
    /// on every tier's path.
    #[test]
    fn finish_matches_the_plain_formulas() {
        let (w, h) = (101, 37);
        let rgb = planes(w, h, 1, 1.0);
        let place = Placement {
            screen: (303.0, 111.0),
            px_scale: 3.0,
            offset: (1.0, 2.0),
        };
        for (tilt_shift, air_on) in [(true, true), (false, true), (true, false)] {
            let fin = Finish {
                night: 0.8,
                tilt_shift,
                focus: FOCUS,
            };
            let mut glow = Glow::default();
            glow.on = air_on;
            glow.air = planes(w, h, 2, 0.9);
            let surf = Picture::default().finish(&rgb, &glow, &place, &fin, &ThreadPool::new(1));

            // reference: the same blurs, then the formulas per pixel
            let mut blur = BoxBlur::default();
            let mut near = Planes::default();
            near.copy_from(&rgb);
            let mut far = Planes::default();
            for ch in &mut near.c {
                blur.blur(ch, w, h, &NEAR_BOXES);
            }
            far.copy_from(&near);
            for ch in &mut far.c {
                blur.blur(ch, w, h, &FAR_BOXES);
            }
            let vig = 0.30 * (1.0 + 0.4 * fin.night as f64);
            let mut worst = 0i32;
            for y in 0..h {
                let up = place.row_up(y) as f64;
                let t = smoothstep(FOCUS.0, FOCUS.1, (up as f32 - 0.52).abs()) as f64;
                for x in 0..w {
                    let i = y * w + x;
                    let at = |p: &Planes| [0, 1, 2].map(|k| p.c[k][i] as f64);
                    let mut c = at(&rgb);
                    if tilt_shift {
                        let (a, b, m) = if t < 0.5 {
                            (at(&rgb), at(&near), t * 2.0)
                        } else {
                            (at(&near), at(&far), t * 2.0 - 1.0)
                        };
                        c = [0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * m);
                        let lum = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
                        let fade = 1.0
                            - ((place.col_x(x) as f64 - 0.5).powi(2) + (up - 0.5).powi(2)) * vig;
                        c = c.map(|v| {
                            ((lum + (v - lum) * 1.12) * 1.03 - 0.015).clamp(0.0, 1.0) * fade
                        });
                    }
                    if air_on {
                        let g = at(&glow.air);
                        c = [0, 1, 2].map(|k| c[k] * (1.0 + g[k] * 0.30) + g[k] * 0.16);
                    }
                    for (k, ch) in c.into_iter().enumerate() {
                        let want = (ch.clamp(0.0, 1.0) * 255.0 + 0.5).floor() as i32;
                        let got = surf.rgba[i * 4 + k] as i32;
                        worst = worst.max((want - got).abs());
                    }
                    assert_eq!(surf.rgba[i * 4 + 3], 255);
                }
            }
            assert!(worst <= 1, "tilt {tilt_shift} air {air_on}: off by {worst}");
        }
    }
}
