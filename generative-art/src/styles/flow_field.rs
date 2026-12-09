//! Thick lines traced along a smooth noise field, each stopping before it touches another.

use std::f64::consts::PI;

use tiny_skia::{LineCap, LineJoin};

use crate::canvas::{Canvas, Pen};
use crate::cx::Ctx;
use crate::params::FlowField;

const G: usize = 72;

pub(crate) fn draw(cx: &mut Ctx, p: &FlowField) {
    let pal = &cx.pal;
    let (wf, hf) = (cx.wf, cx.hf);
    let r = &mut cx.rng;
    let sc = 0.45 + 0.7 * p.bend;
    let turn = PI * (0.35 + 1.1 * p.bend);
    let base = p.direction * PI + r.range(-0.2, 0.2);
    let ox = r.next() * 20.0;
    let m = wf * 0.12;
    // the field is sampled on a coarse grid and stored in single precision
    let mut fa = vec![0.0f32; (G + 1) * (G + 1)];
    for j in 0..=G {
        for i in 0..=G {
            let n = cx.noise.fbm64(
                i as f64 / G as f64 * sc * 1.24 + ox,
                j as f64 / G as f64 * sc * 1.24,
                2,
            );
            fa[j * (G + 1) + i] = (base + n * turn) as f32;
        }
    }
    let ang = |x: f64, y: f64| {
        let gx = ((x + m) / (wf + 2.0 * m)).clamp(0.0, 0.9999) * G as f64;
        let gy = ((y + m) / (hf + 2.0 * m)).clamp(0.0, 0.9999) * G as f64;
        let (i, j) = (gx as usize, gy as usize);
        let (fx, fy) = (gx - i as f64, gy - j as f64);
        let k = j * (G + 1) + i;
        let at = |k: usize| f64::from(fa[k]);
        let a = at(k) + (at(k + 1) - at(k)) * fx;
        let b = at(k + G + 1) + (at(k + G + 2) - at(k + G + 1)) * fx;
        a + (b - a) * fy
    };
    let ground = cx.enc.color(pal.at(pal.pick(0.1, 0.9)), 1.0);
    let cols: Vec<_> = pal
        .pick4(&[0.68, 0.52, 0.38, 0.6], &[0.36, 0.5, 0.64, 0.42])
        .iter()
        .map(|&t| cx.enc.color(pal.at(t), 1.0))
        .collect();
    let acc = cx.enc.color(pal.acc, 1.0);
    let wts = [0.38, 0.26, 0.2, 0.12];
    let acc_w = 0.04;
    let classes: &[f64] = if p.uniform_width {
        &[0.055, 0.032]
    } else {
        &[0.08, 0.048, 0.03]
    };
    let gap = wf * (0.004 + 0.006 * p.gap);
    let cell = wf * 0.09;
    let gw = ((wf + 2.0 * m) / cell).ceil() as i64 + 1;
    let mut grid: Vec<Vec<[f64; 3]>> = vec![Vec::new(); (gw * gw) as usize];
    let st = wf * 0.005;
    let hit = |grid: &Vec<Vec<[f64; 3]>>, x: f64, y: f64, rad: f64| {
        let ci = ((x + m) / cell) as i64;
        let cj = ((y + m) / cell) as i64;
        for dj in -1..=1 {
            for di in -1..=1 {
                let idx = (cj + dj) * gw + ci + di;
                if idx < 0 || idx >= gw * gw {
                    continue;
                }
                for d in &grid[idx as usize] {
                    let (dx, dy) = (d[0] - x, d[1] - y);
                    let rr = d[2] + rad + gap;
                    if dx * dx + dy * dy < rr * rr {
                        return true;
                    }
                }
            }
        }
        false
    };
    let trace = |grid: &Vec<Vec<[f64; 3]>>, mut x: f64, mut y: f64, dir: f64, rad: f64| {
        let mut out = Vec::new();
        for _ in 0..500 {
            if x < -m || y < -m || x > wf + m || y > hf + m || hit(grid, x, y, rad) {
                break;
            }
            out.push((x, y));
            let a = ang(x, y);
            x += a.cos() * st * dir;
            y += a.sin() * st * dir;
        }
        out
    };
    let mut c = Canvas::new(&mut cx.pix);
    c.fill_rect(0.0, 0.0, wf as f32, hf as f32, ground);
    for &wc in classes {
        let rad = wf * wc / 2.0;
        let tries = (220.0 * (0.05 / wc)).round() as usize;
        for _ in 0..tries {
            let sx = r.range(-m * 0.5, wf + m * 0.5);
            let sy = r.range(-m * 0.5, hf + m * 0.5);
            if hit(&grid, sx, sy, rad) {
                continue;
            }
            let b = trace(&grid, sx, sy, -1.0, rad);
            let f = trace(&grid, sx, sy, 1.0, rad);
            let len = (b.len() + f.len()) as f64 * st;
            if len < (rad * 16.0).max(wf * 0.3) {
                continue;
            }
            let pts: Vec<(f64, f64)> = b.iter().skip(1).rev().chain(f.iter()).copied().collect();
            for &(px, py) in pts.iter().step_by(2) {
                let idx = ((py + m) / cell) as i64 * gw + ((px + m) / cell) as i64;
                if idx >= 0 && idx < gw * gw {
                    grid[idx as usize].push([px, py, rad]);
                }
            }
            let mut u = r.next() * (1.0 - acc_w);
            let mut ci = 0;
            while ci < 3 && u > wts[ci] / (1.0 - acc_w) * (1.0 - acc_w) {
                u -= wts[ci];
                ci += 1;
            }
            let col = if r.chance(acc_w) { acc } else { cols[ci] };
            let mut pen = Pen::new();
            for &(px, py) in &pts {
                pen.line_to(px as f32, py as f32);
            }
            c.stroke(pen, col, (rad * 2.0) as f32, LineCap::Butt, LineJoin::Round);
        }
    }
    cx.grain(0.018);
}
