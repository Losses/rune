//! Triangular layers stacked towards one side, each a short gradient along the ramp.

use tiny_skia::{FillRule, GradientStop, LinearGradient, Point, Shader, SpreadMode, Transform};

use crate::canvas::{Canvas, Pen};
use crate::color::Lab64;
use crate::cx::Ctx;
use crate::params::Prism;

pub(crate) fn draw(cx: &mut Ctx, p: &Prism) {
    let k = p.layers as usize;
    let (wf, hf) = (cx.wf, cx.hf);
    let cy = hf * cx.rng.range(0.4, 0.6);
    let step = wf * (0.1 + 0.06 * p.spacing);
    let pal = &cx.pal;
    let enc = &cx.enc;
    let grad = |x0: f64, y0: f64, x1: f64, y1: f64, a: Lab64, b: Lab64| -> Shader<'static> {
        LinearGradient::new(
            Point::from_xy(x0 as f32, y0 as f32),
            Point::from_xy(x1 as f32, y1 as f32),
            vec![
                GradientStop::new(0.0, enc.color(a, 1.0)),
                GradientStop::new(1.0, enc.color(b, 1.0)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        )
        .unwrap_or(Shader::SolidColor(enc.color(a, 1.0)))
    };
    let ground = grad(
        0.0,
        0.0,
        wf,
        hf,
        pal.at(pal.pick(0.04, 0.2)),
        pal.at(pal.pick(0.12, 0.32)),
    );
    let layers: Vec<(Pen, Shader<'static>)> = (0..k)
        .map(|i| {
            let fi = i as f64;
            let (ax, ay) = (wf * 1.2 - fi * step, cy);
            let hb = hf * (1.05 - fi * 0.09);
            let t0 = if pal.dark {
                0.18 + 0.7 * fi / k as f64
            } else {
                0.3 + 0.65 * fi / k as f64
            };
            let shader = grad(
                -wf * 0.2,
                0.0,
                ax,
                0.0,
                pal.at(t0),
                pal.at((t0 + 0.18).min(1.0)),
            );
            let mut pen = Pen::new();
            pen.move_to((-wf * 0.2) as f32, (ay - hb) as f32);
            pen.line_to(ax as f32, ay as f32);
            pen.line_to((-wf * 0.2) as f32, (ay + hb) as f32);
            pen.close();
            (pen, shader)
        })
        .collect();
    let mut c = Canvas::new(&mut cx.pix);
    let mut bg = Pen::new();
    bg.rect(0.0, 0.0, wf as f32, hf as f32);
    c.fill_with(bg, ground, FillRule::Winding);
    for (pen, shader) in layers {
        c.fill_with(pen, shader, FillRule::Winding);
    }
    cx.grain(0.012);
}
