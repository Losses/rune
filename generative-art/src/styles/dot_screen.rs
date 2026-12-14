//! A curved LED panel showing a spectrum: the panel turns away into depth, the lens focuses
//! on one column, and dots nearer or farther open into soft discs.

use rayon::prelude::*;

use crate::color::{lab32, to_u8};
use crate::cx::{Ctx, blur};
use crate::params::DotScreen;

/// One LED as drawn: an ellipse that fades out towards its rim.
struct Dot {
    x: f32,
    y: f32,
    /// Horizontal and vertical radii.
    ra: f32,
    rb: f32,
    /// Radius (in the vertical scale) where the fade to the rim starts.
    r0: f32,
    rgb: [f32; 3],
    alpha: f32,
}

pub(crate) fn draw(cx: &mut Ctx, p: &DotScreen) {
    let pal = &cx.pal;
    let dark = pal.dark;
    let (w, h) = (cx.w, cx.h);
    let (wf, hf) = (cx.wf, cx.hf);
    let r = &mut cx.rng;
    let n = 3 * p.bars.max(1) as usize;
    let m = (n as f64 * r.range(0.42, 0.5)).round() as usize;
    let flip = r.chance(0.5);
    let yaw = r.range(0.8, 1.05);
    let tilt = r.range(-0.12, 0.04);
    let rc_ = n as f64 / r.range(1.1, 1.6);
    let ex = [yaw.cos(), 0.0, yaw.sin()];
    let nr = [yaw.sin(), 0.0, -yaw.cos()];
    let ey = [0.0, tilt.cos(), tilt.sin()];
    let z0 = n as f64 * 0.78;
    let lev = |x: f64| {
        let mut hh = (0.22 + 0.42 * p.level) * (1.0 - 0.5 * x.powf(0.7 + p.rolloff));
        for pk in &p.peaks {
            hh += pk.gain * (-0.5 * ((x - pk.center) / pk.width).powi(2)).exp();
        }
        hh.clamp(0.06, 0.96)
    };
    // (X, Y, Z, lit, position up the column, facing)
    let mut pts: Vec<([f64; 3], f64, f64, f64)> = Vec::new();
    let cols_per = ((n - 1) / 3).max(1) as f64;
    for i in 0..n {
        let bi = i / 3;
        let gapc = i % 3 == 2;
        let x = bi as f64 / cols_per;
        let hh = lev(x) * (1.0 + 0.07 * (bi as f64 * 2.1 + p.phase).sin());
        let lit = if gapc {
            0
        } else {
            (hh * m as f64).round() as i64
        };
        let hold = if gapc {
            -1
        } else {
            let bump = i64::from((bi as u64 * 7 + u64::from(p.hold_offset)).is_multiple_of(3));
            (m as i64 - 1).min(lit + 1 + bump)
        };
        let th = (i as f64 - (n as f64 - 1.0) / 2.0) / rc_;
        let (lx, ld) = (rc_ * th.sin(), rc_ * (1.0 - th.cos()));
        let nm = [
            th.cos() * nr[0] - th.sin() * ex[0],
            0.0,
            th.cos() * nr[2] - th.sin() * ex[2],
        ];
        for j in 0..m {
            let b = j as f64 - (m as f64 - 1.0) / 2.0;
            let xx = lx * ex[0] + ld * nr[0];
            let yy = b * ey[1];
            let zz = z0 + lx * ex[2] + ld * nr[2] + b * ey[2];
            if zz < 2.0 {
                continue;
            }
            let vl = (xx * xx + yy * yy + zz * zz).sqrt();
            let fc = -(nm[0] * xx + nm[2] * zz) / vl;
            if fc < 0.06 {
                continue;
            }
            let on = if (j as i64) < lit {
                1.0
            } else if j as i64 == hold {
                0.55
            } else {
                0.0
            };
            pts.push(([xx, yy, zz], on, j as f64 / (m as f64 - 1.0), fc));
        }
    }
    // a level camera with a lens focused on one column
    let fx = r.range(0.4, 0.6);
    let fth = (fx - 0.5) * n as f64 / rc_;
    let zf = z0 + rc_ * fth.sin() * ex[2] + rc_ * (1.0 - fth.cos()) * nr[2];
    let ff = hf * 0.96 / (m as f64 * tilt.cos() / zf);
    let sx0 = wf * (0.5 - r.range(0.04, 0.12));
    let sy0 = hf * r.range(0.5, 0.56);
    let kc = wf * (0.022 + 0.04 * p.defocus);
    let rr = 0.34;
    pts.sort_by(|a, b| b.0[2].total_cmp(&a.0[2]));
    let enc = &cx.enc;
    let rgb = |c| enc.rgb8(c).map(f32::from);
    let mut dots = Vec::with_capacity(pts.len());
    for &([xx, yy, zz], on, t, fc) in &pts {
        let x0 = sx0 + ff * xx / zz;
        let x = if flip { wf - x0 } else { x0 };
        let y = sy0 - ff * yy / zz;
        let rs = rr * ff / zz;
        let rc = kc * (zz - zf).abs() / zz;
        let ra = rs * (0.45 + 0.55 * fc) + rc;
        let rb = rs + rc;
        if x < -rb || x > wf + rb || y < -rb || y > hf + rb {
            continue;
        }
        let col = if on > 0.0 {
            pal.at(if dark {
                0.55 + 0.42 * t
            } else {
                0.78 + 0.21 * t
            })
        } else {
            pal.at(pal.pick(0.2, 0.5))
        };
        let base = if on > 0.0 {
            0.95 * if on < 1.0 { 0.6 } else { 1.0 }
        } else if dark {
            0.34
        } else {
            0.22
        };
        let al = base * ((rs * rs * (0.45 + 0.55 * fc)) / (ra * rb) * 1.15).min(1.0) * fc.sqrt();
        dots.push(Dot {
            x: x as f32,
            y: y as f32,
            ra: ra as f32,
            rb: rb as f32,
            // the soft rim is 1.2 pixels wide on a 320-pixel cover, and scales with it
            r0: (rb - 1.2 * wf / 320.0 - rc * 0.15).max(0.0) as f32,
            rgb: rgb(col),
            alpha: al as f32,
        });
    }
    // the dots on their own layer, screened together (order does not matter for screen, so
    // bands of rows run in parallel)
    let mut layer = vec![[0.0f32; 4]; w * h];
    layer.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let py = y as f32 + 0.5;
        for d in &dots {
            if py < d.y - d.rb - 1.0 || py > d.y + d.rb + 1.0 {
                continue;
            }
            let x0 = ((d.x - d.ra - 1.0).floor().max(0.0)) as usize;
            let x1 = ((d.x + d.ra + 1.0).ceil().max(0.0) as usize).min(w);
            let k = d.rb / d.ra;
            for (xi, px) in row.iter_mut().enumerate().take(x1).skip(x0) {
                let dx = (xi as f32 + 0.5 - d.x) * k;
                let dy = py - d.y;
                let dist = dx.hypot(dy);
                if dist >= d.rb + 0.5 {
                    continue;
                }
                let fade = if dist <= d.r0 {
                    1.0
                } else {
                    ((d.rb - dist) / (d.rb - d.r0).max(1e-3)).clamp(0.0, 1.0)
                };
                let edge = (d.rb + 0.5 - dist).clamp(0.0, 1.0);
                let a = d.alpha * fade * edge;
                if a <= 0.0 {
                    continue;
                }
                // premultiplied source, screened over the layer
                let s = [
                    d.rgb[0] / 255.0 * a,
                    d.rgb[1] / 255.0 * a,
                    d.rgb[2] / 255.0 * a,
                    a,
                ];
                for c in 0..4 {
                    px[c] = s[c] + px[c] - s[c] * px[c];
                }
            }
        }
    });
    // a faint bloom around the lit area, as the screen would glow in a camera
    let mut bloom: Vec<Vec<f32>> = (0..4)
        .map(|c| layer.iter().map(|p| p[c]).collect())
        .collect();
    {
        let mut refs: Vec<&mut [f32]> = bloom.iter_mut().map(|v| v.as_mut_slice()).collect();
        blur(&mut refs, w, [0, 0, w, h], (wf * 0.03).round());
    }
    let ground = lab32(pal.at(pal.pick(0.03, 0.42)));
    let g = enc.lab8(ground).map(|v| f32::from(to_u8(v)) / 255.0);
    let ga = if dark { 0.45 } else { 0.3 };
    cx.pix
        .data_mut()
        .par_chunks_mut(w * 4)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let i = y * w + x;
                let l = layer[i];
                for c in 0..3 {
                    // the layer over the ground, then the bloom screened on top
                    let d = l[c] + g[c] * (1.0 - l[3]);
                    let s = bloom[c][i] * ga;
                    px[c] = to_u8((s + d - s * d) * 255.0);
                }
                px[3] = 255;
            }
        });
    cx.grain(0.02);
}
