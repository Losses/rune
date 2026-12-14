//! A grid of flat geometric tiles in five colours, sometimes with one tile spanning four
//! cells.

use std::f32::consts::{PI, TAU};

use tiny_skia::{Color, FillRule};

use crate::canvas::{Canvas, Pen};
use crate::color::Lab64;
use crate::cx::Ctx;
use crate::params::Bauhaus;
use crate::random::Rng;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Paper,
    Main,
    Deep,
    Lite,
    Acc,
}

const ROLES: [Role; 5] = [Role::Paper, Role::Main, Role::Deep, Role::Lite, Role::Acc];
const GROUND: [(Role, f64); 4] = [
    (Role::Paper, 0.5),
    (Role::Main, 0.22),
    (Role::Deep, 0.18),
    (Role::Lite, 0.1),
];
const FIGURE: [(Role, f64); 5] = [
    (Role::Main, 0.34),
    (Role::Deep, 0.26),
    (Role::Paper, 0.16),
    (Role::Lite, 0.14),
    (Role::Acc, 0.1),
];

struct Colors {
    lab: [Lab64; 5],
    paint: [Color; 5],
}

impl Colors {
    fn l(&self, r: Role) -> f64 {
        self.lab[r as usize][0]
    }
    fn far(&self, a: Role, b: Role) -> bool {
        (self.l(a) - self.l(b)).abs() >= 0.22
    }
}

/// A weighted pick among the roles `ok` allows; with none allowed, the role furthest in
/// lightness from `b`.
fn wpick(
    r: &mut Rng,
    co: &Colors,
    ws: &[(Role, f64)],
    ok: impl Fn(Role) -> bool,
    acc_left: i32,
    b: Role,
) -> Role {
    let ks: Vec<(Role, f64)> = ws
        .iter()
        .copied()
        .filter(|&(k, _)| ok(k) && (k != Role::Acc || acc_left > 0))
        .collect();
    if ks.is_empty() {
        let mut rest: Vec<Role> = ROLES
            .iter()
            .copied()
            .filter(|&k| k != b && k != Role::Acc)
            .collect();
        rest.sort_by(|x, y| {
            let dx = (co.l(*x) - co.l(b)).abs();
            let dy = (co.l(*y) - co.l(b)).abs();
            dy.partial_cmp(&dx).unwrap_or(std::cmp::Ordering::Equal)
        });
        return rest[0];
    }
    let mut t = r.next() * ks.iter().map(|k| k.1).sum::<f64>();
    for &(k, w) in &ks {
        t -= w;
        if t <= 0.0 {
            return k;
        }
    }
    ks[ks.len() - 1].0
}

pub(crate) fn draw(cx: &mut Ctx, p: &Bauhaus) {
    let n = p.grid.max(1) as usize;
    let cs = cx.wf / n as f64;
    let pal = &cx.pal;
    let lab = if pal.dark {
        [
            pal.at(0.05),
            pal.at(0.62),
            pal.at(0.3),
            pal.at(0.95),
            pal.acc,
        ]
    } else {
        [
            pal.at(0.95),
            pal.at(0.5),
            pal.at(0.1),
            pal.at(0.78),
            pal.acc,
        ]
    };
    let co = Colors {
        lab,
        paint: lab.map(|c| cx.enc.color(c, 1.0)),
    };
    let r = &mut cx.rng;
    let mut used = vec![false; n * n];
    let mut cells = Vec::new();
    if n >= 3 && r.chance(0.75) {
        let (i, j) = (r.int(n - 1), r.int(n - 1));
        cells.push((i, j, 2usize));
        for k in [
            i * n + j,
            (i + 1) * n + j,
            i * n + j + 1,
            (i + 1) * n + j + 1,
        ] {
            used[k] = true;
        }
    }
    for i in 0..n {
        for j in 0..n {
            if !used[i * n + j] {
                cells.push((i, j, 1));
            }
        }
    }
    let mut acc_left = 1 + i32::from(n > 3);
    let mut hero = p.hero;
    let mut c = Canvas::new(&mut cx.pix);
    for (i, j, k) in cells {
        let (x, y) = ((i as f64 * cs) as f32, (j as f64 * cs) as f32);
        let s = (cs * k as f64) as f32;
        let (ccx, ccy) = (x + s / 2.0, y + s / 2.0);
        let o = r.int(4) as f32 * PI / 2.0;
        let b = wpick(r, &co, &GROUND, |_| true, acc_left, Role::Paper);
        let f = wpick(r, &co, &FIGURE, |q| q != b && co.far(q, b), acc_left, b);
        if f == Role::Acc {
            acc_left -= 1;
        }
        let f2 = wpick(
            r,
            &co,
            &FIGURE,
            |q| q != b && q != f && co.far(q, b) && q != Role::Acc,
            acc_left,
            b,
        );
        let mut t = if k == 2 {
            r.pick(&[0, 1, 2, 6, 7, 8, 10])
        } else {
            r.int(15)
        };
        let big = hero;
        if hero {
            t = 0;
            hero = false;
        }
        let col = |q: Role| co.paint[q as usize];
        c.fill_rect(x - 0.5, y - 0.5, s + 1.0, s + 1.0, col(b));
        c.save();
        let mut clip = Pen::new();
        clip.rect(x, y, s, s);
        c.clip(clip);
        let spin = |c: &mut Canvas| {
            c.translate(ccx, ccy);
            c.rotate(o);
            c.translate(-ccx, -ccy);
        };
        let fill = |c: &mut Canvas, pen: Pen, q: Role| c.fill(pen, col(q), FillRule::EvenOdd);
        let mut pen = Pen::new();
        match t {
            0 => {
                pen.arc(ccx, ccy, s * if big { 0.46 } else { 0.34 }, 0.0, TAU, false);
                fill(&mut c, pen, f);
            }
            1 => {
                pen.arc(ccx, ccy, s * 0.44, o, o + PI, false);
                pen.close();
                fill(&mut c, pen, f);
            }
            2 => {
                let q = r.int(4);
                let px = x + if q == 1 || q == 2 { s } else { 0.0 };
                let py = y + if q >= 2 { s } else { 0.0 };
                pen.move_to(px, py);
                pen.arc(
                    px,
                    py,
                    s,
                    q as f32 * PI / 2.0,
                    (q + 1) as f32 * PI / 2.0,
                    false,
                );
                pen.close();
                fill(&mut c, pen, f);
            }
            3 => {
                let q = r.int(4);
                let corners = [(x, y), (x + s, y), (x + s, y + s), (x, y + s)];
                for m in 0..3 {
                    let z = corners[(q + m) % 4];
                    pen.line_to(z.0, z.1);
                }
                pen.close();
                fill(&mut c, pen, f);
            }
            4 => {
                let vv = r.chance(0.5);
                let bw = s / 7.0;
                for m in 0..3 {
                    let m = m as f32;
                    if vv {
                        pen.rect(x + bw * (1.0 + 2.0 * m), y + bw, bw, s - 2.0 * bw);
                    } else {
                        pen.rect(x + bw, y + bw * (1.0 + 2.0 * m), s - 2.0 * bw, bw);
                    }
                }
                fill(&mut c, pen, f);
            }
            5 => {
                pen.arc(ccx, ccy, s * 0.4, 0.0, TAU, false);
                pen.move_to(ccx + s * 0.2, ccy);
                pen.arc(ccx, ccy, s * 0.2, 0.0, TAU, true);
                fill(&mut c, pen, f);
            }
            6 => {
                spin(&mut c);
                pen.move_to(x + s, y + s);
                pen.arc(x + s, y, s, PI / 2.0, PI, false);
                pen.arc(x, y + s, s, -PI / 2.0, 0.0, false);
                pen.close();
                fill(&mut c, pen, f);
            }
            7 => {
                spin(&mut c);
                pen.move_to(ccx - s * 0.44, y + s);
                pen.arc(ccx, y + s, s * 0.44, PI, TAU, false);
                pen.line_to(ccx + s * 0.22, y + s);
                pen.arc(ccx, y + s, s * 0.22, 0.0, PI, true);
                pen.close();
                fill(&mut c, pen, f);
            }
            8 => {
                pen.arc(ccx, ccy, s * 0.4, o, o + PI, false);
                pen.close();
                fill(&mut c, pen, f);
                let mut pen = Pen::new();
                pen.arc(ccx, ccy, s * 0.4, o + PI, o + TAU, false);
                pen.close();
                fill(&mut c, pen, f2);
            }
            9 => {
                spin(&mut c);
                pen.move_to(x, y);
                pen.arc(x, y, s * 0.5, 0.0, PI / 2.0, false);
                pen.close();
                fill(&mut c, pen, f);
                let mut pen = Pen::new();
                pen.move_to(x + s, y + s);
                pen.arc(x + s, y + s, s * 0.5, PI, PI * 1.5, false);
                pen.close();
                fill(&mut c, pen, f2);
            }
            10 => {
                for m in (1..=3).rev() {
                    let mut pen = Pen::new();
                    pen.arc(ccx, ccy, s * 0.14 * m as f32, 0.0, TAU, false);
                    fill(&mut c, pen, if m % 2 == 1 { f } else { b });
                }
            }
            11 => {
                for (px, py, a0) in [
                    (x, y, 0.0),
                    (x + s, y, PI / 2.0),
                    (x + s, y + s, PI),
                    (x, y + s, PI * 1.5),
                ] {
                    pen.move_to(px, py);
                    pen.arc(px, py, s * 0.5, a0, a0 + PI / 2.0, false);
                    pen.close();
                }
                fill(&mut c, pen, f);
            }
            12 => {
                for m in 0..3 {
                    for q in 0..3 {
                        let px = x + s * (0.22 + 0.28 * m as f32);
                        let py = y + s * (0.22 + 0.28 * q as f32);
                        pen.move_to(px + s * 0.08, py);
                        pen.arc(px, py, s * 0.08, 0.0, TAU, false);
                    }
                }
                fill(&mut c, pen, f);
            }
            13 => {
                pen.move_to(ccx, y + s * 0.06);
                pen.line_to(x + s * 0.94, ccy);
                pen.line_to(ccx, y + s * 0.94);
                pen.line_to(x + s * 0.06, ccy);
                pen.close();
                fill(&mut c, pen, f);
                let mut pen = Pen::new();
                pen.arc(ccx, ccy, s * 0.16, 0.0, TAU, false);
                fill(&mut c, pen, b);
            }
            _ => {
                spin(&mut c);
                pen.rect(x, y, s, s * 0.5);
                fill(&mut c, pen, f);
                let mut pen = Pen::new();
                pen.arc(ccx, y + s * 0.5, s * 0.25, 0.0, PI, false);
                pen.close();
                fill(&mut c, pen, f2);
            }
        }
        c.restore();
    }
}
