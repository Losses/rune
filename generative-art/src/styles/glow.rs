//! Waves of light spread out from a source: lenses or crescents with a bright outer rim that
//! sink into the main colour inside. The further a wave is from focus, the more it blurs.

use std::f64::consts::FRAC_1_SQRT_2;

use rayon::prelude::*;

use crate::color::linear_light;
use crate::cx::{Ctx, FloatBuf, blur, emit};
use crate::params::{Glow, GlowLayout};
use crate::random::Rng;

/// What a shape reports at a point: signed distance in pixels, 0 at the outer edge to 1 at the
/// inner edge, and the strengths of the rim and inner lip highlights.
struct Sample {
    d: f64,
    s: f64,
    rim: f64,
    lip: f64,
}

enum Outline {
    /// A convex lens of height `h` on a shallow convex base of depth `b`, half width `a`.
    Lens {
        cx: f64,
        ct: f64,
        rt: f64,
        cb: f64,
        rb: f64,
        a: f64,
        rw: f64,
    },
    /// A crescent between two discs, thick on its axis with pointed tips.
    Crescent {
        sx: f64,
        sy: f64,
        ux: f64,
        uy: f64,
        ro: f64,
        e: f64,
        ri: f64,
        rw: f64,
    },
    /// A glowing disc.
    Disc { x: f64, y: f64, r: f64 },
}

impl Outline {
    fn at(&self, x: f64, y: f64) -> Option<Sample> {
        match *self {
            Outline::Lens {
                cx,
                ct,
                rt,
                cb,
                rb,
                a,
                rw,
            } => {
                let dx = x - cx;
                if dx > a + 2.0 || dx < -a - 2.0 {
                    return None;
                }
                let dt = dx.hypot(y - ct) - rt;
                let db = dx.hypot(y - cb) - rb;
                let d = dt.max(db);
                if d > 1.0 {
                    return None;
                }
                let it = (-dt).max(0.0);
                let ib = (-db).max(0.0);
                Some(Sample {
                    d,
                    s: it / (it + ib + 1e-6),
                    rim: (-it / rw).exp(),
                    lip: 0.6 * (-ib / (rw * 0.35).max(1.0)).exp(),
                })
            }
            Outline::Crescent {
                sx,
                sy,
                ux,
                uy,
                ro,
                e,
                ri,
                rw,
            } => {
                let (dx, dy) = (x - sx, y - sy);
                let yl = dx * ux + dy * uy;
                if yl < -2.0 {
                    return None;
                }
                let (px, py) = (-uy, ux);
                let xl = dx * px + dy * py;
                let d_o = xl.hypot(yl) - ro;
                let d_i = xl.hypot(yl + e) - ri;
                let d = d_o.max(-d_i);
                if d > 1.0 {
                    return None;
                }
                let io = (-d_o).max(0.0);
                let ii = d_i.max(0.0);
                Some(Sample {
                    d,
                    s: io / (io + ii + 1e-6),
                    rim: (-io / rw).exp(),
                    lip: 0.55 * (-ii / (rw * 0.6)).exp(),
                })
            }
            Outline::Disc { x: sx, y: sy, r } => {
                let d = (x - sx).hypot(y - sy) - r;
                if d > 1.0 {
                    return None;
                }
                Some(Sample {
                    d,
                    s: 0.0,
                    rim: 0.8,
                    lip: 0.0,
                })
            }
        }
    }
}

struct Shape {
    outline: Outline,
    bb: [f64; 4],
    /// Blur of the body and of its glow.
    sig: f64,
    sig_g: f64,
    /// Brightness of the body and strength of the glow.
    k: f32,
    ge: f32,
}

fn lens(cx: f64, base: f64, a: f64, h: f64, b: f64, rwk: f64) -> (Outline, [f64; 4]) {
    let rt = (a * a + h * h) / (2.0 * h);
    let ct = base - h + rt;
    let rb = (a * a + b * b) / (2.0 * b);
    let cb = base + b - rb;
    let rw = (h * rwk).max(1.2);
    (
        Outline::Lens {
            cx,
            ct,
            rt,
            cb,
            rb,
            a,
            rw,
        },
        [cx - a, base - h, cx + a, base + b],
    )
}

#[allow(clippy::too_many_arguments)]
fn crescent(
    sx: f64,
    sy: f64,
    ux: f64,
    uy: f64,
    r0: f64,
    t: f64,
    th: f64,
    rwk: f64,
) -> (Outline, [f64; 4]) {
    let ro = r0 + t;
    let e = t * (2.0 * r0 + t) / (2.0 * (r0 - (r0 + t) * th.cos()));
    let ri = r0 + e;
    let rw = t * rwk;
    let (px, py) = (-uy, ux);
    let mut bb: [f64; 4] = [1e9, 1e9, -1e9, -1e9];
    for j in 0..=16 {
        let ph = -th + 2.0 * th * f64::from(j) / 16.0;
        for rr in [ro, r0] {
            let x = sx + (ph.sin() * px + ph.cos() * ux) * rr;
            let y = sy + (ph.sin() * py + ph.cos() * uy) * rr;
            bb = [bb[0].min(x), bb[1].min(y), bb[2].max(x), bb[3].max(y)];
        }
    }
    (
        Outline::Crescent {
            sx,
            sy,
            ux,
            uy,
            ro,
            e,
            ri,
            rw,
        },
        bb,
    )
}

struct Colors {
    rim: [f32; 3],
    core: [f32; 3],
    deep: [f32; 3],
    lip: [f32; 3],
    glow: [f32; 3],
}

pub(crate) fn draw(cx: &mut Ctx, p: &Glow) {
    let pal = &cx.pal;
    let dark = pal.dark;
    let (wf, hf) = (cx.wf, cx.hf);
    let r = &mut cx.rng;
    let layout = match p.layout {
        GlowLayout::Auto => r.pick(&[
            GlowLayout::Swell,
            GlowLayout::Swell,
            GlowLayout::Broadcast,
            GlowLayout::Side,
            GlowLayout::Corner,
        ]),
        l => l,
    };
    let pad = (wf * 0.16).ceil() as usize;
    let mut f = FloatBuf::new(cx.w, cx.h, pad);
    let g0 = linear_light(pal.at(pal.pick(0.02, 0.24)));
    let g1 = linear_light(pal.at(pal.pick(0.06, 0.36)));
    let fw = f.w;
    for (y, ((rr, gg), bb)) in
        f.r.chunks_mut(fw)
            .zip(f.g.chunks_mut(fw))
            .zip(f.b.chunks_mut(fw))
            .enumerate()
    {
        let t = (((y as f64 - pad as f64 + 0.5) / hf).clamp(0.0, 1.0)) as f32;
        rr.fill(g0[0] + (g1[0] - g0[0]) * t);
        gg.fill(g0[1] + (g1[1] - g0[1]) * t);
        bb.fill(g0[2] + (g1[2] - g0[2]) * t);
    }
    let rim = linear_light(pal.at(pal.pick(0.8, 1.0)));
    let gk = if dark { 0.9 } else { 0.6 };
    let col = Colors {
        rim,
        core: linear_light(pal.at(pal.pick(0.5, 0.74))),
        deep: linear_light(pal.at(pal.pick(0.13, 0.34))),
        lip: linear_light(pal.at(pal.pick(0.58, 0.86))),
        glow: rim.map(|x| x * gk),
    };
    let bk = wf * (0.0012 + 0.006 * p.defocus);
    let irr = p.irregularity;
    let jit = |r: &mut Rng| 1.0 + irr * r.range(-0.25, 0.25);
    let mut shapes = Vec::new();
    if layout == GlowLayout::Swell {
        let mut y = hf * r.range(0.3, 0.55);
        let mut a = wf * r.range(0.13, 0.18);
        let mut gap = hf * (0.03 + 0.03 * p.spacing) * jit(r);
        let gq = r.range(1.38, 1.52);
        let rho = 0.19 + 0.08 * p.thickness;
        let mut k = 0;
        while k < 14 && y < hf * 1.25 {
            let h = if k == 0 {
                a * r.range(0.05, 0.08)
            } else {
                (a * rho * jit(r)).min(gap / gq * 0.95)
            };
            let sig = bk * (1.0 + 1.5 * (k as f64 - 1.0).abs());
            let (outline, bb) = lens(wf / 2.0, y, a, h, h * 0.12, 0.3);
            shapes.push(Shape {
                outline,
                bb,
                sig,
                sig_g: sig * 1.6 + h * 0.35,
                k: (0.75 + 0.25 * (k as f64 / 2.0).min(1.0)) as f32,
                ge: 0.55,
            });
            y += gap;
            gap *= gq * jit(r);
            a *= gq;
            k += 1;
        }
    } else {
        let (sx, sy, dirs, r0, th): (f64, f64, Vec<(f64, f64)>, f64, f64);
        match layout {
            GlowLayout::Broadcast => {
                sx = wf / 2.0;
                sy = hf * r.range(0.46, 0.54);
                dirs = vec![(0.0, -1.0), (0.0, 1.0)];
                r0 = wf * r.range(0.15, 0.19);
                th = r.range(1.0, 1.15);
            }
            GlowLayout::Side => {
                let left = r.chance(0.5);
                sx = if left { -wf * 0.06 } else { wf * 1.06 };
                sy = hf * r.range(0.35, 0.65);
                dirs = vec![(if left { 1.0 } else { -1.0 }, 0.0)];
                r0 = wf * r.range(0.12, 0.18);
                th = r.range(0.75, 0.95);
            }
            _ => {
                let cxl = r.chance(0.5);
                let cyt = r.chance(0.5);
                sx = if cxl { -wf * 0.04 } else { wf * 1.04 };
                sy = if cyt { -hf * 0.04 } else { hf * 1.04 };
                let l = FRAC_1_SQRT_2;
                dirs = vec![(if cxl { l } else { -l }, if cyt { l } else { -l })];
                r0 = wf * r.range(0.12, 0.18);
                th = r.range(0.8, 1.0);
            }
        }
        let lam = wf * (0.09 + 0.07 * p.spacing);
        let n = if layout == GlowLayout::Broadcast {
            3
        } else {
            4
        };
        for &(ux, uy) in &dirs {
            let mut rr = r0;
            for k in 0..n {
                let kf = f64::from(k);
                let t = rr * (0.2 + 0.12 * p.thickness) * jit(r);
                let sig = bk * (1.0 + 1.25 * kf);
                let (outline, bb) = crescent(sx, sy, ux, uy, rr, t, th, 0.28);
                shapes.push(Shape {
                    outline,
                    bb,
                    sig,
                    sig_g: sig * 1.7 + t * 0.35,
                    k: (1.0 - 0.07 * kf) as f32,
                    ge: 0.5,
                });
                rr += lam * (1.0 + 0.28 * kf) * jit(r);
            }
        }
        if layout == GlowLayout::Broadcast && p.source_glow > 0.4 {
            let pr = wf * r.range(0.07, 0.09);
            shapes.push(Shape {
                outline: Outline::Disc {
                    x: sx,
                    y: sy,
                    r: pr,
                },
                bb: [sx - pr, sy - pr, sx + pr, sy + pr],
                sig: pr * 0.35,
                sig_g: pr * 1.4,
                k: 1.0,
                ge: (0.9 * p.source_glow) as f32,
            });
        }
    }
    soft_shapes(&mut f, &shapes, &col);
    emit(
        &mut cx.pix,
        &mut cx.rng,
        &cx.enc,
        &f,
        if dark { 6.0 } else { 5.0 },
    );
}

/// Paints the shapes back to front. Each gets an anti-aliased edge and the blur of its own depth
/// of field and is laid over what is below; its rim adds a wider glow.
fn soft_shapes(f: &mut FloatBuf, list: &[Shape], c: &Colors) {
    let (w, h, pad) = (f.w, f.h, f.pad as f64);
    let n = w * h;
    let mut lr = vec![0.0f32; n];
    let mut lg = vec![0.0f32; n];
    let mut lb = vec![0.0f32; n];
    let mut la = vec![0.0f32; n];
    let mut er = vec![0.0f32; n];
    let mut eg = vec![0.0f32; n];
    let mut eb = vec![0.0f32; n];
    let clampi = |v: f64, hi: usize| (v.max(0.0) as usize).min(hi);
    for s in list {
        let m = (3.0 * s.sig_g + 4.0).ceil();
        let x0 = clampi(s.bb[0].floor() + pad - m, w);
        let y0 = clampi(s.bb[1].floor() + pad - m, h);
        let x1 = clampi(s.bb[2].ceil() + pad + m, w);
        let y1 = clampi(s.bb[3].ceil() + pad + m, h);
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        let sx0 = clampi(s.bb[0].floor() + pad - 2.0, w);
        let sy0 = clampi(s.bb[1].floor() + pad - 2.0, h);
        let sx1 = clampi(s.bb[2].ceil() + pad + 2.0, w);
        let sy1 = clampi(s.bb[3].ceil() + pad + 2.0, h);
        // clear the shape's rectangle and paint the body: core to deep colour from the outer
        // edge inwards, with rim and lip
        (
            lr.par_chunks_mut(w),
            lg.par_chunks_mut(w),
            lb.par_chunks_mut(w),
            la.par_chunks_mut(w),
            er.par_chunks_mut(w),
            eg.par_chunks_mut(w),
            eb.par_chunks_mut(w),
        )
            .into_par_iter()
            .enumerate()
            .skip(y0)
            .take(y1 - y0)
            .for_each(|(y, (r0, g0, b0, a0, r1, g1, b1))| {
                for l in [
                    &mut *r0, &mut *g0, &mut *b0, &mut *a0, &mut *r1, &mut *g1, &mut *b1,
                ] {
                    l[x0..x1].fill(0.0);
                }
                if !(sy0..sy1).contains(&y) {
                    return;
                }
                for x in sx0..sx1 {
                    let Some(o) = s.outline.at(x as f64 - pad + 0.5, y as f64 - pad + 0.5) else {
                        continue;
                    };
                    let cov = if o.d < -0.5 {
                        1.0
                    } else if o.d > 0.5 {
                        0.0
                    } else {
                        0.5 - o.d
                    } as f32;
                    if cov <= 0.0 {
                        continue;
                    }
                    let t = (((o.s - 0.2) / 0.8).clamp(0.0, 1.0)) as f32;
                    let tt = t * t * (3.0 - 2.0 * t);
                    let (rm, lp) = (o.rim as f32, o.lip as f32);
                    let body = [&mut *r0, &mut *g0, &mut *b0];
                    let edge = [&mut *r1, &mut *g1, &mut *b1];
                    for (ch, (bd, ed)) in body.into_iter().zip(edge).enumerate() {
                        let mut v = c.core[ch] + (c.deep[ch] - c.core[ch]) * tt;
                        v += (c.rim[ch] - v) * rm;
                        v += (c.lip[ch] - v) * lp;
                        bd[x] = v * s.k * cov;
                        ed[x] = c.glow[ch] * rm * cov * s.ge;
                    }
                    a0[x] = cov;
                }
            });
        let mb = (3.0 * s.sig + 4.0).ceil() as usize;
        blur(
            &mut [&mut lr, &mut lg, &mut lb, &mut la],
            w,
            [
                sx0.saturating_sub(mb),
                sy0.saturating_sub(mb),
                (sx1 + mb).min(w),
                (sy1 + mb).min(h),
            ],
            s.sig,
        );
        blur(
            &mut [&mut er, &mut eg, &mut eb],
            w,
            [x0, y0, x1, y1],
            s.sig_g,
        );
        let (fr, fg, fb) = (&mut f.r, &mut f.g, &mut f.b);
        fr.par_chunks_mut(w)
            .zip(fg.par_chunks_mut(w))
            .zip(fb.par_chunks_mut(w))
            .enumerate()
            .skip(y0)
            .take(y1 - y0)
            .for_each(|(y, ((rr, gg), bb))| {
                for x in x0..x1 {
                    let i = y * w + x;
                    let a = la[i];
                    if a > 0.0 {
                        let q = 1.0 - a;
                        rr[x] = rr[x] * q + lr[i];
                        gg[x] = gg[x] * q + lg[i];
                        bb[x] = bb[x] * q + lb[i];
                    }
                    rr[x] += er[i];
                    gg[x] += eg[i];
                    bb[x] += eb[i];
                }
            });
    }
}
