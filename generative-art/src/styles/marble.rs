//! Marbled paper: noise warped twice through itself, read through a ramp with a pale margin.

use crate::color::{Lab64, ramp_lut};
use crate::cx::{Ctx, shade};
use crate::params::Marble;

pub(crate) fn draw(cx: &mut Ctx, p: &Marble) {
    let r = &mut cx.rng;
    let light_paper = if cx.pal.dark {
        r.chance(0.35)
    } else {
        r.chance(0.8)
    };
    let sc = (0.8 + 0.4 * p.warp) as f32;
    let amp = (1.5 + p.warp) as f32;
    let ox = (r.next() * 30.0) as f32;
    let oy = (r.next() * 30.0) as f32;
    let t0 = r.range(0.41, 0.48);
    let sw = 0.03 + 0.04 * p.edge_softness;
    let pt = if light_paper {
        [0.95, 0.89, 0.82, 0.75, 0.68]
    } else {
        [0.06, 0.12, 0.2, 0.28, 0.36]
    };
    let c = |i: usize| -> Lab64 { cx.pal.at(pt[i]) };
    let lut = ramp_lut(
        &cx.enc,
        &[
            (0.0, c(0)),
            (t0, c(0)),
            (t0 + sw, c(1)),
            (t0 + sw + 0.07, c(2)),
            (t0 + 0.26, c(3)),
            (t0 + 0.46, c(4)),
            (1.0, c(4)),
        ],
    );
    let n = &cx.noise;
    shade(&mut cx.pix, |_, _, u, v| {
        let (x, y) = (u * sc + ox, v * sc + oy);
        let qx = n.fbm(x, y, 3);
        let qy = n.fbm(x + 5.2, y + 1.3, 3);
        let rx = n.fbm(x + amp * qx + 1.7, y + amp * qy + 9.2, 3);
        let ry = n.fbm(x + amp * qx + 8.3, y + amp * qy + 2.8, 3);
        lut_at(&lut, 0.5 + 1.25 * n.fbm(x + amp * rx, y + amp * ry, 3))
    });
    cx.grain(0.012);
}

#[inline]
fn lut_at(lut: &[[f32; 3]], t: f32) -> [f32; 3] {
    lut[(t.clamp(0.0, 1.0) * 255.0) as usize]
}
