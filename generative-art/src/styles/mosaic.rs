//! A treemap of tiles sized by weight, each with a flat shape inside; the first tile takes the
//! strong colour.

use std::f32::consts::{PI, TAU};

use tiny_skia::{Color, FillRule, LineCap, LineJoin};

use crate::canvas::{Canvas, Pen};
use crate::cx::Ctx;
use crate::params::{Mosaic, TileShape};
use crate::random::Rng;

/// Splits the rectangle between the items in two groups of about equal weight across its
/// longer side, recursing until each item has a tile, and hands each tile to `cb` as soon as it
/// is placed.
fn tree_split<F>(items: &[(usize, f64)], rect: [f64; 4], r: &mut Rng, cb: &mut F)
where
    F: FnMut(usize, [f64; 4], &mut Rng),
{
    let [x, y, w, h] = rect;
    if items.len() == 1 {
        cb(items[0].0, rect, r);
        return;
    }
    let tot: f64 = items.iter().map(|t| t.1).sum();
    let mut acc = items[0].1;
    let mut k = 1;
    while k < items.len() - 1 && acc + items[k].1 <= tot / 2.0 {
        acc += items[k].1;
        k += 1;
    }
    let f = acc / tot;
    let (a, b) = items.split_at(k);
    let sw = r.chance(0.5);
    let (first, second, ff) = if sw { (b, a, 1.0 - f) } else { (a, b, f) };
    if w >= h {
        tree_split(first, [x, y, w * ff, h], r, cb);
        tree_split(second, [x + w * ff, y, w * (1.0 - ff), h], r, cb);
    } else {
        tree_split(first, [x, y, w, h * ff], r, cb);
        tree_split(second, [x, y + h * ff, w, h * (1.0 - ff)], r, cb);
    }
}

pub(crate) fn draw(cx: &mut Ctx, p: &Mosaic) {
    if p.tiles.is_empty() {
        return;
    }
    let pal = &cx.pal;
    let (wf, hf) = (cx.wf, cx.hf);
    let col = |t: f64| cx.enc.color(pal.at(t), 1.0);
    let paper = col(pal.pick(0.02, 0.98));
    let main_bg = col(pal.pick(0.62, 0.45));
    let alt_bg = [col(pal.pick(0.28, 0.72)), col(pal.pick(0.16, 0.84))];
    let main_fg = col(pal.pick(0.95, 0.94));
    let fg_other = col(pal.pick(0.62, 0.4));
    let items: Vec<(usize, f64)> = p
        .tiles
        .iter()
        .enumerate()
        .map(|(i, t)| (i, t.weight))
        .collect();
    let mut c = Canvas::new(&mut cx.pix);
    c.fill_rect(0.0, 0.0, wf as f32, hf as f32, paper);
    let mut alt = 0usize;
    tree_split(
        &items,
        [0.0, 0.0, wf, hf],
        &mut cx.rng,
        &mut |idx, rect, r| {
            let [x, y, w, h] = rect.map(|v| v as f32);
            let main = idx == 0;
            let bg = if main {
                main_bg
            } else {
                alt += 1;
                alt_bg[(alt - 1) % 2]
            };
            let fg = if main { main_fg } else { fg_other };
            c.save();
            let mut clip = Pen::new();
            let [sx, sy, sw, sh] = c.snap(x, y, w, h);
            clip.rect(sx, sy, sw, sh);
            c.clip(clip);
            c.fill_rect(x, y, w, h, bg);
            tile(
                &mut c,
                p.tiles[idx].shape,
                [x, y, w, h],
                wf as f32,
                bg,
                fg,
                r,
            );
            c.restore();
        },
    );
}

fn tile(
    c: &mut Canvas,
    shape: TileShape,
    rect: [f32; 4],
    cw: f32,
    bg: Color,
    fg: Color,
    r: &mut Rng,
) {
    let [x, y, w, h] = rect;
    let m = w.min(h);
    let nz = FillRule::Winding;
    let mut pen = Pen::new();
    match shape {
        TileShape::Keys => {
            let nk = 5.max((w / (cw * 0.075)).round() as usize);
            let kw = w / nk as f32;
            for i in 1..nk {
                pen.move_to(x + kw * i as f32, y);
                pen.line_to(x + kw * i as f32, y + h);
            }
            c.stroke(
                pen,
                fg,
                1.0f32.max(cw * 0.004),
                LineCap::Butt,
                LineJoin::Miter,
            );
            let mut pen = Pen::new();
            for i in 0..nk - 1 {
                if i % 7 != 2 && i % 7 != 6 {
                    let [kx, ky, kw2, kh] =
                        c.snap(x + kw * (i + 1) as f32 - kw * 0.3, y, kw * 0.6, h * 0.58);
                    pen.rect(kx, ky, kw2, kh);
                }
            }
            c.fill(pen, fg, nz);
        }
        TileShape::Guitar => {
            let hz = w >= h;
            let sc = if hz { w } else { h } * 0.95;
            c.save();
            c.translate(x + w / 2.0, y + h / 2.0);
            if hz {
                c.rotate(-PI / 2.0);
            }
            c.scale(sc, sc);
            c.translate(0.0, -0.1);
            for (a, b, rx, ry) in [
                (0.0, 0.24, 0.22, 0.21),
                (0.0, -0.04, 0.165, 0.16),
                (0.0, 0.11, 0.15, 0.12),
            ] {
                let mut e = Pen::new();
                e.ellipse(a, b, rx, ry, 0.0, 0.0, TAU, false);
                c.fill(e, fg, nz);
            }
            c.fill_rect(-0.03, -1.2, 0.06, 1.1, fg);
            let mut hole = Pen::new();
            hole.arc(0.0, 0.05, 0.068, 0.0, TAU, false);
            c.fill(hole, bg, nz);
            c.restore();
        }
        TileShape::Sticks => {
            let t0 = (m * 0.17).max(cw * 0.032);
            let t1 = t0 * 0.55;
            let mut stick = |ax: f32, ay: f32, bx: f32, by: f32| {
                let (dx, dy) = (bx - ax, by - ay);
                let l = dx.hypot(dy);
                let (nx, ny) = (-dy / l, dx / l);
                let mut s = Pen::new();
                s.move_to(ax + nx * t0 / 2.0, ay + ny * t0 / 2.0);
                s.line_to(bx + nx * t1 / 2.0, by + ny * t1 / 2.0);
                s.line_to(bx - nx * t1 / 2.0, by - ny * t1 / 2.0);
                s.line_to(ax - nx * t0 / 2.0, ay - ny * t0 / 2.0);
                s.close();
                c.fill(s, fg, nz);
                let mut e = Pen::new();
                e.ellipse(bx, by, t1 * 1.05, t1 * 0.75, dy.atan2(dx), 0.0, TAU, false);
                c.fill(e, fg, nz);
            };
            stick(x - w * 0.08, y + h * 1.08, x + w * 0.8, y + h * 0.14);
            stick(x + w * 1.08, y + h * 1.08, x + w * 0.2, y + h * 0.14);
        }
        TileShape::Mic => {
            let cwd = (w * 0.46).min(h * 0.34);
            let ch = (h * 0.56).min(cwd * 1.9);
            let ccx = x + w / 2.0;
            let top = y + h * 0.12;
            pen.round_rect(ccx - cwd / 2.0, top, cwd, ch, cwd / 2.0);
            c.fill(pen, fg, nz);
            c.fill_rect(
                ccx - cwd / 2.0 - 1.0,
                top + ch * 0.6,
                cwd + 2.0,
                ch * 0.06,
                bg,
            );
            let mut s = Pen::new();
            s.move_to(ccx - cwd * 0.3, top + ch - 1.0);
            s.line_to(ccx + cwd * 0.3, top + ch - 1.0);
            s.line_to(ccx + cwd * 0.12, top + ch + h * 0.12);
            s.line_to(ccx - cwd * 0.12, top + ch + h * 0.12);
            s.close();
            c.fill(s, fg, nz);
            c.fill_rect(ccx - cwd * 0.09, top + ch + h * 0.1, cwd * 0.18, h, fg);
        }
        TileShape::Bass => {
            let hz = w >= h;
            let side = if hz { h } else { w };
            let g = [0.105, 0.085, 0.065, 0.045];
            let pitch = side / (g.len() as f32 + 0.7);
            for (i, gi) in g.iter().enumerate() {
                let c0 = pitch * (i as f32 + 0.85);
                let tw = pitch * 0.62 * gi / 0.105;
                let [sx, sy, sw, sh] = if hz {
                    c.snap(x, y + h - c0 - tw / 2.0, w, tw)
                } else {
                    c.snap(x + c0 - tw / 2.0, y, tw, h)
                };
                pen.rect(sx, sy, sw, sh);
            }
            c.fill(pen, fg, nz);
        }
        TileShape::Wave => {
            pen.move_to(x, y + h);
            for i in 0..=60 {
                let t = i as f32 / 60.0;
                pen.line_to(
                    x + w * t,
                    y + h * 0.55 - h * 0.2 * (TAU * t * 1.5 + 0.6).sin(),
                );
            }
            pen.line_to(x + w, y + h);
            pen.close();
            c.fill(pen, fg, nz);
        }
        TileShape::Square => {
            let per = 2.max((w / (m * 0.9)).round() as usize);
            let pw = w / per as f32;
            pen.move_to(x, y + h);
            for i in 0..per {
                let i = i as f32;
                pen.line_to(x + pw * i, y + h * 0.35);
                pen.line_to(x + pw * (i + 0.5), y + h * 0.35);
                pen.line_to(x + pw * (i + 0.5), y + h * 0.7);
                pen.line_to(x + pw * (i + 1.0), y + h * 0.7);
            }
            pen.line_to(x + w, y + h);
            pen.close();
            c.fill(pen, fg, nz);
        }
        TileShape::Steps => {
            let sq = m / 4.0;
            let (cx0, cy0) = (x + (w - sq * 4.0) / 2.0, y + (h - sq * 4.0) / 2.0);
            let pat = [1, 0, 0, 0, 1, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1];
            for (i, &on) in pat.iter().enumerate() {
                if (on == 1) ^ r.chance(0.15) {
                    let [sx, sy, sw, sh] = c.snap(
                        cx0 + (i % 4) as f32 * sq + sq * 0.08,
                        cy0 + (i / 4) as f32 * sq + sq * 0.08,
                        sq * 0.84,
                        sq * 0.84,
                    );
                    pen.rect(sx, sy, sw, sh);
                }
            }
            c.fill(pen, fg, nz);
        }
        TileShape::Holes => {
            let nh = 6;
            let hz = w >= h;
            for i in 0..nh {
                let t = (i as f32 + 0.5) / nh as f32;
                let (px, py) = if hz {
                    (x + w * t, y + h / 2.0)
                } else {
                    (x + w / 2.0, y + h * t)
                };
                let rr = if hz { w } else { h } / nh as f32 * 0.3;
                pen.move_to(px + rr, py);
                pen.arc(px, py, rr, 0.0, TAU, false);
            }
            c.fill(pen, fg, nz);
        }
        TileShape::Arch => {
            let rr = (w / 2.0).min(h * 0.8) * 0.86;
            pen.move_to(x + w / 2.0 - rr, y + h);
            pen.arc(x + w / 2.0, y + h, rr, PI, TAU, false);
            pen.close();
            c.fill(pen, fg, nz);
        }
        TileShape::Bell => {
            let rr = w.hypot(h) * 0.72;
            pen.move_to(x + w, y + h);
            pen.arc(x + w, y + h, rr, PI, PI * 1.5, false);
            pen.close();
            c.fill(pen, fg, nz);
            let mut inner = Pen::new();
            inner.move_to(x + w, y + h);
            inner.arc(x + w, y + h, rr * 0.55, PI, PI * 1.5, false);
            inner.close();
            c.fill(inner, bg, nz);
        }
    }
}
