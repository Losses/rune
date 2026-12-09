//! Quarter-circle Truchet tiles in a checkerboard of two colours.

use crate::color::{lab32, mix};
use crate::cx::{Ctx, clamp01, shade};
use crate::params::Truchet;

pub(crate) fn draw(cx: &mut Ctx, p: &Truchet) {
    let n = p.cells.max(1) as usize;
    let pal = &cx.pal;
    let a = lab32(pal.at(pal.pick(0.12, 0.88)));
    let b = lab32(pal.at(pal.pick(0.5, 0.52)));
    let flips: Vec<bool> = (0..n * n).map(|_| cx.rng.chance(0.5)).collect();
    let px = n as f32 / cx.w as f32;
    let enc = &cx.enc;
    let nf = n as f32;
    shade(&mut cx.pix, |_, _, u, v| {
        let (gx, gy) = (u * nf, v * nf);
        let i = (gx as usize).min(n - 1);
        let j = (gy as usize).min(n - 1);
        let (fx, fy) = (gx - i as f32, gy - j as f32);
        let odd = ((i + j) & 1 == 1) != p.invert;
        let (bg, fg) = if odd { (a, b) } else { (b, a) };
        let d = if flips[j * n + i] {
            fx.hypot(fy).min((1.0 - fx).hypot(1.0 - fy))
        } else {
            (1.0 - fx).hypot(fy).min(fx.hypot(1.0 - fy))
        };
        let t = clamp01(0.5 - (d - 0.5) / px);
        enc.lab8(mix(bg, fg, t))
    });
    cx.grain(0.01);
}
