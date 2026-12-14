//! The trace of a damped two-pendulum harmonograph, laid down as light on film: every stretch
//! of the trace adds exposure in proportion to its length, the exposure is softened so single
//! passes melt into sheets, and the sheets fold into bright edges where the pendulums turn.

use std::f64::consts::{PI, TAU};

use crate::color::{lab32, mix};
use crate::cx::{Ctx, blur, clamp01, lerp, shade};
use crate::math::FastFloor;
use crate::params::Harmonograph;

pub(crate) fn draw(cx: &mut Ctx, p: &Harmonograph) {
    let pal = &cx.pal;
    let dark = pal.dark;
    let (w, h) = (cx.w, cx.h);
    let (wf, hf) = (cx.wf, cx.hf);
    let r = &mut cx.rng;
    let (fa, fb) = p.ratio.terms();
    let det = 0.004 + 0.012 * p.detune;
    let tt = 160.0 + 260.0 * p.turns.max(0.0);
    let d = 0.97 / tt;
    let dt = 0.03;
    let ph = [
        r.next() * TAU,
        r.next() * TAU,
        r.next() * TAU,
        r.next() * TAU,
    ];
    let rot = p.rotation * PI;
    let (cr, sr) = (rot.cos(), rot.sin());
    let mut pts = Vec::new();
    let mut t = 0.0;
    while t <= tt {
        let e = (-d * t).exp();
        let x = e * ((fa * t + ph[0]).sin() + 0.5 * ((fb + det) * t + ph[1]).sin());
        let y = e * ((fb * t + ph[2]).sin() + 0.5 * ((fa - det) * t + ph[3]).sin());
        pts.push((x * cr - y * sr, x * sr + y * cr));
        t += dt;
    }
    let (mut a, mut b, mut c, mut dd) = (1e9f64, -1e9f64, 1e9f64, -1e9f64);
    for &(x, y) in &pts {
        a = a.min(x);
        b = b.max(x);
        c = c.min(y);
        dd = dd.max(y);
    }
    let s = wf * r.range(1.8, 2.3) / (b - a).max(dd - c);
    let opts_x = [r.range(0.1, 0.22), r.range(0.78, 0.9)];
    let ccx = wf * r.pick(&opts_x);
    let opts_y = [r.range(0.12, 0.3), r.range(0.7, 0.88)];
    let ccy = hf * r.pick(&opts_y);
    let ox = ccx - (a + b) / 2.0 * s;
    let oy = ccy - (c + dd) / 2.0 * s;
    let n = pts.len();
    let m = w * h;
    let mut den = vec![0.0f32; m];
    let mut ts = vec![0.0f32; m];
    let mut splat = |x: f64, y: f64, wt: f64, t: f64| {
        let (x, y) = (x - 0.5, y - 0.5);
        let (i, j) = (x.fast_floor(), y.fast_floor());
        if i < 0.0 || j < 0.0 || i >= (w - 1) as f64 || j >= (h - 1) as f64 {
            return;
        }
        let (fx, fy) = (x - i, y - j);
        let q = j as usize * w + i as usize;
        let ws = [
            (q, (1.0 - fx) * (1.0 - fy) * wt),
            (q + 1, fx * (1.0 - fy) * wt),
            (q + w, (1.0 - fx) * fy * wt),
            (q + w + 1, fx * fy * wt),
        ];
        for (k, a) in ws {
            den[k] = (f64::from(den[k]) + a) as f32;
        }
        for (k, a) in ws {
            ts[k] = (f64::from(ts[k]) + a * t) as f32;
        }
    };
    for k in 0..n.saturating_sub(1) {
        let (x0, y0) = (pts[k].0 * s + ox, pts[k].1 * s + oy);
        let (x1, y1) = (pts[k + 1].0 * s + ox, pts[k + 1].1 * s + oy);
        let l = (x1 - x0).hypot(y1 - y0);
        let steps = (l / 0.5).ceil().max(1.0) as usize;
        let wt = l / steps as f64;
        for j in 0..steps {
            let u = (j as f64 + 0.5) / steps as f64;
            splat(
                x0 + (x1 - x0) * u,
                y0 + (y1 - y0) * u,
                wt,
                (k as f64 + u) / n as f64,
            );
        }
    }
    blur(&mut [&mut den, &mut ts], w, [0, 0, w, h], wf * 0.0042);
    let mut smp: Vec<f32> = den
        .iter()
        .step_by(7)
        .copied()
        .filter(|&v| v > 0.0)
        .collect();
    smp.sort_by(|x, y| x.total_cmp(y));
    let reference = smp
        .get((smp.len() as f64 * 0.985).floor() as usize)
        .copied()
        .filter(|&v| v != 0.0)
        .unwrap_or(1.0)
        * 0.55;
    let v: Vec<f32> = den.iter().map(|&x| 1.0 - (-x / reference).exp()).collect();
    let mut gl = v.clone();
    blur(&mut [&mut gl], w, [0, 0, w, h], wf * 0.035);
    let bgc = lab32(pal.at(pal.pick(0.1, 0.93)));
    let enc = &cx.enc;
    let gk = if dark { 0.35 } else { 0.3 };
    shade(&mut cx.pix, |x, y, _, _| {
        let q = y * w + x;
        let t = if den[q] > 1e-6 { ts[q] / den[q] } else { 0.0 };
        let (lc, gc) = if dark {
            (pal.at32(lerp(0.38, 0.86, t)), pal.at32(lerp(0.22, 0.45, t)))
        } else {
            (pal.at32(lerp(0.62, 0.3, t)), pal.at32(lerp(0.84, 0.66, t)))
        };
        let c = mix(
            mix(bgc, gc, clamp01(gl[q] * gk)),
            lc,
            clamp01(v[q].powf(0.85)) * 0.92,
        );
        enc.lab8(c)
    });
    cx.grain(0.016);
}
