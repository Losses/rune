//! A quarter of a step sequencer ring in the corner: one spoke per step, long where the
//! pattern hits, with the playhead in the accent colour.

use std::f64::consts::PI;

use tiny_skia::{LineCap, LineJoin};

use crate::canvas::{Canvas, Pen};
use crate::cx::Ctx;
use crate::params::{Groove, Sequencer};

pub(crate) fn draw(cx: &mut Ctx, p: &Sequencer) {
    let pal = &cx.pal;
    let swing = p.groove == Groove::Swing;
    let ns = if swing { 12 } else { 16 };
    let mut vel = vec![0.0f64; ns];
    let mut put = |i: usize, v: f64| vel[i] = vel[i].max(v);
    if swing {
        for i in (0..12).step_by(3) {
            put(i, 0.55);
        }
        for i in (2..12).step_by(3) {
            put(i, 0.32);
        }
        put(0, 1.0);
        put(6, 1.0);
        put(3, 0.8);
        put(9, 0.8);
    } else {
        for i in (0..16).step_by(2) {
            put(i, 0.42);
        }
        if p.offbeats {
            for i in (1..16).step_by(2) {
                put(i, 0.22);
            }
        }
        if p.groove == Groove::FourFloor {
            for i in (0..16).step_by(4) {
                put(i, 1.0);
            }
        } else {
            put(0, 1.0);
            put(8, 1.0);
            put(10, 0.9);
        }
        put(4, 0.8);
        put(12, 0.8);
    }
    let (wf, hf) = (cx.wf, cx.hf);
    let r = &mut cx.rng;
    let ccx = wf * r.range(0.98, 1.06);
    let ccy = hf * r.range(0.98, 1.06);
    let r0 = wf * r.range(0.46, 0.54);
    let lw = (wf * 0.042) as f32;
    let tot = ns * 4;
    let ph = p.playhead as usize % ns;
    let ground = cx.enc.color(pal.at(pal.pick(0.32, 0.52)), 1.0);
    let hit = cx.enc.color(pal.at(pal.pick(0.97, 0.98)), 1.0);
    let rest = cx.enc.color(pal.at(pal.pick(0.08, 0.2)), 1.0);
    let acc = cx.enc.color(pal.acc, 1.0);
    let mut c = Canvas::new(&mut cx.pix);
    c.fill_rect(0.0, 0.0, wf as f32, hf as f32, ground);
    for i in 0..tot {
        let v = vel[i % ns];
        let a = PI + (i as f64 + 0.5) / ns as f64 * PI / 2.0;
        let l = wf * (0.04 + 0.26 * v);
        let (ca, sa) = (a.cos(), a.sin());
        let col = if i == ph {
            acc
        } else if v >= 0.8 {
            hit
        } else {
            rest
        };
        let mut pen = Pen::new();
        pen.move_to((ccx + ca * r0) as f32, (ccy + sa * r0) as f32);
        pen.line_to((ccx + ca * (r0 + l)) as f32, (ccy + sa * (r0 + l)) as f32);
        c.stroke(pen, col, lw, LineCap::Round, LineJoin::Miter);
    }
    cx.grain(0.01);
}
