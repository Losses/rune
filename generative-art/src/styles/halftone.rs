//! A screen of round dots that grow along a gentle gradient.

use std::f32::consts::TAU as TAU32;
use std::f64::consts::TAU;

use tiny_skia::FillRule;

use crate::canvas::{Canvas, Pen};
use crate::cx::Ctx;
use crate::params::Halftone;

pub(crate) fn draw(cx: &mut Ctx, p: &Halftone) {
    let pal = &cx.pal;
    let dark = pal.dark;
    let r = &mut cx.rng;
    r.range(-6.0, 6.0);
    // ground and dots are two neighbouring steps of the ramp, so they share a hue and stay low
    // in contrast
    let bt = if dark {
        0.12
    } else if p.strong_ground {
        0.6
    } else {
        0.84
    };
    let ground = cx.enc.color(pal.at(bt), 1.0);
    let dot = cx
        .enc
        .color(pal.at(if dark { bt + 0.2 } else { bt - 0.2 }), 1.0);
    r.next();
    let (wf, hf) = (cx.wf, cx.hf);
    let a = p.angle.to_radians();
    let (cs, sn) = (a.cos(), a.sin());
    let sp = wf / (7.0 + (p.density * 5.0).round());
    let g = r.next() * TAU;
    let (gx, gy) = (g.cos(), g.sin());
    let wv = r.range(1.0, 2.0);
    let ph = r.next() * TAU;
    let d = wf * 0.8;
    let mut pen = Pen::new();
    let mut i = -d;
    while i <= d {
        let mut j = -d;
        while j <= d {
            let x = wf / 2.0 + i * cs - j * sn;
            let y = hf / 2.0 + i * sn + j * cs;
            j += sp;
            if x < -sp || y < -sp || x > wf + sp || y > hf + sp {
                continue;
            }
            let (u, v) = (x / wf - 0.5, y / hf - 0.5);
            let f =
                (0.5 + (u * gx + v * gy) * 1.1 + 0.1 * ((u * gy - v * gx) * wv * TAU + ph).sin())
                    .clamp(0.0, 1.0);
            let rad = sp * 0.48 * f.sqrt();
            if rad < sp * 0.06 {
                continue;
            }
            pen.move_to((x + rad) as f32, y as f32);
            pen.arc(x as f32, y as f32, rad as f32, 0.0, TAU32, false);
        }
        i += sp;
    }
    let mut c = Canvas::new(&mut cx.pix);
    c.fill_rect(0.0, 0.0, wf as f32, hf as f32, ground);
    c.fill(pen, dot, FillRule::Winding);
}
