//! Light through a window, landing on the back wall of a small room.
//!
//! The window is in a side wall and the light lands on the wall facing a level camera, which
//! sees it at an angle: the vertical edges of the patch stay vertical and its top and bottom
//! converge with distance. How soft a shadow edge is follows the distance the light travels
//! from the window to the wall, so the edge near the corner is crisp and the far edge is soft;
//! a plant outside is further from the wall than the frame, so its shadow is softer still.

use std::f64::consts::{PI, TAU};

use rayon::prelude::*;
use tiny_skia::{Color, FillRule, Pixmap};

use crate::canvas::{Canvas, Pen};
use crate::color::{Lab, lab32, mix};
use crate::cx::{Ctx, blur, lerp64, light_rig, shade, smoothstep};
use crate::math::FastFloor;
use crate::noise::Noise;
use crate::params::{LightSource, WindowLight, WindowScene};
use crate::random::Rng;

/// Hermite step from `-w` to `w`.
#[inline]
fn e(x: f64, w: f64) -> f64 {
    let t = ((x + w) / (2.0 * w)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn sst(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn fract(x: f64) -> f64 {
    x - x.fast_floor()
}

/// Points kept in square cells so a pixel only looks at the cells around it.
struct Grid {
    cell: f64,
    nx: i64,
    ny: i64,
    cells: Vec<Vec<[f64; 3]>>,
}

impl Grid {
    fn new(list: &[[f64; 3]], cell: f64, ls: f64, lt: f64) -> Self {
        let nx = (ls / cell).floor() as i64 + 1;
        let ny = (lt / cell).floor() as i64 + 1;
        let mut cells = vec![Vec::new(); (nx * ny) as usize];
        for d in list {
            let (gx, gy) = ((d[0] / cell).floor() as i64, (d[1] / cell).floor() as i64);
            if (0..nx).contains(&gx) && (0..ny).contains(&gy) {
                cells[(gy * nx + gx) as usize].push(*d);
            }
        }
        Self {
            cell,
            nx,
            ny,
            cells,
        }
    }

    fn near(&self, x: f64, y: f64, mut f: impl FnMut(&[f64; 3])) {
        let (gx, gy) = (
            (x / self.cell).fast_floor() as i64,
            (y / self.cell).fast_floor() as i64,
        );
        for j in -1..=1 {
            for i in -1..=1 {
                let (cx, cy) = (gx + i, gy + j);
                if (0..self.nx).contains(&cx) && (0..self.ny).contains(&cy) {
                    for d in &self.cells[(cy * self.nx + cx) as usize] {
                        f(d);
                    }
                }
            }
        }
    }
}

/// The window or filter with everything the seed chose for it.
enum Scene {
    Blinds {
        k: f64,
        open: f64,
        raise: f64,
        cross: bool,
        tr: f64,
    },
    Cross {
        nc: usize,
        nr: usize,
    },
    Arch {
        rr: f64,
        cur: f64,
        cw: f64,
    },
    Shoji {
        nc: usize,
        nr: usize,
        koshi: f64,
    },
    Round,
    Shutters {
        k: f64,
        slit: f64,
        right: bool,
    },
    Glass {
        nc: usize,
        nr: usize,
        k: f64,
        ph: Vec<f64>,
    },
    Rain {
        drops: Grid,
        trails: Vec<[f64; 5]>,
    },
    Curtain {
        nf: f64,
        both: bool,
        right: bool,
        cut: f64,
        vt: f64,
        ph: f64,
    },
    Stained {
        rr: f64,
        pts: Vec<(f64, f64, usize)>,
    },
    Leaves {
        spots: Grid,
    },
    Pool,
}

/// What a scene passes at a point of the window: transmission, the open aperture, and the
/// pane colour of stained glass.
struct Pass {
    t: f64,
    a: f64,
    pane: Option<usize>,
}

struct Window<'a> {
    scene: Scene,
    ls: f64,
    lt: f64,
    w: f64,
    noise: &'a Noise,
}

impl Window<'_> {
    fn rect(u: f64, v: f64, ss: f64, st: f64) -> f64 {
        e(u, ss) * e(1.0 - u, ss) * e(v, st) * e(1.0 - v, st)
    }

    fn bar(x: f64, c: f64, hw: f64, w: f64) -> f64 {
        e((x - c).abs() - hw, w)
    }

    fn arch_ap(&self, rr: f64, u: f64, v: f64, sig: f64) -> f64 {
        let xp = (u - 0.5) * self.ls;
        let yp = v * self.lt;
        let top = if yp < rr {
            e(rr - xp.hypot(yp - rr), sig)
        } else {
            1.0
        };
        top * e(0.5 - (u - 0.5).abs(), sig / self.ls) * e(1.0 - v, sig / self.lt)
    }

    fn pass(&self, u: f64, v: f64, ss: f64, st: f64, sig: f64) -> Pass {
        let (ls, lt, w) = (self.ls, self.lt, self.w);
        let (xp, yp) = (u * ls, v * lt);
        let fu = 0.022 * w / ls;
        let fv = 0.022 * w / lt;
        let rect = Self::rect;
        let bar = Self::bar;
        let mut pane = None;
        let (ap, m) = match &self.scene {
            Scene::Blinds {
                k,
                open,
                raise,
                cross,
                tr,
            } => {
                let ap = rect(u, v, ss, st);
                let mut m = ap * bar(u, 0.5, fu / 2.0, ss);
                if *cross {
                    m *= bar(v, *tr, fv / 2.0, st);
                }
                if v < *raise {
                    let ph = fract(v * k);
                    m *= e(open / 2.0 - (ph - 0.5).abs(), st * k);
                }
                m *= bar(v, raise + 0.012, 0.016, st);
                (ap, m)
            }
            Scene::Cross { nc, nr } => {
                let ap = rect(u, v, ss, st);
                let mut m = ap;
                for i in 1..*nc {
                    m *= bar(u, i as f64 / *nc as f64, fu * 0.4, ss);
                }
                for j in 1..*nr {
                    m *= bar(v, j as f64 / *nr as f64, fv * 0.4, st);
                }
                (ap, m)
            }
            Scene::Arch { rr, cur, cw } => {
                let ap = self.arch_ap(*rr, u, v, sig);
                let mut m = ap * bar(u, 0.5, fu * 0.4, ss);
                let yr = yp - rr;
                if yr < 0.0 {
                    for a in [PI * 0.25, PI * 0.75] {
                        let dd = (-a.sin() * (xp - ls / 2.0) + a.cos() * yr).abs();
                        m *= e(dd - 0.008 * w, sig);
                    }
                } else {
                    m *= bar(yr, 0.0, 0.008 * w, sig);
                }
                let cu = if *cur < 0.0 { u } else { 1.0 - u };
                if cu < *cw {
                    let f = 0.5 + 0.5 * (TAU * (cu * 24.0 + 0.25 * (v * 5.0).sin())).sin();
                    let edge = e(cw - cu, ss * 3.0);
                    m *= lerp64(0.42, 0.72, f) * edge + (1.0 - edge);
                }
                (ap, m)
            }
            Scene::Shoji { nc, nr, koshi } => {
                let ap = rect(u, v, ss, st);
                let mut m = ap * (0.8 + 0.05 * self.noise.fbm64(u * 18.0, v * 18.0, 2));
                for i in 1..*nc {
                    m *= bar(u, i as f64 / *nc as f64, 0.0035 * w / ls, ss);
                }
                for j in 1..*nr {
                    m *= bar(v, j as f64 / *nr as f64 * koshi, 0.006 * w / lt, st);
                }
                m *= e(koshi - v, st) * 0.94 + 0.06;
                m *= e(u - fu * 0.6, ss)
                    * e(1.0 - u - fu * 0.6, ss)
                    * e(v - fv * 0.6, st)
                    * e(1.0 - v - fv * 0.6, st);
                (ap, m)
            }
            Scene::Round => {
                let ap = e(ls / 2.0 - (xp - ls / 2.0).hypot(yp - lt / 2.0), sig);
                (ap, ap)
            }
            Scene::Shutters { k, slit, right } => {
                let ap = rect(u, v, ss, st);
                let mut m = ap * bar(u, 0.5, fu * 0.7, ss) * bar(v, 0.5, fv * 0.5, st);
                let louvred = if *right { u > 0.5 } else { u < 0.5 };
                if louvred {
                    let ph = fract(v * k);
                    m *= e(slit / 2.0 - (ph - 0.5).abs(), st * k);
                } else {
                    m *= e((u - 0.5).abs() - 0.08, ss) * 0.96 + 0.04;
                }
                (ap, m)
            }
            Scene::Glass { nc, nr, k, ph } => {
                let ap = rect(u, v, ss, st);
                let (ncf, nrf) = (*nc as f64, *nr as f64);
                let (gx, gy) = (u * ncf, v * nrf);
                let (bi, bj) = (gx.fast_floor(), gy.fast_floor());
                let (lu, lv) = (gx - bi, gy - bj);
                let mu = 0.012 * w * ncf / ls;
                let mv = 0.012 * w * nrf / lt;
                let (bi, bj) = (bi as i64, bj as i64);
                let phase = ph[((bi * 7 + bj * 3) & 63) as usize];
                let turned = (bi + bj) % 2 != 0;
                let (a2, b2) = if turned { (lv, lu) } else { (lu, lv) };
                let m = ap
                    * e(lu - mu, ss * ncf)
                    * e(1.0 - lu - mu, ss * ncf)
                    * e(lv - mv, st * nrf)
                    * e(1.0 - lv - mv, st * nrf)
                    * (0.78
                        + 0.22 * (TAU * (a2 * k + 0.18 * (TAU * b2 * 1.5 + phase).sin())).cos());
                (ap, m)
            }
            Scene::Rain { drops, trails } => {
                let ap = rect(u, v, ss, st);
                let mut m = ap * bar(u, 0.5, fu * 0.4, ss);
                let mut f = 1.0;
                drops.near(xp, yp, |d| {
                    let q = (xp - d[0]).hypot(yp - d[1]) / d[2];
                    if q < 1.4 {
                        f *= 1.0 - 0.42 * e(1.0 - q, 0.35)
                            + 0.5 * e(0.38 - (xp - d[0]).hypot(yp - d[1] - 0.4 * d[2]) / d[2], 0.2);
                    }
                });
                for t in trails {
                    let dy = yp - t[1];
                    if !(0.0..=t[2]).contains(&dy) {
                        continue;
                    }
                    let dx = (xp - t[0] - w * 0.005 * (dy / (w * 0.025) + t[4]).sin()).abs();
                    if dx < t[3] * 3.0 {
                        f *= 1.0 - 0.32 * e(t[3] - dx, sig * 0.4 + 1.0) * e(t[2] - dy, w * 0.03);
                    }
                }
                m *= f.clamp(0.0, 1.4);
                (ap, m)
            }
            Scene::Curtain {
                nf,
                both,
                right,
                cut,
                vt,
                ph,
            } => {
                let ap = rect(u, v, ss, st);
                let mut m = ap * bar(u, 0.5, fu * 0.4, ss);
                let curt = |cu: f64, ph: f64| {
                    let ed = cut
                        * if v < *vt {
                            1.0 - 0.6 * (v / vt).powi(2)
                        } else {
                            0.4 + 0.28 * sst(*vt, 1.0, v)
                        };
                    let wv = cu / ed;
                    if wv > 1.15 {
                        return 1.0;
                    }
                    let fd = (0.5 + 0.5 * (TAU * (wv * nf + 0.12 * (v * 5.0 + ph).sin())).sin())
                        .powf(1.5);
                    let cov = e(ed - cu, ss * 3.0);
                    1.0 - (cov * (0.72 - 0.5 * fd)).clamp(0.0, 1.0)
                };
                m *= if *both {
                    curt(u, *ph) * curt(1.0 - u, ph + 2.0)
                } else {
                    curt(if *right { 1.0 - u } else { u }, *ph)
                };
                (ap, m)
            }
            Scene::Stained { rr, pts } => {
                let ap = self.arch_ap(*rr, u, v, sig);
                let (mut d1, mut d2, mut k1) = (1e9f64, 1e9f64, 0);
                for q in pts {
                    let d = (xp - q.0).hypot(yp - q.1);
                    if d < d1 {
                        d2 = d1;
                        d1 = d;
                        k1 = q.2;
                    } else if d < d2 {
                        d2 = d;
                    }
                }
                pane = Some(k1);
                (ap, ap * e((d2 - d1) / 2.0 - 0.006 * w, sig))
            }
            Scene::Leaves { spots } => {
                let ap = e(0.56 - (u - 0.5).hypot(v - 0.5) * 1.05, 0.3);
                let mut f = 0.0;
                spots.near(xp, yp, |d| {
                    let q = (xp - d[0]).hypot(yp - d[1]);
                    f += e(d[2] - q, 0.25 * sig + d[2] * 0.4);
                });
                (ap, ap * f.clamp(0.0, 1.0))
            }
            Scene::Pool => {
                let ap = e(0.5 - (u - 0.5).hypot(v - 0.5), 0.22);
                let n = self.noise;
                let (x, y) = (xp / (w * 0.13), yp / (w * 0.13));
                let wx = x + 0.7 * n.fbm64(x * 0.6 + 3.0, y * 0.6 + 1.0, 3);
                let wy = y + 0.7 * n.fbm64(x * 0.6 + 8.0, y * 0.6 + 5.0, 3);
                let val = n.fbm64(wx * 1.2, wy * 1.2, 3);
                (ap, ap * (0.2 + 0.8 * (-val.abs() * 8.0).exp()))
            }
        };
        Pass { t: m, a: ap, pane }
    }
}

/// The shape of the plant beside the window.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Plant {
    Lance,
    Oval,
    Fan,
    Bamboo,
}

/// Plant shadow mask at increasing blur levels, in the window's coordinates.
struct PlantMask {
    tw: usize,
    th: usize,
    levels: Vec<Vec<f32>>,
}

const LV: [f64; 8] = [0.0, 1.5, 3.0, 6.0, 12.0, 24.0, 48.0, 96.0];

impl PlantMask {
    fn bil(&self, a: &[f32], x: f64, y: f64) -> f64 {
        let (tw, th) = (self.tw, self.th);
        let x = x.clamp(0.0, tw as f64 - 1.001);
        let y = y.clamp(0.0, th as f64 - 1.001);
        let (i, j) = (x as usize, y as usize);
        let (fx, fy) = (x - i as f64, y - j as f64);
        let k = j * tw + i;
        let g = |k: usize| f64::from(a[k]);
        (g(k) * (1.0 - fx) + g(k + 1) * fx) * (1.0 - fy)
            + (g(k + tw) * (1.0 - fx) + g(k + tw + 1) * fx) * fy
    }

    fn at(&self, u: f64, v: f64, sg: f64) -> f64 {
        if !(-0.5..=1.5).contains(&u) || !(-0.5..=1.5).contains(&v) {
            return 0.0;
        }
        let x = (u + 0.5) * self.tw as f64 / 2.0 - 0.5;
        let y = (v + 0.5) * self.th as f64 / 2.0 - 0.5;
        let mut i = 0;
        while i < LV.len() - 2 && LV[i + 1] < sg {
            i += 1;
        }
        let f = ((sg - LV[i]) / (LV[i + 1] - LV[i])).clamp(0.0, 1.0);
        self.bil(&self.levels[i], x, y) * (1.0 - f) + self.bil(&self.levels[i + 1], x, y) * f
    }
}

/// Draws the plant or bamboo in the window plane, where the sun shears it like the frame.
#[allow(clippy::too_many_arguments)]
fn plant_mask(
    kind: Plant,
    r: &mut Rng,
    wh: f64,
    ww: f64,
    ls: f64,
    lt: f64,
    w: f64,
    wind: f64,
) -> PlantMask {
    let tw = 512usize;
    let th = (512.0 * wh / ww).round() as usize;
    let mut pix = Pixmap::new(tw as u32, th as u32).expect("plant layer");
    let side = if r.chance(0.5) { -1.0 } else { 1.0 };
    let bam = kind == Plant::Bamboo;
    let sx = 0.5 + side * r.range(if bam { 0.18 } else { 0.3 }, if bam { 0.3 } else { 0.42 });
    let sy = 1.15;
    let ex = sx - side * r.range(if bam { 0.0 } else { 0.12 }, if bam { 0.08 } else { 0.26 });
    let ey = if bam { -0.1 } else { r.range(0.12, 0.26) };
    let mx = lerp64(sx, ex, 0.5) + side * r.range(0.04, 0.1);
    let my = lerp64(sy, ey, 0.5);
    let b2 = |t: f64, a: f64, b: f64, m: f64| {
        (1.0 - t) * (1.0 - t) * a + 2.0 * t * (1.0 - t) * m + t * t * b
    };
    let to_px = |sn: f64, tn: f64| {
        (
            ((sn + 0.5) * tw as f64 / 2.0) as f32,
            ((tn + 0.5) * th as f64 / 2.0) as f32,
        )
    };
    let wind_amp = wind * 0.12;
    let ll = match kind {
        Plant::Fan => 0.27,
        Plant::Oval => 0.34,
        Plant::Lance => 0.42,
        Plant::Bamboo => 0.3,
    };
    let copies = if wind > 0.6 { 2 } else { 1 };
    // a second, shifted copy in strong wind; alpha above 1 is ignored, as on a canvas
    let alpha = 1.0 / copies as f32 + 0.25;
    let mut g = Canvas::new(&mut pix);
    if alpha <= 1.0 {
        g.set_alpha(alpha);
    }
    let poly = |g: &mut Canvas, pts: &[(f64, f64)]| {
        let mut p = Pen::new();
        for &(a, b) in pts {
            let (x, y) = to_px(a, b);
            p.line_to(x, y);
        }
        p.close();
        g.fill(p, Color::BLACK, FillRule::Winding);
    };
    for k in 0..copies {
        let sway = (k as f64 - (copies as f64 - 1.0) / 2.0) * wind_amp * 2.0;
        let st: Vec<(f64, f64)> = (0..=40)
            .map(|i| {
                let t = f64::from(i) / 40.0;
                (b2(t, sx, ex, mx) + sway * t * t * 0.06, b2(t, sy, ey, my))
            })
            .collect();
        let sw = if bam { 0.009 } else { 0.012 } * w / ls;
        let taper = if bam { 0.2 } else { 0.5 };
        let normal = |i: usize| {
            let (a, b) = (st[i.saturating_sub(1)], st[(i + 1).min(40)]);
            let (dx, dy) = ((b.0 - a.0) * ls, (b.1 - a.1) * lt);
            let l = match dx.hypot(dy) {
                l if l != 0.0 => l,
                _ => 1.0,
            };
            (dx / l, dy / l, sw * (1.0 - taper * i as f64 / 40.0))
        };
        let mut outline = Vec::with_capacity(82);
        for (i, s) in st.iter().enumerate() {
            let (dx, dy, wd) = normal(i);
            outline.push((s.0 - dy * wd, s.1 + dx * wd * ls / lt));
        }
        for i in (0..=40).rev() {
            let (dx, dy, wd) = normal(i);
            outline.push((st[i].0 + dy * wd, st[i].1 - dx * wd * ls / lt));
        }
        poly(&mut g, &outline);
        let mut leaves: Vec<(f64, f64, Option<f64>)> = Vec::new();
        if bam {
            for t in [0.3, 0.48, 0.64, 0.8] {
                for j in 0..4 {
                    let sd = if j % 2 == 1 { 1.0 } else { -1.0 };
                    leaves.push((t, sd, Some(PI / 2.0 + sd * r.range(0.5, 1.3))));
                }
            }
        } else {
            for i in 0..7 {
                let t = 0.22 + 0.78 * f64::from(i) / 6.0;
                leaves.push((t, if i % 2 == 1 { 1.0 } else { -1.0 }, None));
            }
        }
        for (t, sd, fixed) in leaves {
            let k = (t * 40.0).round() as usize;
            let (a, b) = (st[k.saturating_sub(1)], st[(k + 1).min(40)]);
            let ta = ((b.1 - a.1) * lt).atan2((b.0 - a.0) * ls);
            let kf = k as f64;
            let an = fixed.unwrap_or(ta + sd * (0.75 + 0.25 * (kf * 1.7).sin())) + sway * 0.5;
            let len = ls * ll * (1.05 - 0.4 * t) * (0.85 + 0.3 * (kf * 2.3 + sd).sin().abs());
            let (bx, by) = (st[k].0 * ls, st[k].1 * lt);
            let (ca, sa) = (an.cos(), an.sin());
            let pt = |u: f64, v: f64| ((bx + ca * u - sa * v) / ls, (by + sa * u + ca * v) / lt);
            let mut o = Vec::new();
            if kind == Plant::Fan {
                o.push(pt(0.0, 0.0));
                for j in 0..=16 {
                    let q = -0.62 + 1.24 * f64::from(j) / 16.0;
                    let rr = len * if j == 8 { 0.72 } else { 1.0 };
                    o.push(pt(q.cos() * rr, q.sin() * rr));
                }
            } else {
                let (wid, pw) = match kind {
                    Plant::Oval => (0.52, 0.7),
                    Plant::Lance => (0.27, 1.15),
                    _ => (0.15, 1.15),
                };
                let pet = if bam { 0.02 } else { 0.14 } * len;
                o.push(pt(0.0, -0.012 * ls));
                o.push(pt(pet, -0.008 * ls));
                let half = |j: i32| {
                    let u = f64::from(j) / 18.0;
                    (
                        u,
                        len * wid * 0.5 * (PI * (u * 1.08).min(1.0)).sin().powf(pw),
                    )
                };
                for j in 0..=18 {
                    let (u, hw) = half(j);
                    o.push(pt(pet + u * len, hw));
                }
                for j in (0..=18).rev() {
                    let (u, hw) = half(j);
                    o.push(pt(pet + u * len, -hw));
                }
                o.push(pt(pet, 0.008 * ls));
                o.push(pt(0.0, 0.012 * ls));
            }
            poly(&mut g, &o);
        }
    }
    drop(g);
    let base: Vec<f32> = pix
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|px| (f32::from(px[3]) / 255.0 * 1.15).min(1.0))
        .collect();
    let levels = LV
        .iter()
        .map(|&sg| {
            let mut a = base.clone();
            if sg > 0.0 {
                blur(&mut [&mut a], tw, [0, 0, tw, th], sg);
            }
            a
        })
        .collect();
    PlantMask { tw, th, levels }
}

pub(crate) fn draw(cx: &mut Ctx, p: &WindowLight) {
    if p.window == WindowScene::Bands {
        bands(cx, p);
        return;
    }
    let pal = &cx.pal;
    let dark = pal.dark;
    let (w, h) = (cx.w, cx.h);
    let (wf, hf) = (cx.wf, cx.hf);
    let sc = p.window;
    let r = &mut cx.rng;
    let field = matches!(sc, WindowScene::Leaves | WindowScene::Pool);
    let night = p.light == LightSource::Lamp;
    let moon = p.light == LightSource::Moon;
    let low = p.light == LightSource::LowSun;
    let high = p.light == LightSource::HighSun;
    // window width and height ranges in metres; a round window takes its width as height
    let sz = match sc {
        WindowScene::Blinds => [1.1, 1.4, 1.3, 1.6],
        WindowScene::Cross => [1.0, 1.3, 1.2, 1.5],
        WindowScene::Arch => [0.8, 1.0, 1.7, 2.0],
        WindowScene::Shoji => [1.2, 1.5, 1.3, 1.5],
        WindowScene::Round => [0.9, 1.1, 0.0, 0.0],
        WindowScene::Shutters => [1.1, 1.3, 1.3, 1.6],
        WindowScene::GlassBlock => [1.0, 1.2, 1.0, 1.2],
        WindowScene::Rain => [1.0, 1.2, 1.3, 1.5],
        WindowScene::Curtain => [1.2, 1.4, 1.6, 1.9],
        WindowScene::StainedGlass => [0.8, 0.95, 1.6, 1.8],
        WindowScene::Leaves => [2.4, 2.6, 2.4, 2.6],
        WindowScene::Pool | WindowScene::Bands => [2.6, 2.8, 2.0, 2.2],
    };
    let ww = r.range(sz[0], sz[1]);
    let wh = if sz[2] != 0.0 {
        r.range(sz[2], sz[3])
    } else {
        ww
    };
    let zn = r.range(0.25, 0.7);
    let y1 = 2.2;
    // the sun: how far the patch stretches along the wall per metre of window, and how
    // steeply its top edge falls
    let q = if low {
        r.range(1.2, 1.7)
    } else if high {
        r.range(0.7, 1.0)
    } else {
        r.range(0.8, 1.3)
    };
    let sl = if low {
        r.range(0.12, 0.28)
    } else if high {
        r.range(0.55, 0.85)
    } else {
        r.range(0.25, 0.6)
    };
    let dl = (q * q + (sl * q) * (sl * q) + 1.0).sqrt();
    let (dx, dy, dz) = (q / dl, -sl * q / dl, 1.0 / dl);
    // at night a street lamp outside: a point light, so the patch spreads out from it
    let lamp = if night {
        let a = -r.range(3.0, 4.5);
        let b = y1 + r.range(1.0, 1.8);
        let c = -(zn + ww) - r.range(2.5, 4.0);
        Some([a, b, c])
    } else {
        None
    };
    let rl = 0.12 * (1.0 + 2.0 * p.softness);
    let soft_k = match sc {
        WindowScene::Shoji | WindowScene::Curtain => 1.6,
        WindowScene::Leaves => 1.4,
        WindowScene::Pool => 1.2,
        _ => 1.0,
    };
    let ang_r = 0.0047 * (1.6 + 3.2 * p.softness) * soft_k * if moon { 1.25 } else { 1.0 };
    let sd = if r.chance(0.5) { 1.0 } else { -1.0 };
    let ls = wf * 0.5;
    let lt = ls * wh / ww;
    let kp = ls / ww;
    let dim = match sc {
        WindowScene::Shoji => 0.85,
        WindowScene::Curtain => 0.92,
        WindowScene::Pool => 0.8,
        WindowScene::Leaves => 0.9,
        _ => 1.0,
    };
    let intensity = ((if night || moon { 0.52 } else { 0.78 }) + 0.2 * p.intensity) * dim;
    let wall0 = lab32(pal.at(pal.pick(0.1, 0.46)));
    let wall1 = lab32(pal.at(pal.pick(0.2, 0.6)));
    let lt_col = lab32(pal.at(if dark {
        if night || moon { 0.6 } else { 0.8 }
    } else {
        0.985
    }));
    let warm = lab32(pal.at(pal.pick(0.7, 0.86)));
    // wall point to window: window coordinates, distance the light travels from the window to
    // the wall, the half-width of the penumbra there, and (for the lamp) the distance from the
    // lamp to the window
    let trace = |x: f64, y: f64| -> [f64; 5] {
        if let Some(l) = lamp {
            let mu = x / (x - l[0]);
            let yw = y + mu * (l[1] - y);
            let zw = mu * l[2];
            let l2 = ((x - l[0]).powi(2) + (y - l[1]).powi(2) + l[2] * l[2]).sqrt();
            let lam = mu * l2;
            [
                (-zw - zn) / ww,
                (y1 - yw) / wh,
                lam,
                rl * lam / (l2 - lam).max(0.5),
                l2 - lam,
            ]
        } else {
            let lam = x / dx;
            [
                (lam * dz - zn) / ww,
                (y1 - (y - lam * dy)) / wh,
                lam,
                lam * ang_r,
                0.0,
            ]
        }
    };
    let to_wall = |u: f64, v: f64| -> (f64, f64) {
        let yw = y1 - v * wh;
        let zw = -(zn + u * ww);
        if let Some(l) = lamp {
            let k = l[2] / (l[2] - zw);
            return (l[0] * (1.0 - k), l[1] + k * (yw - l[1]));
        }
        let ll = -zw / dz;
        (ll * dx, yw + ll * dy)
    };
    // camera: level or nearly so, turned 10 to 24 degrees off the wall, close enough for
    // visible perspective; the lens is shifted to frame the patch
    let ps = (r.next() - 0.5).signum() * r.range(0.17, 0.42);
    let ph0 = r.range(-0.05, 0.05);
    let cf = [ps.sin() * ph0.cos(), ph0.sin(), ps.cos() * ph0.cos()];
    let cr = [ps.cos(), 0.0, -ps.sin()];
    let cu = [-ph0.sin() * ps.sin(), ph0.cos(), -ph0.sin() * ps.cos()];
    let cor: Vec<(f64, f64)> = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]
        .iter()
        .map(|&(u, v)| {
            let (x, y) = to_wall(u, v);
            (sd * x, y)
        })
        .collect();
    let tx = cor.iter().map(|c| c.0).sum::<f64>() / 4.0;
    let ty = cor.iter().map(|c| c.1).sum::<f64>() / 4.0;
    let sp = cor
        .iter()
        .map(|c| (c.0 - tx).abs())
        .chain(cor.iter().map(|c| (c.1 - ty).abs()))
        .fold(f64::NEG_INFINITY, f64::max)
        * 2.0;
    let dc = sp * r.range(1.3, 2.0);
    let cc = [tx - dc * cf[0], ty - dc * cf[1], -dc * cf[2]];
    let nd: Vec<(f64, f64)> = cor
        .iter()
        .map(|&(x, y)| {
            let v = [x - cc[0], y - cc[1], -cc[2]];
            let z = v[0] * cf[0] + v[1] * cf[1] + v[2] * cf[2];
            (
                (v[0] * cr[0] + v[2] * cr[2]) / z,
                (v[0] * cu[0] + v[1] * cu[1] + v[2] * cu[2]) / z,
            )
        })
        .collect();
    let a0 = nd.iter().map(|n| n.0).fold(f64::INFINITY, f64::min);
    let a1 = nd.iter().map(|n| n.0).fold(f64::NEG_INFINITY, f64::max);
    let b0 = nd.iter().map(|n| n.1).fold(f64::INFINITY, f64::min);
    let b1 = nd.iter().map(|n| n.1).fold(f64::NEG_INFINITY, f64::max);
    let fit = if field {
        2.0
    } else if low {
        r.range(0.74, 0.82)
    } else {
        r.range(0.68, 0.78)
    };
    let ff = fit * wf / (a1 - a0).max(b1 - b0);
    let cxs = wf * (0.5 + sd * r.range(0.0, 0.07));
    let cys = hf * r.range(0.5, 0.56);
    let ox = cxs - ff * (a0 + a1) / 2.0;
    let oy = cys + ff * (b0 + b1) / 2.0;
    // what stands in the light: each scene is its own window or filter
    let scene = match sc {
        WindowScene::Blinds => {
            let k = (18.0 + 12.0 * p.slats).round();
            let open = 0.6 + 0.25 * p.slat_open;
            let raise = r.range(0.5, 0.78);
            let cross = r.chance(0.45);
            let tr = raise + (1.0 - raise) * r.range(0.4, 0.6);
            Scene::Blinds {
                k,
                open,
                raise,
                cross,
                tr,
            }
        }
        WindowScene::Cross => {
            let nc = 2 + r.int(2);
            let nr = 2 + r.int(2);
            Scene::Cross { nc, nr }
        }
        WindowScene::Arch | WindowScene::StainedGlass => {
            let rr = ls / 2.0;
            let cur = if r.chance(0.5) { -1.0 } else { 1.0 };
            let cw = r.range(0.22, 0.32);
            if sc == WindowScene::Arch {
                Scene::Arch { rr, cur, cw }
            } else {
                let n = 11 + r.int(6);
                let mut pts = Vec::with_capacity(n);
                for i in 0..n {
                    let x = r.next() * ls;
                    let y = r.range(0.05, 1.0) * lt;
                    let k = if i == 0 { 3 } else { r.int(3) };
                    pts.push((x, y, k));
                }
                Scene::Stained { rr, pts }
            }
        }
        WindowScene::Shoji => {
            let nc = 6 + r.int(3);
            let nr = 3 + r.int(2);
            let koshi = r.range(0.74, 0.82);
            Scene::Shoji { nc, nr, koshi }
        }
        WindowScene::Round => Scene::Round,
        WindowScene::Shutters => {
            let k = (16.0 + 10.0 * p.slats).round();
            let slit = 0.22 + 0.18 * p.slat_open;
            let right = !r.chance(0.5);
            Scene::Shutters { k, slit, right }
        }
        WindowScene::GlassBlock => {
            let nc = 3 + r.int(2);
            let nr = 3usize.max((nc as f64 * lt / ls).round() as usize);
            let k = r.range(2.2, 3.2);
            let ph = (0..64).map(|_| r.next() * TAU).collect();
            Scene::Glass { nc, nr, k, ph }
        }
        WindowScene::Curtain => {
            let nf = r.range(5.0, 7.0);
            let both = r.chance(0.5);
            let right = !r.chance(0.5);
            let cut = if both {
                r.range(0.4, 0.46)
            } else {
                r.range(0.6, 0.72)
            };
            let vt = r.range(0.52, 0.64);
            let ph = r.next() * TAU;
            Scene::Curtain {
                nf,
                both,
                right,
                cut,
                vt,
                ph,
            }
        }
        WindowScene::Rain => {
            // droplets and trails; the loop limit is drawn again on every pass
            let mut drops = Vec::new();
            let mut i = 0;
            while i < 110 + r.int(40) {
                let rad = wf * r.range(0.004, 0.013) * if r.chance(0.12) { 1.7 } else { 1.0 };
                let x = r.next() * ls;
                let y = r.next() * lt;
                drops.push([x, y, rad]);
                i += 1;
            }
            let mut trails = Vec::new();
            let mut i = 0;
            while i < 5 + r.int(4) {
                let a = r.next() * ls;
                let b = r.range(-0.1, 0.6) * lt;
                let c = r.range(0.2, 0.5) * lt;
                let d = wf * r.range(0.002, 0.0035);
                let e = r.next() * TAU;
                trails.push([a, b, c, d, e]);
                i += 1;
            }
            Scene::Rain {
                drops: Grid::new(&drops, wf * 0.05, ls, lt),
                trails,
            }
        }
        WindowScene::Leaves => {
            let mut spots = Vec::new();
            let mut t = 0;
            while spots.len() < 1300 && t < 40000 {
                t += 1;
                let x = r.next() * ls;
                let y = r.next() * lt;
                if cx.noise.fbm64(x / wf * 3.2 + 3.0, y / wf * 3.2 + 7.0, 3) > r.range(-0.2, 0.18) {
                    let rad = wf * r.range(0.0024, 0.0064) * if r.chance(0.12) { 1.8 } else { 1.0 };
                    spots.push([x, y, rad]);
                }
            }
            Scene::Leaves {
                spots: Grid::new(&spots, wf * 0.025, ls, lt),
            }
        }
        WindowScene::Pool | WindowScene::Bands => Scene::Pool,
    };
    let stained_cols: Vec<Lab> = [
        pal.at(pal.pick(0.5, 0.4)),
        pal.at(pal.pick(0.72, 0.62)),
        pal.at(pal.pick(0.9, 0.86)),
        pal.acc,
    ]
    .into_iter()
    .map(lab32)
    .collect();
    // the plant or bamboo beside the window
    let pick_blinds = r.pick(&[Plant::Lance, Plant::Oval, Plant::Fan]);
    let pick_cross = r.pick(&[Plant::Lance, Plant::Oval]);
    let plant = match sc {
        WindowScene::Blinds => Some(pick_blinds),
        WindowScene::Cross => Some(pick_cross),
        WindowScene::Round => Some(Plant::Bamboo),
        _ => None,
    };
    let dpl = if plant == Some(Plant::Bamboo) {
        r.range(0.2, 0.4)
    } else {
        r.range(0.15, 0.35)
    };
    let mask = plant.map(|k| plant_mask(k, r, wh, ww, ls, lt, wf, p.wind));
    let window = Window {
        scene,
        ls,
        lt,
        w: wf,
        noise: &cx.noise,
    };
    // per pixel: transmission, the open aperture (skylight in the shadows), pane, and the
    // height on the window
    let px: Vec<(f32, f32, f32, i8)> = (0..h)
        .into_par_iter()
        .flat_map_iter(|y| {
            let window = &window;
            let mask = mask.as_ref();
            (0..w).map(move |x| {
                let a = (x as f64 + 0.5 - ox) / ff;
                let b = -(y as f64 + 0.5 - oy) / ff;
                let rz = cf[2] + a * cr[2] + b * cu[2];
                let t = -cc[2] / rz;
                let xw = sd * (cc[0] + t * (cf[0] + a * cr[0] + b * cu[0]));
                let yw = cc[1] + t * (cf[1] + b * cu[1]);
                if xw <= 0.01 {
                    return (0.0, 0.0, 0.0, -1);
                }
                let tw = trace(xw, yw);
                let (sn, tn) = (tw[0], tw[1]);
                let sig = tw[3] * kp;
                let mg = 0.1 + 3.0 * sig / ls;
                if !field && (sn < -mg || sn > 1.0 + mg || tn < -mg || tn > 1.0 + mg) {
                    return (0.0, 0.0, tn as f32, -1);
                }
                let o = window.pass(sn, tn, sig / ls, sig / lt, sig);
                let pm = mask.map_or(0.0, |m| {
                    let spread = if lamp.is_some() {
                        rl * (tw[2] + dpl) / (tw[4] - dpl).max(0.5)
                    } else {
                        (tw[2] + dpl) * ang_r
                    };
                    m.at(sn, tn, spread * kp / ls * m.tw as f64 / 2.0)
                });
                let pane = o.pane.map_or(-1, |k| k as i8);
                (o.a as f32, (o.t * (1.0 - 0.9 * pm)) as f32, tn as f32, pane)
            })
        })
        .collect();
    let mut glow: Vec<f32> = px.iter().map(|p| p.1).collect();
    blur(&mut [&mut glow], w, [0, 0, w, h], wf * 0.07);
    let n = &cx.noise;
    let enc = &cx.enc;
    let (cxu, cyv) = ((cxs / wf) as f32, (cys / hf) as f32);
    let light = intensity as f32;
    shade(&mut cx.pix, |x, y, u, v| {
        let q = y * w + x;
        let (ap, li, tn, pane) = px[q];
        let wl = mix(
            wall0,
            wall1,
            (0.55 - 0.7 * (u - cxu).hypot(v - cyv) + 0.04 * n.fbm(u * 5.0, v * 5.0, 3))
                .clamp(0.0, 1.0),
        );
        let lc = mix(lt_col, warm, (0.15 + 0.7 * tn).clamp(0.0, 1.0));
        let lit = if pane >= 0 {
            mix(lc, stained_cols[pane as usize], 0.55)
        } else {
            lc
        };
        let c = mix(
            mix(
                mix(wl, lc, (glow[q] * 0.5 * light).clamp(0.0, 1.0)),
                lc,
                ap * 0.12 * light,
            ),
            lit,
            li.clamp(0.0, 1.0) * light * (1.0 - 0.18 * tn.clamp(0.0, 1.0)),
        );
        enc.lab8(c)
    });
    cx.grain(0.02);
}

/// The first version of window light, kept as a scene: a close crop of wide blind stripes.
fn bands(cx: &mut Ctx, p: &WindowLight) {
    let pal = &cx.pal;
    let (wf, hf) = (cx.wf, cx.hf);
    let r = &mut cx.rng;
    let rig = light_rig(p.light_pos, r);
    let low = rig.len > 1.2;
    let al = rig.ang * 0.9 + r.range(-0.08, 0.08);
    let shm = if low {
        r.range(0.35, 0.55)
    } else {
        r.range(0.12, 0.3)
    };
    let sh = shm * if r.chance(0.5) { -1.0 } else { 1.0 };
    let e1 = [al.cos(), al.sin()];
    let e2 = [-(al + sh).sin(), (al + sh).cos()];
    let ls = wf * r.range(1.0, 1.3);
    let lt = hf * r.range(0.78, 1.0);
    let ccx = lerp64(0.5, rig.x, 0.4) * wf;
    let ccy = lerp64(0.52, rig.y, 0.35) * hf;
    let det = e1[0] * e2[1] - e1[1] * e2[0];
    let k = (5.0 + (p.slats * 4.0).round()) as f32;
    let open = (0.4 + 0.28 * p.slat_open) as f32;
    let s0 = (wf * (0.007 + 0.012 * p.softness)) as f32;
    let it = (0.5 + 0.3 * p.intensity) as f32;
    let wall0 = lab32(pal.at(pal.pick(0.12, 0.52)));
    let wall1 = lab32(pal.at(pal.pick(0.22, 0.66)));
    let lt_col = lab32(pal.at(pal.pick(0.82, 0.99)));
    let warm = lab32(pal.at(pal.pick(0.7, 0.9)));
    let e1 = e1.map(|v| v as f32);
    let e2 = e2.map(|v| v as f32);
    let (det, ls, lt, ccx, ccy) = (det as f32, ls as f32, lt as f32, ccx as f32, ccy as f32);
    let (w32, h32) = (wf as f32, hf as f32);
    let enc = &cx.enc;
    let s = smoothstep;
    shade(&mut cx.pix, |_, _, u, v| {
        let (x, y) = (u * w32 - ccx, v * h32 - ccy);
        let a = (x * e2[1] - y * e2[0]) / det;
        let b = (e1[0] * y - e1[1] * x) / det;
        let (sn, tn) = (a / ls + 0.5, b / lt + 0.5);
        let sig = s0 * (1.0 + 4.0 * tn.clamp(0.0, 1.0));
        let (ss, st) = (sig / ls, sig / lt);
        let ph = tn * k - (tn * k).fast_floor();
        let sk = st * k;
        let m = s(-sk, sk, open / 2.0 - (ph - 0.5).abs())
            * s(-ss, ss, sn)
            * s(-ss, ss, 1.0 - sn)
            * s(-st, st, tn)
            * s(-st, st, 1.0 - tn);
        let d2 = (sn - 0.5).powi(2) * 1.6 + (tn - 0.5).powi(2) * 1.6;
        let amb = 0.16 * it * (-d2 / 0.35).exp();
        let wl = mix(
            wall0,
            wall1,
            (0.5 + 0.6 * ((u - 0.5) * e2[0] + (v - 0.5) * e2[1])).clamp(0.0, 1.0),
        );
        let lc = mix(lt_col, warm, tn.clamp(0.0, 1.0));
        enc.lab8(mix(
            mix(wl, lc, amb),
            lc,
            m * it * (1.0 - 0.25 * tn.clamp(0.0, 1.0)),
        ))
    });
    cx.grain(0.03);
}
