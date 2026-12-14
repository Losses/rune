//! Columns of soft colour bands, each column shifted against the others like a delayed beat.

use crate::color::{Lab, lab32};
use crate::cx::{Ctx, light_rig, shade};
use crate::math::FastFloor;
use crate::params::OffsetBands;

pub(crate) fn draw(cx: &mut Ctx, p: &OffsetBands) {
    let dark = cx.pal.dark;
    let k = p.columns.clamp(3, 4) as usize;
    let nb = p.bands.max(2) as i64;
    let bh = 1.0 / (nb - 1) as f64;
    let sync = (0.12 + p.stagger) * bh;
    let r = &mut cx.rng;
    let y0 = r.next() * bh;
    let seq = if dark {
        [0.1, 0.24, 0.42, 0.62, 0.8, 0.56, 0.3]
    } else {
        [0.4, 0.56, 0.74, 0.94, 0.74, 0.54, 0.36]
    };
    let s0 = i64::from(p.start_step);
    let rig = light_rig(p.light_pos, r);
    let table: Vec<Lab> = (-4..nb + 8)
        .map(|i| lab32(cx.pal.at(seq[(i + s0).rem_euclid(7) as usize])))
        .collect();
    let pat: &[f64] = if k == 4 {
        &[0.0, 0.55, 0.18, 0.8]
    } else {
        &[0.0, 0.5, 0.22]
    };
    let offs: Vec<f32> = pat
        .iter()
        .map(|q| (q * sync + r.range(-0.04, 0.04) * bh * p.jitter) as f32)
        .collect();
    let lit: Vec<f32> = (0..pat.len())
        .map(|j| (-0.025 * ((j as f64 + 0.5) / k as f64 - rig.x).abs() * 2.0) as f32)
        .collect();
    let at = |i: i64| table[i.clamp(0, table.len() as i64 - 1) as usize];
    let (y0, bh) = (y0 as f32, bh as f32);
    let enc = &cx.enc;
    shade(&mut cx.pix, |_, _, u, v| {
        let j = ((u * k as f32).fast_floor() as usize).min(k - 1);
        let b = (v + offs[j] + y0) / bh + 4.0;
        let i = b.fast_floor();
        let f = b - i;
        let i = i as i64;
        let (f2, f3) = (f * f, f * f * f);
        let w = [
            (1.0 - f).powi(3) / 6.0,
            (3.0 * f3 - 6.0 * f2 + 4.0) / 6.0,
            (-3.0 * f3 + 3.0 * f2 + 3.0 * f + 1.0) / 6.0,
            f3 / 6.0,
        ];
        let c = [at(i - 1), at(i), at(i + 1), at(i + 2)];
        let ch = |n: usize| w[0] * c[0][n] + w[1] * c[1][n] + w[2] * c[2][n] + w[3] * c[3][n];
        enc.lab8([ch(0) + lit[j], ch(1), ch(2)])
    });
    cx.grain(0.02);
}
