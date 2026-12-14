//! A mesh gradient: a warped grid of colour control points interpolated smoothly in position
//! and OKLab colour, with a light sheen where the warp folds the surface.

use std::f64::consts::TAU;

use rayon::prelude::*;

use crate::color::{Lab64, dither, to_u8};
use crate::cx::{Ctx, lerp64};
use crate::params::MeshGradient;

struct Node {
    x: f64,
    y: f64,
    c: Lab64,
}

pub(crate) fn draw(cx: &mut Ctx, p: &MeshGradient) {
    let dark = cx.pal.dark;
    let n = 3usize;
    let r = &mut cx.rng;
    let ang = p.direction * TAU + r.range(-0.4, 0.4);
    let (ca, sa) = (ang.cos(), ang.sin());
    let amp = 0.35 + 0.55 * p.warp;
    let (t0, t1) = if dark { (0.12, 0.95) } else { (0.34, 1.0) };
    let (wf, hf) = (cx.wf, cx.hf);
    let mut grid: Vec<Vec<Node>> = Vec::new();
    for j in 0..=n {
        let mut row = Vec::new();
        for i in 0..=n {
            let (u, v) = (i as f64 / n as f64, j as f64 / n as f64);
            let ex = i == 0 || i == n;
            let ey = j == 0 || j == n;
            let dx = if ex {
                0.0
            } else {
                r.range(-amp, amp) / n as f64
            };
            let dy = if ey {
                0.0
            } else {
                r.range(-amp, amp) / n as f64
            };
            let g = (0.5 + ((u - 0.5) * ca + (v - 0.5) * sa) * 0.95 + r.range(-0.3, 0.3))
                .clamp(0.0, 1.0);
            row.push(Node {
                x: (-0.12 + 1.24 * (u + dx)) * wf,
                y: (-0.12 + 1.24 * (v + dy)) * hf,
                c: cx.pal.at(lerp64(t0, t1, g)),
            });
        }
        grid.push(row);
    }
    let steps = 16.max((wf / 12.0).round() as usize);
    mesh_fill(cx, &grid, steps, if dark { 0.06 } else { 0.05 });
    cx.grain(0.012);
}

/// Tessellates the control grid into `s` by `s` cells per patch with Catmull-Rom splines and
/// fills the cells with Gouraud-shaded triangles in order, so folds overlap as they would on a
/// sheet.
fn mesh_fill(cx: &mut Ctx, g: &[Vec<Node>], s: usize, sheen: f64) {
    let (w, h) = (cx.w, cx.h);
    let ny = g.len() - 1;
    let nx = g[0].len() - 1;
    let nu = nx * s + 1;
    let nv = ny * s + 1;
    let gv = |j: isize, i: isize, k: usize| {
        let q = &g[j.clamp(0, ny as isize) as usize][i.clamp(0, nx as isize) as usize];
        match k {
            0 => q.x,
            1 => q.y,
            _ => q.c[k - 2],
        }
    };
    let cr = |a: f64, b: f64, d: f64, e: f64, t: f64| {
        0.5 * (2.0 * b
            + (d - a) * t
            + (2.0 * a - 5.0 * b + 4.0 * d - e) * t * t
            + (3.0 * b - a - 3.0 * d + e) * t * t * t)
    };
    let mut v = vec![0.0f64; nu * nv * 5];
    v.par_chunks_mut(nu * 5).enumerate().for_each(|(jv, row)| {
        for iu in 0..nu {
            let i = (iu / s).min(nx - 1);
            let j = (jv / s).min(ny - 1);
            let su = iu as f64 / s as f64 - i as f64;
            let tv = jv as f64 / s as f64 - j as f64;
            let (ii, ji) = (i as isize, j as isize);
            for k in 0..5 {
                let mut rr = [0.0; 4];
                for (d, r) in rr.iter_mut().enumerate() {
                    let jj = ji + d as isize - 1;
                    *r = cr(
                        gv(jj, ii - 1, k),
                        gv(jj, ii, k),
                        gv(jj, ii + 1, k),
                        gv(jj, ii + 2, k),
                        su,
                    );
                }
                row[iu * 5 + k] = cr(rr[0], rr[1], rr[2], rr[3], tv);
            }
        }
    });
    // cells the warp compresses or folds catch a light sheen
    let j0 =
        (g[0][nx].x - g[0][0].x) / (nu - 1) as f64 * (g[ny][0].y - g[0][0].y) / (nv - 1) as f64;
    let mut sh = vec![0.0f64; nu * nv];
    for jv in 0..nv {
        for iu in 0..nu {
            let o = (jv.min(nv - 2) * nu + iu.min(nu - 2)) * 5;
            let (ou, ov) = (o + 5, o + nu * 5);
            sh[jv * nu + iu] = ((v[ou] - v[o]) * (v[ov + 1] - v[o + 1])
                - (v[ou + 1] - v[o + 1]) * (v[ov] - v[o]))
                / j0;
        }
    }
    for (q, s) in sh.iter().enumerate() {
        v[q * 5 + 2] += sheen * (1.0 - s).clamp(-0.5, 1.0);
    }
    let c0 = g[0][0].c;
    let mut tris = Vec::with_capacity((nu - 1) * (nv - 1) * 2);
    for jv in 0..nv - 1 {
        for iu in 0..nu - 1 {
            let a = (jv * nu + iu) * 5;
            let (b, d) = (a + 5, a + nu * 5);
            let e = d + 5;
            tris.push([a, b, e]);
            tris.push([a, e, d]);
        }
    }
    // rows are split into bands; every band walks all triangles in order, so overlaps resolve
    // as in a single pass
    let band = 16;
    let enc = &cx.enc;
    let v = &v;
    cx.pix
        .data_mut()
        .par_chunks_mut(w * 4 * band)
        .enumerate()
        .for_each(|(bi, chunk)| {
            let y0 = bi * band;
            let rows = chunk.len() / (w * 4);
            let mut lab = vec![[c0[0], c0[1], c0[2]]; w * rows];
            for t in &tris {
                let [p0, p1, p2] = *t;
                let (x0, ya, x1, yb, x2, yc) =
                    (v[p0], v[p0 + 1], v[p1], v[p1 + 1], v[p2], v[p2 + 1]);
                let area = (x1 - x0) * (yc - ya) - (x2 - x0) * (yb - ya);
                if area.abs() < 1e-9 {
                    continue;
                }
                let mny = (ya.min(yb).min(yc).floor().max(0.0) as usize).max(y0);
                let mxy = (ya.max(yb).max(yc).ceil().min((h - 1) as f64) as isize)
                    .min((y0 + rows) as isize - 1);
                if mxy < mny as isize {
                    continue;
                }
                let mnx = x0.min(x1).min(x2).floor().max(0.0) as usize;
                let mxx = x0.max(x1).max(x2).ceil().min((w - 1) as f64) as isize;
                if mxx < mnx as isize {
                    continue;
                }
                for y in mny..=mxy as usize {
                    let py = y as f64 + 0.5;
                    for x in mnx..=mxx as usize {
                        let px = x as f64 + 0.5;
                        let w0 = ((x1 - px) * (yc - py) - (x2 - px) * (yb - py)) / area;
                        let w1 = ((x2 - px) * (ya - py) - (x0 - px) * (yc - py)) / area;
                        let w2 = 1.0 - w0 - w1;
                        if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                            continue;
                        }
                        let c = &mut lab[(y - y0) * w + x];
                        for k in 0..3 {
                            c[k] = w0 * v[p0 + 2 + k] + w1 * v[p1 + 2 + k] + w2 * v[p2 + 2 + k];
                        }
                    }
                }
            }
            for (q, px) in chunk.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let (x, y) = (q % w, y0 + q / w);
                let c = lab[q];
                let rgb = enc.lab8([c[0] as f32, c[1] as f32, c[2] as f32]);
                let dn = dither(x, y);
                px[0] = to_u8(rgb[0] + dn);
                px[1] = to_u8(rgb[1] + dn);
                px[2] = to_u8(rgb[2] + dn);
                px[3] = 255;
            }
        });
}
