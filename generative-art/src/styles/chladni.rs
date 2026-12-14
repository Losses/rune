//! Sand gathers on the lines where a vibrating square or round plate stands still.

use std::f64::consts::PI;

use rayon::prelude::*;

use crate::color::{dither, lab32, mix, to_u8};
use crate::cx::{Ctx, lerp64};
use crate::params::Chladni;

/// The plate's displacement over a grid one pixel larger than the cover on every side.
enum Plate {
    Square {
        n: f64,
        m: f64,
        n2: f64,
        m2: f64,
        s: f64,
        w2: f64,
    },
    Round {
        n: f64,
        m: f64,
        j1: Vec<f32>,
        j2: Vec<f32>,
        w2: f64,
        ph: f64,
    },
}

impl Plate {
    fn at(&self, x: f64, y: f64) -> f32 {
        match self {
            Plate::Square {
                n,
                m,
                n2,
                m2,
                s,
                w2,
            } => {
                let (u, v) = (PI * (x * 0.5 + 0.5), PI * (y * 0.5 + 0.5));
                ((n * u).cos() * (m * v).cos()
                    + s * (m * u).cos() * (n * v).cos()
                    + w2 * ((n2 * u).cos() * (m2 * v).cos() + s * (m2 * u).cos() * (n2 * v).cos()))
                    as f32
            }
            Plate::Round {
                n,
                m,
                j1,
                j2,
                w2,
                ph,
            } => {
                let r = x.hypot(y);
                let th = y.atan2(x);
                (f64::from(lut(j1, r)) * (n * th).cos()
                    + w2 * f64::from(lut(j2, r)) * (m * th + ph).cos()) as f32
            }
        }
    }
}

const LUT_N: usize = 1024;

/// Bessel function of the first kind of order `n` over 0..k, by Simpson's rule on its integral.
fn bessel_lut(n: f64, k: f64) -> Vec<f32> {
    const S: usize = 64;
    (0..=LUT_N)
        .map(|i| {
            let x = k * i as f64 / LUT_N as f64;
            let mut s = 0.0;
            for j in 0..=S {
                let tau = PI * j as f64 / S as f64;
                let w = if j == 0 || j == S {
                    1.0
                } else if j % 2 == 1 {
                    4.0
                } else {
                    2.0
                };
                s += w * (n * tau - x * tau.sin()).cos();
            }
            (s / (3.0 * S as f64)) as f32
        })
        .collect()
}

fn lut(t: &[f32], r: f64) -> f32 {
    let f = r.clamp(0.0, 1.0) * LUT_N as f64;
    let i = (f as usize).min(LUT_N - 1);
    let u = (f - i as f64) as f32;
    t[i] + (t[i + 1] - t[i]) * u
}

pub(crate) fn draw(cx: &mut Ctx, p: &Chladni) {
    let r = &mut cx.rng;
    let round = r.chance(0.45);
    let lo = 2 + (p.complexity * 3.0).round() as usize;
    let pr = if round { 0.88 } else { 1.0 };
    let plate = if !round {
        let n = lo + r.int(4);
        let m = n + 2 * (1 + r.int(2));
        let s = if r.chance(0.5) { 1.0 } else { -1.0 };
        let n2 = n % 2 + 2 * r.int(3);
        let mut m2 = m % 2 + 2 * (1 + r.int(3));
        if m2 == n2 || (n2 == n && m2 == m) || (n2 == m && m2 == n) {
            m2 += 2;
        }
        let w2 = r.range(0.3, 0.6) * lerp64(0.55, 1.0, p.second_mode);
        Plate::Square {
            n: n as f64,
            m: m as f64,
            n2: n2 as f64,
            m2: m2 as f64,
            s,
            w2,
        }
    } else {
        let n = 1 + r.int(lo);
        let m = n * (2 + r.int(2));
        let j1 = bessel_lut(n as f64, r.range(6.0, 10.0) + p.complexity * 8.0);
        let j2 = bessel_lut(m as f64, r.range(7.0, 11.0) + p.complexity * 6.0);
        let w2 = r.range(0.35, 0.7) * lerp64(0.6, 1.0, p.second_mode);
        let ph = r.int(2) as f64 * PI;
        Plate::Round {
            n: n as f64,
            m: m as f64,
            j1,
            j2,
            w2,
            ph,
        }
    };
    let (w, h) = (cx.w, cx.h);
    let wf = cx.wf;
    let lw = (wf * (0.004 + 0.004 * p.sand_width)) as f32;
    let pal = &cx.pal;
    let sand = lab32(pal.at(pal.pick(0.82, 0.18)));
    let base = lab32(pal.bg);
    let outside = lab32(pal.at(pal.pick(0.1, 0.8)));
    let e = 2.0 / (wf * pr);
    let plate_xy = |px: f64, py: f64| {
        (
            ((px + 0.5) / wf - 0.5) * 2.0 / pr,
            ((py + 0.5) / cx.hf - 0.5) * 2.0 / pr,
        )
    };
    // displacement on the pixel grid with a one-pixel border, so the gradient is a central
    // difference of neighbours
    let gw = w + 2;
    let mut field = vec![0.0f32; gw * (h + 2)];
    field.par_chunks_mut(gw).enumerate().for_each(|(j, row)| {
        for (i, f) in row.iter_mut().enumerate() {
            let (x, y) = plate_xy(i as f64 - 1.0, j as f64 - 1.0);
            *f = plate.at(x, y);
        }
    });
    // a round plate draws two random values only for pixels on the plate
    let inside = |x: usize, y: usize| {
        let (px, py) = plate_xy(x as f64, y as f64);
        !round || px.hypot(py) <= 1.0
    };
    let counts: Vec<usize> = (0..h)
        .into_par_iter()
        .map(|y| (0..w).filter(|&x| inside(x, y)).count() * 2)
        .collect();
    let mut starts = Vec::with_capacity(h);
    let mut acc = 0;
    for c in &counts {
        starts.push(acc);
        acc += c;
    }
    let start = cx.rng.clone();
    let enc = &cx.enc;
    cx.pix
        .data_mut()
        .par_chunks_mut(w * 4)
        .enumerate()
        .for_each(|(y, row)| {
            let mut rr = start.ahead(starts[y]);
            for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let c = if !inside(x, y) {
                    let (qx, qy) = plate_xy(x as f64, y as f64);
                    let ed = ((qx.hypot(qy) - 1.0) / e) as f32;
                    let t = (-(ed / (lw * 0.5)).powi(2)).exp() * 0.5;
                    mix(outside, sand, t)
                } else {
                    let k = (y + 1) * gw + x + 1;
                    let f = field[k];
                    let gx = (field[k + 1] - field[k - 1]) / 2.0;
                    let gy = (field[k + gw] - field[k - gw]) / 2.0;
                    let d = f.abs() / (gx.hypot(gy) + 1e-9);
                    let mut t = (-(d / lw).powi(2)).exp() * (0.78 + 0.22 * rr.next() as f32);
                    if (rr.next() as f32) < 0.03 * (-(d / (lw * 4.0)).powi(2)).exp() {
                        t = t.max(0.7);
                    }
                    mix(base, sand, t)
                };
                let c = enc.lab8(c);
                let n = dither(x, y);
                px[0] = to_u8(c[0] + n);
                px[1] = to_u8(c[1] + n);
                px[2] = to_u8(c[2] + n);
                px[3] = 255;
            }
        });
    cx.rng.skip(acc);
}
