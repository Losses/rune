//! Wide flat stripes tilted across the cover.

use tiny_skia::Color;

use crate::canvas::Canvas;
use crate::cx::Ctx;
use crate::params::Stripes;

pub(crate) fn draw(cx: &mut Ctx, p: &Stripes) {
    let r = &mut cx.rng;
    let sign = if r.chance(0.5) { 1.0 } else { -1.0 };
    let ang = p.angle.to_radians() * sign;
    let n = p.count as usize;
    let d = cx.wf.hypot(cx.hf);
    let units: Vec<f64> = (0..n)
        .map(|_| {
            if p.uniform {
                1.0
            } else {
                r.pick(&[1.0, 1.0, 1.6, 2.4])
            }
        })
        .collect();
    let tot: f64 = units.iter().sum();
    let pal = &cx.pal;
    let mut cols: Vec<Color> = pal
        .pick4(&[0.74, 0.56, 0.4, 0.64], &[0.3, 0.48, 0.66, 0.82])
        .iter()
        .map(|&t| cx.enc.color(pal.at(t), 1.0))
        .collect();
    cols.push(cx.enc.color(pal.acc, 1.0));
    let mut seq = Vec::with_capacity(n);
    let mut last = usize::MAX;
    for _ in 0..n {
        let k = loop {
            let k = r.int(cols.len());
            if k == last || (k == 4 && r.chance(0.6)) {
                continue;
            }
            break k;
        };
        seq.push(k);
        last = k;
    }
    let span = d * r.range(0.75, 0.95);
    let start = -span / 2.0 + r.range(-0.15, 0.15) * d;
    let ground = cx.enc.color(pal.at(pal.pick(0.03, 0.08)), 1.0);
    let (wf, hf) = (cx.wf as f32, cx.hf as f32);
    let mut c = Canvas::new(&mut cx.pix);
    c.fill_rect(0.0, 0.0, wf, hf, ground);
    c.save();
    c.translate(wf / 2.0, hf / 2.0);
    c.rotate(ang as f32);
    let mut x = start;
    for i in 0..n {
        let w = span * units[i] / tot;
        c.fill_rect(
            (x - 0.5) as f32,
            -d as f32,
            (w + 1.0) as f32,
            (2.0 * d) as f32,
            cols[seq[i]],
        );
        x += w;
    }
    c.restore();
    cx.grain(0.012);
}
