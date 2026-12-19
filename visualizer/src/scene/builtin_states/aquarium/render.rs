//! 16-pass pixel-art aquarium software rasterizer, procedural swaying flora,
//! half-resolution multi-ramp lighting, caustics, god rays, and bottom-up
//! `CpuSurface` packing.
//!
//! Ported 1:1 from `e6_render.js` with zero global mutable state and
//! deterministic instance-owned RNG and caches.

use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::sync::Arc;

use fearless_simd::Level;

use crate::scene::rv::CpuSurface;

use super::compose::{
    ComposeInputs, compose_to_surface, draw_sky_parallel, fast_sin_cos_f64, fast_sin_f64,
    kelp_width_sin_f64,
};
use super::core::{
    BiomeId, GradId, HangSpec, LightColor, PlantKind, SpecialKind, Spr, bayer, clamp, dark_mul,
    fbm1, glow_pts, grad_for, hash2, hsl, lerp, mixc, pk, rgb_arr, ridge1, sstep, unpk, vn1, vn2,
};
use super::creatures::{FishKind, make_puffed};
use super::world::{
    Aquarium, COL_RING, COL_RING_MASK, GRAD_STOPS, PartKind, Particle, PointLight, RidgeColKey,
    SpecialCreature, SpecialSprites, WorldObj, hash_str,
};

#[inline]
fn jelly_grad(h: f64) -> GradId {
    let hh = h.rem_euclid(360.0);
    if (160.0..235.0).contains(&hh) {
        GradId::Bio
    } else if (235.0..285.0).contains(&hh) {
        GradId::Crystal
    } else if (70.0..160.0).contains(&hh) {
        GradId::Moss
    } else {
        GradId::Rose
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LayerList {
    Mid,
    Back,
}

impl Aquarium {
    // ------------------------------------------------------------------ primitives
    #[inline]
    pub fn px(&mut self, x: f64, y: f64, c: u32, f: u8, l: u8) {
        let xi = x as i32;
        let yi = y as i32;
        if xi < 0 || yi < 0 || (xi as usize) >= self.w || (yi as usize) >= self.h {
            return;
        }
        let i = (yi as usize) * self.w + (xi as usize);
        self.col[i] = c;
        self.fog[i] = f;
        self.lit[i] = l;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn blit(
        &mut self,
        s: &Spr,
        x0: i32,
        y0: i32,
        fv: u8,
        g: f64,
        sway: f64,
        dark: f64,
        jelly: bool,
    ) {
        let w = self.w;
        let h = self.h;
        let sw = s.w;
        let sh = s.h;
        let hh = (sh as f64 * g).round() as i32;
        if hh <= 0 || sw == 0 || sh == 0 {
            return;
        }
        let nk = self.night_k;
        let fgd = self.fg_draw;
        let jf = fv.saturating_add(120);
        let sl = s.lit.as_deref();
        let sfa = s.fa.as_deref();
        let snp = s.npx.as_deref();
        let sal = s.al.as_deref();
        let wi = w as i32;
        let hi = h as i32;

        // Fast path for standard opaque sprites (no night-swap, no alpha, no jelly, g=1, sway=0).
        if snp.is_none() && sal.is_none() && !jelly && (g - 1.0).abs() < f64::EPSILON && sway == 0.0
        {
            let r_start = (-y0).max(0) as usize;
            let r_end = (hi - y0).min(sh as i32).max(0) as usize;
            let c_start = (-x0).max(0) as usize;
            let c_end = (wi - x0).min(sw as i32).max(0) as usize;
            if r_start >= r_end || c_start >= c_end {
                return;
            }
            if fgd {
                let bx0 = (x0 + c_start as i32) as usize;
                let bx1 = (x0 + c_end as i32 - 1) as usize;
                let by0 = (y0 + r_start as i32) as usize;
                let by1 = (y0 + r_end as i32 - 1) as usize;
                if bx0 < self.fg_min_x {
                    self.fg_min_x = bx0;
                }
                if bx1 > self.fg_max_x {
                    self.fg_max_x = bx1;
                }
                if by0 < self.fg_min_y {
                    self.fg_min_y = by0;
                }
                if by1 > self.fg_max_y {
                    self.fg_max_y = by1;
                }
            }
            let col = &mut self.col;
            let fog = &mut self.fog;
            let lit = &mut self.lit;
            let fgm = &mut self.fgm;

            if dark == 0.0 && !fgd {
                match (sfa, sl) {
                    (None, None) => {
                        for r in r_start..r_end {
                            let sy = (y0 + r as i32) as usize;
                            let so = r * sw;
                            let ro = sy * w;
                            let src = &s.px[so..so + sw];
                            let dst_c = &mut col[ro..ro + w];
                            let dst_f = &mut fog[ro..ro + w];
                            let dst_l = &mut lit[ro..ro + w];
                            for (c, &p) in src.iter().enumerate().take(c_end).skip(c_start) {
                                if p == 0 {
                                    continue;
                                }
                                let x = (x0 + c as i32) as usize;
                                dst_c[x] = p;
                                dst_f[x] = fv;
                                dst_l[x] = 0;
                            }
                        }
                    }
                    (None, Some(sl_v)) => {
                        for r in r_start..r_end {
                            let sy = (y0 + r as i32) as usize;
                            let so = r * sw;
                            let ro = sy * w;
                            let src = &s.px[so..so + sw];
                            let src_l = &sl_v[so..so + sw];
                            let dst_c = &mut col[ro..ro + w];
                            let dst_f = &mut fog[ro..ro + w];
                            let dst_l = &mut lit[ro..ro + w];
                            for c in c_start..c_end {
                                let p = src[c];
                                if p == 0 {
                                    continue;
                                }
                                let x = (x0 + c as i32) as usize;
                                dst_c[x] = p;
                                dst_f[x] = fv;
                                dst_l[x] = src_l[c];
                            }
                        }
                    }
                    (Some(fa_v), None) => {
                        for r in r_start..r_end {
                            let sy = (y0 + r as i32) as usize;
                            let so = r * sw;
                            let ro = sy * w;
                            let src = &s.px[so..so + sw];
                            let src_fa = &fa_v[so..so + sw];
                            let dst_c = &mut col[ro..ro + w];
                            let dst_f = &mut fog[ro..ro + w];
                            let dst_l = &mut lit[ro..ro + w];
                            for c in c_start..c_end {
                                let p = src[c];
                                if p == 0 {
                                    continue;
                                }
                                let x = (x0 + c as i32) as usize;
                                dst_c[x] = p;
                                let fa = src_fa[c];
                                dst_f[x] = if fa != 0 { fv.saturating_add(fa) } else { fv };
                                dst_l[x] = 0;
                            }
                        }
                    }
                    (Some(fa_v), Some(sl_v)) => {
                        for r in r_start..r_end {
                            let sy = (y0 + r as i32) as usize;
                            let so = r * sw;
                            let ro = sy * w;
                            let src = &s.px[so..so + sw];
                            let src_fa = &fa_v[so..so + sw];
                            let src_l = &sl_v[so..so + sw];
                            let dst_c = &mut col[ro..ro + w];
                            let dst_f = &mut fog[ro..ro + w];
                            let dst_l = &mut lit[ro..ro + w];
                            for c in c_start..c_end {
                                let p = src[c];
                                if p == 0 {
                                    continue;
                                }
                                let x = (x0 + c as i32) as usize;
                                dst_c[x] = p;
                                let fa = src_fa[c];
                                dst_f[x] = if fa != 0 { fv.saturating_add(fa) } else { fv };
                                dst_l[x] = src_l[c];
                            }
                        }
                    }
                }
            } else {
                for r in r_start..r_end {
                    let sy = (y0 + r as i32) as usize;
                    let so = r * sw;
                    let ro = sy * w;
                    for c in c_start..c_end {
                        let p = s.px[so + c];
                        if p == 0 {
                            continue;
                        }
                        let x = (x0 + c as i32) as usize;
                        let i = ro + x;
                        col[i] = if dark != 0.0 { dark_mul(p, dark) } else { p };
                        fog[i] = match sfa {
                            Some(fa) if fa[so + c] != 0 => fv.saturating_add(fa[so + c]),
                            _ => fv,
                        };
                        lit[i] = sl.map_or(0, |v| v[so + c]);
                        if fgd {
                            fgm[i] = 1;
                        }
                    }
                }
            }
            return;
        }

        let y_base = y0 + sh as i32 - hh;
        let r_start = (-y_base).max(0);
        let r_end = (hi - y_base).min(hh).max(0);
        if r_start >= r_end {
            return;
        }
        if fgd {
            let by0 = (y_base + r_start) as usize;
            let by1 = (y_base + r_end - 1) as usize;
            let bx0 = (x0 - sway.abs().ceil() as i32).max(0) as usize;
            let bx1 = ((x0 + sw as i32 + sway.abs().ceil() as i32).min(wi) - 1).max(0) as usize;
            if bx0 <= bx1 {
                if bx0 < self.fg_min_x {
                    self.fg_min_x = bx0;
                }
                if bx1 > self.fg_max_x {
                    self.fg_max_x = bx1;
                }
                if by0 < self.fg_min_y {
                    self.fg_min_y = by0;
                }
                if by1 > self.fg_max_y {
                    self.fg_max_y = by1;
                }
            }
        }
        let unit_g = (g - 1.0).abs() < f64::EPSILON;
        let sh_over_hh = sh as f64 / hh as f64;
        let inv_sh = 1.0 / sh as f64;

        for r in r_start..r_end {
            let syu = (y_base + r) as usize;
            let srow = if unit_g {
                r as usize
            } else {
                ((r as f64 * sh_over_hh).floor() as usize).min(sh - 1)
            };
            let off = if sway != 0.0 {
                let u = 1.0 - srow as f64 * inv_sh;
                (sway * u * u).round() as i32
            } else {
                0
            };
            let x_row0 = x0 + off;
            let c_start = (-x_row0).max(0) as usize;
            let c_end = (wi - x_row0).min(sw as i32).max(0) as usize;
            if c_start >= c_end {
                continue;
            }
            let so = srow * sw;
            let ro = syu * w;
            for c in c_start..c_end {
                let p = s.px[so + c];
                if p == 0 {
                    continue;
                }
                let xu = (x_row0 + c as i32) as usize;
                let i = ro + xu;
                let mut l_val = sl.map_or(0.0, |v| f64::from(v[so + c]));
                let mut q = p;
                if let Some(npx) = snp {
                    let n = npx[so + c];
                    if n != 0 {
                        q = if nk > 0.02 { mixc(p, n, nk) } else { p };
                        l_val *= nk;
                    }
                }
                let l_u8 = l_val.round().clamp(0.0, 255.0) as u8;
                if let Some(al) = sal
                    && al[so + c] < 255
                {
                    let a = f64::from(al[so + c]) / 255.0;
                    let src = if dark != 0.0 { dark_mul(q, dark) } else { q };
                    self.col[i] = mixc(self.col[i], src, a);
                    self.fog[i] = (f64::from(self.fog[i]) * (1.0 - a) + f64::from(fv) * a)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                    let prev_l = (f64::from(self.lit[i]) * (1.0 - a)).round() as u8;
                    self.lit[i] = prev_l.max(l_u8);
                    if fgd {
                        self.fgm[i] = 1;
                    }
                    continue;
                }
                self.col[i] = if dark != 0.0 { dark_mul(q, dark) } else { q };
                let fa_val = sfa.map_or(0, |v| v[so + c]);
                if fa_val != 0 {
                    self.fog[i] = fv.saturating_add(fa_val);
                } else {
                    self.fog[i] = if jelly {
                        if l_u8 > 150 { fv } else { jf }
                    } else {
                        fv
                    };
                }
                self.lit[i] = l_u8;
                if fgd {
                    self.fgm[i] = 1;
                }
            }
        }
    }

    pub fn shine_spr(&mut self, s: &Spr, x0: i32, y0: i32, k: f64, right: bool) {
        if k < 0.02 {
            return;
        }
        let w = self.w;
        let h = self.h;
        let sw = s.w;
        let sh = s.h;
        let sfa = s.fa.as_deref();
        let tint: u32 = if self.night_k > 0.5 {
            0xFFFF_F0DC
        } else {
            0xFFE6_F6FF
        };
        let top = (sh as f64 * 0.22).round() as usize;
        let bot = ((sh as f64 * 0.62).round() as usize).min(sh.saturating_sub(1));
        let mid = (top + bot) as f64 * 0.5;
        let hw = (bot.saturating_sub(top)) as f64 * 0.5 + 0.5;
        let wi = w as i32;
        let hi = h as i32;

        for r in top..=bot {
            let sy = y0 + r as i32;
            if sy < 0 || sy >= hi {
                continue;
            }
            let bv = 1.0 - (r as f64 + 0.5 - mid - hw * 0.25).abs() / (hw * 1.25);
            if bv <= 0.0 {
                continue;
            }
            for c in 0..sw {
                let idx_s = r * sw + c;
                if s.px[idx_s] == 0 || sfa.is_some_and(|v| v[idx_s] > 30) {
                    continue;
                }
                let x = x0 + c as i32;
                if x < 0 || x >= wi {
                    continue;
                }
                let u = if right {
                    c as f64 / sw as f64
                } else {
                    1.0 - c as f64 / sw as f64
                };
                let hv = if u < 0.12 {
                    u / 0.12
                } else {
                    (0.25 + u).min(1.0)
                };
                let a = k * bv * hv;
                if a < 0.04 {
                    continue;
                }
                let i = (sy as usize) * w + (x as usize);
                self.col[i] = mixc(self.col[i], tint, a.min(0.55));
                let l_val = (a * 170.0).round().clamp(0.0, 255.0) as u8;
                if l_val > self.lit[i] {
                    self.lit[i] = l_val;
                }
            }
        }
    }

    pub fn light(&mut self, x: f64, y: f64, mut r: f64, grad: GradId, mut i: f64) {
        if i < 0.02 || r < 2.0 {
            return;
        }
        if r > 22.0 {
            i *= 22.0 / r;
            r = 22.0;
        }
        if x < -r || x > self.w as f64 + r || y < -r || y > self.h as f64 + r {
            return;
        }
        self.lights.push(PointLight { x, y, r, grad, i });
    }

    pub fn sprite_glow(&mut self, s: &mut Spr, x0: f64, y0: f64, k: f64, fb: bool) {
        if s.glow_pts.is_none() {
            s.glow_pts = Some(glow_pts(s));
        }
        let gpts = s.glow_pts.as_deref().unwrap_or(&[]);
        if !gpts.is_empty() {
            for p in gpts {
                self.light(x0 + p.x, y0 + p.y, p.r, p.g, k * p.w);
            }
        } else if fb {
            for l in &s.lights {
                self.light(x0 + l.x, y0 + l.y, l.r.min(16.0), l.c.to_grad(), l.i * k);
            }
        }
    }

    pub fn splat_lights(&mut self) {
        if self.lights.is_empty() {
            self.lm_has_light = false;
            return;
        }
        let lw = self.lw;
        let lh = self.lh;
        let mut any = false;
        for pl in &self.lights {
            let cx = (pl.x * 0.5 + 1.0) as f32;
            let cy = (pl.y * 0.5 + 1.0) as f32;
            let rr = (pl.r * 0.5) as f32;
            let lut = &self.caches.grad_lut[pl.grad.index()];
            let intensity = (pl.i * 4.2) as f32;
            let r2 = rr * rr;
            if r2 <= 1e-6 {
                continue;
            }
            let s = 63.0f32 / r2;
            let x0 = (cx - rr).floor().max(0.0) as usize;
            let x1 = ((cx + rr).ceil() as isize).min(lw as isize - 1);
            let y0 = (cy - rr).floor().max(0.0) as usize;
            let y1 = ((cy + rr).ceil() as isize).min(lh as isize - 1);
            if x1 < 0 || y1 < 0 {
                continue;
            }
            let x1 = x1 as usize;
            let y1 = y1 as usize;
            any = true;
            for y in y0..=y1 {
                if x0 < self.lm_row_x0[y] {
                    self.lm_row_x0[y] = x0;
                }
                if x1 > self.lm_row_x1[y] {
                    self.lm_row_x1[y] = x1;
                }
                let dy = y as f32 - cy;
                let dy2 = dy * dy;
                let row = y * lw;
                for x in x0..=x1 {
                    let dx = x as f32 - cx;
                    let d = dx * dx + dy2;
                    if d >= r2 {
                        continue;
                    }
                    let q = (((d * s) as usize).min(63)) * 3;
                    let o = row + x;
                    self.lm_r[o] += lut[q] * intensity;
                    self.lm_g[o] += lut[q + 1] * intensity;
                    self.lm_b[o] += lut[q + 2] * intensity;
                }
            }
        }
        self.lm_has_light = any;
    }

    // ------------------------------------------------------------------ per-frame setup
    pub fn prep(&mut self) {
        let w = self.w;
        let h = self.h;
        let cam = self.cam_x;
        let tod = self.tod;
        let t = self.time;
        let cave_idx = BiomeId::Cave.index();

        for x in 0..w {
            let wx = cam + x as f64;
            let (a, b, k) = self.biome_at(wx);
            self.c_a[x] = a as u8;
            self.c_b[x] = b as u8;
            self.c_t[x] = k as f32;
            let cave_w =
                (if a == cave_idx { 1.0 - k } else { 0.0 }) + (if b == cave_idx { k } else { 0.0 });
            let cov = sstep(0.15, 0.85, cave_w);
            self.c_cover[x] = cov as f32;
            let sun_a = self.biomes[a].sun;
            let sun_b = self.biomes[b].sun;
            let sun_v =
                (lerp(sun_a, sun_b, k) * (1.0 - cov * 0.82)).max(cov * (0.3 + 0.25 * tod.w.night));
            self.c_sun[x] = sun_v as f32;
            self.c_tint_r[x] = lerp(self.biomes[a].water[0], self.biomes[b].water[0], k) as f32;
            self.c_tint_g[x] = lerp(self.biomes[a].water[1], self.biomes[b].water[1], k) as f32;
            self.c_tint_b[x] = lerp(self.biomes[a].water[2], self.biomes[b].water[2], k) as f32;
            self.g_top[x] = self.ground_y(wx) as i16;
            self.ceil[x] = if cov <= 0.001 {
                -1
            } else {
                self.ceil_y(wx) as i16
            };
            self.g_form[x] = self.form_at_cached(wx) as f32;
        }

        self.push.fill(0.0);
        for &tw in &self.waves {
            let age = t - tw;
            if !(0.0..=1.8).contains(&age) {
                continue;
            }
            let xf = age * 330.0 - 30.0;
            let amp = (-age * 1.5).exp();
            let x0 = (xf - 80.0).floor().max(0.0) as usize;
            let x1 = ((xf + 30.0).ceil() as isize).min(w as isize - 1);
            if x1 < 0 {
                continue;
            }
            for (x, push) in self.push[..=x1 as usize].iter_mut().enumerate().skip(x0) {
                let d = (x as f64 - xf) / 28.0;
                let w_val = if d > 0.0 {
                    (-d * d * 1.3).exp()
                } else {
                    (-d * d * 0.45).exp()
                };
                *push += (amp * w_val) as f32;
            }
        }

        let ys = f64::from(self.y_surf);
        let span = (h as f64 - ys).max(1.0);
        self.sun_n = [tod.sun[0] / 255.0, tod.sun[1] / 255.0, tod.sun[2] / 255.0];
        for y in 0..h {
            let d = clamp((y as f64 - ys) / span, 0.0, 1.0);
            let dw = d.powf(0.8);
            let da = d.powf(0.9);
            for c in 0..3 {
                self.row_water[y * 3 + c] = lerp(tod.w_t[c], tod.w_d[c], dw) as f32;
                self.row_amb[y * 3 + c] = (lerp(tod.amb_t, tod.amb_b, da) * self.sun_n[c]) as f32;
            }
            self.row_ray[y] =
                (tod.ray * (1.0 - d).powf(1.25) * (0.9 + self.kick * 0.6 + self.acc * 0.3)) as f32;
            self.row_caus[y] = (tod.caus * (1.0 - d * 0.65)) as f32;
            self.wob[y] = ((y as f64 * 0.21 + t * 1.3).sin() * 0.9).round() as i8;
        }
        self.night_k = clamp(tod.glow * 1.15, 0.0, 1.0);
        self.glow_n = tod.glow * (1.0 + self.acc * 0.25);
        self.glow_a = 0.32 + 0.68 * tod.glow;
    }

    // ------------------------------------------------------------------ main render entry
    pub fn render_to_surface(&mut self) -> CpuSurface {
        let cam_raw = self.cam_x;
        self.cam_x = cam_raw.floor();
        let surf = self.render_frame_to_surface();
        self.cam_x = cam_raw;
        surf
    }

    pub fn render_frame_to_surface(&mut self) -> CpuSurface {
        self.prep();
        self.rf += 1;
        self.fog.fill(255);
        self.lit.fill(0);
        self.clear_fgm();
        self.clear_lightmap();
        self.lights.clear();

        self.draw_sky();
        self.draw_toon_curls();
        self.draw_ridge(0);
        self.draw_layer_objs(LayerList::Mid, 0.4, 160, 1);
        self.draw_ridge(1);
        self.ground_glow(LayerList::Mid, 1);
        self.draw_shoals();
        self.draw_whales();
        self.draw_layer_objs(LayerList::Back, 0.7, 92, 2);
        self.draw_ridge(2);
        self.ground_glow(LayerList::Back, 2);
        self.draw_fish(0.0, 0.92);
        self.draw_objs(0);
        self.draw_ground();
        self.draw_objs(1);
        self.draw_specials();
        self.draw_fish(0.92, 9.0);
        self.draw_ceiling();
        self.draw_particles();
        self.draw_fg();
        self.splat_lights();
        self.compose_surface()
    }

    // ------------------------------------------------------------------ sky / surface
    pub fn draw_sky(&mut self) {
        let w = self.w;
        let h = self.h;
        let tod = self.tod;
        let band_h = ((h as f64 * 0.26).round() as usize).min(h);
        let top = [tod.w_t[0] as f32, tod.w_t[1] as f32, tod.w_t[2] as f32];
        let sun = [tod.sun[0] as f32, tod.sun[1] as f32, tod.sun[2] as f32];
        let night = tod.w.night as f32;
        let kb = (self.kick * 0.3 + self.acc * 0.18) as f32;
        draw_sky_parallel(
            w,
            band_h,
            top,
            sun,
            night,
            kb,
            self.time as f32,
            self.cam_x as f32,
            &self.c_tint_r,
            &self.c_tint_g,
            &self.c_tint_b,
            &self.bayer_rows,
            self.caus,
            &mut self.col,
            &mut self.fog,
            &mut self.lit,
            self.level,
            &self.pool,
        );
        self.surf.fill(0);
    }

    pub fn draw_toon_curls(&mut self) {
        let w = self.w;
        let h = self.h;
        let wf = w as f64;
        let hf = h as f64;
        let t = self.time;
        let cam = self.cam_x * 0.2;
        if self.weight_of(self.cam_x + wf * 0.5, 9) < 0.02
            && self.weight_of(self.cam_x, 9) < 0.02
            && self.weight_of(self.cam_x + wf, 9) < 0.02
        {
            return;
        }
        const CW: f64 = 105.0;
        let c0 = ((cam - 40.0) / CW).floor() as i32;
        let c1 = ((cam + wf + 40.0) / CW).floor() as i32;
        const PAL: [[i32; 3]; 6] = [
            [255, 120, 190],
            [120, 230, 255],
            [255, 225, 110],
            [170, 140, 255],
            [130, 240, 170],
            [255, 255, 255],
        ];
        for c in c0..=c1 {
            let h1 = hash2(c, 3, 77);
            let h2 = hash2(c, 5, 77);
            let h3 = hash2(c, 7, 77);
            if h3 < 0.25 {
                continue;
            }
            let cx = f64::from(c) * CW + CW * (0.2 + 0.6 * h1) - cam;
            let cy = hf * (0.33 + 0.12 * h2) + (t * 0.3 + f64::from(c)).sin() * 3.0;
            let k = self.weight_of(self.cam_x + clamp(cx, 0.0, wf - 1.0), 9);
            if k < 0.05 {
                continue;
            }
            let pc = PAL[((hash2(c, 9, 77) * PAL.len() as f64) as usize).min(PAL.len() - 1)];
            let cc = pk(pc[0], pc[1], pc[2]);
            let rad = 8.0 + 10.0 * hash2(c, 11, 77);
            let ring = h3 < 0.45;

            let mut dot = |x: f64, y: f64| {
                let xi = x.round() as i32;
                let yi = y.round() as i32;
                if yi < 0 || (yi as usize) >= h {
                    return;
                }
                for q in 0..2 {
                    let xx = xi + q;
                    if xx < 0 || (xx as usize) >= w {
                        continue;
                    }
                    let i = (yi as usize) * w + (xx as usize);
                    if self.fog[i] < 255 || bayer(xx as usize, yi as usize) > k {
                        continue;
                    }
                    self.col[i] = cc;
                    self.fog[i] = 125;
                    self.lit[i] = 60;
                }
            };

            if ring {
                let n = (rad * 7.0).ceil() as usize;
                for j in 0..n {
                    let a = j as f64 / n as f64 * TAU;
                    dot(cx + a.cos() * rad * 0.6, cy + a.sin() * rad * 0.6);
                }
                dot(cx - rad * 0.25, cy - rad * 0.3);
            } else {
                let turn = if h1 < 0.5 { 1.0 } else { -1.0 };
                let n = 160usize;
                for j in 0..n {
                    let u = j as f64 / n as f64;
                    let a = u * 3.4 * PI;
                    let r = rad * (0.12 + 0.88 * u);
                    dot(
                        cx + turn * (a + t * 0.05).cos() * r,
                        cy + (a + t * 0.05).sin() * r * 0.85,
                    );
                }
                let a1 = 3.4 * PI + t * 0.05;
                let ex = cx + turn * a1.cos() * rad;
                let ey = cy + a1.sin() * rad * 0.85;
                for j in 0..30 {
                    let u = j as f64 / 30.0;
                    dot(
                        ex + turn * u * rad * 1.4,
                        ey + (u * 5.0).sin() * rad * 0.18 + u * rad * 0.1,
                    );
                }
            }
        }
    }

    // ------------------------------------------------------------------ ridges
    #[inline]
    fn soft_ridge(x: f64, sd: u32) -> f64 {
        let r = ridge1(x, sd, 4);
        1.05 - ((1.0 - r) * (1.0 - r) + 0.02).sqrt()
    }

    pub fn ridge_y(&self, li: usize, lx: f64, sx: f64) -> f64 {
        let hf = self.h as f64;
        let s = self.seed % 977;
        let k = (sx as i32).clamp(0, self.w.saturating_sub(1) as i32) as usize;
        let a = usize::from(self.c_a[k]);
        let b = usize::from(self.c_b[k]);
        let t = f64::from(self.c_t[k]);
        let drop = lerp(self.biomes[a].drop, self.biomes[b].drop, t);
        let e = lerp(self.biomes[a].amp, self.biomes[b].amp, t) * 2.4 + 0.3;
        if li == 0 {
            let e0 = e.max(0.8);
            let v = 0.45 * fbm1(lx / 210.0, s + 1, 3)
                + 0.5 * Self::soft_ridge(lx / 90.0, s + 11)
                + 0.06 * fbm1(lx / 14.0, s + 12, 2);
            return hf * (0.6 + drop * 0.6) - hf * 0.34 * e0 * v;
        }
        if li == 1 {
            return hf * (0.7 + drop * 0.8)
                - hf * 0.26
                    * e
                    * (0.85 * Self::soft_ridge(lx / 120.0, s + 2)
                        + 0.15 * fbm1(lx / 25.0, s + 5, 2));
        }
        hf * (0.8 + drop) - hf * 0.16 * e * fbm1(lx / 70.0, s + 3, 4)
    }

    #[inline]
    pub fn pick_b(&self, x: usize, wx: f64, y: usize) -> usize {
        let t = f64::from(self.c_t[x]);
        if t <= 0.001 {
            return usize::from(self.c_a[x]);
        }
        if t >= 0.999 {
            return usize::from(self.c_b[x]);
        }
        if vn2(wx * 0.11, y as f64 * 0.2, 77) * 0.75 + bayer(wx as i32 as usize, y) * 0.25 < t {
            usize::from(self.c_b[x])
        } else {
            usize::from(self.c_a[x])
        }
    }

    pub fn draw_ridge(&mut self, li: usize) {
        let w = self.w;
        let h = self.h;
        if w == 0 || h == 0 {
            return;
        }
        let par = [0.15, 0.4, 0.7][li];
        let fv = [215u8, 160u8, 92u8][li];
        let cam = (self.cam_x * par).round();
        let cam_i = cam as i32;
        let hf = h as f64;
        let bypass = self.bypass_col_cache;
        let seed = (li * 13 + 5) as u32;

        if bypass {
            for x in 0..w {
                let wx = cam + x as f64;
                let top =
                    (self.ridge_y(li, wx, x as f64).round() as i32).clamp(0, h as i32) as usize;
                let bi = self.pick_b(x, wx, top);
                let rp0 = self.biomes[bi].rock[0];
                let rp1 = self.biomes[bi].rock[1];
                let rp2 = self.biomes[bi].rock[2];
                let rp3 = self.biomes[bi].rock[3];
                let rp4 = self.biomes[bi].rock[4];
                for y in top..h {
                    let i = y * w + x;
                    let d = y - top;
                    let n = vn2(wx * 0.06, y as f64 * 0.09, seed);
                    let c = if d < 1 {
                        rp4
                    } else if d < 2 {
                        rp3
                    } else if d < 3 || n > 0.62 {
                        rp2
                    } else if n < 0.3 {
                        rp0
                    } else {
                        rp1
                    };
                    self.col[i] = c;
                    self.fog[i] = fv;
                }
                let cov = f64::from(self.c_cover[x]);
                if cov > 0.05 && li > 0 {
                    let cy = (hf * (0.1 + 0.18 * fbm1(wx / 40.0, 50 + li as u32, 3))
                        + 5.0 * ridge1(wx / 11.0, 60 + li as u32, 4)
                        + if li == 1 { 8.0 } else { 4.0 }
                        - (1.0 - cov) * (hf * 0.28 + 14.0))
                        .round() as i32;
                    let cy_u = cy.clamp(0, h as i32) as usize;
                    for y in 0..cy_u {
                        let i = y * w + x;
                        self.col[i] = rp1;
                        self.fog[i] = fv;
                    }
                }
            }
            return;
        }

        // Pass 1: find missing columns in the row-major ring cache.
        let mut misses: Vec<(usize, usize, RidgeColKey)> = Vec::new();
        for x in 0..w {
            let wxi = cam_i + x as i32;
            let slot = (wxi as usize) & COL_RING_MASK;
            let key = RidgeColKey {
                wx: wxi,
                c_a: self.c_a[x],
                c_b: self.c_b[x],
                c_t_bits: self.c_t[x].to_bits(),
                c_cover_bits: self.c_cover[x].to_bits(),
            };
            if self.col_cache.r_key[li][slot] != key {
                misses.push((x, slot, key));
            }
        }

        if !misses.is_empty() {
            if misses.len() >= 16 && self.pool.threads() > 1 {
                struct RidgeColOut {
                    slot: usize,
                    key: RidgeColKey,
                    top: u16,
                    cy_u: u16,
                    rp1: u32,
                    px: Vec<u32>,
                }
                let n_threads = self.pool.threads();
                let chunk = misses.len().div_ceil(n_threads).max(1);
                let mut batches: Vec<Vec<RidgeColOut>> = (0..misses.len().div_ceil(chunk))
                    .map(|_| Vec::new())
                    .collect();
                let aq_ref: &Aquarium = self;
                aq_ref.pool.par_items(&mut batches, |k, out| {
                    let lo = k * chunk;
                    let hi = ((k + 1) * chunk).min(misses.len());
                    out.reserve(hi - lo);
                    for &(x, slot, key) in &misses[lo..hi] {
                        let wx = cam + x as f64;
                        let top = (aq_ref.ridge_y(li, wx, x as f64).round() as i32)
                            .clamp(0, h as i32) as usize;
                        let bi = aq_ref.pick_b(x, wx, top);
                        let rock = &aq_ref.biomes[bi].rock;
                        let (rp0, rp1, rp2, rp3, rp4) =
                            (rock[0], rock[1], rock[2], rock[3], rock[4]);
                        let mut px = vec![0u32; h - top];
                        for (d, dst) in px.iter_mut().enumerate() {
                            let y = top + d;
                            let n = vn2(wx * 0.06, y as f64 * 0.09, seed);
                            *dst = if d < 1 {
                                rp4
                            } else if d < 2 {
                                rp3
                            } else if d < 3 || n > 0.62 {
                                rp2
                            } else if n < 0.3 {
                                rp0
                            } else {
                                rp1
                            };
                        }
                        let cov = f64::from(aq_ref.c_cover[x]);
                        let cy_u = if cov > 0.05 && li > 0 {
                            let cy = (hf * (0.1 + 0.18 * fbm1(wx / 40.0, 50 + li as u32, 3))
                                + 5.0 * ridge1(wx / 11.0, 60 + li as u32, 4)
                                + if li == 1 { 8.0 } else { 4.0 }
                                - (1.0 - cov) * (hf * 0.28 + 14.0))
                                .round() as i32;
                            cy.clamp(0, h as i32) as u16
                        } else {
                            0
                        };
                        out.push(RidgeColOut {
                            slot,
                            key,
                            top: top as u16,
                            cy_u,
                            rp1,
                            px,
                        });
                    }
                });
                let r_px = &mut self.col_cache.r_px[li];
                for batch in batches {
                    for col_out in batch {
                        let slot = col_out.slot;
                        let top = usize::from(col_out.top);
                        for (d, &c) in col_out.px.iter().enumerate() {
                            r_px[(top + d) * COL_RING + slot] = c;
                        }
                        self.col_cache.r_top[li][slot] = col_out.top;
                        self.col_cache.r_cy[li][slot] = col_out.cy_u;
                        self.col_cache.r_rp1[li][slot] = col_out.rp1;
                        self.col_cache.r_key[li][slot] = col_out.key;
                    }
                }
            } else {
                for &(x, slot, key) in &misses {
                    let wx = cam + x as f64;
                    let top =
                        (self.ridge_y(li, wx, x as f64).round() as i32).clamp(0, h as i32) as usize;
                    let bi = self.pick_b(x, wx, top);
                    let rp0 = self.biomes[bi].rock[0];
                    let rp1 = self.biomes[bi].rock[1];
                    let rp2 = self.biomes[bi].rock[2];
                    let rp3 = self.biomes[bi].rock[3];
                    let rp4 = self.biomes[bi].rock[4];
                    let r_px = &mut self.col_cache.r_px[li];
                    for y in top..h {
                        let d = y - top;
                        let n = vn2(wx * 0.06, y as f64 * 0.09, seed);
                        r_px[y * COL_RING + slot] = if d < 1 {
                            rp4
                        } else if d < 2 {
                            rp3
                        } else if d < 3 || n > 0.62 {
                            rp2
                        } else if n < 0.3 {
                            rp0
                        } else {
                            rp1
                        };
                    }
                    let cov = f64::from(self.c_cover[x]);
                    let cy_u = if cov > 0.05 && li > 0 {
                        let cy = (hf * (0.1 + 0.18 * fbm1(wx / 40.0, 50 + li as u32, 3))
                            + 5.0 * ridge1(wx / 11.0, 60 + li as u32, 4)
                            + if li == 1 { 8.0 } else { 4.0 }
                            - (1.0 - cov) * (hf * 0.28 + 14.0))
                            .round() as i32;
                        cy.clamp(0, h as i32) as usize
                    } else {
                        0
                    };
                    self.col_cache.r_top[li][slot] = top as u16;
                    self.col_cache.r_cy[li][slot] = cy_u as u16;
                    self.col_cache.r_rp1[li][slot] = rp1;
                    self.col_cache.r_key[li][slot] = key;
                }
            }
        }

        // Pass 2: sequential row-major copy from ring cache into framebuffers.
        let slot0 = (cam_i as usize) & COL_RING_MASK;
        let first_len = w.min(COL_RING - slot0);
        let second_len = w - first_len;

        let mut min_top = h;
        let mut max_top = 0usize;
        let mut max_cy = 0usize;
        {
            let r_top = &self.col_cache.r_top[li];
            let r_cy = &self.col_cache.r_cy[li];
            let r_rp1 = &self.col_cache.r_rp1[li];
            let scr_top = &mut self.col_cache.scr_top;
            let scr_cy = &mut self.col_cache.scr_cy;
            let scr_rp1 = &mut self.col_cache.scr_rp1;
            for x in 0..first_len {
                let s = slot0 + x;
                let t = r_top[s];
                let c = r_cy[s];
                scr_top[x] = t;
                scr_cy[x] = c;
                scr_rp1[x] = r_rp1[s];
                let tu = usize::from(t);
                let cu = usize::from(c);
                if tu < min_top {
                    min_top = tu;
                }
                if tu > max_top {
                    max_top = tu;
                }
                if cu > max_cy {
                    max_cy = cu;
                }
            }
            for x in 0..second_len {
                let s = x;
                let dx = first_len + x;
                let t = r_top[s];
                let c = r_cy[s];
                scr_top[dx] = t;
                scr_cy[dx] = c;
                scr_rp1[dx] = r_rp1[s];
                let tu = usize::from(t);
                let cu = usize::from(c);
                if tu < min_top {
                    min_top = tu;
                }
                if tu > max_top {
                    max_top = tu;
                }
                if cu > max_cy {
                    max_cy = cu;
                }
            }
        }

        let r_px = &self.col_cache.r_px[li];
        let scr_top = &self.col_cache.scr_top;
        let col = &mut self.col;
        let fog = &mut self.fog;

        let transition_end = max_top.min(h);
        for y in min_top..transition_end {
            let src_row = &r_px[y * COL_RING..y * COL_RING + COL_RING];
            let ro = y * w;
            let dst_c = &mut col[ro..ro + w];
            let dst_f = &mut fog[ro..ro + w];
            let y16 = y as u16;
            for x in 0..first_len {
                if y16 >= scr_top[x] {
                    dst_c[x] = src_row[slot0 + x];
                    dst_f[x] = fv;
                }
            }
            for (x, &px_v) in src_row.iter().enumerate().take(second_len) {
                let dx = first_len + x;
                if y16 >= scr_top[dx] {
                    dst_c[dx] = px_v;
                    dst_f[dx] = fv;
                }
            }
        }

        for y in transition_end..h {
            let src_row = &r_px[y * COL_RING..y * COL_RING + COL_RING];
            let ro = y * w;
            col[ro..ro + first_len].copy_from_slice(&src_row[slot0..slot0 + first_len]);
            if second_len > 0 {
                col[ro + first_len..ro + w].copy_from_slice(&src_row[..second_len]);
            }
            fog[ro..ro + w].fill(fv);
        }

        if max_cy > 0 {
            let scr_cy = &self.col_cache.scr_cy;
            let scr_rp1 = &self.col_cache.scr_rp1;
            for y in 0..max_cy.min(h) {
                let ro = y * w;
                let dst_c = &mut col[ro..ro + w];
                let dst_f = &mut fog[ro..ro + w];
                let y16 = y as u16;
                for x in 0..w {
                    if y16 < scr_cy[x] {
                        dst_c[x] = scr_rp1[x];
                        dst_f[x] = fv;
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------------ parallax layer objects & glow
    fn draw_layer_objs(&mut self, which: LayerList, par: f64, fv: u8, li: usize) {
        let cam = (self.cam_x * par).round();
        let w = self.w as f64;
        let rf = self.rf;
        let glow_n = self.glow_n;
        let glow_a = self.glow_a;

        let mut list = match which {
            LayerList::Mid => std::mem::take(&mut self.mid),
            LayerList::Back => std::mem::take(&mut self.back),
        };

        let wi = self.w.saturating_sub(1) as i32;
        for o in &mut list {
            let sx = o.x - cam;
            let ow = o.w.max(40) as f64;
            if sx < -ow - 20.0 || sx > w + ow {
                continue;
            }
            let hw = o.spr.as_ref().map_or(o.w.max(12) as f64, |s| s.w as f64) * 0.4;
            let k0 = ((sx - hw).round() as i32).clamp(0, wi) as usize;
            let k1 = ((sx + hw).round() as i32).clamp(0, wi) as usize;
            let uniform_bi = if self.c_a[k0] == self.c_b[k0]
                && self.c_a[k1] == self.c_b[k1]
                && self.c_a[k0] == self.c_a[k1]
            {
                self.c_a[k0] as i8
            } else {
                -1
            };
            let gy = if uniform_bi >= 0 && o.ridge_bi == uniform_bi {
                o.gy_cached
            } else {
                let mut g = -1e9_f64;
                for k in -2..=2 {
                    let d = hw * f64::from(k) * 0.5;
                    g = g.max(self.ridge_y(li, o.x + d, sx + d));
                }
                let gy_new =
                    (g + 2.0 + o.spr.as_ref().map_or(2.0, |s| s.h as f64 * 0.03)).round() as i32;
                o.ridge_bi = uniform_bi;
                gy_new
            };
            o.sx_cached = sx;
            o.gy_cached = gy;
            o.fr_cached = rf;

            if let Some(spr) = &mut o.spr {
                let x0 = (sx - f64::from(spr.ax)).round() as i32;
                let y0 = gy - spr.ay;
                self.blit(spr, x0, y0, fv, 1.0, 0.0, 0.0, spr.jelly);
                if !spr.lights.is_empty() && glow_n > 0.2 {
                    let is_night = spr.lights[0].night;
                    let k = 0.7 * if is_night { glow_n } else { glow_a };
                    self.sprite_glow(spr, sx - f64::from(spr.ax), f64::from(y0), k, false);
                }
                if !spr.lights.is_empty() && !spr.lights[0].night && glow_a > 0.35 {
                    let grad = spr.lights[0].c.to_grad();
                    let mult = if li == 1 { 0.7 } else { 1.0 };
                    self.light(sx, f64::from(gy - 2), 18.0, grad, 0.22 * glow_a * mult);
                }
            } else {
                self.draw_plant(o, sx, gy, fv, 1.0, li);
            }
        }

        match which {
            LayerList::Mid => self.mid = list,
            LayerList::Back => self.back = list,
        }
    }

    fn ground_glow(&mut self, which: LayerList, li: usize) {
        let g_a = self.glow_a;
        if g_a < 0.3 {
            return;
        }
        let w = self.w;
        let h = self.h;
        let fv = [215u8, 160u8, 92u8][li];
        let rf = self.rf;
        let kick = self.kick;

        let list = match which {
            LayerList::Mid => std::mem::take(&mut self.mid),
            LayerList::Back => std::mem::take(&mut self.back),
        };

        for o in &list {
            if o.fr_cached != rf {
                continue;
            }
            let Some(spr) = &o.spr else {
                continue;
            };
            if spr.lights.is_empty() || spr.lights[0].night {
                continue;
            }
            let c: [f64; 3] = match spr.lights[0].c {
                LightColor::Rgb(rgb) => [f64::from(rgb[0]), f64::from(rgb[1]), f64::from(rgb[2])],
                LightColor::Grad(gid) => GRAD_STOPS[gid.index()][1],
            };
            let sx = o.sx_cached;
            let gy = o.gy_cached;
            let rx = (spr.w as f64 * 0.78).max(7.0);
            let ry_u = ((spr.h as f64 * 0.95).round() as i32).max(6);
            let ry_d = (2.0 + spr.h as f64 * 0.2).min(9.0) as i32;
            let k0 = (0.55 + 0.45 * (g_a - 0.3) / 0.7)
                * if li == 1 { 0.8 } else { 1.0 }
                * (1.0 + kick * 0.25)
                * (0.45 + spr.h as f64 / 70.0).min(1.0);
            let x0 = (sx - rx).floor().max(0.0) as usize;
            let x1 = ((sx + rx).ceil() as isize).min(w as isize - 1);
            let y0 = (gy - ry_u).max(1) as usize;
            let y1 = (gy + ry_d).min(h as i32 - 1);
            if x1 < 0 || y1 < 0 {
                continue;
            }
            let x1 = x1 as usize;
            let y1 = y1 as usize;
            for y in y0..=y1 {
                let dy = y as i32 - gy;
                let vy = if dy < 0 {
                    f64::from(dy) / f64::from(ry_u)
                } else {
                    f64::from(dy) / f64::from(ry_d.max(1))
                };
                for x in x0..=x1 {
                    let i = y * w + x;
                    if self.fog[i] != fv || self.lit[i] > 70 {
                        continue;
                    }
                    let rx_s = rx
                        * if dy < 0 {
                            1.0 + 0.45 * f64::from(dy) / f64::from(ry_u)
                        } else {
                            1.0
                        };
                    let dx = (x as f64 - sx) / rx_s.max(1.0);
                    let d = dx * dx + vy * vy;
                    if d >= 1.0 {
                        continue;
                    }
                    let rim = if self.fog[i - w] > fv {
                        1.0
                    } else if y >= 2 && self.fog[i - w * 2] > fv {
                        0.5
                    } else {
                        0.0
                    };
                    let mut wt = (1.0 - d) * (1.0 - d) * (1.0 - d * 0.3) * k0 * (1.0 + rim * 0.9)
                        + (bayer(x, y) - 0.5) * 0.3;
                    wt = if wt > 0.66 {
                        0.85
                    } else if wt > 0.44 {
                        0.62
                    } else if wt > 0.26 {
                        0.42
                    } else if wt > 0.11 {
                        0.22
                    } else {
                        0.0
                    };
                    if wt == 0.0 {
                        continue;
                    }
                    let (r, g, b) = unpk(self.col[i]);
                    let m = (0.2 + 0.4 * wt) * if dy < 0 { 0.8 } else { 1.0 };
                    self.col[i] = pk(
                        (f64::from(r) + (c[0] - f64::from(r)) * m).min(255.0) as i32,
                        (f64::from(g) + (c[1] - f64::from(g)) * m).min(255.0) as i32,
                        (f64::from(b) + (c[2] - f64::from(b)) * m).min(255.0) as i32,
                    );
                    let nl = (220.0 * wt * g_a).round().clamp(0.0, 255.0) as u8;
                    if nl > self.lit[i] {
                        self.lit[i] = nl;
                    }
                    let nf = ((f64::from(fv) * (1.0 - 0.6 * wt)).round().max(0.0) as u8) | 1;
                    self.fog[i] = nf;
                }
            }
        }

        match which {
            LayerList::Mid => self.mid = list,
            LayerList::Back => self.back = list,
        }
    }

    // ------------------------------------------------------------------ shoals, serpent, whales
    pub fn draw_shoals(&mut self) {
        let w = self.w;
        let h = self.h;
        let t = self.time;
        let cam = self.cam_x * 0.4;
        let ys = self.y_surf;
        let span = w as f64 + 360.0;
        let vxs = [7.0, -5.0, 9.0];
        let rads = [26.0, 34.0, 20.0];
        let fvs = [190u8, 205u8, 175u8];
        let sh_col = pk(22, 34, 46);

        for k in 0..3.min(self.shoal_pts.len()) {
            let vx = vxs[k];
            let rad = rads[k];
            let fv = fvs[k];
            let cx = ((k as f64 * 517.0 + t * vx - cam).rem_euclid(span)) - 180.0;
            let cy = f64::from(ys)
                + (h as f64 - f64::from(ys)) * (0.18 + 0.17 * k as f64)
                + (t * 0.13 + k as f64 * 2.0).sin() * 12.0;
            let dir: i32 = if vx > 0.0 { 1 } else { -1 };
            let stretch = 1.0 + 0.4 * (t * 0.21 + k as f64).sin();
            for &[px, py, ph] in &self.shoal_pts[k] {
                let x = (cx + px * rad * stretch + (t * 0.9 + ph).sin() * 2.0).round() as i32;
                let y = (cy + py * rad * 0.42 + (t * 0.7 + ph).cos() * 1.5).round() as i32;
                if y < ys || (y as usize) >= h {
                    continue;
                }
                for j in 0..2 {
                    let xx = x + j * dir;
                    if xx < 0 || (xx as usize) >= w {
                        continue;
                    }
                    let i = (y as usize) * w + (xx as usize);
                    if self.fog[i] < fv {
                        continue;
                    }
                    self.col[i] = sh_col;
                    self.fog[i] = fv;
                    self.lit[i] = 0;
                }
            }
        }
    }

    pub fn draw_serpent(&mut self, s: &SpecialCreature) {
        let n = s.seg_n;
        if n == 0 {
            return;
        }
        let hx = s.lx - self.cam_x * 0.55;
        let dir = if s.vx < 0.0 { 1.0 } else { -1.0 };
        let t = s.ph;
        let fv = 130u8;
        let back = hsl(s.hue, 0.38, 0.36);
        let belly = hsl(48.0, 0.35, 0.66);
        let frill = hsl(s.hue + 170.0, 0.5, 0.58);
        let spot = hsl(s.hue + 20.0, 0.6, 0.7);
        let nk = self.night_k;

        let mut pts = std::mem::take(&mut self.serpent_pts);
        pts.clear();
        for i in 0..n {
            let x = hx + dir * i as f64 * 2.3;
            let y = s.y
                + (t * 1.5 - i as f64 * 0.22).sin() * (3.0 + i as f64 * 0.22)
                + (t * 0.4).sin() * 3.0;
            pts.push((x, y));
        }

        for i in (0..n).rev() {
            let (x, y) = pts[i];
            let u = i as f64 / n as f64;
            let r = 1.2 + 4.2 * (1.0 - u).powf(0.55) * if i < 3 { 1.1 } else { 1.0 };
            let ri = r.ceil() as i32;
            for dy in -ri..=ri {
                for dx in -ri..=ri {
                    if f64::from(dx * dx + dy * dy) > r * r {
                        continue;
                    }
                    let v = f64::from(dy) / r;
                    let c = if v > 0.35 {
                        belly
                    } else {
                        dark_mul(back, 1.15 - (v + 1.0) * 0.25)
                    };
                    self.px(x + f64::from(dx), y + f64::from(dy), c, fv, 0);
                }
            }
            if i > 3 && i % 3 == 0 && i + 4 < n {
                let fh = (r * 0.8 + 1.0).round() as i32;
                for q in 1..=fh {
                    let fx = x - dir * if q > fh - 1 { 1.0 } else { 0.0 };
                    self.px(
                        fx,
                        y - r - f64::from(q) + 1.0,
                        dark_mul(frill, 1.1 - f64::from(q) * 0.08),
                        fv,
                        0,
                    );
                }
            }
            if i > 4 && i % 6 == 2 && nk > 0.2 {
                self.px(x, y, spot, fv - 40, (220.0 * nk).round() as u8);
                self.light(x, y, 7.0, GradId::Bio, 0.25 * nk);
            }
        }

        let (x, y) = pts[0];
        self.serpent_pts = pts;
        for dy in -4..=3i32 {
            for dx in -3..=6i32 {
                let e = (f64::from(dx) / 6.0).powi(2) + (f64::from(dy) / 3.6).powi(2);
                let out = if dx < 0 {
                    dx * dx + dy * dy > 16
                } else {
                    e > 1.0
                };
                if out {
                    continue;
                }
                let c = if dy > 1 {
                    belly
                } else {
                    dark_mul(back, 1.12 - f64::from(dy + 4) * 0.05)
                };
                self.px(x + dir * f64::from(dx), y + f64::from(dy), c, fv, 0);
            }
        }
        for q in 0..4i32 {
            self.px(
                x - dir * f64::from(1 + q),
                y - 4.0 - f64::from(q >> 1),
                dark_mul(frill, 1.05),
                fv,
                0,
            );
            self.px(
                x - dir * f64::from(2 + q),
                y - 3.0 - f64::from(q >> 1),
                dark_mul(frill, 0.9),
                fv,
                0,
            );
        }
        self.px(x + dir * 2.0, y - 1.0, pk(240, 244, 236), fv - 30, 0);
        self.px(x + dir * 3.0, y - 1.0, pk(20, 26, 34), fv - 30, 0);
        self.px(x + dir * 2.0, y - 2.0, pk(240, 244, 236), fv - 30, 0);
        self.px(x + dir * 3.0, y - 2.0, pk(255, 255, 255), fv - 30, 0);
        self.px(x + dir * 6.0, y + 1.0, dark_mul(back, 0.7), fv, 0);
    }

    pub fn draw_whales(&mut self) {
        let specials = std::mem::take(&mut self.specials);
        for s in &specials {
            if s.k == SpecialKind::Serpent {
                self.draw_serpent(s);
            }
        }
        for s in &specials {
            if s.k != SpecialKind::Whale {
                continue;
            }
            if let SpecialSprites::Creature(set) = &s.sprites {
                let frs = if s.vx < 0.0 { &set.left } else { &set.right };
                if frs.is_empty() {
                    continue;
                }
                let fi = ((s.ph * 1.2) as usize) % frs.len();
                let x0 = (s.lx - self.cam_x * 0.4).round() as i32;
                let y0 = (s.y + (s.ph * 0.4).sin() * 3.0).round() as i32;
                self.blit(&frs[fi], x0, y0, 150, 1.0, 0.0, 0.0, false);
            }
        }
        self.specials = specials;
    }

    // ------------------------------------------------------------------ main objects & hanging lamps
    fn foot_y_obj(&mut self, o: &mut WorldObj) -> i32 {
        if let Some(gy) = o.gy {
            return gy;
        }
        let w = o.spr.as_ref().map_or(o.w.max(8) as f64, |s| s.w as f64) * 0.35;
        let g = self
            .ground_y(o.x - w)
            .max(self.ground_y(o.x))
            .max(self.ground_y(o.x + w));
        o.gy = Some(g);
        g
    }

    pub fn draw_objs(&mut self, row: u8) {
        let cam = self.cam_x;
        let w = self.w;
        let wf = w as f64;
        let t = self.time;
        let dt = 1.0 / 60.0;
        let glow_n = self.glow_n;
        let glow_a = self.glow_a;

        let mut objs = std::mem::take(&mut self.objs);
        for o in &mut objs {
            if o.is_ceil || o.row != row || o.g <= 0.001 {
                continue;
            }
            let sx = o.x - cam;
            let hw = o.w.max(20) as f64 * 0.5 + 20.0;
            if sx < -hw || sx > wf + hw {
                continue;
            }
            let gy = self.foot_y_obj(o) + if row == 0 { 3 } else { 1 } + o.sink;
            if o.pulse > 0.0 {
                o.pulse = (o.pulse - dt * 2.5).max(0.0);
            }
            if o.spr.is_some() {
                let open = o.alt.is_some() && o.open_t.is_some_and(|ot| t - ot < 5.5);
                let pu =
                    f64::from(self.push[(sx as i32).clamp(0, w.saturating_sub(1) as i32) as usize]);
                let sway = if o.sway != 0.0 {
                    (t * 1.1 + o.x * 0.05).sin() * o.sway * 1.5 + pu * o.sway * 3.0
                } else {
                    0.0
                };
                let g_clamped = o.g.min(1.3);
                let s_ref = if open {
                    o.alt.as_mut().unwrap()
                } else {
                    o.spr.as_mut().unwrap()
                };
                let x0 = (sx - f64::from(s_ref.ax)).round() as i32;
                let y0 = gy - s_ref.ay;
                self.blit(s_ref, x0, y0, 0, g_clamped, sway, 0.0, s_ref.jelly);
                let hang = s_ref.hang;
                let top = s_ref.top;
                let has_lights = !s_ref.lights.is_empty();
                if let Some((_tx, ty)) = top {
                    o.top_y = Some(f64::from(y0 + ty));
                }
                if o.g > 0.5 && has_lights {
                    let l0 = s_ref.lights[0];
                    let mut intensity = (if l0.night { glow_n } else { glow_a }) * 1.4;
                    if l0.flick {
                        intensity *= 0.82 + 0.18 * vn1(t * 6.0 + o.x, 3);
                    }
                    if l0.pulse {
                        intensity *= 0.8 + 0.25 * (t * 2.0 + o.x).sin() + o.pulse * 0.8;
                    }
                    let y_off = f64::from(y0) + s_ref.h as f64 * (1.0 - o.g.min(1.0));
                    self.sprite_glow(s_ref, f64::from(x0), y_off, intensity, true);
                }
                if let Some(hg) = hang
                    && o.g > 0.98
                {
                    self.draw_hang(hg, x0, y0, o);
                }
                if o.coin && self.sim_rng.next() < 0.01 {
                    let px = sx + (self.sim_rng.next() - 0.5) * 4.0;
                    self.parts.push(Particle {
                        k: PartKind::Spark,
                        x: px,
                        y: f64::from(gy - 3),
                        vx: 0.0,
                        vy: -2.0,
                        life: 0.0,
                        max: 0.5,
                        r: 1,
                        ph: 0.0,
                        c: 0,
                        hot: false,
                        hue: 0,
                    });
                }
            } else {
                let g_clamped = o.g.min(1.3);
                self.draw_plant(o, sx, gy, 0, g_clamped, 3);
            }
        }
        self.objs = objs;
    }

    pub fn draw_hang(&mut self, hg: HangSpec, x0: i32, y0: i32, o: &mut WorldObj) {
        let t = self.time;
        let w = self.w;
        let h = self.h;
        let nk = self.night_k;
        o.hk = (o.hk * 0.96 + self.kick * 0.04).max(0.0);
        let len = (hg.y1 - hg.y0).max(0);
        let a = (t * 1.05 + o.x * 0.07).sin() * 0.16
            + (t * 2.3 + o.x).sin() * 0.04
            + o.hk * 0.25 * (t * 4.0).sin();

        let mut put = |x: f64, y: f64, c: u32, l: u8| {
            let xi = x.round() as i32;
            let yi = y.round() as i32;
            if xi < 0 || yi < 0 || (xi as usize) >= w || (yi as usize) >= h {
                return;
            }
            let i = (yi as usize) * w + (xi as usize);
            self.col[i] = c;
            self.fog[i] = 0;
            if l > self.lit[i] {
                self.lit[i] = l;
            }
        };

        let mut ex = 0.0;
        let len_f = f64::from(len.max(1));
        for j in 0..=len {
            let u = f64::from(j) / len_f;
            let off = a.sin() * f64::from(j) + (u * PI).sin() * (t * 1.7 + o.x).sin() * 0.6;
            let x = f64::from(x0 + hg.x) + off;
            let y = f64::from(y0 + hg.y0 + j);
            let ph = ((j + (t * 2.0) as i32).rem_euclid(3)) as usize;
            put(x, y, hg.rope[ph], 0);
            if ph == 0 {
                put(x + if a > 0.0 { -1.0 } else { 1.0 }, y, hg.rope[2], 0);
            }
            ex = off;
        }

        let lx = f64::from(x0 + hg.x) + ex;
        let ly = f64::from(y0 + hg.y1 + 1);
        for dy in 0..3i32 {
            for dx in -1..=1i32 {
                let k = f64::from(dx.abs()) * 0.4 + f64::from(dy) * 0.2;
                let day = if dy == 0 { hg.shade } else { hg.day };
                let c = if nk > 0.02 {
                    mixc(
                        day,
                        hg.night[(k * 2.0).round().clamp(0.0, 2.0) as usize],
                        nk,
                    )
                } else {
                    day
                };
                let l_u8 = (255.0 * nk * (1.0 - k * 0.5)).round().clamp(0.0, 255.0) as u8;
                put(lx + f64::from(dx), ly + f64::from(dy), c, l_u8);
            }
        }
        if nk > 0.2 {
            self.light(lx, ly + 1.0, 10.0, GradId::Lamp, 0.5 * nk);
        }
    }

    // ------------------------------------------------------------------ all 11 procedural plants
    fn draw_plant(&mut self, o: &mut WorldObj, sx: f64, gy: i32, fv: u8, g: f64, li: usize) {
        let Some(kind) = o.pl else {
            return;
        };
        let t = self.time;
        let sd = if o.pl_seed == 0 { 1 } else { o.pl_seed };
        let dark = if li == 4 { 0.42 } else { 0.0 };
        let w = self.w;
        let h = self.h;
        let fgd = self.fg_draw;
        let pu = if !self.push.is_empty() {
            f64::from(self.push[(sx as i32).clamp(0, w.saturating_sub(1) as i32) as usize])
                * if li == 4 { 1.4 } else { 1.0 }
        } else {
            0.0
        };
        let sway = |j: i32, ph: f64| {
            fast_sin_f64(t * 1.15 + ph - f64::from(j) * 0.09) * 0.7
                + fast_sin_f64(t * 0.47 + ph * 1.7 - f64::from(j) * 0.03) * 0.6
                + pu * 1.4
        };

        macro_rules! put {
            ($x:expr, $y:expr, $c:expr, $l:expr) => {{
                let xi = ($x) as i32;
                let yi = ($y) as i32;
                if xi >= 0 && yi >= 0 && (xi as usize) < w && (yi as usize) < h {
                    let i = (yi as usize) * w + (xi as usize);
                    self.col[i] = if dark != 0.0 { dark_mul($c, dark) } else { $c };
                    self.fog[i] = fv;
                    self.lit[i] = $l;
                    if fgd {
                        self.fgm[i] = 1;
                    }
                }
            }};
        }

        match kind {
            PlantKind::Grass => {
                let rp = self.caches.plant_ramp(o.pl_hue, 0.5, 0.42, 5);
                let n = o.pl_n;
                let glow = o.pl_glow && li >= 3;
                for k in 0..n {
                    let ki = k as i32;
                    let ox = (hash2(ki, 1, sd) - 0.5) * n as f64 * 2.4;
                    let bh =
                        (f64::from(o.pl_h) * (0.55 + 0.45 * hash2(ki, 2, sd)) * g).round() as i32;
                    let ph = hash2(ki, 3, sd) * 6.0;
                    let lean = (hash2(ki, 4, sd) - 0.5) * 0.5;
                    let wide = bh > 9 && hash2(ki, 5, sd) < 0.6;
                    let side_w = if hash2(ki, 6, sd) < 0.5 { -1.0 } else { 1.0 };
                    let mut x = sx + ox;
                    let mut y = f64::from(gy);
                    let inv_bh = 1.0 / f64::from(bh.max(1));
                    for j in 0..bh {
                        let jf = f64::from(j);
                        let u = jf * inv_bh;
                        let th = lean * u
                            + (fast_sin_f64(t * 1.25 + ph - jf * 0.2) * 0.19
                                + fast_sin_f64(t * 0.52 + ph * 1.3 - jf * 0.08) * 0.14
                                + fast_sin_f64(t * 2.6 + ph * 2.0 - jf * 0.45) * 0.05)
                                * (0.25 + u * 1.3)
                            + pu * 0.4 * u;
                        let (sth, cth) = fast_sin_cos_f64(th);
                        x += sth;
                        y -= cth * 0.96;
                        let ci = ((u * 4.6) as usize).min(4);
                        put!(x, y, rp[ci], if glow && u > 0.8 { 230 } else { 0 });
                        if wide && u < 0.45 {
                            put!(x + side_w, y, rp[ci.saturating_sub(1)], 0);
                        }
                    }
                    if glow && bh > 2 {
                        let gid = if (o.pl_hue - 190.0).abs() < 1.0 {
                            GradId::Bio
                        } else {
                            GradId::Moss
                        };
                        self.light(x, y, 7.0, gid, 0.35 * self.glow_a);
                    }
                }
            }
            PlantKind::Stem => {
                let rp = self.caches.plant_ramp(110.0, 0.5, 0.4, 4);
                let tip = self.caches.plant_ramp(o.pl_hue, 0.7, 0.52, 4);
                for k in 0..o.pl_n {
                    let ki = k as i32;
                    let ox = (hash2(ki, 1, sd) - 0.5) * o.pl_n as f64 * 3.2;
                    let bh =
                        (f64::from(o.pl_h) * (0.6 + 0.4 * hash2(ki, 2, sd)) * g).round() as i32;
                    let ph = hash2(ki, 3, sd) * 6.0;
                    let inv_bh = 1.0 / f64::from(bh.max(1));
                    for j in 0..bh {
                        let u = f64::from(j) * inv_bh;
                        let x = (sx + ox + sway(j, ph) * u * 2.5).round();
                        let y = f64::from(gy - j);
                        let leaf = if u > 0.55 { &tip } else { &rp };
                        put!(x, y, rp[1], 0);
                        if j % 3 == 1 {
                            put!(x - 1.0, y, leaf[2], 0);
                            put!(x + 1.0, y, leaf[2], 0);
                            if j % 6 == 1 {
                                put!(x - 2.0, y - 1.0, leaf[3], 0);
                                put!(x + 2.0, y - 1.0, leaf[1], 0);
                            }
                        }
                    }
                }
            }
            PlantKind::Kelp => {
                let rp = self.caches.plant_ramp(o.pl_hue - 6.0, 0.55, 0.34, 5);
                let bl = self.caches.plant_ramp(o.pl_hue, 0.68, 0.46, 5);
                let fl = self.caches.plant_ramp(o.pl_hue + 10.0, 0.6, 0.62, 3);
                let kh = (f64::from(o.pl_h) * g).round() as usize;
                if kh == 0 {
                    return;
                }
                let ph = f64::from(sd % 100) * 0.1;
                let cur0 = fast_sin_f64(t * 0.19 + ph * 0.3) * 0.35 + 0.25;
                if o.cf != self.rf {
                    o.cf = self.rf;
                    o.cur = Some(match o.cur {
                        None => cur0,
                        Some(prev) => prev + (cur0 + pu * 0.35 - prev) * 0.06,
                    });
                }
                let cur = o.cur.unwrap_or(cur0);
                let far = li == 1 || li == 2;
                let step = if far { 7usize } else { 5usize };
                let y_surf = f64::from(self.y_surf);
                let base_lean = (hash2(1, 1, sd) - 0.5) * 0.3;
                let tanh_cur3 = (cur * 3.0).tanh();
                let inv_kh = 1.0 / kh as f64;

                let mut x = sx;
                let mut y = f64::from(gy);
                let mut n = 0usize;
                for j in 0..kh.min(400) {
                    let jf = j as f64;
                    let u = jf * inv_kh;
                    let mut th = base_lean
                        + fast_sin_f64(t * 0.7 + ph - jf * 0.045) * 0.3 * (0.3 + u)
                        + fast_sin_f64(t * 0.31 + ph * 1.7 - jf * 0.02) * 0.18 * u
                        + cur * 0.55 * u * u;
                    let top = y - y_surf;
                    if top < 30.0 {
                        th += tanh_cur3 * (1.0 - top.max(0.0) / 30.0) * 1.1;
                    }
                    let (sth, cth) = fast_sin_cos_f64(th);
                    x += sth;
                    y -= cth;
                    self.kelp_x[n] = x;
                    self.kelp_y[n] = y;
                    n += 1;
                    put!(x, y, rp[2], 0);
                    if u < 0.25 {
                        put!(x + 1.0, y, rp[1], 0);
                    }
                }

                let mut j = 4 + (sd as usize % 3);
                while j + 1 < n {
                    let k = j / step;
                    let side = if k % 2 == 1 { 1.0 } else { -1.0 };
                    let bx = self.kelp_x[j];
                    let by = self.kelp_y[j];
                    let ji = j as i32;
                    let jf = j as f64;
                    let hs = hash2(ji, 7, sd);
                    let len = ((if far { 9.0 } else { 11.0 }) + hs * if far { 8.0 } else { 16.0 })
                        .round() as usize;
                    let wmax = if far {
                        1.6
                    } else {
                        1.8 + hash2(ji, 8, sd) * 1.3
                    };
                    put!(bx + side, by, fl[1], 0);
                    put!(bx + side, by - 1.0, fl[2], 0);
                    let mut lx = bx + side * 1.5;
                    let mut ly = by - 1.0;
                    let mut a = -FRAC_PI_2 + side * (0.5 + hs * 0.5);
                    let sw = ((cur * 1.6 + side * 0.5 + (hs - 0.5) * 0.6) * 1.6
                        + fast_sin_f64(t * 0.6 + jf * 0.7 + ph) * 0.25)
                        .tanh();
                    let flow = -FRAC_PI_2 + sw * (FRAC_PI_2 + 0.25 + 0.25 * hash2(ji, 10, sd));
                    let inv_len = 1.0 / len.max(1) as f64;
                    for q in 0..len {
                        let qf = q as f64;
                        let u = qf * inv_len;
                        let mut da = flow - a;
                        while da > PI {
                            da -= TAU;
                        }
                        while da < -PI {
                            da += TAU;
                        }
                        a += da * (0.14 + 0.22 * u)
                            + fast_sin_f64(t * 1.6 + ph + jf * 0.4 - qf * 0.35) * 0.16 * u
                            + fast_sin_f64(t * 0.7 + jf * 1.3 - qf * 0.12) * 0.05;
                        let (sa, ca) = fast_sin_cos_f64(a);
                        lx += ca * 0.9;
                        ly += sa * 0.9;
                        let wd = (wmax * kelp_width_sin_f64(u) + 0.4)
                            * (0.85 + 0.15 * fast_sin_f64(t * 2.4 + jf - qf * 0.6));
                        let nx = -sa;
                        let ny = ca;
                        let ruff = fast_sin_f64(qf * 1.3 + t * 3.0 + jf) * 0.5;
                        let inv_wd = 1.0 / wd.max(0.6);
                        let mut ww = -wd;
                        while ww <= wd + 0.01 {
                            let e = ww.abs() * inv_wd;
                            let c = if e > 0.75 {
                                bl[if ww * side > 0.0 { 4 } else { 3 }]
                            } else if e < 0.25 {
                                bl[1]
                            } else {
                                bl[2]
                            };
                            let off = ww + if e > 0.75 { ruff } else { 0.0 };
                            put!(lx + nx * off, ly + ny * off, c, 0);
                            ww += 0.7;
                        }
                    }
                    let adv = (step as i32 + (hash2(ji, 9, sd) * 3.0) as i32 - 1).max(1) as usize;
                    j += adv;
                }
            }
            PlantKind::Anem => {
                let base = self.caches.plant_ramp(o.pl_hue, 0.4, 0.35, 4);
                let tent = self.caches.plant_ramp(o.pl_hue, 0.75, 0.6, 5);
                let bw = 4i32;
                let bh = (4.0 * g).round() as i32;
                for y in 0..bh {
                    for x in -bw..=bw {
                        let bi = (1 + (((x + bw) as f64 / (bw * 2) as f64 * 2.0) as usize)).min(3);
                        put!(sx + f64::from(x), f64::from(gy - y), base[bi], 0);
                    }
                }
                for k in 0..o.pl_n {
                    let ki = k as i32;
                    let a = -PI + (k as f64 + 0.5) / o.pl_n.max(1) as f64 * PI;
                    let len = ((6.0 + hash2(ki, 4, sd) * 5.0) * g).round() as i32;
                    let ph = hash2(ki, 5, sd) * 6.0;
                    let mut x = sx + a.cos() * f64::from(bw) * 0.8;
                    let mut y = f64::from(gy - bh);
                    for j in 0..len {
                        let ang = a * 0.45 - FRAC_PI_2
                            + (t * 1.6 + ph + f64::from(j) * 0.4).sin() * 0.35
                            - pu * 0.5;
                        x += ang.cos() * 0.8 + a.cos() * 0.35;
                        y += ang.sin() * 0.9;
                        let ci =
                            (1 + ((f64::from(j) / f64::from(len.max(1)) * 4.0) as usize)).min(4);
                        put!(x, y, tent[ci], if j == len - 1 { 120 } else { 0 });
                    }
                }
            }
            PlantKind::Eels => {
                o.pop = (o.pop - 1.0 / 60.0 * 0.6).max(0.0);
                let body = self.caches.plant_ramp(o.pl_hue, 0.45, 0.72, 4);
                let spot = self.caches.plant_ramp(o.pl_hue, 0.6, 0.3, 3);
                for k in 0..o.pl_n {
                    let ki = k as i32;
                    let ox =
                        (k as f64 - o.pl_n as f64 * 0.5) * 4.0 + (hash2(ki, 1, sd) - 0.5) * 3.0;
                    let ph = hash2(ki, 2, sd) * 6.0;
                    let eh = ((4.0 + (o.pop * 8.0 + 2.0) * (0.6 + 0.4 * hash2(ki, 3, sd))) * g)
                        .round() as i32;
                    put!(sx + ox, f64::from(gy + 1), pk(30, 24, 20), 0);
                    let mut x = sx + ox;
                    for j in 0..eh {
                        let u = f64::from(j) / f64::from(eh.max(1));
                        x = sx + ox + (t * 1.4 + ph + f64::from(j) * 0.3).sin() * 0.8 * u;
                        let c = if (j + ki) % 3 == 0 { spot[1] } else { body[2] };
                        put!(x, f64::from(gy - j), c, 0);
                        put!(x + 1.0, f64::from(gy - j), body[1], 0);
                    }
                    let hx = x + 1.0;
                    let hy = f64::from(gy - eh);
                    put!(hx, hy, body[3], 0);
                    put!(hx + 1.0, hy, body[2], 0);
                    put!(hx + 1.0, hy - 1.0, pk(20, 16, 30), 0);
                }
            }
            PlantKind::Stone => {
                let rp = self.caches.plant_ramp(220.0, 0.12, 0.3, 4);
                for y in 0..3i32 {
                    let pad = if y == 2 { 1 } else { 0 };
                    for x in (-3 + pad)..=(3 - pad) {
                        put!(
                            sx + f64::from(x),
                            f64::from(gy - y),
                            rp[if y == 2 { 2 } else { 1 }],
                            0
                        );
                    }
                }
                let _ = self.foot_y_obj(o);
            }
            PlantKind::Tube => {
                let tube = if o.pl_cold {
                    self.caches.plant_ramp(210.0, 0.2, 0.7, 4)
                } else {
                    self.caches.plant_ramp(30.0, 0.15, 0.82, 4)
                };
                let crown = if o.pl_cold {
                    self.caches.plant_ramp(185.0, 0.9, 0.62, 4)
                } else {
                    self.caches.plant_ramp(355.0, 0.85, 0.56, 4)
                };
                o.ret = (o.ret - 1.0 / 60.0 * 0.8).max(0.0);
                let n = o.pl_n.min(6);
                for k in 0..n {
                    let ki = k as i32;
                    let ox = (k as f64 - n as f64 * 0.5) * 3.0 + (hash2(ki, 1, sd) - 0.5) * 2.0;
                    let th =
                        (f64::from(o.pl_h) * (0.5 + 0.5 * hash2(ki, 2, sd)) * g).round() as i32;
                    let lean = (hash2(ki, 4, sd) - 0.5) * 0.25;
                    for j in 0..th {
                        let tc = if j % 3 == 0 {
                            tube[1]
                        } else if j < 2 {
                            tube[0]
                        } else {
                            tube[2]
                        };
                        put!(sx + ox + f64::from(j) * lean, f64::from(gy - j), tc, 0);
                    }
                    let cx = sx + ox + f64::from(th) * lean;
                    let cy = f64::from(gy - th);
                    let cr = (4.0 * (1.0 - o.ret) * g.min(1.0)).round() as i32;
                    let l_u8 = if o.pl_cold { 230 } else { 90 };
                    for q in 1..=cr {
                        let sw = (t * 2.2 + k as f64 + f64::from(q)).sin() * 0.4;
                        let c1 = crown[if q == cr { 3 } else { 2 }];
                        let c2 = crown[if q == cr { 3 } else { 1 }];
                        put!(cx - f64::from(q) * 0.8 + sw, cy - f64::from(q), c1, l_u8);
                        put!(cx + f64::from(q) * 0.8 + sw, cy - f64::from(q), c1, l_u8);
                        put!(cx + sw * 0.5, cy - f64::from(q) - 1.0, c2, l_u8);
                    }
                    if cr > 1 && self.glow_a > 0.4 {
                        self.light(
                            cx,
                            cy - 2.0,
                            9.0,
                            if o.pl_cold {
                                GradId::Bio
                            } else {
                                GradId::Coral
                            },
                            (if o.pl_cold { 0.35 } else { 0.12 }) * self.glow_a,
                        );
                    }
                }
            }
            PlantKind::Leaf => {
                o.tilt = (o.tilt - 1.0 / 60.0 * 0.9).max(0.0);
                let stem = self.caches.plant_ramp(o.pl_hue, 0.5, 0.36, 4);
                let leaf = self.caches.plant_ramp(o.pl_hue, 0.6, 0.45, 5);
                let lh = (f64::from(o.pl_h) * g).round() as i32;
                let mut x = sx;
                for j in 0..lh {
                    let u = f64::from(j) / f64::from(lh.max(1));
                    x = sx
                        + (t * 0.7 + f64::from(sd) + f64::from(j) * 0.08).sin() * 1.2 * u
                        + pu * 3.0 * u;
                    put!(x, f64::from(gy - j), stem[1], 0);
                }
                let l_span = 7i32;
                let tilt = o.tilt * o.tilt * 0.9 + (t * 0.9 + f64::from(sd)).sin() * 0.08;
                if g > 0.3 {
                    for q in -l_span..=l_span {
                        let qf = f64::from(q);
                        let yy = f64::from(gy - lh)
                            + qf.abs() * 0.18
                            + if q > 0 { qf * tilt } else { -qf * tilt * 0.3 }
                            - 0.5;
                        put!(x + qf, yy, leaf[if q > 2 { 2 } else { 3 }], 0);
                        put!(x + qf, yy + 1.0, leaf[1], 0);
                        if q.abs() < l_span - 1 {
                            put!(x + qf, yy - 1.0, leaf[4], 0);
                        }
                    }
                }
            }
            PlantKind::Berry => {
                let leaf = self.caches.plant_ramp(110.0, 0.5, 0.38, 4);
                let bh = (f64::from(o.pl_h) * g).round() as i32;
                for j in 0..bh {
                    let span = (f64::from(bh - j) * 0.6) as i32;
                    for q in -span..=span {
                        if hash2(q, j, sd) < 0.55 {
                            let ci = ((hash2(q, j, sd + 1) * 3.0) as usize).min(2) + 1;
                            put!(sx + f64::from(q), f64::from(gy - j), leaf[ci], 0);
                        }
                    }
                }
                let glow = 0.55 + 0.45 * (t * 2.0 + f64::from(sd)).sin() + o.pulse;
                for k in 0..4i32 {
                    let bx = sx + (hash2(k, 7, sd) - 0.5) * f64::from(bh);
                    let by = f64::from(gy) - hash2(k, 8, sd) * f64::from(bh) * 0.8 - 1.0;
                    put!(bx, by, pk(255, 196, 74), 255);
                    put!(bx + 1.0, by, pk(255, 150, 40), 220);
                    put!(bx, by - 1.0, pk(255, 236, 160), 255);
                    self.light(bx, by, 11.0, GradId::Berry, 0.5 * glow * self.glow_a);
                }
            }
            PlantKind::Vine => {
                let leaf = self.caches.plant_ramp(105.0, 0.55, 0.4, 4);
                let cy = gy;
                let len = (f64::from(o.pl_h) * g).round() as i32;
                let pulse = 0.6 + o.pulse * 0.8;
                let denom = f64::from(o.pl_h.max(1));
                for j in 0..len {
                    let x = sx
                        + (t * 0.8 + f64::from(sd) + f64::from(j) * 0.12).sin()
                            * 2.0
                            * (f64::from(j) / denom);
                    put!(x, f64::from(cy + j), leaf[1], 0);
                    if j % 3 == (sd % 3) as i32 {
                        let side = if (j / 3) % 2 == 1 { 1.0 } else { -1.0 };
                        put!(x + side, f64::from(cy + j), leaf[2], 0);
                    }
                    if j % 6 == 4 {
                        put!(x + 1.0, f64::from(cy + j), pk(255, 190, 70), 255);
                        put!(x + 1.0, f64::from(cy + j + 1), pk(255, 140, 40), 230);
                        put!(x + 2.0, f64::from(cy + j), pk(255, 232, 150), 255);
                        if j % 12 == 4 {
                            self.light(
                                x + 1.0,
                                f64::from(cy + j),
                                13.0,
                                GradId::Berry,
                                0.5 * pulse * self.glow_a,
                            );
                        }
                    }
                }
            }
            PlantKind::Moss => {
                let leaf = self.caches.plant_ramp(100.0, 0.5, 0.42, 4);
                for q in -5..=5i32 {
                    let len = ((2.0 + hash2(q, 2, sd) * 5.0) * g).round() as i32;
                    for j in 0..len {
                        let ci = if j == len - 1 {
                            3
                        } else {
                            1 + ((hash2(q, j, sd) * 2.0) as usize).min(1)
                        };
                        put!(sx + f64::from(q), f64::from(gy + j), leaf[ci], 0);
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------------ seabed ground
    fn compute_ground_column(
        &self,
        x: usize,
        wx: i32,
        slope: f64,
        out_px: &mut [u32],
        out_lit: &mut [u8],
        out_anim: &mut Vec<u16>,
    ) -> usize {
        let h = self.h;
        let hf = h as f64;
        let gy = i32::from(self.g_top[x]);
        let wxf = f64::from(wx);
        let n7 = vn1(wxf / 17.0, 7);
        let n9 = vn1(wxf / 13.0, 9);
        let n64 = vn1(wxf / 31.0, 64);
        let n71 = vn1(wxf / 19.0, 71);
        let n86 = vn1(wxf / 37.0, 86);
        let n87 = vn1(wxf / 13.0, 87);
        let fh = f64::from(self.g_form[x]);
        let wxu = wx as usize;

        let y_start = gy.clamp(0, h as i32) as usize;
        out_anim.clear();

        for y in y_start..h {
            let bi = self.pick_b(x, wxf, y);
            let bm = &self.biomes[bi];
            let id = bm.id;
            let d = (y as i32 - gy) as f64;
            let di = y as i32 - gy;
            let rel = hf * (bm.base + bm.drop) - f64::from(gy) + fh;

            let mut rk = false;
            let mut sh = 0.0_f64;
            let mut bx = 0.0_f64;
            let mut by = 0.0_f64;
            let mut d1 = 1e9_f64;
            let mut d2 = 1e9_f64;
            let mut id1 = 0i32;
            let mut id2 = 0i32;
            let mut bcol = 0i32;

            if (id == BiomeId::Kelp || id == BiomeId::Vents || id == BiomeId::Abyss)
                && rel > hf * if id == BiomeId::Kelp { 0.045 } else { 0.07 }
                && !(d < 2.0 && slope.abs() < 0.3)
            {
                if id == BiomeId::Kelp {
                    if d < rel * 1.25 + 12.0 {
                        sh = d + 2.5 * n71;
                        let cw = 13.0;
                        let ch = 7.0;
                        let gx0 = (wxf / cw).floor() as i32;
                        let gy0 = (sh / ch).floor() as i32;
                        for j in (gy0 - 1)..=(gy0 + 1) {
                            for i in (gx0 - 1)..=(gx0 + 1) {
                                let px = (f64::from(i) + 0.15 + 0.7 * hash2(i, j, 91)) * cw;
                                let py = (f64::from(j) + 0.15 + 0.7 * hash2(i, j, 92)) * ch;
                                let dd = ((wxf - px) / cw).powi(2) + ((sh - py) / ch).powi(2);
                                if dd < d1 {
                                    d2 = d1;
                                    id2 = id1;
                                    d1 = dd;
                                    bx = px;
                                    by = py;
                                    id1 = i.wrapping_mul(7919).wrapping_add(j);
                                } else if dd < d2 {
                                    d2 = dd;
                                    id2 = i.wrapping_mul(7919).wrapping_add(j);
                                }
                            }
                        }
                        let lim = (rel * 0.9 + 3.0) * (0.5 + 0.75 * vn1(bx / 41.0, 73))
                            + 9.0 * (vn1(bx / 11.0, 74) - 0.5)
                            + 5.0 * (hash2(id1, 1, 76) - 0.5);
                        rk = by < lim;
                    }
                } else {
                    bcol = (wxf / 5.0).floor() as i32;
                    let lim = (rel - hf * 0.05).min(34.0) * (0.7 + 0.45 * n86)
                        + 10.0 * (hash2(bcol, 4, 81) - 0.5)
                        + 4.0 * n87;
                    rk = d < lim;
                }
            }

            let c: u32;
            let mut l_u8 = 0u8;
            let mut is_anim = false;
            let yi = y as i32;
            let yf = y as f64;

            if rk {
                if id == BiomeId::Kelp {
                    let tone = hash2(id1, 0, 75);
                    let lgt = -(sh - by) / 7.0 * 1.3 - (wxf - bx) / 13.0 * 0.6;
                    let mut k =
                        2i32 + if tone > 0.72 {
                            1
                        } else if tone < 0.25 {
                            -1
                        } else {
                            0
                        } + if lgt > 0.3 {
                            1
                        } else if lgt < -0.45 {
                            -1
                        } else {
                            0
                        };
                    let gap = d2.sqrt() - d1.sqrt();
                    if gap < 0.12 {
                        k = if hash2(id1.min(id2), id1.max(id2), 93) < 0.45 {
                            0
                        } else {
                            k.min(1)
                        };
                    }
                    k += if slope < -0.3 {
                        1
                    } else if slope > 0.3 {
                        -1
                    } else {
                        0
                    } - if by > 22.0 + 6.0 * hash2(id1, 2, 76) {
                        1
                    } else {
                        0
                    };
                    let mut cc = bm.rock[k.clamp(0, 4) as usize];
                    if lgt > 0.5 && slope < 0.2 && hash2(wx, yi, 79) < 0.12 {
                        cc = bm.top[0];
                    }
                    c = cc;
                } else {
                    let u = wx - bcol * 5;
                    let jt = 9 + (hash2(bcol, 1, 81) * 6.0) as i32;
                    let jo = (hash2(bcol, 2, 81) * f64::from(jt)) as i32;
                    let tn = hash2(bcol, 3, 81);
                    let mut k = 2i32
                        + if tn > 0.65 {
                            1
                        } else if tn < 0.2 {
                            -1
                        } else {
                            0
                        };
                    if u == 0 {
                        k = 0;
                    } else if u == 1 {
                        k += 1;
                    } else if u == 4 {
                        k -= 1;
                    }
                    if (yi + jo) % jt == 0 && u != 0 {
                        k -= 1;
                    }
                    if d < 2.0 {
                        k += 1;
                    }
                    if d > (rel - hf * 0.05).min(34.0) * 0.7 - 4.0
                        + 10.0 * (hash2(bcol, 4, 81) - 0.5)
                    {
                        k -= 1;
                    }
                    let mut cc = bm.rock[k.clamp(0, 4) as usize];
                    let is_vents = id == BiomeId::Vents;
                    if u == 0
                        && hash2(bcol, yi >> 2, if is_vents { 83 } else { 85 })
                            > if is_vents { 0.965 } else { 0.985 }
                    {
                        cc = bm.speck[0];
                        l_u8 = if is_vents { 160 } else { 170 };
                    }
                    c = cc;
                }
            } else if fh > 5.0 && d < fh - 1.0 && !(d < 2.0 && slope.abs() < 0.35) {
                let bq = (yf + 3.0 * n7) * 0.19 + 0.9 * vn1(yf * 0.11 + wxf * 0.006, 8);
                let st = bq.floor() as i32;
                let fq = bq - f64::from(st);
                let hard = hash2(st, 1, 17) < 0.55;
                let bay = bayer(wxu, y);
                let mot = vn2(wxf / 8.0, yf / 4.0, 11) - 0.5;
                let mut kf = 2.2 + if hard { 0.3 } else { -0.35 } + mot * 0.6
                    - (d / fh.max(8.0)) * 0.9 * (0.8 + 0.4 * n9)
                    + if slope < -0.25 {
                        0.5
                    } else if slope > 0.25 {
                        -0.5
                    } else {
                        0.0
                    };
                if hard && fq < 0.17 && vn2(wxf / 10.0, f64::from(st) * 3.1, 12) > 0.35 {
                    kf += 0.8;
                }
                if !hard && fq > 0.8 && vn2(wxf / 10.0, f64::from(st) * 2.3, 13) > 0.5 {
                    kf -= 0.5;
                }
                let k = (kf + 0.5 + (bay - 0.47) * 0.45).floor() as i32;
                let mut cc = bm.rock[k.clamp(0, 4) as usize];
                if id == BiomeId::Cave && d < 3.0 && hash2(wx, yi, 23) < 0.3 {
                    cc = bm.top[1];
                }
                if (id == BiomeId::Abyss || id == BiomeId::Vents) && hash2(wx >> 1, st, 29) > 0.985
                {
                    cc = bm.speck[0];
                    l_u8 = 180;
                }
                c = cc;
            } else if id == BiomeId::Toon && di < 4 && vn1(wxf / 140.0, 41) > 0.55 {
                let slab = ((wx + if di > 1 { 3 } else { 0 }).rem_euclid(7)) == 0;
                let mut cc = if di == 0 {
                    hsl(225.0, 0.1, 0.6)
                } else if slab {
                    hsl(225.0, 0.1, 0.56)
                } else if hash2(wx, yi, 9) < 0.5 {
                    hsl(225.0, 0.12, 0.42)
                } else {
                    hsl(225.0, 0.12, 0.46)
                };
                if di == 3 {
                    cc = hsl(225.0, 0.14, 0.34);
                }
                c = cc;
            } else if di < if id == BiomeId::Cave { 3 } else { 2 } {
                let ti = ((hash2(wx, yi, 3) * bm.top.len() as f64) as usize).min(bm.top.len() - 1);
                let mut cc = bm.top[ti];
                if slope > 0.3 && di == 0 {
                    cc = mixc(cc, 0, 0.18);
                }
                if id == BiomeId::Cave && hash2(wx, yi, 21) < 0.07 {
                    cc = bm.speck[2];
                    l_u8 = 150;
                }
                c = cc;
            } else if id == BiomeId::Toon {
                let mut k = 3i32 - i32::from(di > 6) - i32::from(di > 18) - i32::from(di > 32);
                if bayer(wxu, y) < (f64::from(di % 6) / 6.0) * 0.5 {
                    k = (k - 1).max(0);
                }
                let mut cc = bm.body[k.clamp(0, 3) as usize];
                if hash2(wx, yi, 15) > 0.955 {
                    let si = ((hash2(wx, yi, 16) * bm.speck.len() as f64) as usize)
                        .min(bm.speck.len() - 1);
                    cc = bm.speck[si];
                }
                c = cc;
            } else if id == BiomeId::Zen && di < 11 {
                let ph = di % 3;
                let soft = di > 7;
                let mut k = if ph == 0 {
                    if soft { 2 } else { 3 }
                } else if ph == 1 {
                    2
                } else {
                    1
                };
                if slope > 0.3 && ph == 0 {
                    k -= 1;
                }
                let mut cc = bm.body[k.clamp(0, 3) as usize];
                if hash2(wx, yi, 5) < 0.008 {
                    let si = ((hash2(wx, yi, 6) * bm.speck.len() as f64) as usize)
                        .min(bm.speck.len() - 1);
                    cc = bm.speck[si];
                }
                c = cc;
            } else {
                let bay = bayer(wxu, y);
                let dd = d + 6.0 * (n64 - 0.5);
                let bs = (bi * 7) as u32;
                let m = vn2(wxf / 11.0, yf / 7.0, bs + 3) * 0.75
                    + hash2(wx >> 1, (yf * 0.7) as i32, bs + 4) * 0.25;
                let kf = 2.5 + (m - 0.5) * 1.7 - dd * 0.042
                    + if slope < -0.3 && d < 6.0 {
                        0.45
                    } else if slope > 0.3 && d < 6.0 {
                        -0.3
                    } else {
                        0.0
                    };
                let mut k = (kf + 0.5 + (bay - 0.47) * 0.5).floor() as i32;
                let pcx = (wxf / 7.0).floor() as i32;
                let pcy = (d / 5.0).floor() as i32;
                let ph = hash2(pcx, pcy, bs + 1);
                let p_thresh = if id == BiomeId::Meadow || id == BiomeId::Toon {
                    0.16
                } else if id == BiomeId::Zen {
                    0.1
                } else {
                    0.3
                } + (d * 0.004).min(0.15);
                let mut cc = if ph < p_thresh {
                    let prx = 1.0 + 1.4 * hash2(pcx, pcy, bs + 2);
                    let pry = (prx * (0.6 + 0.3 * hash2(pcx, pcy, bs + 5))).max(0.8);
                    let px = (f64::from(pcx) + 0.5) * 7.0
                        + (hash2(pcx, pcy, bs + 8) - 0.5) * (7.0 - 2.0 * prx);
                    let py = (f64::from(pcy) + 0.5) * 5.0
                        + (hash2(pcx, pcy, bs + 9) - 0.5) * (5.0 - 2.0 * pry);
                    let ex = (wxf + 0.5 - px) / prx;
                    let ey = (d + 0.5 - py) / pry;
                    if ex * ex + ey * ey < 1.0 {
                        let e = ex * 0.55 + ey;
                        let pt = hash2(pcx, pcy, bs + 10);
                        let is_rk = pt < 0.3;
                        let base = if is_rk {
                            3
                        } else {
                            (k + if pt > 0.8 { 1 } else { -1 }).clamp(0, 3)
                        };
                        let kk = if e < -0.45 {
                            base + 1
                        } else if e > 0.45 {
                            base - 1
                        } else {
                            base
                        };
                        if is_rk {
                            bm.rock[kk.clamp(0, 4) as usize]
                        } else {
                            bm.body[kk.clamp(0, 3) as usize]
                        }
                    } else {
                        let sy = (d - 0.5 - py) / pry;
                        if ex * ex + sy * sy < 1.0 && ey > 0.0 {
                            k -= 1;
                        }
                        bm.body[k.clamp(0, 3) as usize]
                    }
                } else {
                    bm.body[k.clamp(0, 3) as usize]
                };

                let hs = hash2(wx, yi, bs + 11);
                let sp_thresh = if id == BiomeId::Reef || id == BiomeId::Ruins {
                    0.965
                } else if id == BiomeId::Vents {
                    0.985
                } else {
                    0.98
                };
                if hs > sp_thresh {
                    let si = ((hash2(wx, yi, 6) * bm.speck.len() as f64) as usize)
                        .min(bm.speck.len() - 1);
                    cc = bm.speck[si];
                    if (id == BiomeId::Vents && si != 1 && hs > 0.994)
                        || (id == BiomeId::Abyss && si < 2 && hs > 0.99)
                    {
                        is_anim = true;
                    }
                }
                c = cc;
            }

            out_px[y] = c;
            out_lit[y] = if is_anim { 0 } else { l_u8 };
            if is_anim {
                out_anim.push(y as u16);
            }
        }
        y_start
    }

    pub fn draw_ground(&mut self) {
        let w = self.w;
        let h = self.h;
        let cam = self.cam_x;
        let t = self.time;
        let bypass = self.bypass_col_cache;

        if bypass {
            let mut col_px = vec![0u32; h];
            let mut col_lit = vec![0u8; h];
            let mut anim_ys = Vec::new();
            for x in 0..w {
                let wx = (cam + x as f64) as i32;
                let wxf = f64::from(wx);
                let slope = clamp(
                    f64::from(self.ground_y(wxf + 2.0) - self.ground_y(wxf - 2.0)) * 0.25,
                    -1.0,
                    1.0,
                );
                let y_start = self.compute_ground_column(
                    x,
                    wx,
                    slope,
                    &mut col_px,
                    &mut col_lit,
                    &mut anim_ys,
                );
                let mut idx = y_start * w + x;
                for y in y_start..h {
                    self.col[idx] = col_px[y];
                    self.fog[idx] = 0;
                    self.lit[idx] = col_lit[y];
                    idx += w;
                }
                if !anim_ys.is_empty() {
                    let anim_lit = (140.0 + 100.0 * (t * 2.0 + wxf).sin().max(0.0))
                        .round()
                        .clamp(0.0, 255.0) as u8;
                    for &ay in &anim_ys {
                        self.lit[usize::from(ay) * w + x] = anim_lit;
                    }
                }
            }
            return;
        }

        // Pass 1: find missed columns and populate row-major cache (parallel on cold-fill/switch).
        let mut misses: Vec<(usize, i32, usize, f64)> = Vec::new();
        for x in 0..w {
            let wx = (cam + x as f64) as i32;
            let slot = (wx as usize) & COL_RING_MASK;
            if self.col_cache.g_key[slot] != wx {
                let wxf = f64::from(wx);
                let slope = clamp(
                    f64::from(self.ground_y(wxf + 2.0) - self.ground_y(wxf - 2.0)) * 0.25,
                    -1.0,
                    1.0,
                );
                misses.push((x, wx, slot, slope));
            }
        }

        if misses.len() >= 16 {
            struct GroundColOut {
                slot: usize,
                wx: i32,
                y_start: usize,
                col_px: Vec<u32>,
                col_lit: Vec<u8>,
                anim_ys: Vec<u16>,
            }
            let aq: &Aquarium = self;
            let mut results: Vec<GroundColOut> = misses
                .iter()
                .map(|&(_x, wx, slot, _slope)| GroundColOut {
                    slot,
                    wx,
                    y_start: h,
                    col_px: vec![0u32; h],
                    col_lit: vec![0u8; h],
                    anim_ys: Vec::new(),
                })
                .collect();
            self.pool.par_items(&mut results, |i, slot_out| {
                let (x, wx, _slot, slope) = misses[i];
                let y_start = aq.compute_ground_column(
                    x,
                    wx,
                    slope,
                    &mut slot_out.col_px,
                    &mut slot_out.col_lit,
                    &mut slot_out.anim_ys,
                );
                slot_out.y_start = y_start;
            });
            for res in results {
                for y in res.y_start..h {
                    let off = y * COL_RING + res.slot;
                    self.col_cache.g_px[off] = res.col_px[y];
                    self.col_cache.g_lit[off] = res.col_lit[y];
                }
                self.col_cache.g_anim[res.slot] = res.anim_ys;
                self.col_cache.g_ystart[res.slot] = res.y_start as u16;
                self.col_cache.g_key[res.slot] = res.wx;
            }
        } else if !misses.is_empty() {
            let mut col_px = vec![0u32; h];
            let mut col_lit = vec![0u8; h];
            let mut anim_ys = Vec::new();
            for &(x, wx, slot, slope) in &misses {
                let y_start = self.compute_ground_column(
                    x,
                    wx,
                    slope,
                    &mut col_px,
                    &mut col_lit,
                    &mut anim_ys,
                );
                for y in y_start..h {
                    let off = y * COL_RING + slot;
                    self.col_cache.g_px[off] = col_px[y];
                    self.col_cache.g_lit[off] = col_lit[y];
                }
                self.col_cache.g_anim[slot].clear();
                self.col_cache.g_anim[slot].extend_from_slice(&anim_ys);
                self.col_cache.g_ystart[slot] = y_start as u16;
                self.col_cache.g_key[slot] = wx;
            }
        }

        // Pass 2: sequential row-major copy from ring cache into framebuffers.
        let cam_i = cam as i32;
        let slot0 = (cam_i as usize) & COL_RING_MASK;
        let first_len = w.min(COL_RING - slot0);
        let second_len = w - first_len;

        let mut min_top = h;
        let mut max_top = 0usize;
        {
            let g_ystart = &self.col_cache.g_ystart;
            let scr_top = &mut self.col_cache.scr_top;
            for x in 0..first_len {
                let t_y = g_ystart[slot0 + x];
                scr_top[x] = t_y;
                let tu = usize::from(t_y);
                if tu < min_top {
                    min_top = tu;
                }
                if tu > max_top {
                    max_top = tu;
                }
            }
            for (x, &t_y) in g_ystart.iter().enumerate().take(second_len) {
                let dx = first_len + x;
                scr_top[dx] = t_y;
                let tu = usize::from(t_y);
                if tu < min_top {
                    min_top = tu;
                }
                if tu > max_top {
                    max_top = tu;
                }
            }
        }

        let g_px = &self.col_cache.g_px;
        let g_lit = &self.col_cache.g_lit;
        let scr_top = &self.col_cache.scr_top;
        let col = &mut self.col;
        let fog = &mut self.fog;
        let lit = &mut self.lit;

        let transition_end = max_top.min(h);
        for y in min_top..transition_end {
            let src_px = &g_px[y * COL_RING..y * COL_RING + COL_RING];
            let src_lit = &g_lit[y * COL_RING..y * COL_RING + COL_RING];
            let ro = y * w;
            let dst_c = &mut col[ro..ro + w];
            let dst_f = &mut fog[ro..ro + w];
            let dst_l = &mut lit[ro..ro + w];
            let y16 = y as u16;
            for x in 0..first_len {
                if y16 >= scr_top[x] {
                    dst_c[x] = src_px[slot0 + x];
                    dst_f[x] = 0;
                    dst_l[x] = src_lit[slot0 + x];
                }
            }
            for x in 0..second_len {
                let dx = first_len + x;
                if y16 >= scr_top[dx] {
                    dst_c[dx] = src_px[x];
                    dst_f[dx] = 0;
                    dst_l[dx] = src_lit[x];
                }
            }
        }

        for y in transition_end..h {
            let src_px = &g_px[y * COL_RING..y * COL_RING + COL_RING];
            let src_lit = &g_lit[y * COL_RING..y * COL_RING + COL_RING];
            let ro = y * w;
            col[ro..ro + first_len].copy_from_slice(&src_px[slot0..slot0 + first_len]);
            lit[ro..ro + first_len].copy_from_slice(&src_lit[slot0..slot0 + first_len]);
            if second_len > 0 {
                col[ro + first_len..ro + w].copy_from_slice(&src_px[..second_len]);
                lit[ro + first_len..ro + w].copy_from_slice(&src_lit[..second_len]);
            }
            fog[ro..ro + w].fill(0);
        }

        // Apply rare animated speck highlights (Vents / Abyss).
        for x in 0..w {
            let slot = (slot0 + x) & COL_RING_MASK;
            let anim = &self.col_cache.g_anim[slot];
            if !anim.is_empty() {
                let wxf = f64::from(cam_i + x as i32);
                let anim_lit = (140.0 + 100.0 * (t * 2.0 + wxf).sin().max(0.0))
                    .round()
                    .clamp(0.0, 255.0) as u8;
                for &ay in anim {
                    self.lit[usize::from(ay) * w + x] = anim_lit;
                }
            }
        }
    }

    // ------------------------------------------------------------------ ceiling (glow cave)
    pub fn draw_ceiling(&mut self) {
        let w = self.w;
        let h = self.h;
        let cam = self.cam_x;
        let bypass = self.bypass_col_cache;

        let mut max_cy_i = -1i32;
        for &c in &self.ceil[..w] {
            let ci = i32::from(c);
            if ci > max_cy_i {
                max_cy_i = ci;
            }
        }

        if max_cy_i >= 0 {
            let rp_src = &self.biomes[BiomeId::Cave.index()].rock;
            let rp = [rp_src[0], rp_src[1], rp_src[2], rp_src[3], rp_src[4]];
            let moss = self.caches.plant_ramp(100.0, 0.5, 0.4, 4);

            if bypass {
                for x in 0..w {
                    let cy = i32::from(self.ceil[x]);
                    if cy < 0 {
                        continue;
                    }
                    let wx = (cam + x as f64) as i32;
                    let y_end = (cy as usize).min(h.saturating_sub(1));
                    for y in 0..=y_end {
                        let d = cy - y as i32;
                        let c = if d < 1 {
                            moss[2]
                        } else if d < 3 {
                            if hash2(wx, y as i32, 4) < 0.5 {
                                moss[1]
                            } else {
                                rp[3]
                            }
                        } else {
                            let idx = usize::from(d <= 10)
                                + usize::from(hash2(wx >> 1, (y as i32) >> 1, 8) < 0.3);
                            rp[idx.min(4)]
                        };
                        let i = y * w + x;
                        self.col[i] = c;
                        self.fog[i] = 0;
                        self.lit[i] = 0;
                    }
                }
            } else {
                // Pass 1: fill missed ceiling columns into row-major cache.
                for x in 0..w {
                    let cy = i32::from(self.ceil[x]);
                    if cy < 0 {
                        continue;
                    }
                    let wx = (cam + x as f64) as i32;
                    let slot = (wx as usize) & COL_RING_MASK;
                    if self.col_cache.c_key[slot] == wx {
                        continue;
                    }
                    let y_end = (cy as usize).min(h.saturating_sub(1));
                    for y in 0..=y_end {
                        let d = cy - y as i32;
                        let c = if d < 1 {
                            moss[2]
                        } else if d < 3 {
                            if hash2(wx, y as i32, 4) < 0.5 {
                                moss[1]
                            } else {
                                rp[3]
                            }
                        } else {
                            let idx = usize::from(d <= 10)
                                + usize::from(hash2(wx >> 1, (y as i32) >> 1, 8) < 0.3);
                            rp[idx.min(4)]
                        };
                        self.col_cache.c_px[y * COL_RING + slot] = c;
                    }
                    self.col_cache.c_cy[slot] = cy as i16;
                    self.col_cache.c_key[slot] = wx;
                }

                // Pass 2: sequential row-major copy from ring cache into framebuffers.
                let cam_i = cam as i32;
                let slot0 = (cam_i as usize) & COL_RING_MASK;
                let first_len = w.min(COL_RING - slot0);
                let second_len = w - first_len;
                let y_lim = (max_cy_i as usize).min(h.saturating_sub(1));
                let c_px = &self.col_cache.c_px;
                let ceil = &self.ceil;
                let col = &mut self.col;
                let fog = &mut self.fog;
                let lit = &mut self.lit;
                for y in 0..=y_lim {
                    let src_row = &c_px[y * COL_RING..y * COL_RING + COL_RING];
                    let ro = y * w;
                    let dst_c = &mut col[ro..ro + w];
                    let dst_f = &mut fog[ro..ro + w];
                    let dst_l = &mut lit[ro..ro + w];
                    let yi16 = y as i16;
                    for x in 0..first_len {
                        if yi16 <= ceil[x] {
                            dst_c[x] = src_row[slot0 + x];
                            dst_f[x] = 0;
                            dst_l[x] = 0;
                        }
                    }
                    for (x, &px_v) in src_row.iter().enumerate().take(second_len) {
                        let dx = first_len + x;
                        if yi16 <= ceil[dx] {
                            dst_c[dx] = px_v;
                            dst_f[dx] = 0;
                            dst_l[dx] = 0;
                        }
                    }
                }
            }
        }

        let mut objs = std::mem::take(&mut self.objs);
        for o in &mut objs {
            if !o.is_ceil || o.g <= 0.001 {
                continue;
            }
            let sx = o.x - cam;
            if sx < -20.0 || sx > w as f64 + 20.0 {
                continue;
            }
            let cy = match o.cy {
                Some(v) => v,
                None => {
                    let v = self.ceil_y(o.x);
                    o.cy = Some(v);
                    v
                }
            };
            if cy < 2 {
                continue;
            }
            if o.pulse > 0.0 {
                o.pulse = (o.pulse - 1.0 / 60.0 * 2.0).max(0.0);
            }
            if let Some(spr) = &o.spr {
                let x0 = (sx - f64::from(spr.ax)).round() as i32;
                self.blit(spr, x0, cy - 1, 0, 1.0, 0.0, 0.0, false);
            } else {
                let g_clamped = o.g.min(1.3);
                self.draw_plant(o, sx, cy, 0, g_clamped, 3);
            }
        }
        self.objs = objs;
    }

    // ------------------------------------------------------------------ fish & special creatures
    pub fn draw_fish(&mut self, z0: f64, z1: f64) {
        let cam = self.cam_x;
        let t = self.time;
        let wf = self.w as f64;
        let nkg = clamp((self.night_k - 0.35) / 0.4, 0.0, 1.0);
        let glow_a = self.glow_a;
        let mut lights_n = 0usize;
        let mut glints_n = 0usize;

        let schools = std::mem::take(&mut self.schools);
        for sc in &schools {
            if sc.z < z0 || sc.z >= z1 {
                continue;
            }
            let fv = if sc.z < 0.7 {
                96u8
            } else if sc.z < 0.92 {
                48u8
            } else {
                0u8
            };
            let gather = self.build_gather;
            let (gcx, gcy) = if gather > 0.0 && sc.members.len() >= 2 {
                let n = sc.members.len() as f64;
                (
                    sc.members.iter().map(|m| m.x).sum::<f64>() / n,
                    sc.members.iter().map(|m| m.y).sum::<f64>() / n,
                )
            } else {
                (0.0, 0.0)
            };
            let gather = if sc.members.len() >= 2 { gather } else { 0.0 };
            for m in &sc.members {
                let right = m.vx >= 0.0;
                let (mx, my) = if gather > 0.0 {
                    (m.x + (gcx - m.x) * gather, m.y + (gcy - m.y) * gather)
                } else {
                    (m.x, m.y)
                };
                if sc.sp.puff && t - m.puff_t < 2.4 {
                    let key = (hash_str(&sc.sp.id), (sc.z * 100.0).round() as i32);
                    let pf = Arc::clone(self.caches.puffed.entry(key).or_insert_with(|| {
                        let sz = (sc.set.ht as f64 * 0.8 + 2.0).round() as usize;
                        Arc::new(make_puffed(&sc.sp, sz))
                    }));
                    let spr = if right { &pf.right } else { &pf.left };
                    let x0 = (mx - cam - spr.w as f64 * 0.5).round() as i32;
                    let y0 = (my - spr.h as f64 * 0.5).round() as i32;
                    self.blit(spr, x0, y0, fv, 1.0, 0.0, 0.0, false);
                    continue;
                }
                let frs = if right { &sc.set.right } else { &sc.set.left };
                if frs.is_empty() {
                    continue;
                }
                let fi = (m.ph as usize) % frs.len();
                let fr = &frs[fi];
                let x0 = (mx - cam - fr.w as f64 * 0.5).round() as i32;
                let cy_off = fr.cy.map_or(fr.h as f64 * 0.5, f64::from);
                let y0 = (my - cy_off).round() as i32;
                if x0 < -(fr.w as i32) || x0 > self.w as i32 {
                    continue;
                }
                self.blit(fr, x0, y0, fv, 1.0, 0.0, 0.0, false);

                let ga = t - sc.glint - (mx - cam) / wf * 0.3;
                if nkg > 0.0 && ga > 0.0 && ga < 0.55 && sc.set.len >= 8 {
                    let e = (PI * ga / 0.55).sin();
                    let k = e * e * (0.55 + 0.25 * (m.ph * 1.7).sin()) * nkg;
                    self.shine_spr(fr, x0, y0, k, right);
                    if glints_n < 70 && k > 0.12 {
                        glints_n += 1;
                        self.light(
                            mx - cam,
                            my - sc.set.ht as f64 * 0.1,
                            clamp(sc.set.len as f64 * 0.75, 6.0, 15.0),
                            GradId::Lure,
                            k * 0.12,
                        );
                    }
                }
                if let Some(gl) = sc.sp.glow
                    && lights_n < 40
                    && glow_a > 0.4
                {
                    lights_n += 1;
                    let is_angler = sc.sp.kind == FishKind::Angler;
                    let lx = mx - cam
                        + if is_angler {
                            (if right { 1.0 } else { -1.0 }) * fr.w as f64 * 0.45
                        } else {
                            0.0
                        };
                    let ly = my - if is_angler { fr.h as f64 * 0.35 } else { 0.0 };
                    self.light(lx, ly, gl.r, grad_for(rgb_arr(gl.color)), gl.i * glow_a);
                }
            }
        }
        self.schools = schools;
    }

    pub fn draw_specials(&mut self) {
        let cam = self.cam_x;
        let nk = self.night_k;
        let glow_a = self.glow_a;

        let specials = std::mem::take(&mut self.specials);
        for s in &specials {
            if s.k == SpecialKind::Whale || s.k == SpecialKind::Serpent {
                continue;
            }
            let sx = s.x - cam;
            match &s.sprites {
                SpecialSprites::Jelly(set) => {
                    if set.frames.is_empty() {
                        continue;
                    }
                    let nf = set.frames.len();
                    let phase = (s.ph * 2.2 / TAU).rem_euclid(1.0);
                    let fi = ((phase * nf as f64) as usize).min(nf - 1);
                    let fr = &set.frames[fi];
                    self.blit(
                        fr,
                        (sx - fr.w as f64 * 0.5).round() as i32,
                        s.y.round() as i32,
                        20,
                        1.0,
                        0.0,
                        0.0,
                        true,
                    );
                    let gid = set.grad.unwrap_or_else(|| jelly_grad(set.hue));
                    self.light(
                        sx,
                        s.y + set.bh as f64 * 0.6 + 3.0,
                        24.0,
                        gid,
                        0.5 * glow_a * (0.75 + 0.25 * (s.ph * 2.2).sin()),
                    );
                }
                SpecialSprites::Sub(set) => {
                    let right = s.vx >= 0.0;
                    let fi = ((s.ph * 10.0) as usize) & 3;
                    let fr = if right { &set.right[fi] } else { &set.left[fi] };
                    let y = (s.y + (s.ph * 0.7).sin() * 2.0 - fr.h as f64).round() as i32;
                    self.blit(
                        fr,
                        (sx - fr.w as f64 * 0.5).round() as i32,
                        y,
                        0,
                        1.0,
                        0.0,
                        0.0,
                        false,
                    );
                    if nk > 0.15 {
                        let nx = sx
                            + (if right { 1.0 } else { -1.0 })
                                * (f64::from(set.nose.0) - fr.w as f64 * 0.5);
                        let ny = f64::from(y + set.nose.1);
                        self.light(nx, ny, 6.0, GradId::Cold, 0.6 * nk);
                        for k in 1..22 {
                            let d = f64::from(k * 3);
                            let hx = nx + (if right { 1.0 } else { -1.0 }) * d;
                            let hy = ny + d * 0.1;
                            let half = d * 0.3;
                            let a = (0.16 - f64::from(k) * 0.0068) * nk;
                            self.light(hx, hy, 5.0 + f64::from(k) * 0.5, GradId::Lure, a);
                            if k > 3 {
                                self.light(
                                    hx,
                                    hy - half,
                                    4.0 + f64::from(k) * 0.45,
                                    GradId::Lure,
                                    a * 0.6,
                                );
                                self.light(
                                    hx,
                                    hy + half,
                                    4.0 + f64::from(k) * 0.45,
                                    GradId::Lure,
                                    a * 0.6,
                                );
                            }
                        }
                    }
                }
                SpecialSprites::Creature(set) => {
                    let right = s.vx >= 0.0;
                    let frs = if right { &set.right } else { &set.left };
                    if frs.is_empty() {
                        continue;
                    }
                    let rate = if s.rate > 0.0 {
                        s.rate
                    } else if s.k == SpecialKind::Manta {
                        3.0
                    } else {
                        4.0
                    };
                    let fi = ((s.ph * rate) as usize) % frs.len();
                    let fr = &frs[fi];
                    let y = if s.ground {
                        f64::from(self.ground_y(s.x)) - fr.h as f64 + 2.0
                    } else if s.k == SpecialKind::Seahorse {
                        f64::from(self.ground_y(s.x)) - s.hover - fr.h as f64
                            + (s.ph * 1.3).sin() * 2.0
                    } else {
                        s.y + (s.ph * 0.9).sin() * 3.0
                    };
                    let fv = if s.k == SpecialKind::Manta {
                        24u8
                    } else if s.k == SpecialKind::Mola {
                        30u8
                    } else {
                        0u8
                    };
                    self.blit(
                        fr,
                        (sx - fr.w as f64 * 0.5).round() as i32,
                        y.round() as i32,
                        fv,
                        1.0,
                        0.0,
                        0.0,
                        false,
                    );
                    if s.k == SpecialKind::Squid && nk > 0.3 {
                        self.light(sx, y + fr.h as f64 * 0.5, 9.0, GradId::Rose, 0.16 * nk);
                    }
                }
                SpecialSprites::None => {}
            }
        }
        self.specials = specials;
    }

    // ------------------------------------------------------------------ particles & marine snow
    pub fn draw_particles(&mut self) {
        let wf = self.w as f64;
        let hf = self.h as f64;
        let cam = self.cam_x;
        let t = self.time;
        let gl = self.glow_a;
        let ys = f64::from(self.y_surf);
        let span_y = (hf - ys).max(1.0);

        let n_snow = ((self.snow.len() as f64 * (0.4 + 0.6 * self.quality)).round() as usize)
            .min(self.snow.len());
        let snow_col = pk(200, 220, 232);
        for k in 0..n_snow {
            let f = self.snow[k];
            let x =
                (f.x - cam * f.z * 0.9 + (t * 0.3 + f.ph).sin() * 4.0).rem_euclid(wf + 20.0) - 10.0;
            let y = ys + 4.0 + (f.y * hf + t * 2.2 * f.z).rem_euclid(span_y);
            let fv = if f.z < 0.6 {
                150
            } else if f.z < 1.0 {
                80
            } else {
                20
            };
            self.px(x, y, snow_col, fv, if f.z > 1.0 { 40 } else { 0 });
        }

        let night = self.tod.w.night;
        let tod_glow = self.tod.glow;
        let parts = std::mem::take(&mut self.parts);
        for p in &parts {
            if p.life < 0.0 {
                continue;
            }
            let u = p.life / p.max.max(1e-4);
            match p.k {
                PartKind::Bub => {
                    let c = pk(200, 236, 255);
                    let hi = pk(255, 255, 255);
                    if p.r == 1 {
                        self.px(p.x, p.y, c, 20, 80);
                    } else {
                        self.px(p.x - 1.0, p.y, c, 30, 70);
                        self.px(p.x + 1.0, p.y, c, 30, 70);
                        self.px(p.x, p.y - 1.0, c, 30, 70);
                        self.px(p.x, p.y + 1.0, c, 30, 70);
                        self.px(p.x - 1.0, p.y - 1.0, hi, 0, 150);
                    }
                    if p.hot {
                        self.light(p.x, p.y, 6.0, GradId::Ember, 0.14);
                    }
                }
                PartKind::Puff => {
                    if bayer((p.x as i32 as usize) & 3, (p.y as i32 as usize) & 3) > u {
                        self.px(p.x, p.y, p.c, 20, 0);
                    }
                }
                PartKind::Smoke => {
                    if bayer((p.x as i32 as usize) & 3, (p.y as i32 as usize) & 3) > u * 1.1 {
                        self.px(p.x, p.y, pk(46, 40, 52), 60, 0);
                        self.px(p.x + 1.0, p.y, pk(60, 52, 64), 70, 0);
                    }
                }
                PartKind::Spark => {
                    let c = pk(255, 240, 170);
                    self.px(p.x, p.y, c, 0, 255);
                    if u < 0.5 {
                        self.px(p.x - 1.0, p.y, c, 0, 200);
                        self.px(p.x + 1.0, p.y, c, 0, 200);
                        self.px(p.x, p.y - 1.0, c, 0, 200);
                        self.px(p.x, p.y + 1.0, c, 0, 200);
                    }
                    self.light(p.x, p.y, 8.0, GradId::Gold, 0.4);
                }
                PartKind::Plank => {
                    let b = (PI * u.min(1.0)).sin();
                    if b > 0.35 {
                        let k = 0.55 + 0.45 * b;
                        let c = if p.hue != 0 {
                            pk((230.0 * k) as i32, (140.0 * k) as i32, (210.0 * k) as i32)
                        } else {
                            pk((110.0 * k) as i32, (220.0 * k) as i32, (230.0 * k) as i32)
                        };
                        self.px(p.x, p.y, c, 40, (200.0 * b).round() as u8);
                        if b > 0.85 {
                            self.light(
                                p.x,
                                p.y,
                                6.0,
                                if p.hue != 0 {
                                    GradId::Rose
                                } else {
                                    GradId::Bio
                                },
                                0.18 * b * (0.4 + 0.6 * night.max(tod_glow)),
                            );
                        }
                    }
                }
                PartKind::Twk => {
                    let b = (PI * u).sin();
                    if b > 0.3 {
                        self.px(p.x, p.y, pk(200, 232, 240), 70, (150.0 * b).round() as u8);
                    }
                }
                PartKind::Spore => {
                    let b = (PI * u).sin();
                    let c = if p.hue != 0 {
                        pk(255, 170, 230)
                    } else {
                        pk(170, 255, 150)
                    };
                    if b > 0.2 {
                        self.px(p.x, p.y, c, 0, 230);
                    }
                    if b > 0.7 {
                        self.light(
                            p.x,
                            p.y,
                            6.0,
                            if p.hue != 0 {
                                GradId::Rose
                            } else {
                                GradId::Moss
                            },
                            0.25 * gl,
                        );
                    }
                }
            }
        }
        self.parts = parts;
    }

    // ------------------------------------------------------------------ foreground & rim shade
    #[cfg(test)]
    pub(crate) fn draw_layer_objs_pub_mid(&mut self) {
        self.draw_layer_objs(LayerList::Mid, 0.4, 160, 1);
    }

    #[cfg(test)]
    pub(crate) fn draw_layer_objs_pub_back(&mut self) {
        self.draw_layer_objs(LayerList::Back, 0.7, 92, 2);
    }

    #[cfg(test)]
    pub(crate) fn ground_glow_pub_mid(&mut self) {
        self.ground_glow(LayerList::Mid, 1);
    }

    #[cfg(test)]
    pub(crate) fn ground_glow_pub_back(&mut self) {
        self.ground_glow(LayerList::Back, 2);
    }

    pub(crate) fn draw_fg_only(&mut self) {
        let cam = self.cam_x * 1.35;
        let h = self.h as i32;
        let wf = self.w as f64;
        let mut fg = std::mem::take(&mut self.fg);
        for o in &mut fg {
            let sx = o.x - cam;
            let ow = o.w.max(60) as f64;
            if sx < -ow - 20.0 || sx > wf + 80.0 {
                continue;
            }
            let by = h + 8;
            self.fg_draw = true;
            if let Some(spr) = &o.spr {
                let x0 = (sx - f64::from(spr.ax)).round() as i32;
                self.blit(spr, x0, by - spr.ay, 120, 1.0, 0.0, 0.42, false);
            } else {
                // Expand fg bounding box once per plant instead of per pixel.
                if self.w > 0 && self.h > 0 {
                    let px0 = (sx - ow - 120.0).max(0.0) as usize;
                    let px1 = ((sx + ow + 120.0) as usize).min(self.w - 1);
                    let py0 = (by - o.pl_h - 24).max(0) as usize;
                    if px0 <= px1 {
                        if px0 < self.fg_min_x {
                            self.fg_min_x = px0;
                        }
                        if px1 > self.fg_max_x {
                            self.fg_max_x = px1;
                        }
                        if py0 < self.fg_min_y {
                            self.fg_min_y = py0;
                        }
                        self.fg_max_y = self.h - 1;
                    }
                }
                self.draw_plant(o, sx, by, 120, 1.0, 4);
            }
            self.fg_draw = false;
        }
        self.fg = fg;
    }

    pub fn draw_fg(&mut self) {
        self.draw_fg_only();
        self.shade_fg();
    }

    pub fn shade_fg(&mut self) {
        let w = self.w;
        let h = self.h;
        if w < 2 || self.fg_min_y > self.fg_max_y || self.fg_min_x > self.fg_max_x {
            return;
        }
        let day = 1.0 - self.night_k * 0.85;
        let rim = pk(
            (70.0 + 160.0 * self.sun_n[0] * day) as i32,
            (80.0 + 170.0 * self.sun_n[1] * day) as i32,
            (90.0 + 165.0 * self.sun_n[2] * day) as i32,
        );
        let y_start = self.fg_min_y.max(1);
        let y_end = self.fg_max_y.min(h - 1);
        let x_start = self.fg_min_x.max(1);
        let x_end = self.fg_max_x.min(w - 2);
        if y_start > y_end || x_start > x_end {
            return;
        }
        let inv_h = 1.0 / h as f64;
        for y in y_start..=y_end {
            let ro = y * w;
            let depth = y as f64 * inv_h;
            let base = 150.0 - 95.0 * depth;
            for x in x_start..=x_end {
                let i = ro + x;
                if self.fgm[i] == 0 {
                    continue;
                }
                let up = self.fgm[i - w];
                let up2 = if y > 1 { self.fgm[i - 2 * w] } else { 0 };
                let lf = self.fgm[i - 1];
                let rt = self.fgm[i + 1];
                let mut f = base;
                if up == 0 {
                    self.col[i] = mixc(self.col[i], rim, 0.5);
                    f -= 35.0;
                } else if up2 == 0 {
                    self.col[i] = mixc(self.col[i], rim, 0.22);
                    f -= 15.0;
                } else if lf == 0 {
                    self.col[i] = mixc(self.col[i], rim, 0.18);
                }
                if lf == 0 || rt == 0 {
                    f += if bayer(x, y) < 0.5 { 55.0 } else { 30.0 };
                }
                self.fog[i] = f.clamp(0.0, 235.0) as u8;
            }
        }
    }

    // ------------------------------------------------------------------ final light + water compose
    pub fn compose_surface(&mut self) -> CpuSurface {
        let level = self.level;
        self.compose_surface_with_level(level)
    }

    pub fn compose_surface_with_level(&mut self, level: Level) -> CpuSurface {
        let tod = self.tod;
        let t = self.time;
        let cam = self.cam_x;
        let inp = ComposeInputs {
            w: self.w,
            h: self.h,
            lw: self.lw,
            lh: self.lh,
            lm_has_light: self.lm_has_light,
            lm_row_x0: &self.lm_row_x0,
            lm_row_x1: &self.lm_row_x1,
            lm_r: &self.lm_r,
            lm_g: &self.lm_g,
            lm_b: &self.lm_b,
            lx0: &self.lx0,
            lwx: &self.lwx,
            col: &self.col,
            fog: &self.fog,
            lit: &self.lit,
            fgm: &self.fgm,
            g_top: &self.g_top,
            c_sun: &self.c_sun,
            c_tint_r: &self.c_tint_r,
            c_tint_g: &self.c_tint_g,
            c_tint_b: &self.c_tint_b,
            row_water: &self.row_water,
            row_amb: &self.row_amb,
            row_ray: &self.row_ray,
            row_caus: &self.row_caus,
            ray_tex: self.ray_tex,
            caus: self.caus,
            vig: &self.vig,
            bayer_rows: &self.bayer_rows,
            sun_n: [
                self.sun_n[0] as f32,
                self.sun_n[1] as f32,
                self.sun_n[2] as f32,
            ],
            slant: tod.slant as f32,
            o1: (cam * 0.25 + t * 5.0 + (t * 0.31).sin() * 9.0) as i32,
            o2: (-cam * 0.12 - t * 3.3 + 300.0 + (t * 0.23 + 1.0).sin() * 12.0) as i32,
            o3: (cam * 0.4 + t * 1.7 + 610.0) as i32,
            c1y: (t * 9.0) as i32,
            c2y: (t * 6.0 + 20.0) as i32,
            t_a: (t * 7.0) as i32,
            t_b: (t * 5.0) as i32,
            cam_g: cam as i32,
            cam_f: (cam * 1.35) as i32,
            cam4: (cam * 0.4) as f32,
            cam7: (cam * 0.7) as f32,
            qual: self.quality as f32,
            abs_k: clamp(self.night_k * 1.1, 0.0, 1.0) as f32,
            bloom: (0.06 + 0.06 * tod.glow + self.kick * 0.05 + self.acc * 0.06) as f32,
            lk: (0.56 * (1.0 + self.kick * 0.55 + self.acc * 0.35)) as f32,
            ck: (1.0 + self.kick * 0.9) as f32,
        };
        compose_to_surface(&inp, &mut self.compose_workers, level, &self.pool)
    }
}
