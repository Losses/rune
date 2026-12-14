//! Three knitted strands are braided across the cover and lie on the ground under a soft
//! window light.
//!
//! Each strand is a tube knitted from thick plied wool in stocking stitch: columns of V-shaped
//! stitches wrapped around the tube, so the stitches narrow towards its edges and the outline is
//! scalloped. A strand lies on the ground and rests on another where it crosses it, sagging back
//! to the ground within about two of its radii. Shadows come from that geometry: a ray marched
//! towards the light over the height map gives a shadow that is sharp near the blocker and
//! widens into a penumbra further away, and the ground sees less of the sky around every
//! strand. Shadowed colours move to a deeper step of the ramp instead of towards grey.

use std::f64::consts::{PI, TAU};

use rayon::prelude::*;

use crate::color::{Lab64, dither, lab32, to_u8};
use crate::cx::{Ctx, blur};
use crate::math::FastFloor;
use crate::params::Braid;

const N: usize = 300;
const TRX: usize = 56;
const TRY: usize = 56;
const HW: f64 = 0.82;
const WALES: f64 = 7.0;
const RELIEF: f64 = 0.2;
const LIGHT: [f64; 3] = [-0.5, -0.55, 0.67];

#[inline]
fn sst(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn hsh(a: f64, b: f64, c: f64) -> f64 {
    let v = (a * 127.1 + b * 311.7 + c * 74.7).sin() * 43_758.545_3;
    v - v.fast_floor()
}

/// Per-pixel data of one strand: distance outside the tube, position along the strand (0 to 1
/// and in pixels), tangent, offset across the strand, tube radius and height of its centre.
#[derive(Clone, Copy)]
struct Px {
    d: f32,
    t: f32,
    s: f32,
    tx: f32,
    ty: f32,
    lt: f32,
    rd: f32,
    hc: f32,
}

const EMPTY: Px = Px {
    d: 1e9,
    t: 0.0,
    s: 0.0,
    tx: 0.0,
    ty: 0.0,
    lt: 0.0,
    rd: 0.0,
    hc: 0.0,
};

/// One stamp along a strand: position, radius, depth in the weave, position along the strand
/// (0 to 1 and in pixels).
#[derive(Clone, Copy)]
struct Stamp {
    x: f64,
    y: f64,
    r: f64,
    s: f64,
    acc: f64,
}

/// The stitch tile: loop heights, ply lines, slopes and which loop each texel belongs to.
struct Tile {
    ht: Vec<f32>,
    py: Vec<f32>,
    gx: Vec<f32>,
    gy: Vec<f32>,
    lid: Vec<[i8; 3]>,
}

impl Tile {
    fn new() -> Self {
        let n = TRX * TRY;
        let mut ht = vec![0.0f32; n];
        let mut py = vec![0.0f32; n];
        let mut lid = vec![[0i8; 3]; n];
        for ty in 0..TRY {
            for tx in 0..TRX {
                let x = (tx as f64 + 0.5) / TRX as f64 - 0.5;
                let y = (ty as f64 + 0.5) / TRY as f64;
                let (mut best, mut ply) = (0.0f64, 0.5f64);
                let mut id = [0i8; 3];
                for dr in -1i8..=1 {
                    for dc in -1i8..=1 {
                        for sd in [-1.0f64, 1.0] {
                            let cx = f64::from(dc) + sd * 0.235;
                            let cy = f64::from(dr) + 0.5;
                            let (ax, ay) = (sd * 0.3, HW);
                            let la = ax.hypot(ay);
                            let (ux, uy) = (ax / la, ay / la);
                            let (px, pyy) = (x - cx, (y - cy) * HW);
                            let al = px * ux + pyy * uy;
                            let ac = -px * uy + pyy * ux;
                            let an = al / (0.62 * la);
                            let cn = ac / 0.25;
                            let r2 = an * an + cn * cn;
                            if r2 < 1.0 {
                                let z = (1.0 - r2).sqrt() * (1.0 - 0.12 * an);
                                if z > best {
                                    best = z;
                                    ply = 0.5 + 0.5 * (TAU * (an * 2.2 + cn * 0.9 * sd)).sin();
                                    id = [dr, dc, i8::from(sd > 0.0)];
                                }
                            }
                        }
                    }
                }
                ht[ty * TRX + tx] = best as f32;
                py[ty * TRX + tx] = ply as f32;
                lid[ty * TRX + tx] = id;
            }
        }
        let raw = ht.clone();
        for ty in 0..TRY {
            for tx in 0..TRX {
                let mut sm = 0.0f64;
                for j in -1i64..=1 {
                    for i in -1i64..=1 {
                        let yy = (ty as i64 + j).rem_euclid(TRY as i64) as usize;
                        let xx = (tx as i64 + i).rem_euclid(TRX as i64) as usize;
                        sm += f64::from(raw[yy * TRX + xx]);
                    }
                }
                ht[ty * TRX + tx] = (sm / 9.0) as f32;
            }
        }
        let h = |x: i64, y: i64| {
            f64::from(
                ht[(y.rem_euclid(TRY as i64) as usize) * TRX + x.rem_euclid(TRX as i64) as usize],
            )
        };
        let mut gx = vec![0.0f32; n];
        let mut gy = vec![0.0f32; n];
        for ty in 0..TRY as i64 {
            for tx in 0..TRX as i64 {
                let i = ty as usize * TRX + tx as usize;
                gx[i] = ((h(tx + 1, ty) - h(tx - 1, ty)) * TRX as f64 / 2.0) as f32;
                gy[i] = ((h(tx, ty + 1) - h(tx, ty - 1)) * TRY as f64 / 2.0 / HW) as f32;
            }
        }
        Self {
            ht,
            py,
            gx,
            gy,
            lid,
        }
    }

    fn at(a: &[f32], u: f64, v: f64) -> f64 {
        let u = (u - u.fast_floor()) * TRX as f64 - 0.5;
        let v = (v - v.fast_floor()) * TRY as f64 - 0.5;
        let (i, j) = (u.fast_floor(), v.fast_floor());
        let (fx, fy) = (u - i, v - j);
        let (i, j) = (i as i64, j as i64);
        let i0 = (i + TRX as i64) as usize % TRX;
        let i1 = (i + 1) as usize % TRX;
        let j0 = (j + TRY as i64) as usize % TRY;
        let j1 = (j + 1) as usize % TRY;
        let g = |j: usize, i: usize| f64::from(a[j * TRX + i]);
        (g(j0, i0) * (1.0 - fx) + g(j0, i1) * fx) * (1.0 - fy)
            + (g(j1, i0) * (1.0 - fx) + g(j1, i1) * fx) * fy
    }
}

/// Light at one point of a knitted strand.
struct Knit {
    ambient: f64,
    key: f64,
    jitter: f64,
    bounce: f64,
}

/// Shades one point: `a` along the strand and `l` across it (pixels), tube radius `rad`,
/// strand radius `r0k`, tangent `(tx, ty)`, strand `k`.
#[allow(clippy::too_many_arguments)]
fn knit(tile: &Tile, a: f64, l: f64, rad: f64, r0k: f64, tx: f64, ty: f64, k: usize) -> Knit {
    let sn = (l / rad).clamp(-0.999, 0.999);
    let ph = sn.asin();
    let cs = ph.cos();
    let w = PI * r0k / WALES;
    let h = w * HW;
    let amp = sst(2.5, 5.0, w);
    let (nax, nay) = (-ty, tx);
    let (nx, ny, nz) = (sn * nax, sn * nay, cs);
    let (ax, ay, az) = (cs * nax, cs * nay, -sn);
    let u = ph * WALES / PI + 0.5;
    let v = a / h;
    let (ci, rj) = (u.fast_floor(), v.fast_floor());
    let li = (((v - rj) * TRY as f64) as usize).min(TRY - 1) * TRX
        + (((u - ci) * TRX as f64) as usize).min(TRX - 1);
    let id = tile.lid[li];
    let jt = hsh(
        ci + f64::from(id[1]),
        rj + f64::from(id[0]),
        (k * 2) as f64 + f64::from(id[2]),
    );
    let ht = Tile::at(&tile.ht, u, v);
    let rel = RELIEF * amp;
    let gx = Tile::at(&tile.gx, u, v) * rel;
    let gy = Tile::at(&tile.gy, u, v) * rel;
    let py = Tile::at(&tile.py, u, v);
    let (mut mx, mut my, mut mz) = (nx - ax * gx - tx * gy, ny - ay * gx - ty * gy, nz - az * gx);
    let ml = match (mx * mx + my * my + mz * mz).sqrt() {
        l if l != 0.0 => l,
        _ => 1.0,
    };
    mx /= ml;
    my /= ml;
    mz /= ml;
    let key = ((mx * LIGHT[0] + my * LIGHT[1] + mz * LIGHT[2] + 0.5) / 1.5).max(0.0);
    let bounce = (my * 0.7 + mz * 0.3).max(0.0) * 0.18;
    let ao = 1.0 - amp * 0.38 * (1.0 - ht).powi(2) * (0.25 + 0.75 * cs);
    let rest = ao * (0.78 + 0.22 * cs) * (1.0 + amp * (0.06 * (py - 0.5) * ht + 0.06 * (jt - 0.5)));
    Knit {
        ambient: (0.4 + bounce) * rest,
        key: 0.72 * key * rest,
        jitter: jt,
        bounce,
    }
}

/// For each 8 by 8 block, an upper bound of the heights a ray in direction `dir` meets after
/// leaving any pixel of the block: the highest point within two blocks of the ray from the
/// block's centre. Rounding moves a sample at most half a pixel, so one block would do.
fn ahead_bound(topa: &[f32], w: usize, h: usize, dir: (f64, f64)) -> (Vec<f32>, usize) {
    const B: usize = 8;
    const PAD: usize = 2;
    let (bw, bh) = (w.div_ceil(B), h.div_ceil(B));
    let mut bm = vec![0.0f32; bw * bh];
    for y in 0..h {
        for x in 0..w {
            let b = &mut bm[(y / B) * bw + x / B];
            *b = b.max(topa[y * w + x]);
        }
    }
    // block maxima spread over two blocks each way, on a grid with two blocks of margin
    let (ew, eh) = (bw + 2 * PAD, bh + 2 * PAD);
    let mut spread = vec![0.0f32; ew * eh];
    for ey in 0..eh {
        for ex in 0..ew {
            let mut m = 0.0f32;
            for by in ey.saturating_sub(2 * PAD)..=ey.min(bh - 1) {
                for bx in ex.saturating_sub(2 * PAD)..=ex.min(bw - 1) {
                    m = m.max(bm[by * bw + bx]);
                }
            }
            spread[ey * ew + ex] = m;
        }
    }
    let step = B as f64 / 2.0;
    let ahead = (0..bw * bh)
        .into_par_iter()
        .map(|i| {
            let (bx, by) = (i % bw, i / bw);
            let (cx, cy) = ((bx * B) as f64 + 3.5, (by * B) as f64 + 3.5);
            let mut m = 0.0f32;
            let mut s = 0.0;
            loop {
                let ex = ((cx + dir.0 * s) / B as f64).floor() + PAD as f64;
                let ey = ((cy + dir.1 * s) / B as f64).floor() + PAD as f64;
                if ex < 0.0 || ey < 0.0 || ex >= ew as f64 || ey >= eh as f64 {
                    break;
                }
                m = m.max(spread[ey as usize * ew + ex as usize]);
                s += step;
            }
            m
        })
        .collect();
    (ahead, bw)
}

/// Sorts strand indices with a comparator by binary insertion. The comparator need not be
/// transitive (three strands can each be over one other), so the order depends on the algorithm,
/// and this one keeps it fixed.
fn insertion_sort(ord: &mut [usize], cmp: impl Fn(usize, usize) -> f64) {
    for i in 1..ord.len() {
        let pivot = ord[i];
        let (mut left, mut right) = (0, i);
        while left < right {
            let mid = (left + right) / 2;
            if cmp(pivot, ord[mid]) < 0.0 {
                right = mid;
            } else {
                left = mid + 1;
            }
        }
        ord.copy_within(left..i, left + 1);
        ord[left] = pivot;
    }
}

pub(crate) fn draw(cx: &mut Ctx, p: &Braid) {
    let pal = &cx.pal;
    let dark = pal.dark;
    let (w, h) = (cx.w, cx.h);
    let (wf, hf) = (cx.wf, cx.hf);
    let m_px = w * h;
    let r = &mut cx.rng;
    let bg = pal.at(pal.pick(0.1, 0.9));
    let tone = if dark {
        [0.8, 0.6, 0.4]
    } else {
        [0.3, 0.48, 0.66]
    };
    let rr: [f64; 3] = p.widths.map(|v| wf * (0.026 + 0.17 * v));
    let rm = (rr[0] + rr[1] + rr[2]) / 3.0;
    let rmax = rr[0].max(rr[1]).max(rr[2]);
    let cyc = p.twists.min(1.75 * wf / (7.0 * rmax));
    let amp_a = rm * (3.4 - 0.5 * p.tightness);
    let sway = wf * (0.03 + 0.09 * p.sway) * if r.chance(0.5) { -1.0 } else { 1.0 };
    let ang = -p.slope;
    let loose = r.range(0.25, 0.3);
    let spread = wf * r.range(0.34, 0.4);
    let jit = [
        r.range(-0.05, 0.05) * wf,
        r.range(-0.05, 0.05) * wf,
        r.range(-0.05, 0.05) * wf,
    ];
    let gap = wf * 0.011;
    let g = |s: f64| {
        let t = (s - loose) / 0.035;
        0.035 * if t > 20.0 { t } else { t.exp().ln_1p() }
    };
    let (dx, dy) = (ang.cos(), ang.sin());
    let (nx, ny) = (-dy, dx);
    let (x0, y0, ll) = (-wf * 0.1, hf * 1.1, wf * 1.75);
    let theta = |k: usize, s: f64| TAU * cyc * g(s) + 4.0 * PI / 3.0 + TAU * k as f64 / 3.0;
    let mut qs: Vec<Vec<Stamp>> = Vec::with_capacity(3);
    for k in 0..3 {
        let mut q: Vec<Stamp> = Vec::with_capacity(N + 1);
        let mut acc = 0.0;
        for i in 0..=N {
            let s = i as f64 / N as f64;
            let th = theta(k, s);
            let m = sst(0.0, loose, s);
            let lat =
                th.sin() * amp_a * m + ((k as f64 - 1.0) * spread + jit[k]) * (1.0 - m).powf(1.6);
            let z = -(2.0 * th).sin() * m.sqrt();
            let u = s * ll;
            let sw = sway * (PI * s).sin();
            let x = x0 + u * dx + (sw + lat) * nx;
            let y = y0 + u * dy + (sw + lat) * ny;
            if i > 0 {
                acc += (x - q[i - 1].x).hypot(y - q[i - 1].y);
            }
            q.push(Stamp {
                x,
                y,
                r: rr[k] * (1.0 + 0.08 * z),
                s,
                acc,
            });
        }
        qs.push(q);
    }
    // at a crossing the two strands' depths are compared at one shared moment of the weave, so
    // each crossing has a single strand on top
    let zf = |k: usize, s: f64| -(2.0 * theta(k, s)).sin() * sst(0.0, loose, s).sqrt();
    // height of each strand's centre above the ground
    let hc: Vec<Vec<f64>> = (0..3)
        .map(|k| {
            let q = &qs[k];
            let mut sup: Vec<f64> = q.iter().map(|s| s.r).collect();
            for i in 0..=N {
                let Stamp { x, y, r, s: si, .. } = q[i];
                for (j2, qj) in qs.iter().enumerate() {
                    if j2 == k {
                        continue;
                    }
                    let (mut bd, mut bi) = (1e9f64, 0usize);
                    for i2 in (0..=N).step_by(2) {
                        let dd = (qj[i2].x - x).powi(2) + (qj[i2].y - y).powi(2);
                        if dd < bd {
                            bd = dd;
                            bi = i2;
                        }
                    }
                    for (i2, sj) in qj
                        .iter()
                        .enumerate()
                        .take((bi + 2).min(N) + 1)
                        .skip(bi.saturating_sub(2))
                    {
                        let dd = (sj.x - x).powi(2) + (sj.y - y).powi(2);
                        if dd < bd {
                            bd = dd;
                            bi = i2;
                        }
                    }
                    let rj = qj[bi].r;
                    let dist = bd.sqrt();
                    let sa = (si + qj[bi].s) / 2.0;
                    if dist >= r + rj || zf(k, sa) <= zf(j2, sa) {
                        continue;
                    }
                    sup[i] = sup[i].max(rj + ((r + rj).powi(2) - dist * dist).sqrt());
                }
            }
            q.iter()
                .map(|st| {
                    let mut hh = st.r;
                    let rb = 2.2 * st.r;
                    for i2 in 0..=N {
                        if sup[i2] <= st.r {
                            continue;
                        }
                        let da = q[i2].acc - st.acc;
                        let v = sup[i2] - da * da / (2.0 * rb);
                        if v > hh {
                            hh = v;
                        }
                    }
                    hh
                })
                .collect()
        })
        .collect();
    // per strand, distance to the nearest point of the stamped trail, with position and height
    // interpolated between stamps; bands of rows walk all segments in order
    let tg: Vec<Vec<(f64, f64)>> = qs
        .iter()
        .map(|q| {
            (0..=N)
                .map(|i| {
                    let (a, b) = (q[i.saturating_sub(1)], q[(i + 1).min(N)]);
                    let l = match (b.x - a.x).hypot(b.y - a.y) {
                        l if l != 0.0 => l,
                        _ => 1.0,
                    };
                    ((b.x - a.x) / l, (b.y - a.y) / l)
                })
                .collect()
        })
        .collect();
    let mut strands: Vec<Vec<Px>> = (0..3).map(|_| vec![EMPTY; m_px]).collect();
    let band = 8;
    let [s0, s1, s2] = &mut strands[..] else {
        unreachable!("three strands")
    };
    s0.par_chunks_mut(w * band)
        .zip(s1.par_chunks_mut(w * band))
        .zip(s2.par_chunks_mut(w * band))
        .enumerate()
        .for_each(|(bi, ((c0, c1), c2))| {
            let yb0 = bi * band;
            let rows = c0.len() / w;
            let out: [&mut [Px]; 3] = [c0, c1, c2];
            for k in 0..3 {
                let q = &qs[k];
                let buf = &mut *out[k];
                for i in 0..N {
                    let (a, b) = (q[i], q[i + 1]);
                    let (ex, ey) = (b.x - a.x, b.y - a.y);
                    let (ta, tb) = (tg[k][i], tg[k][i + 1]);
                    // pixels further out are never read: every use of the distance asks
                    // for less than the gap
                    let e = a.r.max(b.r) + gap + 2.0;
                    let ya = ((a.y.min(b.y) - e).floor().max(0.0) as usize).max(yb0);
                    let ybm = (a.y.max(b.y) + e).ceil().min((h - 1) as f64);
                    if ybm < ya as f64 {
                        continue;
                    }
                    let yb = (ybm as usize).min(yb0 + rows - 1);
                    let xa = (a.x.min(b.x) - e).floor().max(0.0) as usize;
                    let xbm = (a.x.max(b.x) + e).ceil().min((w - 1) as f64);
                    if xbm < xa as f64 || ya > yb {
                        continue;
                    }
                    let xb = xbm as usize;
                    for py in ya..=yb {
                        for px in xa..=xb {
                            let fx = px as f64 + 0.5 - a.x;
                            let fy = py as f64 + 0.5 - a.y;
                            let a0 = fx * ta.0 + fy * ta.1;
                            let a1 =
                                (b.x - px as f64 - 0.5) * tb.0 + (b.y - py as f64 - 0.5) * tb.1;
                            let hh = if a0 + a1 > 0.0 {
                                (a0 / (a0 + a1)).clamp(0.0, 1.0)
                            } else if a0 > 0.0 {
                                1.0
                            } else {
                                0.0
                            };
                            // a pixel belongs only to the segment whose slab holds it
                            if (a0 < -0.5 && i > 0) || (a1 < -0.5 && i < N - 1) {
                                continue;
                            }
                            let (vx, vy) = (fx - ex * hh, fy - ey * hh);
                            let dl = vx.hypot(vy);
                            let rad = a.r + (b.r - a.r) * hh;
                            let dd = dl - rad;
                            let o = &mut buf[(py - yb0) * w + px];
                            if dd < f64::from(o.d) {
                                let ux = ta.0 + (tb.0 - ta.0) * hh;
                                let uy = ta.1 + (tb.1 - ta.1) * hh;
                                let tl = match ux.hypot(uy) {
                                    l if l != 0.0 => l,
                                    _ => 1.0,
                                };
                                let (ttx, tty) = (ux / tl, uy / tl);
                                *o = Px {
                                    d: dd as f32,
                                    t: (a.s + (b.s - a.s) * hh) as f32,
                                    s: (a.acc + (b.acc - a.acc) * hh) as f32,
                                    tx: ttx as f32,
                                    ty: tty as f32,
                                    lt: (-vx * tty + vy * ttx) as f32,
                                    rd: rad as f32,
                                    hc: (hc[k][i] + (hc[k][i + 1] - hc[k][i]) * hh) as f32,
                                };
                            }
                        }
                    }
                }
            }
        });
    // height of each strand's top surface, and of the highest one
    let surface = |o: &Px| {
        let rad = f64::from(o.rd);
        let dl = f64::from(o.d) + rad;
        if rad == 0.0 || dl >= rad {
            return 0.0;
        }
        f64::from(o.hc) + (rad * rad - dl * dl).sqrt()
    };
    // the three strands' surfaces side by side, so a ray step reads one cache line
    let top: Vec<[f32; 3]> = (0..m_px)
        .into_par_iter()
        .map(|q| [0, 1, 2].map(|k| surface(&strands[k][q]) as f32))
        .collect();
    let hmax = strands
        .iter()
        .map(|st| st.par_iter().map(surface).reduce(|| 0.0, f64::max))
        .fold(0.0, f64::max);
    let topa: Vec<f32> = (0..m_px)
        .into_par_iter()
        .map(|q| top[q][0].max(top[q][1]).max(top[q][2]).max(0.0))
        .collect();
    let mut tb1 = topa.clone();
    let mut tb2 = topa.clone();
    blur(&mut [&mut tb1], w, [0, 0, w, h], wf * 0.035);
    blur(&mut [&mut tb2], w, [0, 0, w, h], wf * 0.01);
    let (tan_e, tan_a, ldx, ldy, ka, kk) = (0.9, 0.17, -0.673, -0.74, 0.55, 0.45);
    let ao_at = |q: usize, h0: f64| {
        (1.0 - 0.45 * ((f64::from(tb1[q]) - h0) / (rm * 1.5)).clamp(0.0, 1.0)
            - 0.35 * ((f64::from(tb2[q]) - h0) / (rm * 0.8)).clamp(0.0, 1.0))
        .clamp(0.0, 1.0)
    };
    let (ahead, bw) = ahead_bound(&topa, w, h, (ldx, ldy));
    let vis_at = |qx: usize, qy: usize, h0: f64, k: Option<usize>| {
        let mut mn = 1e9f64;
        let mut t = 1.0f64;
        let tmax = (hmax - h0) / tan_e + 2.0;
        while t < tmax {
            // rounded to the nearest pixel; truncation floors the non-negative values kept
            let zx = qx as f64 + ldx * t + 0.5;
            let zy = qy as f64 + ldy * t + 0.5;
            if zx < 0.0 || zy < 0.0 {
                break;
            }
            let (x, y) = (zx as usize, zy as usize);
            if x >= w || y >= h {
                break;
            }
            let q2 = y * w + x;
            let mut oc = 0.0f64;
            for (jj, &tp) in top[q2].iter().enumerate() {
                if Some(jj) != k && f64::from(tp) > oc {
                    oc = f64::from(tp);
                }
            }
            let m = (h0 + t * tan_e - oc) / (t * tan_a);
            if m < mn {
                mn = m;
                if mn < -1.0 {
                    break;
                }
            }
            let next = t + (t * 0.02).max(0.7);
            // stop once no strand ahead can lower the result: below the bound every later
            // sample stays above the current minimum, or above 1 where the step saturates
            let hb = f64::from(ahead[(y >> 3) * bw + (x >> 3)]);
            let floor = mn.min(1.0) + 1e-9;
            if h0 >= hb || h0 + next * tan_e - hb >= floor * next * tan_a {
                break;
            }
            t = next;
        }
        sst(-1.0, 1.0, mn)
    };
    // sky seen from the ground, at half resolution: how high the strands rise above the
    // horizon in many directions
    let (w2, h2) = (w >> 1, h >> 1);
    let (nd, ns) = (12usize, 10usize);
    let reach = rm * 3.2;
    let steps: Vec<f64> = (1..=ns)
        .map(|si| reach * (si as f64 / ns as f64).powf(1.6) + 1.0)
        .collect();
    let mut ga: Vec<f32> = (0..w2 * h2)
        .into_par_iter()
        .map(|i| {
            let (x2, y2) = (i % w2, i / w2);
            let (px, py) = ((2 * x2 + 1) as f64, (2 * y2 + 1) as f64);
            let j0 = hsh(x2 as f64, y2 as f64, 9.0) * TAU / nd as f64;
            let mut oc = 0.0;
            for di in 0..nd {
                let an = j0 + di as f64 * TAU / nd as f64;
                let (ca, sa) = (an.cos(), an.sin());
                let mut tm = 0.0f64;
                for &dd in &steps {
                    let (zx, zy) = (px + ca * dd + 0.5, py + sa * dd + 0.5);
                    if zx < 0.0 || zy < 0.0 {
                        break;
                    }
                    let (x, y) = (zx as usize, zy as usize);
                    if x >= w || y >= h {
                        break;
                    }
                    let t = f64::from(topa[y * w + x]) / dd;
                    if t > tm {
                        tm = t;
                    }
                }
                oc += tm * tm / (1.0 + tm * tm);
            }
            (1.0 - oc / nd as f64) as f32
        })
        .collect();
    if w2 > 0 && h2 > 0 {
        blur(&mut [&mut ga], w2, [0, 0, w2, h2], 1.5);
    }
    let g_at = |qx: usize, qy: usize| {
        if w2 < 2 || h2 < 2 {
            return 1.0;
        }
        let u = (qx as f64 / 2.0 - 0.5).max(0.0).min(w2 as f64 - 1.001);
        let v = (qy as f64 / 2.0 - 0.5).max(0.0).min(h2 as f64 - 1.001);
        let (i, j) = (u as usize, v as usize);
        let (fx, fy) = (u - i as f64, v - j as f64);
        let o = j * w2 + i;
        let gg = |k: usize| f64::from(ga[k]);
        (gg(o) * (1.0 - fx) + gg(o + 1) * fx) * (1.0 - fy)
            + (gg(o + w2) * (1.0 - fx) + gg(o + w2 + 1) * fx) * fy
    };
    let order = |q: usize, limit: f64| {
        let mut ord = [0usize; 3];
        let mut n = 0;
        for (k, st) in strands.iter().enumerate() {
            if f64::from(st[q].d) < limit {
                ord[n] = k;
                n += 1;
            }
        }
        insertion_sort(&mut ord[..n], |a, b| {
            let s = (f64::from(strands[a][q].t) + f64::from(strands[b][q].t)) / 2.0;
            zf(a, s) - zf(b, s)
        });
        (ord, n)
    };
    // which strand is on top at each pixel and how much of the light reaches it; the light map
    // is then softened by a pixel or two
    let mut vv: Vec<f32> = (0..m_px)
        .into_par_iter()
        .map(|q| {
            let (qx, qy) = (q % w, q / w);
            let (ord, n) = order(q, 0.5);
            if n == 0 {
                return vis_at(qx, qy, 0.0, None) as f32;
            }
            let k = ord[n - 1];
            let t = f64::from(top[q][k]);
            let h0 = if t != 0.0 {
                t
            } else {
                f64::from(strands[k][q].rd)
            };
            vis_at(qx, qy, h0, Some(k)) as f32
        })
        .collect();
    blur(&mut [&mut vv], w, [0, 0, w, h], wf * 0.0028);
    let tile = Tile::new();
    let sc = pal.at(pal.pick(0.0, 0.7));
    let lb: Vec<[Lab64; 2]> = tone
        .iter()
        .map(|&t| {
            let d = if dark { -0.07 } else { 0.07 };
            [pal.at(t + d), pal.at(t - d)]
        })
        .collect();
    let enc = &cx.enc;
    let bgl = bg;
    let sub = [[-0.25, -0.25], [0.25, -0.25], [-0.25, 0.25], [0.25, 0.25]];
    let edge_at = |a: f64, r0k: f64| {
        let ww = PI * r0k / WALES;
        let hh = ww * HW;
        r0k * sst(2.5, 5.0, ww) * 0.028 * (TAU * (a / hh - 0.5)).cos()
    };
    cx.pix
        .data_mut()
        .par_chunks_mut(w * 4)
        .enumerate()
        .for_each(|(qy, row)| {
            for (qx, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let q = qy * w + qx;
                let gb = ka * g_at(qx, qy) + kk * f64::from(vv[q]);
                let gc = [
                    sc[0] + (bgl[0] - sc[0]) * gb,
                    sc[1] + (bgl[1] - sc[1]) * gb,
                    sc[2] + (bgl[2] - sc[2]) * gb,
                ];
                let ground = enc.lab8(lab32(gc));
                let mut c = [
                    f64::from(ground[0]),
                    f64::from(ground[1]),
                    f64::from(ground[2]),
                ];
                let (ord, n) = order(q, wf * 0.01);
                for &k in &ord[..n] {
                    let o = strands[k][q];
                    let (tx, ty) = (f64::from(o.tx), f64::from(o.ty));
                    let (a, l, rad) = (f64::from(o.s), f64::from(o.lt), f64::from(o.rd));
                    let dd = f64::from(o.d) - edge_at(a, rr[k]);
                    let cov = (0.5 - dd).clamp(0.0, 1.0);
                    if cov <= 0.0 {
                        continue;
                    }
                    let (mut fa, mut fk, mut cj, mut bo) = (0.0, 0.0, 0.0, 0.0);
                    for [sx, sy] in sub {
                        let kn = knit(
                            &tile,
                            a + sx * tx + sy * ty,
                            l - sx * ty + sy * tx,
                            rad,
                            rr[k],
                            tx,
                            ty,
                            k,
                        );
                        fa += kn.ambient;
                        fk += kn.key;
                        cj += kn.jitter;
                        bo += kn.bounce;
                    }
                    let (fa, fk, cj, bo) = (fa / 4.0, fk / 4.0, cj / 4.0, bo / 4.0);
                    // occlusion on a strand comes only from its neighbours, measured from near
                    // the top of its own tube
                    let hao = f64::from(o.hc) + rad * 0.7;
                    let f = fa * ao_at(q, hao) + fk * f64::from(vv[q]);
                    let [c0, c1] = lb[k];
                    let t = f64::from(o.t);
                    let lbase = c0[0] + (c1[0] - c0[0]) * t;
                    let a0 = c0[1] + (c1[1] - c0[1]) * t;
                    let b0 = c0[2] + (c1[2] - c0[2]) * t;
                    let sat =
                        1.0 + 0.18 * (1.0 - f).clamp(0.0, 1.0) - 0.15 * (f - 1.0).clamp(0.0, 1.0);
                    let hz = (cj - 0.5) * 0.012;
                    let lf = (lbase * (0.35 + 0.65 * f)
                        + if f > 1.0 {
                            (1.0 - lbase) * 0.25 * (f - 1.0)
                        } else {
                            0.0
                        })
                    .clamp(0.0, 1.0);
                    let col = enc.lab8([
                        (lf + (bgl[0] - lf) * bo * 0.25) as f32,
                        (a0 * sat + (bgl[1] - a0) * bo * 0.25 + hz) as f32,
                        (b0 * sat + (bgl[2] - b0) * bo * 0.25 - hz) as f32,
                    ]);
                    for ch in 0..3 {
                        c[ch] += (f64::from(col[ch]) - c[ch]) * cov;
                    }
                }
                let e = dither(qx, qy);
                px[0] = to_u8(c[0] as f32 + e);
                px[1] = to_u8(c[1] as f32 + e);
                px[2] = to_u8(c[2] as f32 + e);
                px[3] = 255;
            }
        });
    cx.grain(0.012);
}
