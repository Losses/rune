//! Procedural garden, ruin, cartoon-town buildings, and research submarine
//! generators for Aquarium.
//!
//! Ported 1:1 from `e2b_build.js`. All generators are pure, deterministic,
//! and stateless functions taking an explicit [`Rng`] and parameters.

#![allow(dead_code)]

use std::f64::consts::PI;

use super::core::{
    GradId, HangSpec, LightColor, LightSpec, Rng, ShadeOpts, Spr, bayer, clamp, dark_mul, flip_spr,
    hash2, hsl, mask_disc, mask_line, mixc, pk, ramp, shade_mask, vn1, vn2,
};

// ---------------------------------------------------------------------------
// Building canvas & shared drawing helpers (`e2b_build.js`)
// ---------------------------------------------------------------------------

fn cv(w: usize, h: usize) -> Spr {
    let mut s = Spr::new(w, h);
    s.npx = Some(vec![0u32; w * h]);
    s.lit = Some(vec![0u8; w * h]);
    s
}

#[inline]
fn cv_in(s: &Spr, x: i32, y: i32) -> bool {
    x >= 0 && y >= 0 && (x as usize) < s.w && (y as usize) < s.h
}

#[inline]
fn cset(s: &mut Spr, x: i32, y: i32, c: u32) {
    if !cv_in(s, x, y) {
        return;
    }
    let i = (y as usize) * s.w + (x as usize);
    s.px[i] = c;
    if let Some(npx) = s.npx.as_deref_mut() {
        npx[i] = 0;
    }
    if let Some(lit) = s.lit.as_deref_mut() {
        lit[i] = 0;
    }
}

#[inline]
fn cglow(s: &mut Spr, x: i32, y: i32, day: u32, night: u32, l: f64) {
    if !cv_in(s, x, y) {
        return;
    }
    let i = (y as usize) * s.w + (x as usize);
    s.px[i] = day;
    if let Some(npx) = s.npx.as_deref_mut() {
        npx[i] = night;
    }
    if let Some(lit) = s.lit.as_deref_mut() {
        lit[i] = l.round().clamp(0.0, 255.0) as u8;
    }
}

#[inline]
fn cget(s: &Spr, x: i32, y: i32) -> u32 {
    if cv_in(s, x, y) {
        s.px[(y as usize) * s.w + (x as usize)]
    } else {
        0
    }
}

fn crect_const(s: &mut Spr, x0: i32, y0: i32, x1: i32, y1: i32, c: u32) {
    for y in y0..=y1 {
        for x in x0..=x1 {
            cset(s, x, y, c);
        }
    }
}

fn crect_fn<F: Fn(i32, i32) -> u32>(s: &mut Spr, x0: i32, y0: i32, x1: i32, y1: i32, f: F) {
    for y in y0..=y1 {
        for x in x0..=x1 {
            cset(s, x, y, f(x, y));
        }
    }
}

#[inline]
fn b_shade(c: u32, k: f64) -> u32 {
    if k >= 1.0 {
        mixc(c, 0xFFFF_FFFF, (k - 1.0).min(1.0))
    } else {
        dark_mul(c, k)
    }
}

/// Window glow color ramps (`WIN_RAMPS` in `e2b_build.js`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WinRamp {
    Paper,
    Amber,
    Candle,
    Red,
    Cold,
}

impl WinRamp {
    const fn stops(self) -> [[i32; 3]; 3] {
        match self {
            Self::Paper => [[255, 244, 214], [255, 214, 140], [238, 150, 70]],
            Self::Amber => [[255, 236, 190], [255, 190, 90], [214, 110, 40]],
            Self::Candle => [[255, 250, 232], [255, 226, 160], [246, 172, 96]],
            Self::Red => [[255, 228, 170], [255, 140, 80], [200, 50, 50]],
            Self::Cold => [[236, 250, 255], [150, 220, 255], [70, 130, 210]],
        }
    }
}

#[inline]
fn win_col(rp: WinRamp, d: f64) -> u32 {
    let stops = rp.stops();
    let (a, b, t) = if d < 0.5 {
        (stops[0], stops[1], d * 2.0)
    } else {
        (stops[1], stops[2], (d - 0.5) * 2.0)
    };
    pk(
        (f64::from(a[0]) + f64::from(b[0] - a[0]) * t) as i32,
        (f64::from(a[1]) + f64::from(b[1] - a[1]) * t) as i32,
        (f64::from(a[2]) + f64::from(b[2] - a[2]) * t) as i32,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowKind {
    Lattice,
    Grid,
    Cross,
}

#[allow(clippy::too_many_arguments)]
fn c_window(
    s: &mut Spr,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    frame: u32,
    dark: u32,
    rp: WinRamp,
    kind: WindowKind,
    rng: Option<&mut Rng>,
) {
    let cx = f64::from(x0 + x1) * 0.5;
    let cy = f64::from(y0 + y1) * 0.5;
    let hx = (f64::from(x1 - x0) * 0.5).max(1.0);
    let hy = (f64::from(y1 - y0) * 0.5).max(1.0);
    let lit = match rng {
        Some(r) => r.chance(0.82),
        None => true,
    };
    for y in y0..=y1 {
        for x in x0..=x1 {
            let edge = x == x0 || x == x1 || y == y0 || y == y1;
            if edge {
                cset(s, x, y, frame);
                continue;
            }
            let bar = match kind {
                WindowKind::Lattice => (x - x0) % 2 == 0 || (y - y0) % 3 == 0,
                WindowKind::Grid => (x - x0) % 3 == 0 || (y - y0) % 3 == 0,
                WindowKind::Cross => {
                    (f64::from(x) - cx).abs() < 0.6 || (f64::from(y) - cy).abs() < 0.6
                }
            };
            if bar {
                cset(s, x, y, b_shade(frame, 0.85));
                continue;
            }
            let d = (((f64::from(x) - cx) / hx).hypot((f64::from(y) - cy) / hy) * 0.85).min(1.0);
            if lit {
                cglow(s, x, y, dark, win_col(rp, d), (250.0 - d * 90.0).round());
            } else {
                cset(s, x, y, dark);
            }
        }
    }
}

fn c_lantern(s: &mut Spr, x: i32, y: i32, body: u32, rp: WinRamp) {
    cset(s, x, y, 0xFF20_2A30);
    cset(s, x, y + 1, 0xFF20_2A30);
    for j in 0..4i32 {
        for i in -1..=1i32 {
            let top = j == 0 || j == 3;
            let d = (f64::from(i.abs()) * 0.6 + (f64::from(j) - 1.5).abs() * 0.3).min(1.0);
            if top {
                cset(s, x + i, y + 2 + j, b_shade(body, 0.55));
            } else {
                let day = if i == 1 { b_shade(body, 0.75) } else { body };
                cglow(s, x + i, y + 2 + j, day, win_col(rp, d), 255.0 - d * 80.0);
            }
        }
    }
    cset(s, x, y + 6, b_shade(body, 0.5));
}

fn weather(s: &mut Spr, rng: &mut Rng, amt: f64, moss: Option<u32>) {
    let w = s.w;
    let h = s.h;
    let sd = rng.ri(1, 1_000_000) as u32;
    let m2 = moss.unwrap_or_else(|| pk(70, 118, 66));
    let m1 = b_shade(m2, 0.7);
    let lit = s.lit.as_deref();
    for y in 1..h {
        for x in 0..w {
            let i = y * w + x;
            if s.px[i] == 0 || lit.is_some_and(|l| l[i] != 0) {
                continue;
            }
            let up = s.px[i - w];
            if up == 0 && vn2(x as f64 * 0.45, y as f64 * 0.3, sd) < amt * 1.1 {
                s.px[i] = if hash2(x as i32, y as i32, sd) < 0.5 {
                    m2
                } else {
                    m1
                };
                if y + 1 < h && s.px[i + w] != 0 && hash2(x as i32, 1, sd) < amt {
                    s.px[i + w] = m1;
                }
            } else if hash2(x as i32, y as i32, sd.wrapping_add(3)) < amt * 0.025 {
                s.px[i] = mixc(s.px[i], 0xFFD8_E0E6, 0.6);
            }
        }
    }
}

#[inline]
fn h3(a: [f64; 3]) -> u32 {
    hsl(a[0], a[1], a[2])
}

// ---------------------------------------------------------------------------
// Pagoda (all 6 styles)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct PagodaStyle {
    roof: [f64; 3],
    wood: [f64; 3],
    wall: [f64; 3],
    trim: [f64; 3],
    win: WinRamp,
}

/// Number of pagoda / shrine color styles (`PAGODA_STYLES`).
pub const PAGODA_STYLE_COUNT: usize = 6;

const PAGODA_STYLES: [PagodaStyle; PAGODA_STYLE_COUNT] = [
    PagodaStyle {
        roof: [200.0, 0.12, 0.34],
        wood: [8.0, 0.7, 0.46],
        wall: [40.0, 0.3, 0.86],
        trim: [45.0, 0.15, 0.85],
        win: WinRamp::Paper,
    },
    PagodaStyle {
        roof: [168.0, 0.36, 0.46],
        wood: [20.0, 0.42, 0.32],
        wall: [38.0, 0.24, 0.8],
        trim: [168.0, 0.3, 0.7],
        win: WinRamp::Paper,
    },
    PagodaStyle {
        roof: [222.0, 0.16, 0.22],
        wood: [354.0, 0.55, 0.34],
        wall: [44.0, 0.34, 0.76],
        trim: [44.0, 0.75, 0.6],
        win: WinRamp::Candle,
    },
    PagodaStyle {
        roof: [140.0, 0.32, 0.34],
        wood: [350.0, 0.5, 0.44],
        wall: [48.0, 0.38, 0.82],
        trim: [48.0, 0.5, 0.78],
        win: WinRamp::Amber,
    },
    PagodaStyle {
        roof: [30.0, 0.12, 0.42],
        wood: [25.0, 0.26, 0.38],
        wall: [35.0, 0.12, 0.66],
        trim: [35.0, 0.1, 0.72],
        win: WinRamp::Amber,
    },
    PagodaStyle {
        roof: [210.0, 0.3, 0.4],
        wood: [200.0, 0.15, 0.3],
        wall: [210.0, 0.08, 0.82],
        trim: [210.0, 0.25, 0.75],
        win: WinRamp::Cold,
    },
];

/// Multi-tiered garden pagoda (`P.pagoda`, picks from all 6 styles).
pub fn pagoda(rng: &mut Rng, h: usize) -> Spr {
    let st = *rng.pick(&PAGODA_STYLES);
    pagoda_inner(rng, h, st)
}

/// Multi-tiered pagoda with an explicit style index (`0..6`).
pub fn pagoda_styled(rng: &mut Rng, h: usize, style_idx: usize) -> Spr {
    pagoda_inner(rng, h, PAGODA_STYLES[style_idx % PAGODA_STYLE_COUNT])
}

fn pagoda_inner(rng: &mut Rng, h: usize, st: PagodaStyle) -> Spr {
    let roof_c = h3(st.roof);
    let wood_c = h3(st.wood);
    let wall_c = h3(st.wall);
    let trim_c = h3(st.trim);
    let rp = st.win;
    let tiers = *rng.pick(&[2i32, 3, 3, 3, 4, 5]);
    let hf = h as f64;
    let w = (hf * rng.r(0.82, 1.0)).round().max(12.0) as usize;
    let wf = w as f64;
    let mut s = cv(w, h);
    let cx = (w / 2) as i32;
    let flare = rng.r(1.2, 1.9);
    let upturn = rng.ri(1, 3);
    let balcony = rng.chance(0.6);
    let lanterns = rng.chance(0.6);
    let broken = rng.chance(0.15);
    let pb = rng.ri(3, 5);
    let spire = (hf * if tiers > 3 { 0.16 } else { 0.12 }).round() as i32;
    let avail = hf - f64::from(pb) - f64::from(spire);
    let tf = f64::from(tiers);
    let th0 = avail / (tf - (tf - 1.0) * 0.06 * tf * 0.5);

    // Stone platform with steps.
    let pw = (wf * 0.4).round() as i32;
    let hi = h as i32;
    for y in (hi - pb)..hi {
        for x in (cx - pw)..=(cx + pw) {
            let mortar =
                ((y - (hi - pb)) % 2 == 1 && (x + y * 3).rem_euclid(5) == 0) || y == hi - pb;
            let col = if mortar {
                hsl(30.0, 0.06, 0.46)
            } else {
                let sh = if x < cx - pw + 2 {
                    1.1
                } else if x > cx + pw - 2 {
                    0.8
                } else {
                    1.0
                };
                b_shade(hsl(30.0, 0.07, 0.6), sh)
            };
            cset(&mut s, x, y, col);
        }
    }
    for k in 0..(pb - 1) {
        let col = if k % 2 != 0 {
            hsl(30.0, 0.06, 0.5)
        } else {
            hsl(30.0, 0.06, 0.64)
        };
        crect_const(
            &mut s,
            cx - 3 - k,
            hi - pb + 1 + k,
            cx + 3 + k,
            hi - pb + 1 + k,
            col,
        );
    }

    let mut yb = hi - pb;
    for k in 0..tiers {
        let kf = f64::from(k);
        let th = (th0 * (1.0 - kf * 0.06)).round().max(4.0) as i32;
        let wh = (f64::from(th) * 0.5).round() as i32;
        let rh = (th - wh).max(1);
        let bw = ((wf * (0.3 - kf * (0.2 / tf))).round() as i32).max(4);
        let ew = (cx - 1).min((f64::from(bw) + f64::from(rh) * flare).round() as i32);
        let wt = yb - wh;

        for y in wt..yb {
            for x in (cx - bw)..=(cx + bw) {
                let side = f64::from(x - (cx - bw)) / f64::from(2 * bw);
                let c = if y >= yb - 2 {
                    b_shade(wood_c, 0.75)
                } else {
                    b_shade(wall_c, 1.06 - side * 0.16)
                };
                cset(&mut s, x, y, c);
            }
        }
        let posts: Vec<i32> = if bw > 9 {
            let third = (f64::from(bw) / 3.0).round() as i32;
            vec![-bw, -third, third, bw]
        } else {
            vec![-bw, bw]
        };
        for &p in &posts {
            for y in wt..yb {
                cset(
                    &mut s,
                    cx + p,
                    y,
                    b_shade(wood_c, if p < 0 { 1.0 } else { 0.8 }),
                );
                if p.abs() == bw {
                    cset(
                        &mut s,
                        cx + p + if p < 0 { 1 } else { -1 },
                        y,
                        b_shade(wood_c, 0.9),
                    );
                }
            }
        }
        crect_const(&mut s, cx - bw, wt, cx + bw, wt, b_shade(wood_c, 0.9));

        let cells = posts.len() - 1;
        for q in 0..cells {
            let a = cx + posts[q] + 2;
            let b = cx + posts[q + 1] - 2;
            if b - a < 2 {
                continue;
            }
            let mid = (f64::from(a + b) * 0.5).round() as i32;
            let hw = ((b - a) / 2).clamp(1, 3);
            if k == 0 && (cells == 1 || q == 1) {
                c_window(
                    &mut s,
                    mid - hw - 1,
                    wt + 2,
                    mid + hw + 1,
                    yb - 1,
                    b_shade(wood_c, 0.7),
                    hsl(20.0, 0.3, 0.12),
                    rp,
                    WindowKind::Grid,
                    None,
                );
                continue;
            }
            let wy1 = (yb - 3).min(wt + 2 + (wh - 6).max(3));
            c_window(
                &mut s,
                mid - hw,
                wt + 2,
                mid + hw,
                wy1,
                b_shade(wood_c, 0.8),
                hsl(20.0, 0.3, 0.14),
                rp,
                if st.win == WinRamp::Cold {
                    WindowKind::Cross
                } else {
                    WindowKind::Lattice
                },
                Some(rng),
            );
        }

        if balcony && k > 0 && wh > 5 {
            for x in (cx - bw - 2)..=(cx + bw + 2) {
                cset(&mut s, x, yb - 3, trim_c);
                if (x - cx) % 3 == 0 {
                    cset(&mut s, x, yb - 2, b_shade(trim_c, 0.8));
                }
            }
        }

        for x in (cx - bw - 1)..=(cx + bw + 1) {
            cset(
                &mut s,
                x,
                wt - 1,
                if (x & 1) != 0 {
                    b_shade(wood_c, 0.6)
                } else {
                    b_shade(wood_c, 1.05)
                },
            );
        }

        let ry0 = wt - 1 - rh;
        let top_w = ((f64::from(bw) * 0.55).round() as i32).max(2);
        for y in ry0..(wt - 1) {
            let u = f64::from(wt - 1 - y) / f64::from(rh);
            let hw_r =
                (f64::from(top_w) + f64::from(ew - top_w) * (1.0 - u).powf(flare)).round() as i32;
            for x in (cx - hw_r)..=(cx + hw_r) {
                let dx = x - cx;
                let rib = ((dx + 100) & 1) == 0;
                let mut c = b_shade(
                    roof_c,
                    (if rib { 1.12 } else { 0.9 })
                        * (0.9 + u * 0.25)
                        * if dx < 0 { 1.03 } else { 0.94 },
                );
                if y == wt - 2 {
                    c = if (dx & 1) != 0 {
                        b_shade(trim_c, 1.0)
                    } else {
                        b_shade(roof_c, 0.6)
                    };
                }
                if (f64::from(dx.abs()) - f64::from(hw_r)).abs() < 0.6 && y != wt - 2 {
                    c = b_shade(roof_c, 1.28);
                }
                cset(&mut s, x, y, c);
            }
        }
        for q in 1..=upturn {
            cset(&mut s, cx - ew - q, wt - 2 - q, b_shade(roof_c, 1.2));
            cset(&mut s, cx + ew + q, wt - 2 - q, b_shade(roof_c, 1.0));
        }
        crect_const(
            &mut s,
            cx - top_w,
            ry0,
            cx + top_w,
            ry0,
            b_shade(roof_c, 1.35),
        );

        for x in (cx - bw)..=(cx + bw) {
            for y in wt..(wt + 2) {
                if cv_in(&s, x, y) {
                    let i = (y as usize) * w + (x as usize);
                    let is_lit = s.lit.as_deref().is_some_and(|l| l[i] != 0);
                    if !is_lit && s.px[i] != 0 {
                        s.px[i] = dark_mul(s.px[i], if y == wt { 0.6 } else { 0.8 });
                    }
                }
            }
        }

        if lanterns && k < tiers - 1 && ew > bw + 3 {
            c_lantern(
                &mut s,
                cx - ew + 1,
                wt - 1,
                hsl(4.0, 0.7, 0.45),
                WinRamp::Red,
            );
            c_lantern(
                &mut s,
                cx + ew - 1,
                wt - 1,
                hsl(4.0, 0.7, 0.45),
                WinRamp::Red,
            );
        }
        yb = ry0 + ((f64::from(rh) * 0.25).round() as i32).max(1);
        if broken && k == tiers - 1 {
            let cut = rng.ri(-2, 2);
            let sd = rng.ri(1, 999) as u32;
            for y in (ry0 - 2)..wt {
                let edge = cx
                    + cut
                    + (f64::from(y - ry0) * 0.5 + vn1(f64::from(y) * 0.7, sd) * 3.0).round() as i32;
                for x in edge..(w as i32) {
                    cset(&mut s, x, y, 0);
                }
            }
        }
    }

    if !broken {
        let top = yb - 1;
        for j in 0..spire {
            let y = top - j;
            cset(&mut s, cx, y, hsl(40.0, 0.5, 0.5));
            if j > 1 && j < spire - 3 && j % 2 == 0 {
                cset(&mut s, cx - 1, y, hsl(40.0, 0.45, 0.42));
                cset(&mut s, cx + 1, y, hsl(40.0, 0.45, 0.35));
            }
        }
        cset(&mut s, cx, top - spire, hsl(44.0, 0.75, 0.66));
        cset(&mut s, cx, top - spire - 1, hsl(44.0, 0.7, 0.75));
    }

    let w_amt = rng.r(0.12, 0.32);
    weather(&mut s, rng, w_amt, None);
    let mut light = LightSpec::new(
        f64::from(cx),
        hf * 0.5,
        12.0,
        LightColor::Grad(GradId::Lamp),
        0.8,
    );
    light.night = true;
    light.flick = true;
    s.lights.push(light);
    s
}

// ---------------------------------------------------------------------------
// Stone lantern (all 4 kinds)
// ---------------------------------------------------------------------------

/// The 4 stone lantern (`tōrō`) forms in `P.lantern`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LanternKind {
    Tall,
    Snow,
    Squat,
    Post,
}

impl LanternKind {
    pub const ALL: [Self; 4] = [Self::Tall, Self::Snow, Self::Squat, Self::Post];
}

/// Stone garden lantern (`P.lantern`, picks from all 4 kinds).
pub fn lantern(rng: &mut Rng, h: usize) -> Spr {
    let kind = *rng.pick(&[
        LanternKind::Tall,
        LanternKind::Tall,
        LanternKind::Snow,
        LanternKind::Squat,
        LanternKind::Post,
    ]);
    lantern_kind(rng, h, kind)
}

/// Stone garden lantern of an explicit [`LanternKind`].
pub fn lantern_kind(rng: &mut Rng, h: usize, kind: LanternKind) -> Spr {
    let stone_hue = *rng.pick(&[150.0, 40.0, 210.0, 30.0]);
    let stone = hsl(stone_hue, rng.r(0.04, 0.12), rng.r(0.56, 0.68));
    let hf = h as f64;
    let w = (hf
        * if kind == LanternKind::Snow {
            1.05
        } else {
            0.72
        })
    .round()
    .max(8.0) as usize;
    let wf = w as f64;
    let mut s = cv(w, h);
    let cx = (w / 2) as i32;
    let rp = *rng.pick(&[WinRamp::Paper, WinRamp::Candle, WinRamp::Amber]);

    let sh = |c: u32, x0: i32, x1: i32, x: i32| -> u32 {
        b_shade(
            c,
            1.12 - f64::from(x - x0) / f64::from((x1 - x0).max(1)) * 0.3,
        )
    };
    let slab = |s: &mut Spr, y0: i32, y1: i32, hw: i32, c: u32| {
        for y in y0..=y1 {
            for x in (cx - hw)..=(cx + hw) {
                let col = if y == y0 {
                    b_shade(c, 1.12)
                } else {
                    sh(c, cx - hw, cx + hw, x)
                };
                cset(s, x, y, col);
            }
        }
    };

    let mut y = h as i32 - 1;
    if kind == LanternKind::Snow {
        let leg_h = (hf * 0.38).round().max(1.0) as i32;
        for l in [-1i32, 0, 1] {
            for j in 0..leg_h {
                let x = cx
                    + l * (wf * 0.3 * (1.0 - f64::from(j) / f64::from(leg_h) * 0.5)).round() as i32;
                cset(&mut s, x, y - j, sh(stone, 0, 2, l + 1));
                if l != 0 {
                    cset(&mut s, x - l, y - j, b_shade(stone, 0.85));
                }
            }
        }
        y -= leg_h;
        slab(&mut s, y - 1, y, (wf * 0.32).round() as i32, stone);
        y -= 2;
    } else {
        let bh = if kind == LanternKind::Squat { 2 } else { 3 };
        slab(&mut s, y - bh + 1, y, (wf * 0.34).round() as i32, stone);
        y -= bh;
        let shaft_mul = match kind {
            LanternKind::Tall => 0.34,
            LanternKind::Post => 0.42,
            _ => 0.14,
        };
        let shaft_h = (hf * shaft_mul).round() as i32;
        let shw = ((wf
            * if kind == LanternKind::Post {
                0.14
            } else {
                0.11
            })
        .round() as i32)
            .max(1);
        for j in 0..shaft_h {
            for x in (cx - shw)..=(cx + shw) {
                let col = if j % 5 == 2 && x == cx - shw {
                    b_shade(stone, 0.8)
                } else {
                    sh(stone, cx - shw, cx + shw, x)
                };
                cset(&mut s, x, y - j, col);
            }
        }
        y -= shaft_h;
        slab(&mut s, y - 1, y, (wf * 0.3).round() as i32, stone);
        y -= 2;
    }

    let fb_h = ((hf * 0.16).round() as i32).max(4);
    let fbw = (wf * if kind == LanternKind::Snow { 0.2 } else { 0.24 }).round() as i32;
    for j in 0..fb_h {
        for x in (cx - fbw)..=(cx + fbw) {
            cset(&mut s, x, y - j, sh(stone, cx - fbw, cx + fbw, x));
        }
    }
    let op = (fbw - 2).max(1);
    let shape = *rng.pick(&[0u8, 1, 2]); // 0=square, 1=round, 2=moon
    for j in 1..(fb_h - 1) {
        for x in (cx - op)..=(cx + op) {
            let u = f64::from(x - cx) / (f64::from(op) + 0.5);
            let v = (f64::from(j) - f64::from(fb_h) * 0.5 + 0.5) / (f64::from(fb_h) * 0.5 - 0.5);
            let open = match shape {
                0 => true,
                1 => u * u + v * v <= 1.05,
                _ => u * u + v * v <= 1.05 && (u - 0.45) * (u - 0.45) + v * v >= 0.5,
            };
            if open {
                let d = (u.hypot(v) * 0.8).min(1.0);
                cglow(
                    &mut s,
                    x,
                    y - j,
                    hsl(25.0, 0.25, 0.12),
                    win_col(rp, d),
                    250.0 - d * 70.0,
                );
            }
        }
    }
    y -= fb_h;

    let rw = (wf * if kind == LanternKind::Snow { 0.5 } else { 0.44 }).round() as i32;
    let rh = ((hf
        * if kind == LanternKind::Snow {
            0.16
        } else {
            0.13
        })
    .round() as i32)
        .max(3);
    for j in 0..rh {
        let hw = (f64::from(rw) - f64::from(rw - 2) * (f64::from(j) / f64::from(rh)).powf(0.8))
            .round() as i32;
        for x in (cx - hw)..=(cx + hw) {
            let col = if j == 0 {
                b_shade(stone, 0.7)
            } else {
                sh(stone, cx - hw, cx + hw, x)
            };
            cset(&mut s, x, y - j, col);
        }
    }
    cset(&mut s, cx - rw - 1, y - 1, b_shade(stone, 1.1));
    cset(&mut s, cx + rw + 1, y - 1, b_shade(stone, 0.9));
    y -= rh;

    cset(&mut s, cx, y, b_shade(stone, 1.05));
    cset(&mut s, cx - 1, y - 1, b_shade(stone, 1.15));
    cset(&mut s, cx, y - 1, b_shade(stone, 1.0));
    cset(&mut s, cx + 1, y - 1, b_shade(stone, 0.85));
    cset(&mut s, cx, y - 2, b_shade(stone, 1.1));

    let w_amt = rng.r(0.18, 0.4);
    weather(&mut s, rng, w_amt, None);
    let mut light = LightSpec::new(
        f64::from(cx),
        hf * 0.5,
        12.0,
        LightColor::Grad(GradId::Lamp),
        0.7,
    );
    light.night = true;
    light.flick = true;
    s.lights.push(light);
    s
}

// ---------------------------------------------------------------------------
// Torii gate
// ---------------------------------------------------------------------------

/// Traditional torii gate (`P.torii`).
pub fn torii(rng: &mut Rng, h: usize) -> Spr {
    let red = rng.chance(0.75);
    let wood = if red {
        let hue = *rng.pick(&[6.0, 10.0, 14.0]);
        hsl(hue, 0.72, 0.46)
    } else {
        hsl(30.0, 0.08, 0.58)
    };
    let dark = if red {
        hsl(220.0, 0.15, 0.16)
    } else {
        hsl(30.0, 0.08, 0.38)
    };
    let hf = h as f64;
    let w = (hf * rng.r(1.0, 1.3)).round().max(10.0) as usize;
    let wf = w as f64;
    let mut s = cv(w, h);
    let cx = (w / 2) as i32;
    let pw = (wf * 0.3).round() as i32;
    let lean = rng.chance(0.2);
    let hi = h as i32;

    let p_top = (hf * 0.14).round() as i32;
    for p in [-pw, pw] {
        for y in p_top..hi {
            let x = cx
                + p
                + if lean && f64::from(y) < hf * 0.5 {
                    i32::from(p > 0)
                } else {
                    0
                };
            cset(&mut s, x - 1, y, b_shade(wood, 1.08));
            cset(&mut s, x, y, wood);
            cset(&mut s, x + 1, y, b_shade(wood, 0.8));
            if y > hi - 4 {
                cset(&mut s, x - 1, y, dark);
                cset(&mut s, x, y, dark);
                cset(&mut s, x + 1, y, b_shade(dark, 0.8));
            }
        }
    }

    let ny = (hf * 0.32).round() as i32;
    crect_fn(&mut s, cx - pw - 3, ny, cx + pw + 3, ny + 1, |_, y| {
        b_shade(wood, if y == ny { 1.08 } else { 0.85 })
    });

    let ky = (hf * 0.12).round() as i32;
    let kw = pw + (wf * 0.14).round() as i32;
    for x in (cx - kw)..=(cx + kw) {
        let e = f64::from((x - cx).abs()) / f64::from(kw.max(1));
        let lift = (e.powi(4) * 3.0).round() as i32;
        cset(&mut s, x, ky - lift, dark);
        cset(&mut s, x, ky + 1 - lift, b_shade(wood, 1.05));
        cset(&mut s, x, ky + 2 - lift, b_shade(wood, 0.82));
        if red {
            cset(&mut s, x, ky + 3 - lift, b_shade(wood, 0.7));
        }
    }

    crect_fn(&mut s, cx - 1, ky + 3, cx + 1, ny - 1, |_, y| {
        if y == ky + 3 || y == ny - 1 {
            dark
        } else {
            hsl(44.0, 0.5, 0.6)
        }
    });

    let w_amt = rng.r(0.1, 0.25);
    weather(&mut s, rng, w_amt, None);
    s
}

// ---------------------------------------------------------------------------
// Small shrine hall
// ---------------------------------------------------------------------------

/// Small garden shrine hall (`P.shrine`).
pub fn shrine(rng: &mut Rng, h: usize) -> Spr {
    let st = *rng.pick(&PAGODA_STYLES);
    let roof_c = h3(st.roof);
    let wood_c = h3(st.wood);
    let wall_c = h3(st.wall);
    let trim_c = h3(st.trim);
    let rp = st.win;
    let hf = h as f64;
    let w = (hf * rng.r(1.2, 1.5)).round().max(12.0) as usize;
    let wf = w as f64;
    let mut s = cv(w, h);
    let cx = (w / 2) as i32;
    let hi = h as i32;
    let base = 3i32;
    let bw = (wf * 0.32).round() as i32;
    let wh = (hf * 0.38).round() as i32;
    let rh = (hi - base - wh - 1).max(2);

    crect_fn(
        &mut s,
        cx - bw - 3,
        hi - base,
        cx + bw + 3,
        hi - 1,
        |x, y| {
            if y == hi - base {
                hsl(30.0, 0.06, 0.66)
            } else if (x + y * 2).rem_euclid(6) == 0 {
                hsl(30.0, 0.06, 0.44)
            } else {
                hsl(30.0, 0.07, 0.56)
            }
        },
    );

    let wt = hi - base - wh;
    crect_fn(&mut s, cx - bw, wt, cx + bw, hi - base - 1, |x, _| {
        b_shade(
            wall_c,
            1.05 - f64::from(x - cx + bw) / f64::from((2 * bw).max(1)) * 0.15,
        )
    });
    let half_bw = (f64::from(bw) * 0.5).round() as i32;
    for p in [-bw, -half_bw, half_bw, bw] {
        crect_const(
            &mut s,
            cx + p,
            wt,
            cx + p,
            hi - base - 1,
            b_shade(wood_c, if p < 0 { 1.0 } else { 0.8 }),
        );
    }

    c_window(
        &mut s,
        cx - half_bw + 1,
        wt + 2,
        cx + half_bw - 1,
        hi - base - 1,
        b_shade(wood_c, 0.8),
        hsl(25.0, 0.3, 0.12),
        rp,
        WindowKind::Lattice,
        None,
    );
    let side_h = ((f64::from(wh) * 0.4).round() as i32).max(2);
    c_window(
        &mut s,
        cx - bw + 2,
        wt + 3,
        cx - half_bw - 2,
        wt + 3 + side_h,
        b_shade(wood_c, 0.8),
        hsl(25.0, 0.3, 0.12),
        rp,
        WindowKind::Grid,
        Some(rng),
    );
    c_window(
        &mut s,
        cx + half_bw + 2,
        wt + 3,
        cx + bw - 2,
        wt + 3 + side_h,
        b_shade(wood_c, 0.8),
        hsl(25.0, 0.3, 0.12),
        rp,
        WindowKind::Grid,
        Some(rng),
    );

    let ew = (cx - 1).min(bw + (f64::from(rh) * 1.6).round() as i32);
    for j in 0..rh {
        let u = f64::from(j) / f64::from(rh);
        let hw =
            (f64::from(ew) - (f64::from(ew) - f64::from(bw) * 0.4) * u.powf(0.7)).round() as i32;
        let y = wt - 1 - j;
        for x in (cx - hw)..=(cx + hw) {
            let dx = x - cx;
            let mut c = b_shade(
                roof_c,
                (if ((dx + 100) & 1) != 0 { 0.92 } else { 1.1 }) * (0.92 + u * 0.2),
            );
            if j == 0 {
                c = if (dx & 1) != 0 {
                    b_shade(roof_c, 0.6)
                } else {
                    trim_c
                };
            }
            cset(&mut s, x, y, c);
        }
    }

    let ry = wt - rh;
    let ridge_hw = (f64::from(bw) * 0.5).round() as i32;
    crect_const(
        &mut s,
        cx - ridge_hw,
        ry,
        cx + ridge_hw,
        ry,
        b_shade(roof_c, 1.35),
    );
    cset(&mut s, cx - ridge_hw - 1, ry - 1, b_shade(roof_c, 1.3));
    cset(&mut s, cx + ridge_hw + 1, ry - 1, b_shade(roof_c, 1.1));
    cset(&mut s, cx - ew - 1, wt - 2, b_shade(roof_c, 1.2));
    cset(&mut s, cx + ew + 1, wt - 2, b_shade(roof_c, 1.0));

    for x in (cx - bw)..=(cx + bw) {
        if cv_in(&s, x, wt) {
            let i = (wt as usize) * w + (x as usize);
            let is_lit = s.lit.as_deref().is_some_and(|l| l[i] != 0);
            if !is_lit {
                s.px[i] = dark_mul(s.px[i], 0.6);
            }
        }
    }

    if rng.chance(0.7) {
        c_lantern(
            &mut s,
            cx - bw - 2,
            wt - 1,
            hsl(4.0, 0.7, 0.45),
            WinRamp::Red,
        );
        c_lantern(
            &mut s,
            cx + bw + 2,
            wt - 1,
            hsl(4.0, 0.7, 0.45),
            WinRamp::Red,
        );
    }

    let w_amt = rng.r(0.12, 0.3);
    weather(&mut s, rng, w_amt, None);
    let mut light = LightSpec::new(
        f64::from(cx),
        hf * 0.6,
        12.0,
        LightColor::Grad(GradId::Lamp),
        0.8,
    );
    light.night = true;
    light.flick = true;
    s.lights.push(light);
    s
}

// ---------------------------------------------------------------------------
// Sunken castle keep (all 4 styles)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct CastleStyle {
    stone: [f64; 3],
    roof: [f64; 3],
    cloth: [f64; 3],
}

/// Number of sunken castle styles (`CASTLE_STYLES`).
pub const CASTLE_STYLE_COUNT: usize = 4;

const CASTLE_STYLES: [CastleStyle; CASTLE_STYLE_COUNT] = [
    CastleStyle {
        stone: [215.0, 0.08, 0.66],
        roof: [205.0, 0.3, 0.36],
        cloth: [352.0, 0.6, 0.42],
    },
    CastleStyle {
        stone: [34.0, 0.18, 0.64],
        roof: [8.0, 0.55, 0.4],
        cloth: [210.0, 0.5, 0.4],
    },
    CastleStyle {
        stone: [180.0, 0.07, 0.58],
        roof: [168.0, 0.38, 0.44],
        cloth: [44.0, 0.6, 0.5],
    },
    CastleStyle {
        stone: [280.0, 0.06, 0.62],
        roof: [260.0, 0.25, 0.34],
        cloth: [140.0, 0.4, 0.38],
    },
];

/// Sunken castle keep (`P.castle`, picks from all 4 styles).
pub fn castle(rng: &mut Rng, h: usize) -> Spr {
    let st = *rng.pick(&CASTLE_STYLES);
    castle_inner(rng, h, st)
}

/// Sunken castle keep with an explicit style index (`0..4`).
pub fn castle_styled(rng: &mut Rng, h: usize, style_idx: usize) -> Spr {
    castle_inner(rng, h, CASTLE_STYLES[style_idx % CASTLE_STYLE_COUNT])
}

fn castle_inner(rng: &mut Rng, h: usize, st: CastleStyle) -> Spr {
    let stone_c = h3(st.stone);
    let roof_c = h3(st.roof);
    let cloth_c = h3(st.cloth);
    let rp = *rng.pick(&[WinRamp::Amber, WinRamp::Candle, WinRamp::Cold]);
    let hf = h as f64;
    let w = (hf * rng.r(1.05, 1.35)).round().max(16.0) as usize;
    let wf = w as f64;
    let hi = h as i32;
    let mut s = cv(w, h);

    let blocks = |s: &mut Spr, x0: i32, y0: i32, x1: i32, y1: i32, k: f64| {
        for y in y0..=y1 {
            for x in x0..=x1 {
                let row = (y - y0).div_euclid(3);
                let joint =
                    (y - y0).rem_euclid(3) == 2 || (x - x0 + (row & 1) * 3).rem_euclid(6) == 0;
                let side = f64::from(x - x0) / f64::from((x1 - x0).max(1));
                let col = if joint {
                    b_shade(stone_c, 0.68 * k)
                } else {
                    b_shade(
                        stone_c,
                        (1.1 - side * 0.25) * k * (0.94 + hash2(x >> 1, row, 5) * 0.12),
                    )
                };
                cset(s, x, y, col);
            }
        }
    };
    let cren = |s: &mut Spr, x0: i32, x1: i32, y: i32| {
        for x in x0..=x1 {
            if (x - x0).rem_euclid(4) < 2 {
                cset(s, x, y - 1, b_shade(stone_c, 1.1));
                cset(s, x, y - 2, b_shade(stone_c, 1.15));
            }
        }
    };
    let slit = |s: &mut Spr, x: i32, y: i32, n: i32| {
        for j in 0..n {
            cset(s, x, y + j, hsl(220.0, 0.2, 0.1));
        }
    };
    let arched = |s: &mut Spr, rng: &mut Rng, x: i32, y: i32, hw: i32, hh: i32| {
        for j in 0..hh {
            for i in -hw..=hw {
                if j < hw && f64::from(i * i + (hw - j) * (hw - j)) > f64::from(hw * hw) + 0.5 {
                    continue;
                }
                let d = ((f64::from(i) / (f64::from(hw) + 0.5))
                    .hypot((f64::from(j) - f64::from(hh) * 0.5) / (f64::from(hh) * 0.5))
                    * 0.85)
                    .min(1.0);
                if rng.next() < 0.85 || j > 1 {
                    cglow(
                        s,
                        x + i,
                        y + j,
                        hsl(220.0, 0.2, 0.12),
                        win_col(rp, d),
                        245.0 - d * 80.0,
                    );
                }
            }
        }
        for i in (-hw - 1)..=(hw + 1) {
            cset(s, x + i, y + hh, b_shade(stone_c, 0.8));
        }
    };

    // Curtain wall.
    let wall_top = (hf * rng.r(0.5, 0.6)).round() as i32;
    let wx0 = (wf * 0.1).round() as i32;
    let wx1 = (wf * 0.9).round() as i32;
    blocks(&mut s, wx0, wall_top, wx1, hi - 1, 0.92);
    cren(&mut s, wx0, wx1, wall_top);

    // Gate with portcullis.
    let gx = (wf * rng.r(0.4, 0.6)).round() as i32;
    let gw = 3i32;
    let gh = (f64::from(hi - wall_top) * 0.55).round() as i32;
    for j in 0..gh {
        for i in -gw..=gw {
            if j < gw && f64::from(i * i + (gw - j) * (gw - j)) > f64::from(gw * gw) + 0.5 {
                continue;
            }
            let col = if (i + 10) % 2 == 0 || j % 3 == 0 {
                hsl(30.0, 0.2, 0.28)
            } else {
                hsl(220.0, 0.25, 0.08)
            };
            cset(&mut s, gx + i, hi - gh + j, col);
        }
    }

    // Towers.
    let n_t = rng.ri(2, 4) as usize;
    let mut xs = Vec::with_capacity(n_t);
    for k in 0..n_t {
        let base_x = if n_t == 1 {
            0.5
        } else {
            0.12 + 0.76 * (k as f64) / ((n_t - 1) as f64) + rng.r(-0.04, 0.04)
        };
        xs.push(base_x);
    }
    let tall = rng.ri(0, n_t as i32 - 1) as usize;
    struct TowerSpec {
        tx: f64,
        th: f64,
        tw: i32,
        cone: bool,
        broken: bool,
    }
    let towers: Vec<TowerSpec> = xs
        .into_iter()
        .enumerate()
        .map(|(k, tx)| TowerSpec {
            tx,
            th: if k == tall {
                rng.r(0.85, 0.95)
            } else {
                rng.r(0.55, 0.78)
            },
            tw: rng.ri(4, 6) + i32::from(k == tall),
            cone: rng.chance(0.7),
            broken: rng.chance(0.18),
        })
        .collect();

    for (idx, t) in towers.iter().enumerate() {
        let tx = (wf * t.tx).round() as i32;
        let top = (hf * (1.0 - t.th)).round() as i32;
        let x0 = (tx - t.tw).max(0);
        let x1 = (tx + t.tw).min(w as i32 - 1);
        blocks(&mut s, x0, top, x1, hi - 1, 1.0);
        for x in (x0 - 1)..=(x1 + 1) {
            cset(&mut s, x, top, b_shade(stone_c, 1.2));
        }
        arched(&mut s, rng, tx, top + 4, 1, 4);
        let mut y = top + 11;
        while y < hi - 4 {
            slit(&mut s, tx + if y % 2 != 0 { -2 } else { 2 }, y, 3);
            y += 7;
        }
        if t.broken {
            let span = f64::from((x1 - x0).max(1));
            for yy in (top - 1)..(top + 5) {
                for x in x0..=x1 {
                    if hash2(x, yy, 9)
                        < 0.35 + f64::from(yy - top) * -0.05 + f64::from(x - x0) / span * 0.6
                    {
                        cset(&mut s, x, yy, 0);
                    }
                }
            }
            continue;
        }
        if t.cone {
            let ch = (f64::from(t.tw) * rng.r(1.8, 2.6)).round().max(1.0) as i32;
            for j in 0..ch {
                let hw =
                    (f64::from(t.tw + 1) * (1.0 - f64::from(j) / f64::from(ch))).round() as i32;
                for x in (tx - hw)..=(tx + hw) {
                    let rib = if ((x - tx + 20) & 1) != 0 { 0.9 } else { 1.08 };
                    let side = if x < tx { 1.08 } else { 0.88 };
                    cset(&mut s, x, top - 1 - j, b_shade(roof_c, rib * side));
                }
            }
            for x in (tx - t.tw - 1)..=(tx + t.tw + 1) {
                cset(&mut s, x, top - 1, b_shade(roof_c, 0.65));
            }
            if idx == tall {
                let py = top - 1 - ch;
                for j in 0..4 {
                    cset(&mut s, tx, py - j, hsl(30.0, 0.2, 0.3));
                }
                for j in 0..3 {
                    for i in 1..=(4 - j) {
                        if hash2(i, j, 4) < 0.85 {
                            cset(
                                &mut s,
                                tx + i,
                                py - 3 + j,
                                b_shade(cloth_c, if i == 1 { 1.1 } else { 0.9 }),
                            );
                        }
                    }
                }
            }
        } else {
            cren(&mut s, x0, x1, top);
        }
    }

    // Wall torches on either side of the gate.
    for bx in [gx - 7, gx + 7] {
        if bx < wx0 + 2 || bx > wx1 - 2 {
            continue;
        }
        cset(&mut s, bx, hi - gh - 2, hsl(30.0, 0.2, 0.25));
        cglow(
            &mut s,
            bx,
            hi - gh - 3,
            hsl(30.0, 0.2, 0.2),
            win_col(WinRamp::Amber, 0.0),
            255.0,
        );
        cglow(
            &mut s,
            bx - 1,
            hi - gh - 3,
            hsl(30.0, 0.2, 0.2),
            win_col(WinRamp::Amber, 0.6),
            200.0,
        );
        cglow(
            &mut s,
            bx + 1,
            hi - gh - 3,
            hsl(30.0, 0.2, 0.2),
            win_col(WinRamp::Amber, 0.6),
            200.0,
        );
        cglow(
            &mut s,
            bx,
            hi - gh - 4,
            0,
            win_col(WinRamp::Amber, 0.9),
            160.0,
        );
    }

    for x in 0..w {
        let i = (h - 1) * w + x;
        let is_lit = s.lit.as_deref().is_some_and(|l| l[i] != 0);
        if s.px[i] != 0 && !is_lit {
            s.px[i] = dark_mul(s.px[i], 0.7);
        }
    }
    let w_amt = rng.r(0.15, 0.35);
    weather(&mut s, rng, w_amt, Some(pk(62, 110, 74)));
    let mut light = LightSpec::new(
        wf * 0.5,
        hf * 0.5,
        12.0,
        LightColor::Grad(GradId::Lamp),
        0.8,
    );
    light.night = true;
    light.flick = true;
    s.lights.push(light);
    s
}

// ---------------------------------------------------------------------------
// Research submarine (4 animation frames + left-flipped mirrors)
// ---------------------------------------------------------------------------

/// Four-frame right- and left-facing research submarine sprite set (`CREATURES_EXTRA.sub`).
#[derive(Clone, Debug)]
pub struct SubFrames {
    pub right: [Spr; 4],
    pub left: [Spr; 4],
    pub w: usize,
    pub h: usize,
    pub nose: (i32, i32),
    pub prop: (i32, i32),
}

/// Generate the 4 propeller animation frames of the research submarine (`CREATURES_EXTRA.sub`).
pub fn gen_sub_frames(rng: &mut Rng) -> SubFrames {
    let hull_h = *rng.pick(&[46.0, 22.0, 180.0, 200.0, 4.0]);
    let hull = hsl(
        hull_h,
        if (hull_h - 200.0).abs() < f64::EPSILON {
            0.12
        } else {
            0.72
        },
        if (hull_h - 200.0).abs() < f64::EPSILON {
            0.84
        } else {
            0.54
        },
    );
    let band = hsl((hull_h + 180.0) % 360.0, 0.35, 0.34);
    let brass = hsl(40.0, 0.55, 0.5);
    let glass = hsl(205.0, 0.45, 0.22);
    let len = rng.ri(30, 38);
    let rad = rng.ri(5, 7);
    let w = (len + 12) as usize;
    let h = (rad * 2 + 12) as usize;
    let cy = h as i32 - rad - 3;
    let x0 = 7i32;
    let x1 = x0 + len;
    let rf = f64::from(rad);

    let blade_sets: [&[i32]; 4] = [&[-3, -2, -1], &[3, 2, 1], &[-2, -1], &[2, 1]];
    let mut right_vec = Vec::with_capacity(4);
    let mut left_vec = Vec::with_capacity(4);

    for blades in &blade_sets {
        let mut s = cv(w, h);
        // Capsule hull.
        for y in (cy - rad)..=(cy + rad) {
            for x in (x0 - rad)..=(x1 + rad) {
                let ex = if x < x0 {
                    x0
                } else if x > x1 {
                    x1
                } else {
                    x
                };
                let dx = x - ex;
                let dy = y - cy;
                if f64::from(dx * dx + dy * dy) > rf * rf + 0.5 {
                    continue;
                }
                if x < x0 - rad + 3 && dx < 0 && dx * dx + dy * dy > (rad - 2) * (rad - 2) {
                    continue;
                }
                let v = -f64::from(dy) / rf;
                let mut c = b_shade(hull, 0.72 + 0.42 * (v * 0.5 + 0.5));
                if (dy - 1).abs() < 1 && x > x0 && x < x1 - 2 {
                    c = b_shade(band, 0.9 + v * 0.2);
                }
                if y == cy - rad + 1 && x > x0 + 2 && x < x1 - 4 {
                    c = b_shade(hull, 1.25);
                }
                if (x - x0).rem_euclid(7) == 0 && dy.abs() < rad - 1 && (dy - 1).abs() >= 1 {
                    c = b_shade(c, 0.82);
                }
                cset(&mut s, x, y, c);
            }
        }
        // Tail cone.
        for x in (x0 - rad - 3)..(x0 - rad + 3) {
            let hh = (f64::from(x - (x0 - rad - 3)) * 0.8).round() as i32;
            for y in (cy - hh)..=(cy + hh) {
                cset(
                    &mut s,
                    x,
                    y,
                    b_shade(hull, 0.8 + f64::from(cy - y) / (rf * 2.0) * 0.4),
                );
            }
        }
        // Fins.
        for j in 0..4 {
            cset(
                &mut s,
                x0 - rad + j - 1,
                cy - rad - 1 + j,
                b_shade(band, 1.0),
            );
            cset(
                &mut s,
                x0 - rad + j - 1,
                cy + rad + 1 - j,
                b_shade(band, 0.75),
            );
        }
        // Conning tower & periscope.
        let tx = x0 + (f64::from(len) * 0.55).round() as i32;
        let tw = 5i32;
        let ty = cy - rad - 4;
        for y in ty..(cy - rad + 1) {
            for x in (tx - tw)..=(tx + tw) {
                if y == ty && (x == tx - tw || x == tx + tw) {
                    continue;
                }
                let sh = if y == ty {
                    1.2
                } else {
                    1.0 - f64::from(x - tx + tw) / f64::from(2 * tw) * 0.25
                };
                cset(&mut s, x, y, b_shade(hull, sh));
            }
        }
        cglow(
            &mut s,
            tx + 2,
            ty + 2,
            glass,
            win_col(WinRamp::Candle, 0.3),
            220.0,
        );
        cglow(
            &mut s,
            tx + 3,
            ty + 2,
            glass,
            win_col(WinRamp::Candle, 0.6),
            190.0,
        );
        for j in 1..5 {
            cset(&mut s, tx - 2, ty - j, hsl(210.0, 0.08, 0.4));
        }
        cset(&mut s, tx - 1, ty - 4, hsl(210.0, 0.08, 0.5));
        cset(&mut s, tx, ty - 4, glass);

        // Portholes.
        for k in 0..3 {
            let px = x0 + 6 + k * (f64::from(len) * 0.2).round() as i32;
            let py = cy - 1;
            for (dx, dy) in [
                (-1, -1),
                (0, -1),
                (1, -1),
                (-1, 0),
                (1, 0),
                (-1, 1),
                (0, 1),
                (1, 1),
            ] {
                cset(
                    &mut s,
                    px + dx,
                    py + dy,
                    b_shade(brass, if dy < 0 { 1.15 } else { 0.85 }),
                );
            }
            cglow(
                &mut s,
                px,
                py,
                if k == 1 { b_shade(glass, 1.6) } else { glass },
                win_col(WinRamp::Candle, 0.2),
                240.0,
            );
        }

        // Nose dome.
        for y in (cy - rad + 2)..=(cy + rad - 2) {
            for x in (x1 + 1)..=(x1 + rad) {
                let dx = x - x1;
                let dy = y - cy;
                if dx * dx + dy * dy <= (rad - 1) * (rad - 1) {
                    let day = if dy < -1 && dx < 3 {
                        b_shade(glass, 2.0)
                    } else {
                        glass
                    };
                    let d = (f64::from(dx).hypot(f64::from(dy)) / rf).min(1.0);
                    cglow(&mut s, x, y, day, win_col(WinRamp::Cold, d), 230.0);
                }
            }
        }
        for y in (cy - rad + 1)..=(cy + rad - 1) {
            cset(&mut s, x1 + 1, y, b_shade(brass, 0.9));
        }

        // Propeller in a ring.
        let ppx = x0 - rad - 4;
        for y in (cy - 3)..=(cy + 3) {
            cset(&mut s, ppx - 1, y, b_shade(band, 0.7));
        }
        for &b in *blades {
            cset(
                &mut s,
                ppx - 2,
                cy + b,
                b_shade(brass, 1.1 - f64::from(b.abs()) * 0.08),
            );
        }
        cset(&mut s, ppx - 2, cy, b_shade(brass, 0.8));

        // Rust and growth spots.
        for _ in 0..6 {
            let rx = x0 + rng.ri(0, len);
            let ry = cy + rad - rng.ri(0, 2);
            if cget(&s, rx, ry) != 0 {
                cset(&mut s, rx, ry, hsl(24.0, 0.5, 0.32));
            }
        }

        s.ax = (w >> 1) as i32;
        s.ay = h as i32;
        left_vec.push(flip_spr(&s));
        right_vec.push(s);
    }

    let mut ri = right_vec.into_iter();
    let mut li = left_vec.into_iter();
    SubFrames {
        right: [
            ri.next().unwrap(),
            ri.next().unwrap(),
            ri.next().unwrap(),
            ri.next().unwrap(),
        ],
        left: [
            li.next().unwrap(),
            li.next().unwrap(),
            li.next().unwrap(),
            li.next().unwrap(),
        ],
        w,
        h,
        nose: (x1 + rad, cy),
        prop: (0, cy),
    }
}

// ---------------------------------------------------------------------------
// Cartoon-town shared material & shape helpers (`e2b_build.js`)
// ---------------------------------------------------------------------------

#[inline]
fn tq(k: f64, x: i32, y: i32) -> f64 {
    let v = k + (bayer(x.rem_euclid(4) as usize, y.rem_euclid(4) as usize) - 0.5) * 0.12;
    if v > 1.1 {
        1.16
    } else if v > 0.97 {
        1.02
    } else if v > 0.84 {
        0.88
    } else if v > 0.7 {
        0.74
    } else {
        0.6
    }
}

#[inline]
fn round_k(x: i32, cx: f64, hw: f64) -> f64 {
    let u = (f64::from(x) + 0.5 - cx) / hw.max(1.0);
    1.14 - 0.34 * (u + 0.35) * (u + 0.35)
}

#[inline]
fn toon_rust() -> u32 {
    hsl(18.0, 0.55, 0.34)
}

#[inline]
fn toon_rust2() -> u32 {
    hsl(26.0, 0.62, 0.48)
}

fn mat_wood(c: u32, x: i32, y: i32, sd: u32, pw: i32, horiz: bool) -> u32 {
    let (a, b) = if horiz { (y, x) } else { (x, y) };
    let pi = a.div_euclid(pw);
    let la = a - pi * pw;
    if la == 0 {
        return b_shade(c, 0.68);
    }
    let mut k = 0.93 + 0.14 * hash2(pi, 0, sd);
    let g = vn2(
        f64::from(a) * 0.9,
        f64::from(b) * 0.14 + f64::from(pi) * 5.3,
        sd.wrapping_add(1),
    );
    if g > 0.7 {
        k *= 0.85;
    } else if g < 0.18 {
        k *= 1.07;
    }
    if hash2(pi, b.div_euclid(9), sd.wrapping_add(2)) < 0.1
        && la == (pw >> 1)
        && b.rem_euclid(9) == 4
    {
        k *= 0.6;
    }
    b_shade(c, k)
}

fn mat_tin(c: u32, x: i32, y: i32, sd: u32) -> u32 {
    let mut col = b_shade(c, 1.0 + (hash2(x, y >> 2, sd) - 0.5) * 0.1);
    let streak = if hash2(x, 0, sd.wrapping_add(5)) < 0.1 {
        0.14 * vn1(f64::from(y) * 0.2, sd.wrapping_add(x as u32))
    } else {
        0.0
    };
    let v = vn2(f64::from(x) * 0.3, f64::from(y) * 0.24, sd.wrapping_add(4)) + streak;
    if v > 0.76 {
        col = if hash2(x, y, sd.wrapping_add(6)) < 0.5 {
            toon_rust()
        } else {
            toon_rust2()
        };
    } else if v > 0.66 && hash2(x, y, sd.wrapping_add(7)) < 0.55 {
        col = mixc(col, toon_rust2(), 0.55);
    }
    col
}

fn mat_shell(c: u32, band: u32, x: i32, y: i32, sd: u32) -> u32 {
    let q = f64::from(y) * 0.9 + (f64::from(x) * 0.35 + f64::from(sd)).sin() * 1.4;
    if q.rem_euclid(3.2) < 0.8 {
        return b_shade(c, 0.9);
    }
    if hash2(x, y, sd) < 0.05 {
        return band;
    }
    c
}

fn mat_stone(c: u32, spot: u32, x: i32, y: i32, sd: u32) -> u32 {
    if hash2(x, y, sd) < 0.05 {
        return b_shade(c, 0.66);
    }
    if hash2(x, y + 1, sd) < 0.05 {
        return b_shade(c, 1.14);
    }
    let g = vn2(f64::from(x) * 0.4, f64::from(y) * 0.4, sd.wrapping_add(3));
    if g > 0.7 {
        spot
    } else if g < 0.22 {
        b_shade(c, 0.92)
    } else {
        c
    }
}

#[inline]
fn c_nail(s: &mut Spr, x: i32, y: i32) {
    cset(s, x, y, hsl(210.0, 0.08, 0.7));
    cset(s, x, y + 1, hsl(210.0, 0.1, 0.32));
}

#[inline]
fn c_rivet(s: &mut Spr, x: i32, y: i32, c: u32) {
    if cget(s, x, y) == 0 {
        return;
    }
    cset(s, x, y, b_shade(c, 1.35));
    if cget(s, x + 1, y + 1) != 0 {
        cset(s, x + 1, y + 1, b_shade(c, 0.62));
    }
}

fn toon_rim(s: &mut Spr) {
    let w = s.w;
    let h = s.h;
    let src = s.px.clone();
    let lit = s.lit.as_deref();
    let al = s.al.as_deref();
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let c = src[i];
            if c == 0 || lit.is_some_and(|l| l[i] != 0) || al.is_some_and(|a| a[i] < 255) {
                continue;
            }
            let up = y == 0 || src[i - w] == 0;
            let dn = y + 1 == h || src[i + w] == 0;
            let rt = x + 1 == w || src[i + 1] == 0;
            let lf = x == 0 || src[i - 1] == 0;
            if dn {
                s.px[i] = b_shade(c, 0.7);
            } else if up {
                s.px[i] = b_shade(c, 1.12);
            } else if rt {
                s.px[i] = b_shade(c, 0.86);
            } else if lf {
                s.px[i] = b_shade(c, 1.04);
            }
        }
    }
}

fn wonk(s: &Spr, lean: f64, bow: f64) -> Spr {
    let pad = (lean.abs() * s.h as f64 + bow.abs()).ceil() as usize + 1;
    let w = s.w + pad * 2;
    let h = s.h;
    let mut o = cv(w, h);
    if s.al.is_some() {
        o.al = Some(vec![255u8; w * h]);
    }
    let sh = |y: i32| -> i32 {
        (lean * f64::from(h as i32 - 1 - y) + bow * (PI * f64::from(y) / h as f64).sin()).round()
            as i32
    };
    for y in 0..h {
        let d = sh(y as i32);
        for x in 0..s.w {
            let j = y * s.w + x;
            if s.px[j] == 0 {
                continue;
            }
            let dx = x as i32 + pad as i32 + d;
            if dx < 0 || (dx as usize) >= w {
                continue;
            }
            let i = y * w + dx as usize;
            o.px[i] = s.px[j];
            if let (Some(onpx), Some(snpx)) = (o.npx.as_deref_mut(), s.npx.as_deref()) {
                onpx[i] = snpx[j];
            }
            if let (Some(olit), Some(slit)) = (o.lit.as_deref_mut(), s.lit.as_deref()) {
                olit[i] = slit[j];
            }
            if let (Some(oal), Some(sal)) = (o.al.as_deref_mut(), s.al.as_deref()) {
                oal[i] = sal[j];
            }
        }
    }
    o.ax = s.ax + pad as i32;
    o.ay = s.ay;
    o.lights = s
        .lights
        .iter()
        .map(|l| {
            let mut nl = *l;
            let ly = clamp(l.y.round(), 0.0, (h - 1) as f64) as i32;
            nl.x = l.x + pad as f64 + f64::from(sh(ly));
            nl
        })
        .collect();
    o
}

#[inline]
fn toon_lean(rng: &mut Rng) -> (f64, f64) {
    (rng.r(-0.09, 0.09), rng.r(-1.6, 1.6))
}

fn c_port(s: &mut Spr, cx: f64, cy: f64, r: f64, rim: u32, rp: WinRamp, lit: bool) {
    let y0 = (cy - r - 1.0).floor() as i32;
    let y1 = (cy + r + 1.0).ceil() as i32;
    let x0 = (cx - r - 1.0).floor() as i32;
    let x1 = (cx + r + 1.0).ceil() as i32;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let d = (f64::from(x) + 0.5 - cx).hypot(f64::from(y) + 0.5 - cy);
            if d > r + 0.9 {
                continue;
            }
            if d > r - 0.4 {
                cset(
                    s,
                    x,
                    y,
                    b_shade(rim, if f64::from(y) < cy { 1.18 } else { 0.8 }),
                );
                continue;
            }
            let g = (d / r).min(1.0);
            let day = if (f64::from(x) - cx) < -r * 0.2 && (f64::from(y) - cy) < -r * 0.2 {
                hsl(205.0, 0.5, 0.72)
            } else {
                hsl(215.0, 0.45, 0.28)
            };
            if !lit {
                cset(s, x, y, day);
            } else {
                cglow(
                    s,
                    x,
                    y,
                    day,
                    win_col(rp, g * 0.9),
                    (255.0 - g * 80.0).round(),
                );
            }
        }
    }
    if r >= 2.5 {
        c_rivet(
            s,
            (cx + r * 0.7).round() as i32,
            (cy - r * 0.7).round() as i32,
            rim,
        );
    }
}

fn c_door(s: &mut Spr, cx: f64, by: i32, w: i32, h: i32, wood: u32, frame: Option<u32>) {
    let hw = f64::from(w) * 0.5;
    let ry = f64::from(by - h) + hw;
    let sd = (cx * 13.0 + f64::from(by)).round() as u32;
    let x0 = (cx - hw - 1.0).floor() as i32;
    let x1 = (cx + hw + 1.0).ceil() as i32;
    let fr_col = frame.unwrap_or_else(|| b_shade(wood, 0.6));
    for y in (by - h)..=by {
        for x in x0..=x1 {
            let dx = f64::from(x) + 0.5 - cx;
            let yf = f64::from(y);
            let in_arch = yf >= ry || dx.hypot(yf + 0.5 - ry) <= hw;
            let in_frame = if yf >= ry - 1.0 {
                dx.abs() <= hw + 1.0
            } else {
                dx.hypot(yf + 0.5 - ry) <= hw + 1.0
            };
            if in_arch && dx.abs() <= hw {
                let c = mat_wood(wood, x, y, sd, 2, false);
                cset(
                    s,
                    x,
                    y,
                    b_shade(c, if dx.abs() > hw - 1.0 { 0.75 } else { 1.0 }),
                );
            } else if in_frame && y < by {
                cset(
                    s,
                    x,
                    y,
                    b_shade(
                        fr_col,
                        if (x + y).rem_euclid(3) != 0 {
                            1.0
                        } else {
                            0.82
                        },
                    ),
                );
            }
        }
    }
    cset(
        s,
        (cx + hw * 0.45).round() as i32,
        (f64::from(by) - f64::from(h) * 0.42).round() as i32,
        hsl(45.0, 0.8, 0.62),
    );
    cset(s, cx.round() as i32, by, b_shade(wood, 0.5));
}

#[inline]
fn toon_win(rng: &mut Rng) -> WinRamp {
    *rng.pick(&[WinRamp::Amber, WinRamp::Candle, WinRamp::Paper])
}

fn c_pipe(s: &mut Spr, x: i32, y: i32, len: i32, c: u32, rng: &mut Rng) -> (i32, i32) {
    let mut px = x;
    let mut py = y;
    let kink = if rng.chance(0.6) {
        if rng.chance(0.5) { 1 } else { -1 }
    } else {
        0
    };
    let kink_j = (f64::from(len) * 0.55).round() as i32;
    for j in 0..len {
        if kink != 0 && j == kink_j {
            for _ in 0..3 {
                px += kink;
                cset(s, px, py, b_shade(c, 0.9));
                cset(s, px, py - 1, b_shade(c, 1.15));
            }
        }
        let cc = if j > len - 3 { b_shade(c, 0.6) } else { c };
        cset(s, px - 1, py, b_shade(cc, 1.2));
        cset(s, px, py, cc);
        cset(s, px + 1, py, b_shade(cc, 0.75));
        py -= 1;
    }
    for q in -2..=2 {
        cset(s, px + q, py, b_shade(c, if q < 0 { 1.2 } else { 0.8 }));
        cset(s, px + q, py - 1, b_shade(c, 1.05));
    }
    (px, py - 1)
}

#[allow(clippy::too_many_arguments)]
fn c_roof(s: &mut Spr, cx: f64, by: i32, hw: f64, rh: i32, c: u32, tilt: f64, rng: &mut Rng) {
    let sd = rng.ri(1, 1_000_000) as u32;
    let rhf = f64::from(rh.max(1));
    for y in (by - rh)..=by {
        let t = f64::from(y - (by - rh)) / rhf;
        let half = hw * t.powf(0.9) + if y == by { 1.0 } else { 0.0 };
        let c0 = cx + tilt * f64::from(by - y);
        let x0 = (c0 - half).floor() as i32;
        let x1 = (c0 + half).ceil() as i32;
        for x in x0..=x1 {
            let row = (by - y).div_euclid(2);
            let lx = x + (row & 1) * 2;
            let edge = (by - y) % 2 == 0;
            let mut col = if hash2(lx.div_euclid(4), row, sd) < 0.12 {
                b_shade(c, 0.85)
            } else {
                c
            };
            if edge {
                col = b_shade(col, 0.72);
            } else if (lx & 3) == 0 {
                col = b_shade(col, 0.86);
            }
            cset(s, x, y, b_shade(col, tq(round_k(x, c0, half + 1.0), x, y)));
        }
    }
}

fn toon_house_light(s: &mut Spr, x: f64, y: f64) {
    let mut l = LightSpec::new(x, y, 12.0, LightColor::Grad(GradId::Lamp), 0.8);
    l.night = true;
    l.flick = true;
    s.lights.push(l);
}

// ---------------------------------------------------------------------------
// Cartoon-town buildings (all 9 `toon*` generators in `e2b_build.js`)
// ---------------------------------------------------------------------------

/// Sunken barrel house (`P.toonBarrel`).
pub fn toon_barrel(rng: &mut Rng, h: usize) -> Spr {
    let wood_h = *rng.pick(&[26.0, 20.0, 32.0, 190.0, 350.0, 150.0]);
    let wood = hsl(wood_h, rng.r(0.5, 0.68), rng.r(0.46, 0.56));
    let hoop_h = *rng.pick(&[210.0, 40.0]);
    let hoop = hsl(hoop_h, 0.2, 0.5);
    let sd = rng.ri(1, 1_000_000) as u32;
    let hf = h as f64;
    let w = (hf * 0.82).round().max(10.0) as usize;
    let wf = w as f64;
    let mut s = cv(w, h);
    let cx = wf * 0.5;
    let top = (hf * 0.26).round() as i32;
    let bw = wf * 0.4;
    let rp = toon_win(rng);
    let tilt = (rng.next() - 0.5) * 0.14;
    let hi = h as i32;
    let bh = (hi - top).max(1);

    for y in top..hi {
        let u = f64::from(y - top) / f64::from(bh);
        let hw = bw * (0.84 + 0.16 * (PI * u).sin());
        let x0 = (cx - hw).floor() as i32;
        let x1 = (cx + hw).ceil() as i32 - 1;
        for x in x0..=x1 {
            let mut c = mat_wood(wood, x, y, sd, 4, false);
            let yy = f64::from(y - top) + (f64::from(x) - cx) * tilt;
            for hu in [0.1, 0.5, 0.9] {
                if (yy - hu * f64::from(bh)).abs() < 1.1 {
                    c = mat_tin(hoop, x, y, sd);
                }
            }
            if y < top + 2 {
                c = mat_wood(b_shade(wood, 1.25), x, y, sd, 2, true);
            }
            cset(&mut s, x, y, b_shade(c, tq(round_k(x, cx, hw), x, y)));
        }
    }

    if rng.chance(0.65) {
        let px = (cx + rng.r(-0.1, 0.35) * bw).round() as i32;
        let py = (f64::from(top) + f64::from(bh) * rng.r(0.55, 0.7)).round() as i32;
        let pw = ((bw * 0.55).round() as i32).max(5);
        let pc = hsl(*rng.pick(&[40.0, 30.0, 200.0]), 0.35, 0.62);
        for y in py..(py + 3) {
            for x in px..(px + pw) {
                if cget(&s, x, y) != 0 {
                    cset(
                        &mut s,
                        x,
                        y,
                        b_shade(
                            mat_wood(pc, x, y, sd.wrapping_add(9), 3, true),
                            tq(round_k(x, cx, bw), x, y),
                        ),
                    );
                }
            }
        }
        c_nail(&mut s, px + 1, py);
        c_nail(&mut s, px + pw - 2, py);
    }

    c_door(
        &mut s,
        cx - bw * 0.05,
        hi - 1,
        ((bw * 0.7).round() as i32).max(5),
        (f64::from(bh) * 0.38).round() as i32,
        hsl(20.0, 0.45, 0.32),
        Some(hsl(30.0, 0.12, 0.55)),
    );
    let pr = ((bw * 0.24).round()).max(2.0);
    let lit1 = rng.chance(0.85);
    c_port(
        &mut s,
        cx - bw * 0.45,
        f64::from(top) + f64::from(bh) * 0.32,
        pr,
        hoop,
        rp,
        lit1,
    );
    if rng.chance(0.6) {
        let lit2 = rng.chance(0.85);
        c_port(
            &mut s,
            cx + bw * 0.5,
            f64::from(top) + f64::from(bh) * 0.4,
            pr * 0.8,
            hoop,
            rp,
            lit2,
        );
    }
    if rng.chance(0.5) {
        let rcx = cx + rng.r(-1.0, 1.0);
        let r_hue = *rng.pick(&[355.0, 205.0, 140.0, 45.0]);
        let rtilt = rng.r(-0.04, 0.04);
        c_roof(
            &mut s,
            rcx,
            top,
            bw * 0.8,
            (hf * 0.2).round() as i32,
            hsl(r_hue, 0.5, 0.52),
            rtilt,
            rng,
        );
    } else {
        c_pipe(
            &mut s,
            (cx + bw * 0.4).round() as i32,
            top - 1,
            (hf * 0.15).round() as i32,
            hsl(210.0, 0.12, 0.45),
            rng,
        );
    }
    weather(&mut s, rng, 0.22, Some(hsl(105.0, 0.45, 0.4)));
    toon_rim(&mut s);
    toon_house_light(&mut s, cx, hf * 0.55);
    let (l, b) = toon_lean(rng);
    wonk(&s, l, b)
}

/// Tin can house with peeled lid and ring pull (`P.toonCan`).
pub fn toon_can(rng: &mut Rng, h: usize) -> Spr {
    let hue = *rng.pick(&[150.0, 175.0, 350.0, 30.0, 205.0, 280.0]);
    let label = hsl(hue, 0.55, 0.6);
    let stripe = hsl((hue + 160.0) % 360.0, 0.6, 0.62);
    let tin = hsl(210.0, 0.08, 0.7);
    let sd = rng.ri(1, 1_000_000) as u32;
    let hf = h as f64;
    let w = (hf * 0.7).round().max(10.0) as usize;
    let wf = w as f64;
    let mut s = cv(w, h);
    let cx = wf * 0.5;
    let top = (hf * 0.12).round() as i32;
    let bw = wf * 0.4;
    let rp = toon_win(rng);
    let dots = rng.chance(0.5);
    let dent_u = rng.r(0.3, 0.7);
    let dent_s = if rng.chance(0.5) { -1.0 } else { 1.0 };
    let dent_a = rng.r(0.08, 0.16);
    let hi = h as i32;
    let bh = (hi - top).max(1);

    for y in top..hi {
        let u = f64::from(y - top) / f64::from(bh);
        let dent = dent_a * (-((u - dent_u) / 0.13).powi(2)).exp();
        let hl = bw * (1.0 - if dent_s < 0.0 { dent } else { 0.0 });
        let hr = bw * (1.0 - if dent_s > 0.0 { dent } else { 0.0 });
        let x0 = (cx - hl).floor() as i32;
        let x1 = (cx + hr).ceil() as i32 - 1;
        for x in x0..=x1 {
            let k = round_k(x, cx, bw)
                * (1.0
                    - dent
                        * 1.4
                        * if dent_s * (f64::from(x) - cx) > 0.0 {
                            1.0
                        } else {
                            0.0
                        });
            let tear = 0.86 + 0.05 * vn1(f64::from(x) * 0.9, sd.wrapping_add(2));
            let c = if u < 0.08 || u > 0.93 || u > tear {
                mat_tin(
                    b_shade(tin, if (y - top) % 2 != 0 { 0.92 } else { 1.05 }),
                    x,
                    y,
                    sd,
                )
            } else {
                let mut lc = b_shade(label, 0.96 + 0.06 * hash2(x >> 1, y >> 1, sd));
                let is_stripe = if dots {
                    (x + (y >> 2) * 2).rem_euclid(6) == 0 && y.rem_euclid(4) == 0
                } else {
                    (u - 0.45).abs() < 0.06
                };
                if is_stripe {
                    lc = stripe;
                }
                if hash2(x, y, sd.wrapping_add(3)) < 0.03 {
                    lc = b_shade(label, 1.25);
                }
                lc
            };
            cset(&mut s, x, y, b_shade(c, tq(k, x, y)));
        }
        if u > 0.1 && u < 0.9 && y.rem_euclid(4) == 1 {
            c_rivet(&mut s, (cx + bw * 0.62).round() as i32, y, tin);
        }
    }

    let lx0 = (cx - bw).floor() as i32;
    let lx1 = (cx + bw).ceil() as i32;
    for x in (lx0 - 1)..=lx1 {
        cset(&mut s, x, top, b_shade(tin, 1.25));
        cset(&mut s, x, top + 1, b_shade(tin, 0.78));
    }
    let fx0 = (cx - bw * 0.1).round() as i32;
    for x in fx0..=lx1 {
        let lift = (f64::from(x - fx0) * 0.45).round() as i32;
        for q in 0..2 {
            cset(
                &mut s,
                x,
                top - 1 - lift - q,
                b_shade(tin, if q != 0 { 1.3 } else { 0.95 }),
            );
        }
    }
    let rx = (cx + bw * 0.6).round() as i32;
    let ry = top - 2 - (f64::from(rx - fx0) * 0.45).round() as i32;
    for (dx, dy) in [(-1, -1), (0, -2), (1, -2), (2, -1), (1, 0), (0, 0)] {
        cset(&mut s, rx + dx, ry + dy - 1, b_shade(tin, 1.2));
    }

    c_door(
        &mut s,
        cx - bw * 0.25,
        hi - 1,
        ((bw * 0.6).round() as i32).max(5),
        (f64::from(bh) * 0.32).round() as i32,
        hsl(30.0, 0.5, 0.38),
        Some(b_shade(tin, 0.8)),
    );
    let pr = ((bw * 0.22).round()).max(2.0);
    let n_ports = if h > 40 { 3 } else { 2 };
    for k in 0..n_ports {
        let px = cx + (if k % 2 != 0 { bw * 0.4 } else { -bw * 0.42 }) + rng.r(-1.0, 1.0);
        let py = f64::from(top) + f64::from(bh) * (0.24 + k as f64 * 0.21);
        let lit = rng.chance(0.85);
        c_port(&mut s, px, py, pr, tin, rp, lit);
    }
    weather(&mut s, rng, 0.14, Some(hsl(150.0, 0.4, 0.4)));
    toon_rim(&mut s);
    toon_house_light(&mut s, cx, hf * 0.5);
    let (l, b) = toon_lean(rng);
    wonk(&s, l * 0.6, b)
}

/// Spiral conch shell house (`P.toonShell`).
pub fn toon_shell(rng: &mut Rng, h: usize) -> Spr {
    let hue = *rng.pick(&[12.0, 22.0, 335.0, 40.0, 300.0]);
    let base = hsl(hue, 0.58, 0.72);
    let band = hsl(hue - 8.0, 0.62, 0.55);
    let lip = hsl(hue + 8.0, 0.7, 0.85);
    let sd = rng.ri(1, 1_000_000) as u32;
    let hf = h as f64;
    let w = (hf * 0.72).round().max(10.0) as usize;
    let wf = w as f64;
    let mut s = cv(w, h);
    let cx = wf * 0.5;
    let bw = wf * 0.44;
    let rp = toon_win(rng);
    let lean = rng.r(-0.14, 0.14);
    let hi = h as i32;
    let period = (hf * 0.14).max(4.0);

    for y in 0..hi {
        let u = f64::from(y) / hf;
        let hw = (bw * u.powf(0.75)).max(0.8);
        let c0 = cx + lean * (hf - f64::from(y)) * 0.6;
        let x0 = (c0 - hw).floor() as i32;
        let x1 = (c0 + hw).ceil() as i32 - 1;
        for x in x0..=x1 {
            let sp = (f64::from(y) * 0.9 + (f64::from(x) - c0) * 0.55 + 400.0).rem_euclid(period);
            let mut c = if sp < 2.2 {
                band
            } else {
                mat_shell(base, band, x, y, sd)
            };
            if (2.2..3.0).contains(&sp) {
                c = b_shade(base, 1.18);
            }
            if sp < 2.2 && hash2(x, y, sd.wrapping_add(4)) < 0.25 {
                c = b_shade(band, 0.86);
            }
            cset(&mut s, x, y, b_shade(c, tq(round_k(x, c0, hw), x, y)));
        }
    }

    let lip_x0 = (cx - bw - 2.0).floor() as i32;
    let lip_x1 = (cx + bw + 1.0).ceil() as i32;
    for y in (hi - 4)..hi {
        for x in lip_x0..=lip_x1 {
            if y == hi - 4 && (f64::from(x) < cx - bw || f64::from(x) > cx + bw) {
                continue;
            }
            let pearl = if vn2(f64::from(x) * 0.4, f64::from(y) * 0.6, sd.wrapping_add(7)) > 0.6 {
                hsl(hue + 40.0, 0.4, 0.9)
            } else {
                lip
            };
            let km = if y == hi - 4 { 1.1 } else { 0.95 };
            cset(
                &mut s,
                x,
                y,
                b_shade(pearl, tq(round_k(x, cx, bw + 2.0) * km, x, y)),
            );
        }
    }

    c_door(
        &mut s,
        cx,
        hi - 2,
        ((bw * 0.6).round() as i32).max(5),
        (hf * 0.24).round() as i32,
        hsl(330.0, 0.4, 0.35),
        Some(b_shade(lip, 0.85)),
    );
    let pr = ((bw * 0.2).round()).max(2.0);
    let lit1 = rng.chance(0.85);
    c_port(
        &mut s,
        cx - bw * 0.3 + lean * hf * 0.25,
        hf * 0.48,
        pr,
        lip,
        rp,
        lit1,
    );
    if h > 40 {
        let lit2 = rng.chance(0.85);
        c_port(
            &mut s,
            cx + bw * 0.2 + lean * hf * 0.35,
            hf * 0.3,
            pr * 0.8,
            lip,
            rp,
            lit2,
        );
    }

    let n_barn = rng.ri(2, 5);
    for _ in 0..n_barn {
        let bx = (cx + rng.r(-0.8, 0.8) * bw).round() as i32;
        let by = (hf * rng.r(0.55, 0.9)).round() as i32;
        if cget(&s, bx, by) != 0 {
            cset(&mut s, bx, by, hsl(40.0, 0.15, 0.86));
            if cget(&s, bx + 1, by) != 0 {
                cset(&mut s, bx + 1, by, hsl(40.0, 0.12, 0.62));
            }
        }
    }

    weather(&mut s, rng, 0.12, Some(hsl(110.0, 0.4, 0.42)));
    toon_rim(&mut s);
    toon_house_light(&mut s, cx, hf * 0.55);
    let (_, b) = toon_lean(rng);
    wonk(&s, 0.0, b)
}

/// Lumpy stone dome cottage (`P.toonDome`).
pub fn toon_dome(rng: &mut Rng, h: usize) -> Spr {
    let hue = *rng.pick(&[280.0, 330.0, 15.0, 190.0, 95.0]);
    let rock = hsl(hue, 0.38, 0.56);
    let spot = hsl(hue + 30.0, 0.45, 0.46);
    let rp = toon_win(rng);
    let sd = rng.ri(1, 1_000_000) as u32;
    let hf = h as f64;
    let w = (hf * 1.6).round().max(12.0) as usize;
    let wf = w as f64;
    let mut s = cv(w, h);
    let cx = wf * 0.5 + rng.r(-2.0, 2.0);
    let n_knobs = rng.ri(1, 3);
    let mut knobs = Vec::with_capacity(n_knobs as usize);
    for _ in 0..n_knobs {
        knobs.push((
            rng.r(0.15, 0.85) * wf,
            rng.r(0.3, 0.75) * hf,
            rng.r(0.14, 0.24) * hf,
        ));
    }

    for y in 0..h {
        let yf = y as f64;
        for x in 0..w {
            let xf = x as f64;
            let dx = (xf + 0.5 - cx) / (wf * 0.47);
            let dy = (hf - yf - 0.5) / (hf * 0.9);
            let bump = 0.18 * vn1(xf * 0.22, sd) + 0.08 * vn1(xf * 0.7, sd.wrapping_add(2));
            let mut inside = dx * dx + dy * dy <= 0.92 + bump;
            if !inside {
                for &(kx, ky, kr) in &knobs {
                    if (xf + 0.5 - kx).hypot((yf + 0.5 - (hf - ky)) * 1.1) < kr {
                        inside = true;
                        break;
                    }
                }
            }
            if !inside {
                continue;
            }
            let k = 1.15 - 0.3 * (dx + 0.4) * (dx + 0.4) + (dy - 0.5) * 0.2;
            let xi = x as i32;
            let yi = y as i32;
            cset(
                &mut s,
                xi,
                yi,
                b_shade(mat_stone(rock, spot, xi, yi, sd), tq(k, xi, yi)),
            );
        }
    }

    let dx_door = cx + wf * rng.r(0.02, 0.16);
    let dh = (hf * 0.5).round() as i32;
    c_door(
        &mut s,
        dx_door,
        h as i32 - 1,
        ((hf * 0.34).round() as i32).max(5),
        dh,
        hsl(30.0, 0.45, 0.35),
        Some(hsl(hue, 0.15, 0.72)),
    );
    let px = cx - wf * rng.r(0.15, 0.25);
    let py = hf * rng.r(0.42, 0.55);
    let pr = ((hf * 0.13).round()).max(2.0);
    let lit = rng.chance(0.85);
    c_port(&mut s, px, py, pr, hsl(hue, 0.25, 0.72), rp, lit);
    if rng.chance(0.6) {
        c_pipe(
            &mut s,
            (cx - wf * 0.05).round() as i32,
            (hf * 0.06).round() as i32,
            (hf * 0.25).round() as i32,
            hsl(210.0, 0.12, 0.45),
            rng,
        );
    }
    weather(&mut s, rng, 0.34, Some(hsl(100.0, 0.45, 0.4)));
    toon_rim(&mut s);
    toon_house_light(&mut s, cx, hf * 0.6);
    s
}

/// Clear glass bottle house with per-pixel alpha `al` and swinging lamp `hang` (`P.toonBottle`).
pub fn toon_bottle(rng: &mut Rng, h: usize) -> Spr {
    let hue = *rng.pick(&[140.0, 165.0, 195.0, 35.0]);
    let glass = hsl(hue, 0.5, 0.62);
    let cork = hsl(30.0, 0.45, 0.5);
    let rp = toon_win(rng);
    let sd = rng.ri(1, 1_000_000) as u32;
    let hf = h as f64;
    let w = (hf * 0.52).round().max(10.0) as usize;
    let wf = w as f64;
    let mut s = cv(w, h);
    let cx = wf * 0.5;
    let bw = wf * 0.44;
    let neck = wf * 0.16;
    let mut al = vec![255u8; w * h];
    let sh = (hf * 0.5).round() as i32;
    let nk = (hf * 0.18).round() as i32;
    let ck = (hf * 0.09).round() as i32;
    let hi = h as i32;
    let hw_at = |y: i32| -> f64 {
        if y < ck {
            neck + 0.8
        } else if y < nk {
            neck
        } else if y < sh {
            neck + (bw - neck) * (f64::from(y - nk) / f64::from((sh - nk).max(1)) * PI * 0.5).sin()
        } else {
            bw
        }
    };
    let floor_y = hi - 4;
    let lpx = (cx - bw * 0.25).round() as i32;
    let lpy_glow = (f64::from(sh) + f64::from(hi - sh) * 0.15).round() as i32 + 1;

    for y in 0..hi {
        let hw = hw_at(y);
        let x0 = (cx - hw).floor() as i32;
        let x1 = (cx + hw).ceil() as i32 - 1;
        for x in x0..=x1 {
            if !cv_in(&s, x, y) {
                continue;
            }
            let u = (f64::from(x) + 0.5 - cx) / hw;
            let i = (y as usize) * w + (x as usize);
            if y < ck {
                cset(
                    &mut s,
                    x,
                    y,
                    b_shade(
                        mat_wood(cork, x, y, sd, 2, true),
                        tq(round_k(x, cx, hw), x, y),
                    ),
                );
                continue;
            }
            let edge = u.abs() > 0.8 || y == ck || y >= hi - 1;
            let mut c = glass;
            let mut a = 95u8;
            if edge {
                c = b_shade(glass, if u.abs() > 0.8 && u < 0.0 { 1.3 } else { 0.9 });
                a = 200;
            }
            if u > -0.62 && u < -0.44 && f64::from(y) > f64::from(nk) * 0.6 && y < hi - 3 {
                c = mixc(glass, 0xFFFF_FFFF, 0.75);
                a = 230;
            }
            if u > 0.5
                && u < 0.6
                && y > sh
                && f64::from(y) < f64::from(sh) + f64::from(hi - sh) * 0.3
            {
                c = mixc(glass, 0xFFFF_FFFF, 0.5);
                a = 170;
            }
            if y >= floor_y && u.abs() < 0.8 {
                c = b_shade(
                    hsl(42.0, 0.45, 0.7),
                    tq(1.0 - f64::from(y - floor_y) * 0.08, x, y),
                );
                a = 255;
                if hash2(x, y, sd) < 0.15 {
                    c = hsl(20.0, 0.5, 0.6);
                }
            }
            cset(&mut s, x, y, c);
            al[i] = a;
            if a < 255 && y > nk {
                let d = ((f64::from(x) + 0.5 - f64::from(lpx))
                    .hypot(f64::from(y - lpy_glow) * 0.8)
                    / (bw * 1.3))
                    .min(1.0);
                if let Some(npx) = s.npx.as_deref_mut() {
                    npx[i] = if d < 0.95 {
                        mixc(win_col(rp, d), c, d * d * 0.8)
                    } else {
                        b_shade(c, 0.5)
                    };
                }
                if let Some(lit) = s.lit.as_deref_mut() {
                    lit[i] = (110.0 * (1.0 - d)).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }

    // Little room inside: table with cup.
    let tx = (cx + bw * 0.15).round() as i32;
    let ty = floor_y - 1;
    for x in (tx - 2)..=(tx + 2) {
        if cv_in(&s, x, ty - 3) {
            cset(&mut s, x, ty - 3, hsl(25.0, 0.45, 0.4));
            al[((ty - 3) as usize) * w + (x as usize)] = 255;
        }
    }
    for lx in [tx - 2, tx + 2] {
        for y in (ty - 2)..=ty {
            if cv_in(&s, lx, y) {
                cset(&mut s, lx, y, hsl(25.0, 0.45, 0.32));
                al[(y as usize) * w + (lx as usize)] = 255;
            }
        }
    }
    if cv_in(&s, tx, ty - 4) {
        cset(&mut s, tx, ty - 4, hsl(0.0, 0.0, 0.92));
        al[((ty - 4) as usize) * w + (tx as usize)] = 255;
    }

    // Swinging hanging lamp descriptor.
    let lpy = (f64::from(sh) + f64::from(hi - sh) * 0.15).round() as i32;
    s.hang = Some(HangSpec {
        x: lpx,
        y0: nk + 1,
        y1: lpy,
        day: hsl(48.0, 0.5, 0.78),
        night: [win_col(rp, 0.0), win_col(rp, 0.35), win_col(rp, 0.7)],
        rope: [
            hsl(36.0, 0.35, 0.62),
            hsl(30.0, 0.3, 0.42),
            hsl(26.0, 0.28, 0.3),
        ],
        shade: hsl(40.0, 0.2, 0.42),
    });

    // Hatch door set into the glass.
    c_door(
        &mut s,
        cx + bw * 0.4,
        hi - 1,
        5,
        (hf * 0.2).round() as i32,
        hsl(25.0, 0.45, 0.35),
        Some(hsl(hue, 0.25, 0.45)),
    );

    // String tied around the neck.
    let nx0 = (cx - neck).floor() as i32;
    let nx1 = (cx + neck).ceil() as i32 - 1;
    for x in nx0..=nx1 {
        if cv_in(&s, x, ck + 1) {
            cset(&mut s, x, ck + 1, hsl(40.0, 0.3, 0.7));
            al[((ck + 1) as usize) * w + (x as usize)] = 255;
        }
    }

    if let Some(lit) = s.lit.as_deref() {
        for i in 0..w * h {
            if s.px[i] != 0 && lit[i] == 255 {
                al[i] = 255;
            }
        }
    }
    s.al = Some(al);
    toon_rim(&mut s);
    let mut light = LightSpec::new(cx, hf * 0.62, 14.0, LightColor::Grad(GradId::Lamp), 0.9);
    light.night = true;
    light.flick = true;
    s.lights.push(light);
    s
}

/// Stacked crooked multi-material rooms (`P.toonTower`).
pub fn toon_tower(rng: &mut Rng, h: usize) -> Spr {
    let hf = h as f64;
    let w = (hf * 0.5).round().max(10.0) as usize;
    let wf = w as f64;
    let mut s = cv(w, h);
    let rp = toon_win(rng);
    let sd = rng.ri(1, 1_000_000) as u32;
    let mut y = h as i32 - 1;
    let mut k = 0i32;
    let mut hw = wf * rng.r(0.4, 0.46);
    let mut cx = wf * 0.5;
    let roof_h = (hf * 0.16).round() as i32;

    while y > roof_h + 6 && k < 4 {
        let bh = ((hf * rng.r(0.18, 0.28)).round() as i32).max(7);
        let slope = rng.r(-0.08, 0.08);
        let mat = *rng.pick(&[0u8, 1, 2, 0, 3]); // 0=wood, 1=tin, 2=stone, 3=shell
        let c = match mat {
            1 => hsl(*rng.pick(&[200.0, 175.0, 350.0, 40.0]), 0.35, 0.62),
            2 => hsl(*rng.pick(&[30.0, 210.0, 280.0]), 0.18, 0.62),
            3 => hsl(*rng.pick(&[12.0, 335.0, 40.0]), 0.55, 0.74),
            _ => hsl(*rng.pick(&[25.0, 18.0, 190.0, 140.0, 350.0]), 0.5, 0.52),
        };
        let spot = b_shade(c, 0.85);
        let x0 = (cx - hw).floor() as i32;
        let x1 = (cx + hw).ceil() as i32 - 1;
        for j in 0..bh {
            let yy = y - j;
            if yy < 0 {
                break;
            }
            for x in x0..=x1 {
                let top_y = y - bh + 1 + (slope * (f64::from(x) - cx)).round() as i32;
                if yy < top_y {
                    continue;
                }
                let corner_cut = yy == top_y && (x == x0 || x == x1);
                if corner_cut {
                    continue;
                }
                let sd_k = sd.wrapping_add(k as u32);
                let mut col = match mat {
                    0 => mat_wood(c, x, yy, sd_k, 3, (k & 1) != 0),
                    1 => mat_tin(c, x, yy, sd_k),
                    2 => mat_stone(c, spot, x, yy, sd_k),
                    _ => mat_shell(c, b_shade(c, 0.8), x, yy, sd_k),
                };
                if mat == 2
                    && ((yy - y).rem_euclid(4) == 0
                        || (x + ((yy - y).div_euclid(4) & 1) * 3).rem_euclid(6) == 0)
                {
                    col = b_shade(c, 0.78);
                }
                let km = round_k(x, cx, hw) * if yy == top_y { 1.12 } else { 1.0 };
                cset(&mut s, x, yy, b_shade(col, tq(km, x, yy)));
            }
        }
        if mat == 1 {
            let mut yy = y - bh + 3;
            while yy < y {
                c_rivet(&mut s, (cx - hw + 1.0).round() as i32, yy, c);
                c_rivet(&mut s, (cx + hw - 2.0).round() as i32, yy, c);
                yy += 3;
            }
        }

        let wy = f64::from(y) - f64::from(bh) * 0.55;
        let wx = cx + if k % 2 != 0 { hw * 0.3 } else { -hw * 0.28 };
        if rng.chance(0.5) {
            let lit = rng.chance(0.8);
            c_port(
                &mut s,
                wx,
                wy,
                (hw * 0.32).min(f64::from(bh) * 0.24).max(1.5),
                b_shade(c, 1.25),
                rp,
                lit,
            );
        } else {
            let ww = ((hw * 0.28).round() as i32).max(2);
            let wh = ((f64::from(bh) * 0.34).round() as i32).max(3);
            let wy0 = (wy - f64::from(wh) * 0.5).round() as i32;
            let wy1 = (wy + f64::from(wh) * 0.5).round() as i32;
            let wx0 = (wx - f64::from(ww)).round() as i32;
            let wx1 = (wx + f64::from(ww)).round() as i32;
            c_window(
                &mut s,
                wx0,
                wy0,
                wx1,
                wy1,
                hsl(30.0, 0.35, 0.4),
                hsl(215.0, 0.4, 0.28),
                rp,
                WindowKind::Cross,
                Some(rng),
            );
            for q in 0..(wh + 1) {
                cset(&mut s, wx0 - 1, wy0 + q, b_shade(c, 0.6));
            }
        }
        if k == 0 {
            c_door(
                &mut s,
                cx + hw * 0.35,
                y,
                ((hw * 0.5).round() as i32).max(4),
                (f64::from(bh) * 0.6).round() as i32,
                hsl(25.0, 0.45, 0.35),
                None,
            );
        }

        let top = y - bh + 1 - (slope.abs() * hw).round() as i32;
        let nhw = hw * rng.r(0.72, 0.92);
        let room = hw - nhw;
        let ncx = cx + clamp(rng.r(-room, room), -room, room);
        y = top - 1;
        let bmw = nhw + 2.0;
        let bx0 = (ncx - bmw).floor() as i32;
        let bx1 = (ncx + bmw).ceil() as i32 - 1;
        for x in bx0..=bx1 {
            cset(
                &mut s,
                x,
                y,
                b_shade(mat_wood(hsl(25.0, 0.4, 0.36), x, y, sd, 5, true), 1.1),
            );
            cset(&mut s, x, y - 1, b_shade(hsl(25.0, 0.4, 0.42), 1.15));
        }
        y -= 2;
        hw = nhw;
        cx = ncx;
        k += 1;
    }

    let r_hue = *rng.pick(&[355.0, 205.0, 140.0, 30.0]);
    let rtilt = rng.r(-0.04, 0.04);
    c_roof(
        &mut s,
        cx,
        y,
        hw + 2.0,
        roof_h,
        hsl(r_hue, 0.5, 0.5),
        rtilt,
        rng,
    );
    if rng.chance(0.6) {
        c_pipe(
            &mut s,
            (cx + hw * 0.4).round() as i32,
            y - (f64::from(roof_h) * 0.4).round() as i32,
            (hf * 0.07).round() as i32,
            hsl(210.0, 0.12, 0.45),
            rng,
        );
    }
    weather(&mut s, rng, 0.16, Some(hsl(105.0, 0.45, 0.4)));
    toon_rim(&mut s);
    toon_house_light(&mut s, wf * 0.5, hf * 0.5);
    let (l, b) = toon_lean(rng);
    wonk(&s, l * 0.5, b)
}

/// Striped brick lighthouse with railed gallery and glowing lamp room (`P.toonLighthouse`).
pub fn toon_lighthouse(rng: &mut Rng, h: usize) -> Spr {
    let hf = h as f64;
    let w = (hf * 0.46).round().max(12.0) as usize;
    let wf = w as f64;
    let mut s = cv(w, h);
    let cx = wf * 0.5;
    let red = hsl(*rng.pick(&[355.0, 8.0, 205.0]), 0.62, 0.52);
    let white = hsl(40.0, 0.3, 0.9);
    let sd = rng.ri(1, 1_000_000) as u32;
    let lr = (hf * 0.16).round() as i32;
    let body0 = lr + 4;
    let bw0 = wf * 0.2;
    let bw1 = wf * 0.36;
    let rp = WinRamp::Candle;
    let iron = hsl(210.0, 0.15, 0.32);
    let hi = h as i32;
    let body_h = (hi - body0).max(1);

    for y in body0..hi {
        let u = f64::from(y - body0) / f64::from(body_h);
        let hw = bw0 + (bw1 - bw0) * u;
        let band = ((u * 5.0).floor() as i32) % 2;
        let row = y >> 1;
        let x0 = (cx - hw).floor() as i32;
        let x1 = (cx + hw).ceil() as i32 - 1;
        for x in x0..=x1 {
            let base = if band != 0 { white } else { red };
            let mut c = if (y & 1) == 0 || (x + (row & 1) * 2).rem_euclid(4) == 0 {
                b_shade(base, 0.82)
            } else {
                b_shade(base, 0.96 + 0.08 * hash2(x >> 2, row, sd))
            };
            if hash2(x, y, sd.wrapping_add(1)) < 0.02 {
                c = b_shade(base, 0.7);
            }
            cset(&mut s, x, y, b_shade(c, tq(round_k(x, cx, hw), x, y)));
        }
    }

    let gx0 = (cx - bw0 - 3.0).floor() as i32;
    let gx1 = (cx + bw0 + 2.0).ceil() as i32;
    for x in gx0..=gx1 {
        cset(&mut s, x, body0 - 1, b_shade(iron, 0.9));
        cset(&mut s, x, body0, b_shade(iron, 0.7));
        if (x & 1) == 0 {
            cset(&mut s, x, body0 - 3, iron);
        }
        cset(&mut s, x, body0 - 4, b_shade(iron, 1.2));
    }

    let lx0 = (cx - bw0 + 1.0).floor() as i32;
    let lx1 = (cx + bw0 - 1.0).ceil() as i32 - 1;
    let mut y = body0 - 2;
    while y >= 4 {
        for x in lx0..=lx1 {
            let d = ((f64::from(x) + 0.5 - cx).abs() / bw0 * 0.8
                + (f64::from(y) - f64::from(body0 + 2) * 0.5).abs() / f64::from(lr.max(1)) * 0.4)
                .min(1.0);
            if (x - lx0).rem_euclid(3) == 0 {
                cset(&mut s, x, y, iron);
            } else {
                let day = if f64::from(x) < cx - 1.0 && y < body0 - 4 {
                    hsl(195.0, 0.4, 0.85)
                } else {
                    hsl(195.0, 0.35, 0.66)
                };
                cglow(&mut s, x, y, day, win_col(rp, d), 255.0 - d * 60.0);
            }
        }
        y -= 1;
    }

    for y in 0..4 {
        let hw = bw0 * (0.3 + f64::from(y) * 0.25);
        let x0 = (cx - hw).floor() as i32;
        let x1 = (cx + hw).ceil() as i32 - 1;
        for x in x0..=x1 {
            cset(
                &mut s,
                x,
                y,
                b_shade(mat_tin(red, x, y, sd), tq(round_k(x, cx, hw), x, y)),
            );
        }
    }

    c_door(
        &mut s,
        cx,
        hi - 1,
        ((bw1 * 0.6).round() as i32).max(5),
        (hf * 0.12).round() as i32,
        hsl(25.0, 0.45, 0.35),
        Some(hsl(30.0, 0.1, 0.6)),
    );
    for k in 1..4 {
        c_port(
            &mut s,
            cx + if k % 2 != 0 { 1.0 } else { -1.0 } * wf * 0.04,
            f64::from(body0) + f64::from(body_h) * f64::from(k) * 0.22,
            (wf * 0.06).max(1.5),
            white,
            WinRamp::Amber,
            true,
        );
    }

    weather(&mut s, rng, 0.14, Some(hsl(105.0, 0.45, 0.4)));
    toon_rim(&mut s);
    let mut light = LightSpec::new(
        cx,
        f64::from(lr) * 0.6 + 2.0,
        22.0,
        LightColor::Grad(GradId::Lamp),
        1.1,
    );
    light.night = true;
    s.lights.push(light);
    let lean = rng.r(-0.03, 0.03);
    let bow = rng.r(-0.8, 0.8);
    wonk(&s, lean, bow)
}

/// Crooked cartoon street lamp (`P.toonLamp`).
pub fn toon_lamp(rng: &mut Rng, h: usize) -> Spr {
    let w = 9usize;
    let mut s = cv(w, h);
    let pole = hsl(230.0, 0.2, 0.3);
    let dir = if rng.chance(0.5) { 1 } else { -1 };
    let px = if dir > 0 { 2 } else { 6 };
    let hi = h as i32;
    for y in 4..hi {
        let col = if y > hi - 3 {
            b_shade(pole, 1.1)
        } else if y % 5 == 0 {
            b_shade(pole, 1.3)
        } else {
            pole
        };
        cset(&mut s, px, y, col);
    }
    cset(&mut s, px - 1, hi - 1, pole);
    cset(&mut s, px + 1, hi - 1, pole);
    for q in 0..3 {
        cset(&mut s, px + dir * q, 3, pole);
    }
    let lx = px + dir * 3;
    for y in 4..=6 {
        for x in (lx - 1)..=(lx + 1) {
            let d = f64::from((x - lx).abs()) * 0.4 + f64::from(y - 4) * 0.2;
            cglow(
                &mut s,
                x,
                y,
                hsl(50.0, 0.3, 0.8),
                win_col(WinRamp::Candle, d),
                255.0,
            );
        }
    }
    cset(&mut s, lx, 3, pole);
    toon_rim(&mut s);
    let mut light = LightSpec::new(
        f64::from(lx),
        6.0,
        14.0,
        LightColor::Grad(GradId::Lamp),
        0.9,
    );
    light.night = true;
    s.lights.push(light);
    s
}

/// Branching cartoon tube coral with knob tips (`P.toonCoral`).
pub fn toon_coral(rng: &mut Rng, h: usize, hue: f64) -> Spr {
    let hf = h as f64;
    let w = (hf * 0.9).round().max(4.0) as usize;
    let mut m = vec![0u8; w * h];
    let th = (hf * 0.12).max(2.4);

    #[allow(clippy::too_many_arguments)]
    fn grow(
        rng: &mut Rng,
        m: &mut [u8],
        w: usize,
        h: usize,
        x: f64,
        y: f64,
        a: f64,
        len: f64,
        t: f64,
        d: i32,
    ) {
        let x1 = x + a.cos() * len;
        let y1 = y + a.sin() * len;
        mask_line(m, w, h, x, y, x1, y1, t, 1);
        if d <= 0 {
            mask_disc(m, w, h, x1, y1 - 0.5, t * 0.85 + 0.6, t * 0.85 + 0.6, 2);
            return;
        }
        let a_l = a - rng.r(0.4, 0.75);
        let l_l = len * rng.r(0.6, 0.8);
        grow(rng, m, w, h, x1, y1, a_l, l_l, (t * 0.85).max(1.5), d - 1);
        let a_r = a + rng.r(0.4, 0.75);
        let l_r = len * rng.r(0.6, 0.8);
        grow(rng, m, w, h, x1, y1, a_r, l_r, (t * 0.85).max(1.5), d - 1);
    }

    let a0 = -PI * 0.5 + rng.r(-0.15, 0.15);
    let depth = if rng.chance(0.5) { 2 } else { 1 };
    grow(
        rng,
        &mut m,
        w,
        h,
        w as f64 * 0.5,
        hf - 1.0,
        a0,
        hf * 0.36,
        th,
        depth,
    );

    let r1 = ramp(hue, 0.55, 0.55, 5, 0.42);
    let r2 = ramp(hue + 10.0, 0.6, 0.66, 4, 0.36);
    let seed = rng.ri(1, 1_000_000) as u32;
    let mut s = shade_mask(
        &m,
        w,
        h,
        &[&r1, &r2],
        ShadeOpts {
            tex: 0.04,
            seed,
            ..ShadeOpts::default()
        },
    );
    s.npx = Some(vec![0u32; w * h]);
    if s.lit.is_none() {
        s.lit = Some(vec![0u8; w * h]);
    }
    s
}

// ---------------------------------------------------------------------------
// Unified building dispatch API
// ---------------------------------------------------------------------------

/// All 14 static/landmark building types ported from `e2b_build.js`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum BuildingKind {
    Pagoda = 0,
    Lantern = 1,
    Torii = 2,
    Shrine = 3,
    Castle = 4,
    ToonBarrel = 5,
    ToonCan = 6,
    ToonShell = 7,
    ToonDome = 8,
    ToonBottle = 9,
    ToonTower = 10,
    ToonLighthouse = 11,
    ToonLamp = 12,
    ToonCoral = 13,
}

impl BuildingKind {
    pub const COUNT: usize = 14;
    pub const ALL: [Self; Self::COUNT] = [
        Self::Pagoda,
        Self::Lantern,
        Self::Torii,
        Self::Shrine,
        Self::Castle,
        Self::ToonBarrel,
        Self::ToonCan,
        Self::ToonShell,
        Self::ToonDome,
        Self::ToonBottle,
        Self::ToonTower,
        Self::ToonLighthouse,
        Self::ToonLamp,
        Self::ToonCoral,
    ];
}

/// Generate any building sprite by [`BuildingKind`], height `h`, and optional `hue` (used by `ToonCoral`).
pub fn gen_building(kind: BuildingKind, rng: &mut Rng, h: usize, hue: f64) -> Spr {
    match kind {
        BuildingKind::Pagoda => pagoda(rng, h),
        BuildingKind::Lantern => lantern(rng, h),
        BuildingKind::Torii => torii(rng, h),
        BuildingKind::Shrine => shrine(rng, h),
        BuildingKind::Castle => castle(rng, h),
        BuildingKind::ToonBarrel => toon_barrel(rng, h),
        BuildingKind::ToonCan => toon_can(rng, h),
        BuildingKind::ToonShell => toon_shell(rng, h),
        BuildingKind::ToonDome => toon_dome(rng, h),
        BuildingKind::ToonBottle => toon_bottle(rng, h),
        BuildingKind::ToonTower => toon_tower(rng, h),
        BuildingKind::ToonLighthouse => toon_lighthouse(rng, h),
        BuildingKind::ToonLamp => toon_lamp(rng, h),
        BuildingKind::ToonCoral => toon_coral(rng, h, hue),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_non_empty(s: &Spr, label: &str) {
        assert!(
            s.w > 0 && s.h > 0,
            "{label}: zero dimensions ({}x{})",
            s.w,
            s.h
        );
        assert_eq!(s.px.len(), s.w * s.h, "{label}: px len mismatch");
        let opaque = s.px.iter().filter(|&&c| c != 0).count();
        assert!(opaque > 0, "{label}: zero opaque pixels");
        assert!(s.npx.is_some(), "{label}: missing npx buffer");
        assert!(s.lit.is_some(), "{label}: missing lit buffer");
    }

    #[test]
    fn all_14_buildings_generate_deterministically() {
        for (idx, kind) in BuildingKind::ALL.into_iter().enumerate() {
            let seed = 8000 + idx as u32 * 53;
            let h = match kind {
                BuildingKind::ToonLamp => 22,
                BuildingKind::ToonCoral => 26,
                BuildingKind::Lantern => 30,
                BuildingKind::Shrine | BuildingKind::Torii => 36,
                BuildingKind::ToonLighthouse => 76,
                _ => 56,
            };
            let mut r1 = Rng::new(seed);
            let mut r2 = Rng::new(seed);
            let s1 = gen_building(kind, &mut r1, h, 315.0);
            let s2 = gen_building(kind, &mut r2, h, 315.0);
            assert_non_empty(&s1, &format!("{kind:?}"));
            assert_eq!(s1.px, s2.px, "{kind:?} not deterministic");
            assert_eq!(s1.npx, s2.npx, "{kind:?} npx not deterministic");

            if kind == BuildingKind::ToonBottle {
                assert!(s1.al.is_some(), "toon_bottle missing alpha glass buffer");
                assert!(s1.hang.is_some(), "toon_bottle missing hanging lamp spec");
            }
            if !matches!(kind, BuildingKind::Torii | BuildingKind::ToonCoral) {
                assert!(!s1.lights.is_empty(), "{kind:?} missing lights");
            }
        }
    }

    #[test]
    fn all_pagoda_styles_castle_styles_and_lantern_kinds() {
        for style in 0..PAGODA_STYLE_COUNT {
            let mut r = Rng::new(9100 + style as u32);
            let s = pagoda_styled(&mut r, 64, style);
            assert_non_empty(&s, &format!("pagoda_style_{style}"));
        }
        for style in 0..CASTLE_STYLE_COUNT {
            let mut r = Rng::new(9200 + style as u32);
            let s = castle_styled(&mut r, 64, style);
            assert_non_empty(&s, &format!("castle_style_{style}"));
        }
        for (i, kind) in LanternKind::ALL.into_iter().enumerate() {
            let mut r = Rng::new(9300 + i as u32);
            let s = lantern_kind(&mut r, 32, kind);
            assert_non_empty(&s, &format!("lantern_{kind:?}"));
        }
    }

    #[test]
    fn submarine_generates_4_frames_with_mirrors_and_glow() {
        let mut r1 = Rng::new(7777);
        let mut r2 = Rng::new(7777);
        let sub1 = gen_sub_frames(&mut r1);
        let sub2 = gen_sub_frames(&mut r2);
        assert!(sub1.w > 0 && sub1.h > 0);
        assert_eq!(sub1.nose, sub2.nose);
        assert_eq!(sub1.prop, sub2.prop);
        for f in 0..4 {
            assert_non_empty(&sub1.right[f], &format!("sub.right[{f}]"));
            assert_non_empty(&sub1.left[f], &format!("sub.left[{f}]"));
            assert_eq!(sub1.right[f].px, sub2.right[f].px);
            assert_eq!(sub1.left[f].px, sub2.left[f].px);
            assert!(
                sub1.right[f].lit.as_deref().unwrap().iter().any(|&v| v > 0),
                "sub frame {f} missing emissive portholes/dome"
            );
        }
        // Propeller blades differ across frames.
        assert_ne!(sub1.right[0].px, sub1.right[1].px);
    }
}
