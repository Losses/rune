//! Soft colour fields around one key light, the whole field gently warped by noise.

use crate::color::{Lab, lab32};
use crate::cx::{Ctx, light_rig, shade_scaled};
use crate::params::Aura;

struct Blob {
    x: f32,
    y: f32,
    r: f32,
    c: Lab,
    w: f32,
}

pub(crate) fn draw(cx: &mut Ctx, p: &Aura) {
    let pal = &cx.pal;
    let dark = pal.dark;
    let r = &mut cx.rng;
    let rig = light_rig(p.light, r);
    let ts = if dark {
        [0.16, 0.34, 0.5, 0.68]
    } else {
        [0.14, 0.3, 0.46, 0.62]
    };
    let k = 4 + r.int(2);
    let mut blobs = Vec::with_capacity(k + 2);
    for i in 0..k {
        let x = r.range(-0.1, 1.1);
        let y = r.range(-0.1, 1.1);
        let rr = r.range(0.26, 0.5);
        let t = ts[(i + r.int(4)) % 4] + r.range(-0.05, 0.05);
        let w = r.range(0.8, 1.2);
        blobs.push(Blob {
            x: x as f32,
            y: y as f32,
            r: rr as f32,
            c: lab32(pal.at(t)),
            w: w as f32,
        });
    }
    let size = if dark {
        0.28 + 0.14 * p.light_size
    } else {
        0.2 + 0.1 * p.light_size
    };
    blobs.push(Blob {
        x: rig.x as f32,
        y: rig.y as f32,
        r: (size * rig.len.min(1.3)) as f32,
        c: lab32(pal.at(pal.pick(0.86, 0.99))),
        w: (pal.pick(1.4, 0.9) + 0.6 * p.light_strength) as f32,
    });
    if p.spark {
        let x = (rig.x + r.range(-0.14, 0.14)).clamp(0.14, 0.86);
        let y = (rig.y + r.range(-0.14, 0.14)).clamp(0.12, 0.88);
        blobs.push(Blob {
            x: x as f32,
            y: y as f32,
            r: (0.09 + 0.05 * p.light_strength) as f32,
            c: lab32(pal.at(1.0)),
            w: 1.6,
        });
    }
    let bg = lab32(pal.at(pal.pick(0.04, 0.9)));
    let wb = 0.3f32;
    let sw = (0.12 + 0.12 * p.warp) as f32;
    let ox = (r.next() * 20.0) as f32;
    let n = &cx.noise;
    let enc = &cx.enc;
    shade_scaled(&mut cx.pix, 0.5, |_, _, u, v| {
        let x = u + sw * n.fbm(u * 1.5 + ox, v * 1.5, 3);
        let y = v + sw * n.fbm(u * 1.5 + ox + 9.1, v * 1.5 + 3.7, 3);
        let mut tw = wb;
        let mut acc = [bg[0] * wb, bg[1] * wb, bg[2] * wb];
        for b in &blobs {
            let w = b.w * (-2.0 * ((x - b.x).powi(2) + (y - b.y).powi(2)) / (b.r * b.r)).exp();
            for (a, c) in acc.iter_mut().zip(b.c) {
                *a += c * w;
            }
            tw += w;
        }
        enc.lab8([acc[0] / tw, acc[1] / tw, acc[2] / tw])
    });
    cx.grain(0.035 + 0.035 * p.grain);
}
