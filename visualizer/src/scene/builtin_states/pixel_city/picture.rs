//! The finished frame at art resolution: tilt-shift depth of field, a little
//! more colour and contrast, the vignette, and the soft glow tail of every
//! light, packed as one RGBA8 texel per art pixel.
//!
//! Every effect is computed per art pixel, so the GPU only scales the art up.
//! The blurs run on the art grid, which is anchored to world pixels; effects
//! tied to the screen (the sharp band, the vignette) are evaluated where the
//! art pixel's centre lands on screen this frame, so they follow a scrolling
//! pixel smoothly.

use crate::scene::rv::CpuSurface;

use super::composite::Planes;
use super::filters::BoxBlur;
use super::world::smoothstep;

/// Box widths of the first tilt-shift level (σ ≈ 1.4 art px).
const NEAR_BOXES: [usize; 3] = [3, 3, 3];
/// Further boxes from the first level to the second (σ ≈ 3.1 art px).
const FAR_BOXES: [usize; 2] = [9, 3];
/// Box widths of the glow tail (σ ≈ 6.5 art px).
const GLOW_BOXES: [usize; 3] = [13, 13, 13];

/// Entries of the `1 - exp(-5 L)` table over `L` in `[0, GLOW_LUT_MAX]`.
const GLOW_LUT_LEN: usize = 2048;
const GLOW_LUT_MAX: f32 = 2.5;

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
    /// Strength of the glow tail (`0` = none).
    pub glow: f32,
}

/// Reusable buffers of the finishing stage.
pub struct Picture {
    blur: BoxBlur,
    near: Planes,
    far: Planes,
    glow_lut: Vec<f32>,
    vignette_x: Vec<f32>,
}

impl Default for Picture {
    fn default() -> Self {
        let glow_lut = (0..GLOW_LUT_LEN)
            .map(|i| 1.0 - (-5.0 * GLOW_LUT_MAX * i as f32 / (GLOW_LUT_LEN - 1) as f32).exp())
            .collect();
        Self {
            blur: BoxBlur::default(),
            near: Planes::default(),
            far: Planes::default(),
            glow_lut,
            vignette_x: Vec::new(),
        }
    }
}

impl Picture {
    /// `1 - exp(-5 L)`: a lone window still gets a visible halo, while a whole
    /// lit district levels off instead of washing out.
    #[inline]
    fn glow_curve(&self, l: f32) -> f32 {
        let t = (l.max(0.0) * ((GLOW_LUT_LEN - 1) as f32 / GLOW_LUT_MAX)).min((GLOW_LUT_LEN - 1) as f32);
        let i = (t as usize).min(GLOW_LUT_LEN - 2);
        let f = t - i as f32;
        self.glow_lut[i] + (self.glow_lut[i + 1] - self.glow_lut[i]) * f
    }

    /// Finish `rgb` and pack it. `light` is the light map; it is blurred in place.
    pub fn finish(
        &mut self,
        rgb: &Planes,
        light: &mut Planes,
        place: &Placement,
        fin: &Finish,
    ) -> CpuSurface {
        let (w, h) = (rgb.w, rgb.h);
        if fin.tilt_shift {
            self.near.copy_from(rgb);
            for ch in &mut self.near.c {
                self.blur.blur(ch, w, h, &NEAR_BOXES);
            }
            self.far.copy_from(&self.near);
            for ch in &mut self.far.c {
                self.blur.blur(ch, w, h, &FAR_BOXES);
            }
            let vig = 0.30 * (1.0 + 0.4 * fin.night);
            self.vignette_x.clear();
            self.vignette_x
                .extend((0..w).map(|x| (place.col_x(x) - 0.5).powi(2) * vig));
        }
        let glow = fin.glow > 0.0;
        if glow {
            for ch in &mut light.c {
                self.blur.blur(ch, w, h, &GLOW_BOXES);
            }
        }
        let glow_k = 0.42 * fin.glow;

        let mut rgba = vec![255u8; w * h * 4];
        for y in 0..h {
            let up = place.row_up(y);
            // sharp band across the middle, softening toward the top and bottom
            let t = smoothstep(0.12, 0.47, (up - 0.52).abs());
            let vig_y = (up - 0.5).powi(2) * 0.30 * (1.0 + 0.4 * fin.night);
            for x in 0..w {
                let i = y * w + x;
                let mut c = rgb.get(i);
                if fin.tilt_shift {
                    let near = self.near.get(i);
                    c = if t < 0.5 {
                        mix(c, near, t * 2.0)
                    } else {
                        mix(near, self.far.get(i), t * 2.0 - 1.0)
                    };
                    let lum = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
                    let fade = 1.0 - (self.vignette_x[x] + vig_y);
                    c = c.map(|v| ((lum + (v - lum) * 1.12) * 1.03 - 0.015).clamp(0.0, 1.0) * fade);
                }
                if glow {
                    let l = light.get(i);
                    c = [
                        c[0] + self.glow_curve(l[0]) * glow_k,
                        c[1] + self.glow_curve(l[1]) * glow_k,
                        c[2] + self.glow_curve(l[2]) * glow_k,
                    ];
                }
                let o = i * 4;
                for (k, v) in c.into_iter().enumerate() {
                    rgba[o + k] = (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                }
            }
        }
        CpuSurface {
            width: w as u32,
            height: h as u32,
            rgba,
        }
    }
}

#[inline]
fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}
