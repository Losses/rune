//! The silhouette of an instrument in fog: sharp near one focus point and lost in haze away
//! from it.

use std::f32::consts::TAU;

use rayon::prelude::*;
use tiny_skia::{BlendMode, Color, FillRule, LineCap, LineJoin, Pixmap, Transform};

use crate::canvas::{Canvas, Pen};
use crate::color::linear_light;
use crate::cx::{Ctx, FloatBuf, blur, emit, lerp, smoothstep};
use crate::params::{Fog, Silhouette};

const NZ: FillRule = FillRule::Winding;

pub(crate) fn draw(cx: &mut Ctx, p: &Fog) {
    let pal = &cx.pal;
    let dark = pal.dark;
    let (w, h) = (cx.w, cx.h);
    let (wf, hf) = (cx.wf, cx.hf);
    let shape = p.subject;
    let (z, focus) = frame(shape);
    let r = &mut cx.rng;
    let lean = p.lean
        + r.range(-0.12, 0.12)
        + if shape == Silhouette::Flute {
            -0.6
        } else {
            0.0
        };
    let sz = hf * z * r.range(0.95, 1.1);
    let (a, b) = (sz * lean.cos(), sz * lean.sin());
    let xs = [r.range(0.36, 0.44), r.range(0.56, 0.64)];
    let tx = wf * r.pick(&xs);
    let ty = hf * r.range(0.38, 0.52);
    let ccx = tx - (a * focus[0] - b * focus[1]);
    let ccy = ty - (b * focus[0] + a * focus[1]);
    let mut layer = Pixmap::new(w as u32, h as u32).expect("silhouette layer");
    {
        let mut g = Canvas::new(&mut layer);
        g.set_transform(Transform::from_row(
            a as f32, b as f32, -b as f32, a as f32, ccx as f32, ccy as f32,
        ));
        draw_silhouette(&mut g, shape);
    }
    let fx = ccx + a * focus[0] - b * focus[1];
    let fy = ccy + b * focus[0] + a * focus[1];
    let mut m1: Vec<f32> = layer
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|px| f32::from(px[3]) / 255.0)
        .collect();
    let mut m2 = m1.clone();
    blur(&mut [&mut m1], w, [0, 0, w, h], wf * (0.008 + 0.01 * p.fog));
    blur(&mut [&mut m2], w, [0, 0, w, h], wf * (0.03 + 0.03 * p.fog));
    let f0 = linear_light(pal.at(pal.pick(0.42, 0.96)));
    let f1 = linear_light(pal.at(pal.pick(0.14, 0.84)));
    let sil = linear_light(pal.at(pal.pick(0.02, 0.36)));
    let ox = (r.next() * 20.0) as f32;
    let mut f = FloatBuf::new(w, h, 0);
    let dens = if dark { 0.85 } else { 0.72 };
    let n = &cx.noise;
    let (wf32, hf32) = (wf as f32, hf as f32);
    let (fx, fy) = (fx as f32, fy as f32);
    f.r.par_chunks_mut(w)
        .zip(f.g.par_chunks_mut(w))
        .zip(f.b.par_chunks_mut(w))
        .enumerate()
        .for_each(|(y, ((rr, gg), bb))| {
            for x in 0..w {
                let i = y * w + x;
                let (u, v) = ((x as f32 + 0.5) / wf32, (y as f32 + 0.5) / hf32);
                let (dx, dy) = (x as f32 - fx, y as f32 - fy);
                let gl = (-((dx / wf32 / 0.6).powi(2) + (dy / hf32 / 0.6).powi(2))).exp();
                let bl = smoothstep(0.06, 0.62, dx.hypot(dy) / wf32);
                let dn = 0.8 + 0.35 * n.fbm(u * 1.6 + ox, v * 1.6, 3);
                let m = (lerp(m1[i], m2[i], bl) * dens * dn).clamp(0.0, 1.0);
                rr[x] = lerp(lerp(f1[0], f0[0], gl), sil[0], m);
                gg[x] = lerp(lerp(f1[1], f0[1], gl), sil[1], m);
                bb[x] = lerp(lerp(f1[2], f0[2], gl), sil[2], m);
            }
        });
    emit(&mut cx.pix, &mut cx.rng, &cx.enc, &f, 7.0);
}

/// The size of a silhouette relative to the cover and the point of it that stays clearest.
fn frame(s: Silhouette) -> (f64, [f64; 2]) {
    match s {
        Silhouette::Piano => (0.85, [-0.25, -0.1]),
        Silhouette::AcousticGuitar | Silhouette::ElectricGuitar | Silhouette::BassGuitar => {
            (1.3, [0.0, 0.02])
        }
        Silhouette::Cello => (1.3, [0.0, 0.0]),
        Silhouette::Microphone => (1.3, [0.0, -0.36]),
        Silhouette::Drums => (1.0, [0.05, -0.1]),
        Silhouette::Pads => (1.05, [0.0, 0.0]),
        Silhouette::Synth => (0.72, [0.0, -0.36]),
        Silhouette::ElectricPiano => (0.85, [0.0, -0.2]),
        Silhouette::Flute => (1.1, [-0.3, 0.0]),
        Silhouette::Trumpet => (1.1, [0.25, 0.0]),
        Silhouette::Saxophone => (1.3, [0.18, 0.2]),
        Silhouette::Harp => (1.15, [0.0, -0.1]),
    }
}

const INK: Color = Color::BLACK;

fn ell(g: &mut Canvas, x: f32, y: f32, a: f32, b: f32, rot: f32) {
    let mut p = Pen::new();
    p.ellipse(x, y, a, b, rot, 0.0, TAU, false);
    g.fill(p, INK, NZ);
}

fn rrect(g: &mut Canvas, x: f32, y: f32, w: f32, h: f32, r: f32) {
    let mut p = Pen::new();
    p.round_rect(x, y, w, h, r);
    g.fill(p, INK, NZ);
}

fn cut_out(g: &mut Canvas, f: impl FnOnce(&mut Canvas)) {
    g.set_blend(BlendMode::DestinationOut);
    f(g);
    g.set_blend(BlendMode::SourceOver);
}

/// A tube along a polyline, its radius running from `r0` to `r1`, built from overlapping
/// discs.
fn tube(g: &mut Canvas, pts: &[[f32; 2]], r0: f32, r1: f32) {
    let mut lens = vec![0.0f32];
    for i in 1..pts.len() {
        let l = lens[i - 1] + (pts[i][0] - pts[i - 1][0]).hypot(pts[i][1] - pts[i - 1][1]);
        lens.push(l);
    }
    let tot = match lens.last() {
        Some(&t) if t != 0.0 => t,
        _ => 1.0,
    };
    let mut p = Pen::new();
    for i in 1..pts.len() {
        let (a, b) = (pts[i - 1], pts[i]);
        let sl = lens[i] - lens[i - 1];
        let n = (sl / 0.003).ceil().max(1.0) as usize;
        for k in 0..=n {
            let t = k as f32 / n as f32;
            let (x, y) = (a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t);
            let r = r0 + (r1 - r0) * (lens[i - 1] + sl * t) / tot;
            p.move_to(x + r, y);
            p.arc(x, y, r, 0.0, TAU, false);
        }
    }
    g.fill(p, INK, NZ);
}

/// Points along a cubic Bezier curve.
fn bz(a: [f32; 2], b: [f32; 2], c: [f32; 2], d: [f32; 2], n: usize) -> Vec<[f32; 2]> {
    (0..=n)
        .map(|i| {
            let t = i as f32 / n as f32;
            let u = 1.0 - t;
            let k = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
            [
                k[0] * a[0] + k[1] * b[0] + k[2] * c[0] + k[3] * d[0],
                k[0] * a[1] + k[1] * b[1] + k[2] * c[1] + k[3] * d[1],
            ]
        })
        .collect()
}

fn guitar(g: &mut Canvas, hole: bool, cutaway: bool, nl: f32) {
    ell(g, 0.0, 0.24, 0.22, 0.21, 0.0);
    ell(g, 0.0, -0.04, 0.165, 0.16, 0.0);
    ell(g, 0.0, 0.11, 0.15, 0.12, 0.0);
    g.fill_rect(-0.028, -0.12 - nl, 0.056, nl, INK);
    rrect(g, -0.052, -0.27 - nl, 0.104, 0.16, 0.025);
    if hole {
        cut_out(g, |g| ell(g, 0.0, 0.05, 0.065, 0.065, 0.0));
    }
    if cutaway {
        cut_out(g, |g| ell(g, 0.17, -0.14, 0.1, 0.1, 0.0));
    }
}

fn keys(g: &mut Canvas, synth: bool) {
    g.set_alpha(0.7);
    rrect(g, -0.85, -0.46, 1.7, 0.2, 0.02);
    g.set_alpha(0.5);
    for i in 0..15 {
        g.fill_rect(-0.85 + i as f32 * 0.1135 + 0.006, -0.25, 0.1015, 0.36, INK);
    }
    g.set_alpha(1.0);
    for i in 0..14 {
        if [0, 1, 3, 4, 5].contains(&(i % 7)) {
            rrect(
                g,
                -0.85 + (i + 1) as f32 * 0.1135 - 0.034,
                -0.25,
                0.068,
                0.22,
                0.008,
            );
        }
    }
    if synth {
        g.set_alpha(0.7);
        rrect(g, -0.85, -0.86, 1.7, 0.42, 0.03);
        g.set_alpha(1.0);
        for row in 0..2 {
            for i in 0..8 {
                ell(
                    g,
                    -0.66 + i as f32 * 0.19,
                    -0.74 + row as f32 * 0.17,
                    0.045,
                    0.045,
                    0.0,
                );
            }
        }
    }
}

/// Draws the silhouette in a unit frame, about one unit tall and centred.
fn draw_silhouette(g: &mut Canvas, s: Silhouette) {
    match s {
        Silhouette::Piano => {
            let mut p = Pen::new();
            p.move_to(-0.55, -0.02);
            p.line_to(0.58, -0.02);
            p.quad_to(0.66, -0.02, 0.66, 0.04);
            p.line_to(0.66, 0.1);
            p.line_to(-0.55, 0.1);
            p.close();
            g.fill(p, INK, NZ);
            g.fill_rect(-0.68, 0.0, 0.14, 0.07, INK);
            let mut p = Pen::new();
            p.move_to(-0.46, -0.02);
            p.line_to(-0.43, -0.47);
            p.cubic_to((-0.12, -0.5), (0.16, -0.2), 0.62, -0.11);
            p.line_to(0.64, -0.02);
            p.close();
            g.fill(p, INK, NZ);
            g.fill_rect(-0.53, 0.1, 0.05, 0.32, INK);
            g.fill_rect(0.5, 0.1, 0.05, 0.32, INK);
            g.fill_rect(-0.335, 0.1, 0.03, 0.27, INK);
            g.fill_rect(-0.37, 0.35, 0.1, 0.035, INK);
        }
        Silhouette::AcousticGuitar => guitar(g, true, false, 0.5),
        Silhouette::ElectricGuitar => guitar(g, false, true, 0.5),
        Silhouette::BassGuitar => guitar(g, false, true, 0.68),
        Silhouette::Cello => {
            ell(g, 0.0, 0.2, 0.19, 0.2, 0.0);
            ell(g, 0.0, -0.13, 0.155, 0.16, 0.0);
            ell(g, 0.0, 0.04, 0.12, 0.14, 0.0);
            cut_out(g, |g| {
                ell(g, 0.19, 0.035, 0.07, 0.07, 0.0);
                ell(g, -0.19, 0.035, 0.07, 0.07, 0.0);
            });
            g.fill_rect(-0.022, -0.64, 0.044, 0.4, INK);
            rrect(g, -0.03, -0.74, 0.06, 0.12, 0.02);
            ell(g, 0.0, -0.77, 0.04, 0.04, 0.0);
            g.fill_rect(-0.008, 0.38, 0.016, 0.16, INK);
        }
        Silhouette::Microphone => {
            rrect(g, -0.08, -0.52, 0.16, 0.34, 0.08);
            g.fill_rect(-0.092, -0.29, 0.184, 0.03, INK);
            let mut p = Pen::new();
            p.move_to(-0.07, -0.2);
            p.line_to(0.07, -0.2);
            p.line_to(0.045, -0.03);
            p.line_to(-0.045, -0.03);
            p.close();
            g.fill(p, INK, NZ);
            tube(g, &[[0.0, -0.04], [0.0, 0.05], [0.46, 0.31]], 0.014, 0.014);
            ell(g, 0.47, 0.31, 0.035, 0.035, 0.0);
            tube(g, &[[0.19, 0.15], [0.19, 0.62]], 0.016, 0.016);
            for e in [[-0.02, 0.74], [0.42, 0.74], [0.23, 0.76]] {
                tube(g, &[[0.19, 0.6], e], 0.012, 0.012);
            }
        }
        Silhouette::Drums => {
            ell(g, 0.0, 0.14, 0.3, 0.06, 0.0);
            g.fill_rect(-0.3, -0.02, 0.6, 0.16, INK);
            ell(g, 0.0, -0.02, 0.3, 0.06, 0.0);
            tube(g, &[[0.0, 0.2], [0.0, 0.42]], 0.014, 0.014);
            for e in [[-0.2, 0.58], [0.2, 0.58], [0.02, 0.55]] {
                tube(g, &[[0.0, 0.4], e], 0.011, 0.011);
            }
            ell(g, 0.34, -0.42, 0.32, 0.03, -0.18);
            ell(g, 0.34, -0.44, 0.05, 0.02, -0.18);
            tube(g, &[[0.34, -0.42], [0.4, 0.58]], 0.012, 0.012);
            ell(g, -0.44, -0.2, 0.18, 0.018, 0.05);
            ell(g, -0.44, -0.235, 0.18, 0.018, 0.05);
            tube(g, &[[-0.44, -0.2], [-0.44, 0.58]], 0.012, 0.012);
        }
        Silhouette::Pads => {
            g.set_alpha(0.45);
            rrect(g, -0.5, -0.42, 1.0, 0.84, 0.05);
            g.set_alpha(1.0);
            for i in 0..4 {
                for j in 0..4 {
                    rrect(
                        g,
                        -0.42 + i as f32 * 0.21,
                        -0.24 + j as f32 * 0.16,
                        0.18,
                        0.13,
                        0.02,
                    );
                }
            }
            for i in 0..5 {
                ell(g, -0.38 + i as f32 * 0.11, -0.34, 0.028, 0.028, 0.0);
            }
        }
        Silhouette::Synth => keys(g, true),
        Silhouette::ElectricPiano => keys(g, false),
        Silhouette::Flute => {
            tube(g, &[[-0.8, 0.0], [0.8, 0.0]], 0.032, 0.03);
            ell(g, -0.58, -0.03, 0.06, 0.026, 0.0);
            for i in 0..7 {
                ell(g, -0.1 + i as f32 * 0.11, -0.025, 0.03, 0.03, 0.0);
            }
            tube(g, &[[-0.12, -0.045], [0.6, -0.045]], 0.008, 0.008);
        }
        Silhouette::Trumpet => {
            let mut p = Pen::new();
            p.move_to(0.08, -0.035);
            p.cubic_to((0.3, -0.04), (0.44, -0.08), 0.55, -0.22);
            p.line_to(0.55, 0.22);
            p.cubic_to((0.44, 0.08), (0.3, 0.04), 0.08, 0.035);
            p.close();
            g.fill(p, INK, NZ);
            tube(g, &[[-0.55, 0.0], [0.1, 0.0]], 0.022, 0.03);
            ell(g, -0.6, 0.0, 0.02, 0.045, 0.0);
            tube(
                g,
                &[
                    [-0.3, 0.0],
                    [-0.4, 0.0],
                    [-0.4, 0.15],
                    [0.04, 0.15],
                    [0.04, 0.08],
                ],
                0.02,
                0.02,
            );
            for x in [-0.14, -0.06, 0.02] {
                rrect(g, x - 0.024, -0.14, 0.048, 0.3, 0.012);
                rrect(g, x - 0.03, -0.21, 0.06, 0.035, 0.012);
                g.fill_rect(x - 0.007, -0.18, 0.014, 0.05, INK);
            }
        }
        Silhouette::Saxophone => {
            let mut pts = bz(
                [-0.22, -0.66],
                [-0.08, -0.68],
                [0.0, -0.6],
                [0.02, -0.48],
                24,
            );
            pts.push([0.06, 0.25]);
            pts.extend(
                bz([0.06, 0.25], [0.08, 0.47], [0.3, 0.47], [0.3, 0.25], 24)
                    .into_iter()
                    .skip(1),
            );
            pts.push([0.32, 0.04]);
            tube(g, &pts, 0.016, 0.1);
            ell(g, 0.33, 0.02, 0.14, 0.045, -0.12);
            for i in 0..6 {
                ell(
                    g,
                    -0.03 + i as f32 * 0.01,
                    -0.3 + i as f32 * 0.1,
                    0.025,
                    0.025,
                    0.0,
                );
            }
        }
        Silhouette::Harp => {
            let nk = bz(
                [-0.3, -0.45],
                [-0.1, -0.72],
                [0.12, -0.22],
                [0.36, -0.36],
                40,
            );
            let sb = |x: f32| 0.52 + (x + 0.26) / 0.62 * -0.86;
            tube(g, &[[-0.33, 0.56], [-0.31, -0.45]], 0.034, 0.03);
            tube(g, &nk, 0.032, 0.028);
            tube(g, &[[-0.26, 0.52], [0.36, -0.34]], 0.085, 0.035);
            rrect(g, -0.4, 0.52, 0.26, 0.05, 0.01);
            let mut p = Pen::new();
            for pt in nk.iter().take(38).skip(4).step_by(2) {
                p.move_to(pt[0], pt[1]);
                p.line_to(pt[0], sb(pt[0]));
            }
            g.stroke(p, INK, 0.006, LineCap::Round, LineJoin::Miter);
        }
    }
}
