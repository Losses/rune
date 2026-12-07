#![allow(dead_code, clippy::type_complexity)]
//! 1:1 port of `composite.frag` from `像素城节拍.html`.
//!
//! Applies pixel-space composite effects over the merged scene buffers:
//! - drifting cloud shadows
//! - airborne object shadows (`sky_shadow`)
//! - street-lamp ground pools & vehicle headlight beams
//! - water reflections with animated sine wobble
//! - time-of-day aerial perspective haze
//! - street-lamp & park-lamp halos
//! - night cemetery ghosts
//! - flying objects (airliners with contrails & nav/landing lights, bird flocks,
//!   hot-air balloons, and UFO with tractor beam & rising cow)

use std::f32::consts::TAU;

use super::palette::*;
use super::schedule::{SkyKind, SkyObj};
use super::sprites_core::*;
use super::world::*;

/// Flag bits packed into per-pixel `flags` buffer (matching `scene_p0` `emit`).
pub const FLAG_WATER: u8 = 1;
pub const FLAG_BEAM_LV1: u8 = 2;
pub const FLAG_BEAM_LV2: u8 = 4;

#[inline]
fn gl_fract(x: f32) -> f32 {
    x - x.floor()
}

#[inline]
fn len2(x: f32, y: f32) -> f32 {
    (x * x + y * y).sqrt()
}

#[inline]
fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

#[inline]
pub fn emissive_ramp(r: usize) -> bool {
    r == R_LIGHT || r == R_NEON || r == R_NEONC || r == R_NEONG || r == R_SIGR || r == R_LED
}

/// Emissive ramps occupy raw indices `[235, 245) ∪ [255, 275)`; `darker` /
/// `lighter` never leave their ramp, so testing the current color is equivalent
/// to testing `col / 5` without the per-pixel integer division.
#[inline]
fn emissive_col(col: i32) -> bool {
    (col as u32).wrapping_sub(235) < 10 || (col as u32).wrapping_sub(255) < 20
}

#[inline]
pub fn iso_v(w: (f32, f32)) -> (f32, f32) {
    (16.0 * (w.0 - w.1), -8.0 * (w.0 + w.1))
}

#[inline]
fn liner_len(obj: &SkyObj) -> f32 {
    if obj.alt > 195.0 { 0.95 } else { 1.8 }
}

#[inline]
fn liner_fade(obj: &SkyObj) -> f32 {
    if obj.alt > 195.0 {
        return 1.0;
    }
    if obj.ph < 38.0 {
        (obj.ph / 1.5).min(1.0)
    } else if obj.ph >= 58.0 {
        ((90.0 - obj.ph) / 1.5).min(1.0)
    } else {
        1.0
    }
}

#[inline]
fn balloon_colours(liv_ramp: usize) -> (usize, usize) {
    match liv_ramp {
        R_FRED => (R_FRED, R_FYEL),
        R_FBLU => (R_FBLU, R_WHITE),
        R_FVIO => (R_FVIO, R_FYEL),
        _ => (R_PINE, R_CREAM),
    }
}

// ---------------------------------------------------------------- shadows of things in the air

/// Shadow darkening level (`0..=2`) cast by airborne objects at map pixel `p`.
pub fn sky_shadow(objs: &[SkyObj], shadow: f32, p: (f32, f32), sp: (i32, i32)) -> i32 {
    let mut best = 0;
    for obj in objs.iter().take(12) {
        let alt = obj.alt;
        if alt > 170.0 || matches!(obj.kind, SkyKind::Birds) {
            continue;
        }
        let fade = if matches!(obj.kind, SkyKind::Liner) {
            liner_fade(obj)
        } else {
            1.0
        };
        if fade < 1.0 && bayer4(sp.0, sp.1) >= fade {
            continue;
        }
        let sx = obj.gx + 2.0 + alt * shadow;
        let sy = obj.gy - 1.0;
        let d = (p.0 - sx, p.1 - sy);
        if d.0.abs() > 48.0 || d.1.abs() > 30.0 {
            continue;
        }
        let in_ = match obj.kind {
            SkyKind::Liner => plane_shape(d, (obj.hx, obj.hz), liner_len(obj), 0, 0) >= 0,
            SkyKind::Ufo => (d.0 / 8.0).powi(2) + (d.1 / 3.0).powi(2) <= 1.0,
            SkyKind::Balloon => (d.0 / 6.0).powi(2) + (d.1 / 3.0).powi(2) <= 1.0,
            SkyKind::Birds => false,
        };
        if in_ {
            best = best.max(if alt > 70.0 { 1 } else { 2 });
        }
    }
    best
}

// ---------------------------------------------------------------- birds: tiny two-frame silhouettes

#[inline]
pub fn bird_pix(b: (i32, i32), up: bool) -> bool {
    if up {
        (b.1 == 1 && (b.0 == -2 || b.0 == 2)) || (b.1 == 0 && b.0.abs() <= 1)
    } else {
        (b.1 == 0 && b.0.abs() <= 1) || (b.1 == -1 && (b.0 == -2 || b.0 == 2))
    }
}

// ---------------------------------------------------------------- one flying object: colour index or TR

/// Evaluate one flying object at map pixel `p`.
///
/// Returns `(raw_palette_index_or_TR, is_emissive)` and updates translucent
/// underlay `(blend_a, blend_c)` for contrails and the UFO tractor beam.
#[allow(clippy::too_many_arguments)]
pub fn sky_obj(
    obj: &SkyObj,
    k: usize,
    wall: f32,
    dusk: f32,
    p: (f32, f32),
    sp: (i32, i32),
    blend_a: &mut f32,
    blend_c: &mut [f32; 3],
) -> (i32, bool) {
    let alt = obj.alt;
    let c = (obj.gx, obj.gy + alt);
    let d = (p.0 - c.0, p.1 - c.1);
    let fade = if matches!(obj.kind, SkyKind::Liner) {
        liner_fade(obj)
    } else {
        1.0
    };
    if fade < 1.0 && bayer4(sp.0, sp.1) >= fade {
        return (TR, false);
    }

    match obj.kind {
        SkyKind::Liner => {
            let wd = (obj.hx, obj.hz);
            let len = liner_len(obj);
            let fv_raw = iso_v(wd);
            let fv = (fv_raw.0 * len, fv_raw.1 * len);
            // contrails: two thin streaks from the engines, widening and fading behind
            if obj.trail {
                let flen = len2(fv.0, fv.1).max(1e-5);
                let n = (fv.0 / flen, fv.1 / flen);
                let pp = (-n.1, n.0);
                let tb = -(d.0 * n.0 + d.1 * n.1) - flen * 0.35;
                if tb > 0.0 && tb < 170.0 {
                    let rt_iso = iso_v((-wd.1, wd.0));
                    let po = (rt_iso.0 * len * 0.17 * pp.0 + rt_iso.1 * len * 0.17 * pp.1).abs();
                    let o = (d.0 * pp.0 + d.1 * pp.1).abs();
                    let w = 0.55 + tb * 0.012;
                    if (o - po - tb * 0.006).abs() < w {
                        let a = 0.6 * (1.0 - tb / 170.0);
                        if a > *blend_a {
                            *blend_a = a;
                            *blend_c = [0.97, 0.97, 1.0];
                        }
                    }
                }
            }
            if d.0.abs() > len * 20.0 + 6.0 || d.1.abs() > len * 12.0 + 10.0 {
                return (TR, false);
            }
            let rt = (-wd.1, wd.0);
            if obj.nav {
                // navigation lights: red port, green starboard, white tail strobe, red beacon
                let tip_r = iso_v((
                    (wd.0 * -0.15 + rt.0 * 0.46) * len,
                    (wd.1 * -0.15 + rt.1 * 0.46) * len,
                ));
                let tip_l = iso_v((
                    (wd.0 * -0.15 - rt.0 * 0.46) * len,
                    (wd.1 * -0.15 - rt.1 * 0.46) * len,
                ));
                if len2(d.0 - tip_r.0, d.1 - tip_r.1) < 0.8 {
                    return (p_col(R_NEONG, 4), true);
                }
                if len2(d.0 - tip_l.0, d.1 - tip_l.1) < 0.8 {
                    return (p_col(R_SIGR, 4), true);
                }
                let ft = gl_fract(wall * 1.1 + k as f32 * 0.37);
                let tail = iso_v((wd.0 * -0.52 * len, wd.1 * -0.52 * len));
                if ft < 0.07 && len2(d.0 - tail.0, d.1 - tail.1) < 0.9 {
                    return (p_col(R_LED, 4), true);
                }
                let beacon = iso_v((wd.0 * 0.05 * len, wd.1 * 0.05 * len));
                if gl_fract(wall * 0.9 + k as f32 * 0.21) < 0.12
                    && len2(d.0 - beacon.0, d.1 - beacon.1 - 1.0) < 0.8
                {
                    return (p_col(R_SIGR, 4), true);
                }
            }
            let landing = obj.alt <= 195.0 && obj.ph < 19.0;
            if landing {
                let nose = iso_v((wd.0 * 0.53 * len, wd.1 * 0.53 * len));
                if len2(d.0 - nose.0, d.1 - nose.1) < 1.3 {
                    return (p_col(R_LED, 4), true);
                }
            }
            (
                plane_full(d, wd, len, obj.liv_ramp, 0, 6.0 * len / 1.8),
                false,
            )
        }
        SkyKind::Birds => {
            // a flock: V formation or a loose wheeling group
            let n = (obj.count as usize).min(12);
            if d.0.abs() > 60.0 || d.1.abs() > 40.0 {
                return (TR, false);
            }
            let iv = iso_v((obj.hx, obj.hz));
            let ilen = len2(iv.0, iv.1).max(1e-5);
            let f = (iv.0 / ilen, iv.1 / ilen);
            let pp = (-f.1, f.0);
            let v = obj.vform;
            for i in 0..n {
                let off = if v {
                    let r = i.div_ceil(2) as f32;
                    let side = if (i & 1) == 1 { 1.0 } else { -1.0 };
                    (
                        -f.0 * r * 6.0 + pp.0 * side * r * 4.5,
                        -f.1 * r * 6.0
                            + pp.1 * side * r * 4.5
                            + (obj.ph * 1.3 + i as f32).sin() * 0.6,
                    )
                } else {
                    let a = i as f32 * 2.399 + obj.ph * 0.35;
                    let rr = 4.0 + 9.0 * gl_fract(i as f32 * 0.618);
                    (a.cos() * rr * 1.8, a.sin() * rr * 0.7)
                };
                let b = ((d.0 - off.0).floor() as i32, (d.1 - off.1).floor() as i32);
                if b.0.abs() > 2 || b.1.abs() > 1 {
                    continue;
                }
                let up = gl_fract(obj.ph * if v { 1.6 } else { 3.4 } + i as f32 * 0.37) < 0.5;
                if bird_pix(b, up) {
                    return (p_col(R_OUT, if dusk > 0.4 { 0 } else { 2 }), false);
                }
            }
            (TR, false)
        }
        SkyKind::Ufo => {
            // the UFO, with its tractor beam and a very surprised cow
            if obj.beam > 0.0 {
                let prog = obj.beam;
                let y = -d.1;
                if y > 2.0 && y < alt {
                    let w = 2.5 + (y / alt) * 7.0;
                    if d.0.abs() < w {
                        let inner = if d.0.abs() <= w - 1.0 { 1.0 } else { 0.0 };
                        let a = 0.30 + 0.08 * (y * 0.7 - wall * 9.0).sin() + 0.06 * inner;
                        if a > *blend_a {
                            *blend_a = a;
                            *blend_c = [0.70, 1.0, 0.82];
                        }
                    }
                    // the cow rises with the beam
                    let cc_y = -alt + 1.0 + (alt - 4.0) * smoothstep(0.05, 0.95, prog);
                    let q = (d.0.floor() as i32, (d.1 - cc_y).floor() as i32);
                    if prog < 0.96 {
                        if q.0.abs() <= 2 && (q.1 == 1 || q.1 == 2) {
                            let col = if (q.0 == 0 && q.1 == 2) || (q.0 == 1 && q.1 == 1) {
                                p_col(R_OUT, 0)
                            } else {
                                p_col(R_WHITE, 4)
                            };
                            return (col, false);
                        }
                        if q.0 == -3 && (q.1 == 1 || q.1 == 2) {
                            let col = if q.1 == 1 {
                                p_col(R_PINK, 3)
                            } else {
                                p_col(R_WHITE, 3)
                            };
                            return (col, false);
                        }
                        if (q.0 == -2 || q.0 == 2) && q.1 == 0 {
                            return (p_col(R_OUT, 1), false);
                        }
                    }
                }
            }
            if d.0.abs() > 11.0 || d.1 > 8.0 || d.1 < -4.0 {
                return (TR, false);
            }
            // rim lights chase round the hull
            for i in 0..7 {
                let th = i as f32 * (TAU / 7.0) + wall * 2.6;
                let lp = (8.4 * th.cos(), -0.4 + 1.4 * th.sin());
                if th.sin() < 0.15 && len2(d.0 - lp.0, d.1 - lp.1) < 0.85 {
                    let r = match i % 4 {
                        0 => R_NEON,
                        1 => R_NEONG,
                        2 => R_NEONC,
                        _ => R_LED,
                    };
                    return (p_col(r, 4), true);
                }
            }
            let ex = d.0 / 9.0;
            let ey = d.1 / 2.6;
            if ex * ex + ey * ey <= 1.0 {
                if (d.1 + 0.3).abs() < 0.5 {
                    return (p_col(R_METAL, 1), false);
                }
                let sh = if d.1 > 0.6 {
                    4
                } else if d.1 > -0.6 {
                    3
                } else {
                    2
                };
                return (p_col(R_METAL, sh), false);
            }
            if d.1 < -1.0 && d.1 > -2.4 && d.0.abs() < 3.6 {
                return (p_col(R_NEONC, 3), true);
            }
            let gx = d.0 / 4.3;
            let gy = (d.1 - 1.2) / 4.2;
            if d.1 > 1.2 && gx * gx + gy * gy <= 1.0 {
                let h = (d.0, d.1 - 2.8);
                if len2(h.0 + 0.7, h.1 - 0.3) < 0.55 || len2(h.0 - 0.7, h.1 - 0.3) < 0.55 {
                    return (p_col(R_OUT, 0), false);
                }
                if len2(h.0, h.1) < 1.7 && d.1 < 4.4 {
                    return (p_col(R_MINT, 3), false);
                }
                return (
                    p_col(R_GLASS2, if gx < -0.3 && gy > 0.3 { 4 } else { 3 }),
                    false,
                );
            }
            (TR, false)
        }
        SkyKind::Balloon => {
            // hot-air balloon: striped envelope, burner, basket
            if d.0.abs() > 9.0 || d.1 < -2.0 || d.1 > 19.0 {
                return (TR, false);
            }
            let e = (d.0, d.1 - 10.0);
            let yr = e.1 / 8.0;
            let hw = if e.1 > -5.0 {
                7.0 * (1.0 - yr * yr).max(0.0).sqrt()
            } else {
                2.2 + (e.1 + 8.5) * 1.0
            };
            if e.1 > -8.5 && e.1 < 8.0 && e.0.abs() < hw {
                let (c0, c1) = balloon_colours(obj.liv_ramp);
                let g = e.0 / hw.max(0.5);
                let gore = ((g + 1.0) * 3.0).floor() as i32;
                let mut sh = if g < -0.45 {
                    4
                } else if g < 0.35 {
                    3
                } else {
                    2
                };
                if e.1 < -6.5 {
                    sh -= 1;
                }
                return (p_col(if (gore & 1) == 0 { c0 } else { c1 }, sh), false);
            }
            if d.1 >= 0.0 && d.1 < 1.5 && d.0.abs() < 1.6 {
                return (p_col(R_WOOD, if d.0 < 0.0 { 3 } else { 2 }), false);
            }
            if d.1 >= 1.5 && d.1 < 2.5 && ((d.0 + 1.5).abs() < 0.5 || (d.0 - 1.5).abs() < 0.5) {
                return (p_col(R_OUT, 2), false);
            }
            if d.1 >= 1.5 && d.1 < 2.5 && d.0.abs() < 0.6 && gl_fract(wall * 0.37) < 0.18 {
                return (p_col(R_LIGHT, 4), true);
            }
            (TR, false)
        }
    }
}

// ---------------------------------------------------------------- easter egg: ghosts drift over cemeteries at night

pub fn ghost(ctx: &DrawCtx<'_>, p: (f32, f32)) -> [f32; 4] {
    if ctx.night < 0.55 {
        return [0.0; 4];
    }
    let gx = p.0.floor() as i32;
    let gy = (p.1 - 14.0).floor() as i32;
    let k = gx - 2 * gy;
    let m = -gx - 2 * gy;
    let c0 = (fdiv(k - 1, 32), fdiv(m - 2, 32));
    const OFF: [(i32, i32); 5] = [(0, 0), (1, 0), (0, 1), (-1, 0), (0, -1)];
    for &(ox, oz) in &OFF {
        let c = (c0.0 + ox, c0.1 + oz);
        let ci = ctx.cell_info(c.0, c.1);
        if ci.arch != A_CEMETERY && ci.arch != A_CHAPEL {
            continue;
        }
        let h = hsh2(c.0, c.1, 3301, ctx.cfg.seed);
        if u01(h) > 0.28 {
            continue;
        }
        let u = u01(pcg(h));
        let vis = smoothstep(0.25, 0.6, (ctx.wall * 0.23 + u * TAU).sin())
            * smoothstep(0.55, 0.8, ctx.night);
        if vis <= 0.0 {
            continue;
        }
        let cc = (16.0 * (c.0 - c.1) as f32, -8.0 * (c.0 + c.1 + 1) as f32);
        let gc = (
            cc.0 + 4.0 * (ctx.wall * 0.55 + u * 9.0).sin(),
            cc.1 + 13.0 + 2.5 * (ctx.wall * 1.7 + u * 5.0).sin(),
        );
        let e = (p.0 - gc.0, p.1 - gc.1);
        if e.0.abs() > 5.0 || e.1.abs() > 7.0 {
            continue;
        }
        let body = len2(e.0, e.1 - 1.8) < 3.3
            || (e.0.abs() < 3.3
                && e.1 < 1.8
                && e.1 > -3.6 + 0.9 * (e.0 * 2.0 + ctx.wall * 6.0).sin());
        if !body {
            continue;
        }
        if ((e.0 + 1.2).abs() < 0.6 || (e.0 - 1.2).abs() < 0.6) && e.1 > 1.6 && e.1 < 3.4 {
            return [0.08, 0.06, 0.16, vis];
        }
        if len2(e.0, e.1 - 0.3) < 0.75 {
            return [0.12, 0.08, 0.2, vis * 0.9];
        }
        return [0.86, 0.93, 1.0, vis * 0.72];
    }
    [0.0; 4]
}

// ---------------------------------------------------------------- street-lamp light at night

pub fn lamp_colour(st: u8, h: u32) -> [f32; 3] {
    if st == ST_CHINA {
        return [1.0, 0.46, 0.30]; // red paper lanterns
    }
    if st == ST_EURO || st == ST_XMAS || st == ST_PERSIA {
        return [1.0, 0.62, 0.26]; // gas-lamp amber
    }
    if st == ST_AFRICA {
        return [1.0, 0.50, 0.16]; // torches
    }
    if st == ST_TOKYO || st == ST_JPRURAL {
        return [0.78, 0.94, 1.0]; // cool LED
    }
    if st == ST_CYBER {
        return if (h & 1) == 0 {
            [0.30, 0.95, 1.0]
        } else {
            [1.0, 0.36, 0.72]
        };
    }
    [1.0, 0.82, 0.55] // warm white
}

/// One street lamp of road cell `c` (if it has one): `(pole_foot_world, head_offset_px, rgb)`.
pub fn lamp_of(ctx: &DrawCtx<'_>, c: (i32, i32)) -> Option<((f32, f32), (f32, f32), [f32; 3])> {
    let ci = ctx.cell_info(c.0, c.1);
    if ci.kind != K_ROAD || !ci.sidewalk {
        return None;
    }
    let dir = ci.road_dir;
    if dir != 1 && dir != 2 {
        return None;
    }
    if ctx.cell_impact_t(&ci) > ctx.time {
        return None;
    }
    let along = if dir == 1 { c.0 } else { c.1 };
    let (side0, side1) = if ci.avenue {
        (
            if ci.variant == 1 { 0.9 } else { -9.0 },
            if ci.variant == 0 { 7.1 } else { -9.0 },
        )
    } else {
        (0.9, 7.1)
    };
    let (ft, mut arm) = if (along & 1) == 0 {
        if side0 < 0.0 {
            return None;
        }
        (side0 - 0.2, 1.0f32)
    } else {
        if side1 < 0.0 {
            return None;
        }
        (side1 + 0.2, -1.0f32)
    };
    let lp = if dir == 1 {
        (c.0 as f32 + 1.0 - 4.0 / 8.0, c.1 as f32 + 1.0 - ft / 8.0)
    } else {
        (c.0 as f32 + 1.0 - ft / 8.0, c.1 as f32 + 1.0 - 4.0 / 8.0)
    };
    if dir == 2 {
        arm = -arm;
    }
    let head = match ci.style {
        ST_CHINA => (2.0 * arm, 8.5),
        ST_EURO | ST_XMAS | ST_PERSIA => (0.0, 11.5),
        ST_TOKYO | ST_JPRURAL => (2.0 * arm, 10.5),
        ST_AFRICA => (0.0, 7.5),
        ST_CYBER => (0.0, 12.5),
        _ => (2.5 * arm, 12.5),
    };
    let lc = lamp_colour(ci.style, hsh2(c.0, c.1, 1401, ctx.cfg.seed));
    Some((lp, head, lc))
}

/// The lantern on a post in some park cells (`drawPark` mode 1).
pub fn park_lamp_of(
    ctx: &DrawCtx<'_>,
    c: (i32, i32),
) -> Option<((f32, f32), (f32, f32), [f32; 3])> {
    let ci = ctx.cell_info(c.0, c.1);
    if ci.arch != A_PARK || ci.variant == 1 {
        return None;
    }
    if pcg(ci.seed ^ (261u32.wrapping_mul(0x85EB_CA6B))) % 4 != 1 {
        return None;
    }
    if ctx.cell_impact_t(&ci) > ctx.time {
        return None;
    }
    let lp = (c.0 as f32 + 1.0 - 1.0 / 8.0, c.1 as f32 + 1.0 - 5.0 / 8.0);
    let head = (0.0, 8.5);
    let lc = [1.0, 0.74, 0.40];
    Some((lp, head, lc))
}

/// Soft halo in the air around every lamp head near map pixel `p`.
pub fn lamp_halo(ctx: &DrawCtx<'_>, p: (f32, f32)) -> [f32; 3] {
    let gx = p.0.floor() as i32;
    let gy = (p.1 - 11.0).floor() as i32;
    let k = gx - 2 * gy;
    let m = -gx - 2 * gy;
    let c0 = (fdiv(k - 1, 32), fdiv(m - 2, 32));
    let mut acc = [0.0f32; 3];
    for dz in -1..=1 {
        for dx in -1..=1 {
            let cell = (c0.0 + dx, c0.1 + dz);
            for kind in 0..2 {
                let opt = if kind == 0 {
                    lamp_of(ctx, cell)
                } else {
                    park_lamp_of(ctx, cell)
                };
                if let Some((lp, hd, lc)) = opt {
                    let hs = (16.0 * (lp.0 - lp.1) + hd.0, -8.0 * (lp.0 + lp.1) + hd.1);
                    let dxp = p.0 - hs.0;
                    let dyp = (p.1 - hs.1) * 1.1;
                    let r2 = dxp * dxp + dyp * dyp;
                    if r2 > 400.0 {
                        continue;
                    }
                    let g = 0.55 * (-r2 / 7.0).exp()
                        + 0.30 * (-r2 / 45.0).exp()
                        + 0.16 * (-r2 / 170.0).exp();
                    acc[0] += lc[0] * g;
                    acc[1] += lc[1] * g;
                    acc[2] += lc[2] * g;
                }
            }
        }
    }
    acc
}

/// Strongest lamp pool at world point `w`: returns `(level 0..=2, rgb)`.
pub fn lamp_pool(ctx: &DrawCtx<'_>, w: (f32, f32), sp: (i32, i32)) -> (i32, [f32; 3]) {
    let mut lc = [0.0f32; 3];
    let c0 = (w.0.floor() as i32, w.1.floor() as i32);
    let mut best = 0.0f32;
    for dz in -1..=1 {
        for dx in -1..=1 {
            let c = (c0.0 + dx, c0.1 + dz);
            let ci = ctx.cell_info(c.0, c.1);
            if ci.kind != K_ROAD || !ci.sidewalk {
                continue;
            }
            let dir = ci.road_dir;
            if dir != 1 && dir != 2 {
                continue;
            }
            if ctx.cell_impact_t(&ci) > ctx.time {
                continue;
            }
            let along = if dir == 1 { c.0 } else { c.1 };
            let (side0, side1) = if ci.avenue {
                (
                    if ci.variant == 1 { 0.9 } else { -9.0 },
                    if ci.variant == 0 { 7.1 } else { -9.0 },
                )
            } else {
                (0.9, 7.1)
            };
            let ft = if (along & 1) == 0 {
                if side0 < 0.0 {
                    continue;
                }
                side0 + 0.6
            } else {
                if side1 < 0.0 {
                    continue;
                }
                side1 - 0.6
            };
            let lp = if dir == 1 {
                (c.0 as f32 + 1.0 - 4.0 / 8.0, c.1 as f32 + 1.0 - ft / 8.0)
            } else {
                (c.0 as f32 + 1.0 - ft / 8.0, c.1 as f32 + 1.0 - 4.0 / 8.0)
            };
            let intensity = 1.0 - len2(w.0 - lp.0, w.1 - lp.1) / 0.72;
            if intensity > best {
                best = intensity;
                lc = lamp_colour(ci.style, hsh2(c.0, c.1, 1401, ctx.cfg.seed));
            }
        }
    }
    for dz in -1..=1 {
        for dx in -1..=1 {
            if let Some((plp, _, plc)) = park_lamp_of(ctx, (c0.0 + dx, c0.1 + dz)) {
                let intensity = 1.0 - len2(w.0 - plp.0, w.1 - plp.1) / 0.6;
                if intensity > best {
                    best = intensity;
                    lc = plc;
                }
            }
        }
    }
    if best > 0.58 {
        return (2, lc);
    }
    if best > 0.24 {
        return (1, lc);
    }
    if best > 0.04 && bayer4(sp.0, sp.1) < (best - 0.04) / 0.20 {
        return (1, lc);
    }
    (0, lc)
}

/// Drifting cloud shadow test at world-pixel `(sx, sy)`.
#[inline]
pub fn cloud_shadow_darkens(ctx: &DrawCtx<'_>, sx: i32, sy: i32, cloud: f32) -> bool {
    if cloud <= 0.01 {
        return false;
    }
    let k = sx - 2 * sy;
    let m = -sx - 2 * sy;
    let wx = (k as f32 - 0.5) / 32.0;
    let wz = (m as f32 - 1.5) / 32.0;
    let cl = vnoise(
        (wx + ctx.wall * 0.35) * 0.09,
        (wz + ctx.wall * 0.12) * 0.09,
        901,
        ctx.cfg.seed,
    ) * 0.65
        + vnoise((wx + ctx.wall * 0.5) * 0.25, wz * 0.25, 902, ctx.cfg.seed) * 0.35;
    let dith = (((((sx & 3) * 4 + (sy & 3)) * 7) % 16) as f32 / 16.0 - 0.5) * 0.05;
    let thr = 0.78 - cloud * 0.22 + dith;
    cl > thr
}

// ---------------------------------------------------------------- full-frame composite passes

/// Merged per-pixel scene buffers (origin bottom-left, `y` up, row-major `y * w + x`).
pub struct SceneBuffers<'a> {
    pub w: usize,
    pub h: usize,
    /// Raw palette indices (`0..315`).
    pub col: &'a [i32],
    /// Depth value (`1` = ground, `> 1` = sprite, `0` = empty).
    pub depth: &'a [u16],
    /// Bitflags (`FLAG_WATER`, `FLAG_BEAM_LV1`, `FLAG_BEAM_LV2`).
    pub flags: &'a [u8],
}

#[inline]
fn lookup_rgb(pal: &PaletteTables, palette_rgba: &[[u8; 4]; 256], raw_col: i32) -> [f32; 3] {
    let idx = pal.remap_raw(raw_col) as usize;
    let px = palette_rgba[idx];
    [
        px[0] as f32 / 255.0,
        px[1] as f32 / 255.0,
        px[2] as f32 / 255.0,
    ]
}

/// 1:1 port of `composite.frag`'s `main()`, writing linear/sRGB `[r, g, b, em]`
/// per pixel (where `em` is emission in `0..=1`).
#[allow(clippy::too_many_arguments)]
pub fn composite_frame_rgba(
    ctx: &DrawCtx<'_>,
    bufs: &SceneBuffers<'_>,
    cam: (i32, i32),
    sky: &[SkyObj],
    cloud: f32,
    reflections: bool,
    pal: &PaletteTables,
    palette_rgba: &[[u8; 4]; 256],
    out_rgba: &mut [[f32; 4]],
) {
    let w = bufs.w;
    let h = bufs.h;
    debug_assert_eq!(out_rgba.len(), w * h);

    const HAZE_DAY: [f32; 3] = [0.72, 0.82, 0.95];
    const HAZE_DUSK: [f32; 3] = [0.98, 0.62, 0.45];
    const HAZE_DAWN: [f32; 3] = [0.98, 0.80, 0.70];
    const HAZE_NIGHT: [f32; 3] = [0.10, 0.12, 0.25];
    let mut haze = mix3(HAZE_DAY, HAZE_DAWN, ctx.dawn);
    haze = mix3(haze, HAZE_DUSK, ctx.dusk);
    haze = mix3(haze, HAZE_NIGHT, ctx.night);
    let night_lamp_k = smoothstep(0.3, 0.8, ctx.night);
    let night_halo_k = smoothstep(0.3, 0.85, ctx.night) * 0.85;

    for py in 0..h {
        let sy = py as i32 + cam.1;
        let hy = py as f32 / h.max(1) as f32;
        let hk = smoothstep(0.35, 1.0, hy)
            * (0.10 + 0.10 * ctx.dusk.max(ctx.dawn))
            * (1.0 - 0.5 * ctx.night);
        let row = py * w;
        for px in 0..w {
            let idx = row + px;
            let sx = px as i32 + cam.0;
            let sp = (sx, sy);
            let mut col = bufs.col[idx];
            let depth = bufs.depth[idx];
            let flags = bufs.flags[idx];
            let ramp = (col.max(0) / 5) as usize;
            let water = (flags & FLAG_WATER) != 0 && depth == 1;

            // drifting cloud shadows
            if cloud > 0.01 && !emissive_ramp(ramp) && cloud_shadow_darkens(ctx, sx, sy, cloud) {
                col = darker(col);
            }

            let p = (sx as f32 + 0.5, sy as f32 + 0.5);
            if !sky.is_empty() && !emissive_ramp(ramp) {
                let sh = sky_shadow(sky, ctx.shadow, p, sp);
                for n in 0..2 {
                    if n < sh {
                        col = darker(col);
                    }
                }
            }

            // street lamps light the ground (and, more faintly, whatever stands on it)
            let mut lamp_lv = 0;
            let mut lamp_c = [0.0f32; 3];
            let mut beam_px = false;
            if ctx.night > 0.3 && !emissive_ramp(ramp) {
                let k = sx - 2 * sy;
                let m = -sx - 2 * sy;
                let wp = ((k as f32 - 0.5) / 32.0, (m as f32 - 1.5) / 32.0);
                let (lv, lc) = lamp_pool(ctx, wp, sp);
                lamp_lv = lv;
                lamp_c = lc;
                // headlight beams marked by program 0 on the road ahead of each car
                if (flags & FLAG_BEAM_LV1) != 0 && depth == 1 {
                    let bl = if (flags & FLAG_BEAM_LV2) != 0 { 2 } else { 1 };
                    if bl > lamp_lv {
                        lamp_lv = bl;
                        lamp_c = [1.0, 0.93, 0.78];
                        beam_px = true;
                    }
                }
                if depth > 1 {
                    lamp_lv = lamp_lv.min(1);
                }
                for n in 0..2 {
                    if n < lamp_lv {
                        col = lighter(col);
                    }
                }
            }

            let mut rgb = lookup_rgb(pal, palette_rgba, col);
            if lamp_lv > 0 {
                let k = (if lamp_lv == 2 { 0.78 } else { 0.42 }) * night_lamp_k;
                let add = if beam_px { 0.09 } else { 0.03 };
                let lit = [
                    (rgb[0] * lamp_c[0] * 1.6 + lamp_c[0] * add).min(1.0),
                    (rgb[1] * lamp_c[1] * 1.6 + lamp_c[1] * add).min(1.0),
                    (rgb[2] * lamp_c[2] * 1.6 + lamp_c[2] * add).min(1.0),
                ];
                rgb = mix3(rgb, lit, k);
            }

            // water reflections: mirror what stands on the far bank about the waterline
            if water && reflections {
                let mut up = 0usize;
                for n in 1..=28 {
                    let ny = (py + n).min(h - 1);
                    let qidx = ny * w + px;
                    if !((bufs.flags[qidx] & FLAG_WATER) != 0 && bufs.depth[qidx] == 1) {
                        up = n;
                        break;
                    }
                }
                if up > 0 {
                    let wob = (sy as f32 * 0.9 + ctx.wall * 2.3).sin() * 0.8
                        + (sy as f32 * 0.37 - ctx.wall * 1.3).sin() * 0.6;
                    let src_x = (px as i32 + wob.round() as i32).clamp(0, w as i32 - 1) as usize;
                    let src_y = (py + 2 * up - 1).min(h - 1);
                    let ridx = src_y * w + src_x;
                    if bufs.depth[ridx] > 0 {
                        let rc = lookup_rgb(pal, palette_rgba, bufs.col[ridx]);
                        let k = 0.42 * (1.0 - up as f32 / 32.0);
                        rgb = mix3(rgb, [rc[0] * 0.82, rc[1] * 0.9, rc[2]], k);
                    }
                }
            }

            // emission: lamps, windows, neon
            let mut em = 0.0f32;
            if emissive_ramp(ramp) {
                let sh = col - ramp as i32 * 5;
                em = ((0.15 + 0.85 * ctx.night) * (0.40 + 0.15 * sh as f32)).clamp(0.0, 1.0);
            }

            // time-of-day haze toward the top of the screen (aerial perspective)
            if em < 0.05 {
                rgb = mix3(rgb, haze, hk);
            }

            // lamp halos glow in the air over everything at street level
            if ctx.night > 0.3 {
                let halo = lamp_halo(ctx, p);
                rgb[0] += halo[0] * night_halo_k;
                rgb[1] += halo[1] * night_halo_k;
                rgb[2] += halo[2] * night_halo_k;
            }

            // ghosts (night), then everything in the air, highest last
            let gh = ghost(ctx, p);
            if gh[3] > 0.0 {
                rgb = mix3(rgb, [gh[0], gh[1], gh[2]], gh[3]);
                em = em.max(0.45 * gh[3]);
            }

            let mut b_a = 0.0f32;
            let mut b_c = [1.0f32; 3];
            let mut sc = TR;
            let mut s_em = false;
            let mut s_alt = 0.0f32;
            for (k, obj) in sky.iter().take(12).enumerate() {
                let (c, e) = sky_obj(obj, k, ctx.wall, ctx.dusk, p, sp, &mut b_a, &mut b_c);
                if c >= 0 {
                    sc = c;
                    s_em = e;
                    s_alt = obj.alt;
                }
            }
            if b_a > 0.0 {
                rgb = mix3(rgb, b_c, b_a);
                if b_c[1] > 0.99 && b_c[0] < 0.8 {
                    em = em.max(0.35 * b_a);
                }
            }
            if sc >= 0 {
                rgb = lookup_rgb(pal, palette_rgba, sc);
                em = if s_em { 0.9 } else { 0.0 };
                // aerial perspective: high flyers sit a little into the haze
                if !s_em {
                    rgb = mix3(rgb, haze, hk * 0.5 + smoothstep(150.0, 320.0, s_alt) * 0.28);
                }
            }

            out_rgba[idx] = [rgb[0], rgb[1], rgb[2], em];
        }
    }
}

#[inline]
fn sky_shadow_bbox(obj: &SkyObj, shadow: f32) -> Option<(i32, i32, i32, i32)> {
    let alt = obj.alt;
    if alt > 170.0 || matches!(obj.kind, SkyKind::Birds) {
        return None;
    }
    let sx = obj.gx + 2.0 + alt * shadow;
    let sy = obj.gy - 1.0;
    let (rx, ry) = match obj.kind {
        SkyKind::Liner => (49.0, 31.0),
        SkyKind::Ufo => (10.0, 5.0),
        SkyKind::Balloon => (8.0, 5.0),
        SkyKind::Birds => return None,
    };
    Some((
        (sx - rx).floor() as i32,
        (sx + rx).ceil() as i32,
        (sy - ry).floor() as i32,
        (sy + ry).ceil() as i32,
    ))
}

#[inline]
fn sky_obj_bbox(obj: &SkyObj) -> (i32, i32, i32, i32) {
    let cx = obj.gx;
    let cy = obj.gy + obj.alt;
    match obj.kind {
        SkyKind::Liner => {
            let len = liner_len(obj);
            let rx = len * 20.0 + 8.0;
            let ry = len * 12.0 + 12.0;
            let mut x0 = cx - rx;
            let mut x1 = cx + rx;
            let mut y0 = cy - ry;
            let mut y1 = cy + ry;
            if obj.trail {
                let fv_raw = iso_v((obj.hx, obj.hz));
                let fv = (fv_raw.0 * len, fv_raw.1 * len);
                let flen = len2(fv.0, fv.1).max(1e-5);
                let nx = fv.0 / flen;
                let ny = fv.1 / flen;
                let tx = cx - nx * (175.0 + flen * 0.35);
                let ty = cy - ny * (175.0 + flen * 0.35);
                x0 = x0.min(tx - 16.0);
                x1 = x1.max(tx + 16.0);
                y0 = y0.min(ty - 16.0);
                y1 = y1.max(ty + 16.0);
            }
            (
                x0.floor() as i32,
                x1.ceil() as i32,
                y0.floor() as i32,
                y1.ceil() as i32,
            )
        }
        SkyKind::Birds => (
            (cx - 61.0).floor() as i32,
            (cx + 61.0).ceil() as i32,
            (cy - 41.0).floor() as i32,
            (cy + 41.0).ceil() as i32,
        ),
        SkyKind::Balloon => (
            (cx - 10.0).floor() as i32,
            (cx + 10.0).ceil() as i32,
            (cy - 3.0).floor() as i32,
            (cy + 20.0).ceil() as i32,
        ),
        SkyKind::Ufo => {
            let y0 = if obj.beam > 0.0 {
                obj.gy - 2.0
            } else {
                cy - 5.0
            };
            (
                (cx - 12.0).floor() as i32,
                (cx + 12.0).ceil() as i32,
                y0.floor() as i32,
                (cy + 9.0).ceil() as i32,
            )
        }
    }
}

#[inline]
fn stamp_lamp_pool(
    lp: (f32, f32),
    radius: f32,
    cam: (i32, i32),
    w: usize,
    h: usize,
    lamp_lv: &mut [u8],
) {
    let cx = 16.0 * (lp.0 - lp.1);
    let cy = -8.0 * (lp.0 + lp.1);
    let rx = (16.0 * radius * 1.45).ceil() as i32;
    let ry = (8.0 * radius * 1.45).ceil() as i32;
    let px0 = (cx.floor() as i32 - rx - cam.0).max(0);
    let px1 = (cx.ceil() as i32 + rx - cam.0).min(w as i32 - 1);
    let py0 = (cy.floor() as i32 - ry - cam.1).max(0);
    let py1 = (cy.ceil() as i32 + ry - cam.1).min(h as i32 - 1);
    if px0 > px1 || py0 > py1 {
        return;
    }
    let inv_r = 1.0 / radius;
    for py in py0..=py1 {
        let sy = py + cam.1;
        let row = py as usize * w;
        for px in px0..=px1 {
            let sx = px + cam.0;
            let k = sx - 2 * sy;
            let m = -sx - 2 * sy;
            let wx = (k as f32 - 0.5) / 32.0;
            let wz = (m as f32 - 1.5) / 32.0;
            let intensity = 1.0 - len2(wx - lp.0, wz - lp.1) * inv_r;
            if intensity <= 0.04 {
                continue;
            }
            let lv = if intensity > 0.58 {
                2u8
            } else if intensity > 0.24 || bayer4(sx, sy) < (intensity - 0.04) / 0.20 {
                1u8
            } else {
                0u8
            };
            if lv > 0 {
                let idx = row + px as usize;
                if lv > lamp_lv[idx] {
                    lamp_lv[idx] = lv;
                }
            }
        }
    }
}

fn build_lamp_lv_buffer(
    ctx: &DrawCtx<'_>,
    cam: (i32, i32),
    w: usize,
    h: usize,
    lamp_lv: &mut [u8],
) {
    lamp_lv.fill(0);
    let wi = w as i32;
    let hi = h as i32;
    let corners = [
        (cam.0, cam.1),
        (cam.0 + wi, cam.1),
        (cam.0, cam.1 + hi),
        (cam.0 + wi, cam.1 + hi),
    ];
    let (mut min_i, mut max_i, mut min_j, mut max_j) = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
    for (sx, sy) in corners {
        let i = fdiv(sx - 2 * sy, 32);
        let j = fdiv(-sx - 2 * sy, 32);
        min_i = min_i.min(i);
        max_i = max_i.max(i);
        min_j = min_j.min(j);
        max_j = max_j.max(j);
    }
    // Diamond-cull to cells whose lamp pool (max reach ±34 px in x, ±26 px
    // below / ±10 px above the cell) can overlap the viewport.
    let s_lo = fdiv(-2 * (cam.1 + hi), 16) - 4;
    let s_hi = fdiv(-2 * cam.1, 16) + 2;
    let d_lo = fdiv(cam.0, 16) - 3;
    let d_hi = fdiv(cam.0 + wi, 16) + 3;
    for j in (min_j - 2)..=(max_j + 2) {
        for i in (min_i - 2)..=(max_i + 2) {
            let s = i + j;
            let d = i - j;
            if s < s_lo || s > s_hi || d < d_lo || d > d_hi {
                continue;
            }
            let ci = ctx.cell_info(i, j);
            if ci.kind == K_ROAD && ci.sidewalk {
                let dir = ci.road_dir;
                if (dir == 1 || dir == 2) && ctx.cell_impact_t(&ci) <= ctx.time {
                    let along = if dir == 1 { i } else { j };
                    let (side0, side1) = if ci.avenue {
                        (
                            if ci.variant == 1 { 0.9 } else { -9.0 },
                            if ci.variant == 0 { 7.1 } else { -9.0 },
                        )
                    } else {
                        (0.9, 7.1)
                    };
                    let ft_opt = if (along & 1) == 0 {
                        if side0 >= 0.0 {
                            Some(side0 + 0.6)
                        } else {
                            None
                        }
                    } else if side1 >= 0.0 {
                        Some(side1 - 0.6)
                    } else {
                        None
                    };
                    if let Some(ft) = ft_opt {
                        let lp = if dir == 1 {
                            (i as f32 + 1.0 - 4.0 / 8.0, j as f32 + 1.0 - ft / 8.0)
                        } else {
                            (i as f32 + 1.0 - ft / 8.0, j as f32 + 1.0 - 4.0 / 8.0)
                        };
                        stamp_lamp_pool(lp, 0.72, cam, w, h, lamp_lv);
                    }
                }
            } else if let Some((plp, _, _)) = park_lamp_of(ctx, (i, j)) {
                stamp_lamp_pool(plp, 0.6, cam, w, h, lamp_lv);
            }
        }
    }
}

fn build_cloud_grid(
    ctx: &DrawCtx<'_>,
    cam: (i32, i32),
    w: usize,
    h: usize,
    grid: &mut Vec<f32>,
) -> usize {
    let gw = w / 4 + 2;
    let gh = h / 4 + 2;
    grid.resize(gw * gh, 0.0);
    for gy in 0..gh {
        let sy = cam.1 + (gy * 4) as i32;
        let row = gy * gw;
        for gx in 0..gw {
            let sx = cam.0 + (gx * 4) as i32;
            let k = sx - 2 * sy;
            let m = -sx - 2 * sy;
            let wx = (k as f32 - 0.5) / 32.0;
            let wz = (m as f32 - 1.5) / 32.0;
            grid[row + gx] = vnoise(
                (wx + ctx.wall * 0.35) * 0.09,
                (wz + ctx.wall * 0.12) * 0.09,
                901,
                ctx.cfg.seed,
            ) * 0.65
                + vnoise((wx + ctx.wall * 0.5) * 0.25, wz * 0.25, 902, ctx.cfg.seed) * 0.35;
        }
    }
    gw
}

#[inline]
fn sample_cloud_grid(
    grid: &[f32],
    gw: usize,
    px: usize,
    py: usize,
    sx: i32,
    sy: i32,
    cloud: f32,
) -> bool {
    let gx = px >> 2;
    let gy = py >> 2;
    let fx = (px & 3) as f32 * 0.25;
    let fy = (py & 3) as f32 * 0.25;
    let r0 = gy * gw + gx;
    let r1 = r0 + gw;
    let a = grid[r0] + (grid[r0 + 1] - grid[r0]) * fx;
    let b = grid[r1] + (grid[r1 + 1] - grid[r1]) * fx;
    let cl = a + (b - a) * fy;
    let dith = (((((sx & 3) * 4 + (sy & 3)) * 7) % 16) as f32 / 16.0 - 0.5) * 0.05;
    cl > 0.78 - cloud * 0.22 + dith
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn shade_base_pixel<const HAS_SKY_SH: bool>(
    ctx: &DrawCtx<'_>,
    bufs: &SceneBuffers<'_>,
    px: usize,
    py: usize,
    sx: i32,
    sy: i32,
    cloud: f32,
    reflections: bool,
    sky_sh: i32,
    lamp_lv_buf: &[u8],
    cloud_grid: &[f32],
    cloud_gw: usize,
) -> i32 {
    let w = bufs.w;
    let h = bufs.h;
    let idx = py * w + px;
    let sp = (sx, sy);
    let mut col = bufs.col[idx];
    let depth = bufs.depth[idx];
    let flags = bufs.flags[idx];
    let emissive = emissive_col(col);
    let water = (flags & FLAG_WATER) != 0 && depth == 1;

    if cloud > 0.01 && !emissive && sample_cloud_grid(cloud_grid, cloud_gw, px, py, sx, sy, cloud) {
        col = darker(col);
    }
    if HAS_SKY_SH && sky_sh > 0 && !emissive {
        for n in 0..2 {
            if n < sky_sh {
                col = darker(col);
            }
        }
    }
    if ctx.night > 0.3 && !emissive {
        let mut lamp_lv = lamp_lv_buf[idx] as i32;
        if (flags & FLAG_BEAM_LV1) != 0 && depth == 1 {
            let bl = if (flags & FLAG_BEAM_LV2) != 0 { 2 } else { 1 };
            lamp_lv = lamp_lv.max(bl);
        }
        if depth > 1 {
            lamp_lv = lamp_lv.min(1);
        }
        for n in 0..2 {
            if n < lamp_lv {
                col = lighter(col);
            }
        }
    }
    if water && reflections {
        let mut up = 0usize;
        for n in 1..=28 {
            let ny = (py + n).min(h - 1);
            let qidx = ny * w + px;
            if !((bufs.flags[qidx] & FLAG_WATER) != 0 && bufs.depth[qidx] == 1) {
                up = n;
                break;
            }
        }
        if up > 0 {
            let wob = (sy as f32 * 0.9 + ctx.wall * 2.3).sin() * 0.8
                + (sy as f32 * 0.37 - ctx.wall * 1.3).sin() * 0.6;
            let src_x = (px as i32 + wob.round() as i32).clamp(0, w as i32 - 1) as usize;
            let src_y = (py + 2 * up - 1).min(h - 1);
            let ridx = src_y * w + src_x;
            if bufs.depth[ridx] > 0 {
                let k = 0.42 * (1.0 - up as f32 / 32.0);
                if bayer4(sp.0, sp.1) < k {
                    let rc = bufs.col[ridx];
                    let r_ramp = (rc.max(0) / 5) as usize;
                    if emissive_ramp(r_ramp) {
                        col = rc;
                    } else if r_ramp == R_OUT || r_ramp == R_ASPH || shade_of(rc) <= 2 {
                        col = p_col(R_WATER, 1);
                    } else {
                        col = darker(rc);
                    }
                }
            }
        }
    }
    col
}

/// Fast indexed-palette composite pass for the 256-color `CpuSurface` pipeline.
///
/// Applies cloud shadows, sky shadows, street-lamp/headlight lighting steps,
/// dithered water reflections, night cemetery ghosts, and sky objects (including
/// contrails and UFO tractor beam) directly into `out_idx` (`0..255`).
/// Sky shadows, sky objects, and cemetery ghosts are tightly bbox-culled for
/// lossless O(bbox) cost instead of scanning every screen pixel.
#[allow(clippy::too_many_arguments)]
pub fn composite_frame_indexed(
    ctx: &DrawCtx<'_>,
    bufs: &SceneBuffers<'_>,
    cam: (i32, i32),
    sky: &[SkyObj],
    cloud: f32,
    reflections: bool,
    pal: &PaletteTables,
    lamp_lv: &mut [u8],
    cloud_grid: &mut Vec<f32>,
    out_idx: &mut [u8],
) {
    let w = bufs.w;
    let h = bufs.h;
    let wi = w as i32;
    let hi = h as i32;
    debug_assert_eq!(out_idx.len(), w * h);
    debug_assert_eq!(lamp_lv.len(), w * h);

    if ctx.night > 0.3 {
        build_lamp_lv_buffer(ctx, cam, w, h, lamp_lv);
    }
    let cloud_gw = if cloud > 0.01 {
        build_cloud_grid(ctx, cam, w, h, cloud_grid)
    } else {
        0
    };

    // Pass 1: full-screen base shading (fast path when daytime + no clouds + no reflections).
    if cloud <= 0.01 && ctx.night <= 0.3 && !reflections {
        for (dst, &c) in out_idx.iter_mut().zip(bufs.col.iter()) {
            *dst = pal.remap_raw(c);
        }
    } else {
        for py in 0..h {
            let sy = py as i32 + cam.1;
            let row = py * w;
            for px in 0..w {
                let sx = px as i32 + cam.0;
                let col = shade_base_pixel::<false>(
                    ctx,
                    bufs,
                    px,
                    py,
                    sx,
                    sy,
                    cloud,
                    reflections,
                    0,
                    lamp_lv,
                    cloud_grid,
                    cloud_gw,
                );
                out_idx[row + px] = pal.remap_raw(col);
            }
        }
    }

    // Pass 2: bbox-culled airborne object shadows (`sky_shadow`).
    let sky_slice = &sky[..sky.len().min(12)];
    for obj in sky_slice {
        if let Some((x0, x1, y0, y1)) = sky_shadow_bbox(obj, ctx.shadow) {
            let px0 = (x0 - cam.0).max(0);
            let px1 = (x1 - cam.0).min(wi - 1);
            let py0 = (y0 - cam.1).max(0);
            let py1 = (y1 - cam.1).min(hi - 1);
            if px0 > px1 || py0 > py1 {
                continue;
            }
            for py in py0..=py1 {
                let sy = py + cam.1;
                let row = py as usize * w;
                for px in px0..=px1 {
                    let sx = px + cam.0;
                    let p = (sx as f32 + 0.5, sy as f32 + 0.5);
                    let sh = sky_shadow(sky_slice, ctx.shadow, p, (sx, sy));
                    if sh > 0 {
                        let col = shade_base_pixel::<true>(
                            ctx,
                            bufs,
                            px as usize,
                            py as usize,
                            sx,
                            sy,
                            cloud,
                            reflections,
                            sh,
                            lamp_lv,
                            cloud_grid,
                            cloud_gw,
                        );
                        out_idx[row + px as usize] = pal.remap_raw(col);
                    }
                }
            }
        }
    }

    // Pass 3: bbox-culled night cemetery ghosts.
    if ctx.night >= 0.55 {
        let corners = [
            (cam.0, cam.1),
            (cam.0 + wi, cam.1),
            (cam.0, cam.1 + hi),
            (cam.0 + wi, cam.1 + hi),
        ];
        let (mut min_i, mut max_i, mut min_j, mut max_j) = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
        for (sx, sy) in corners {
            let i = fdiv(sx - 2 * sy, 32);
            let j = fdiv(-sx - 2 * sy, 32);
            min_i = min_i.min(i);
            max_i = max_i.max(i);
            min_j = min_j.min(j);
            max_j = max_j.max(j);
        }
        for j in (min_j - 2)..=(max_j + 2) {
            for i in (min_i - 2)..=(max_i + 2) {
                let ci = ctx.cell_info(i, j);
                if ci.arch != A_CEMETERY && ci.arch != A_CHAPEL {
                    continue;
                }
                let h_val = hsh2(i, j, 3301, ctx.cfg.seed);
                if u01(h_val) > 0.28 {
                    continue;
                }
                let u = u01(pcg(h_val));
                let vis = smoothstep(0.25, 0.6, (ctx.wall * 0.23 + u * TAU).sin())
                    * smoothstep(0.55, 0.8, ctx.night);
                if vis <= 0.0 {
                    continue;
                }
                let cc = (16.0 * (i - j) as f32, -8.0 * (i + j + 1) as f32);
                let gc = (
                    cc.0 + 4.0 * (ctx.wall * 0.55 + u * 9.0).sin(),
                    cc.1 + 13.0 + 2.5 * (ctx.wall * 1.7 + u * 5.0).sin(),
                );
                let px0 = ((gc.0 - 6.0).floor() as i32 - cam.0).max(0);
                let px1 = ((gc.0 + 6.0).ceil() as i32 - cam.0).min(wi - 1);
                let py0 = ((gc.1 - 8.0).floor() as i32 - cam.1).max(0);
                let py1 = ((gc.1 + 8.0).ceil() as i32 - cam.1).min(hi - 1);
                for py in py0..=py1 {
                    let sy = py + cam.1;
                    let row = py as usize * w;
                    for px in px0..=px1 {
                        let sx = px + cam.0;
                        let gh = ghost(ctx, (sx as f32 + 0.5, sy as f32 + 0.5));
                        if gh[3] > 0.0 && bayer4(sx, sy) < gh[3] {
                            let col = if gh[0] < 0.2 {
                                p_col(R_OUT, 0)
                            } else {
                                p_col(R_LED, 4)
                            };
                            out_idx[row + px as usize] = pal.remap_raw(col);
                        }
                    }
                }
            }
        }
    }

    // Pass 4: bbox-culled flying objects + contrails / tractor beam (in altitude order).
    for (k, obj) in sky_slice.iter().enumerate() {
        let (x0, x1, y0, y1) = sky_obj_bbox(obj);
        let px0 = (x0 - cam.0).max(0);
        let px1 = (x1 - cam.0).min(wi - 1);
        let py0 = (y0 - cam.1).max(0);
        let py1 = (y1 - cam.1).min(hi - 1);
        if px0 > px1 || py0 > py1 {
            continue;
        }
        for py in py0..=py1 {
            let sy = py + cam.1;
            let row = py as usize * w;
            for px in px0..=px1 {
                let sx = px + cam.0;
                let p = (sx as f32 + 0.5, sy as f32 + 0.5);
                let mut b_a = 0.0f32;
                let mut b_c = [1.0f32; 3];
                let (sc, _) = sky_obj(obj, k, ctx.wall, ctx.dusk, p, (sx, sy), &mut b_a, &mut b_c);
                if b_a > 0.0 && bayer4(sx, sy) < b_a {
                    let col = if b_c[1] > 0.99 && b_c[0] < 0.8 {
                        p_col(R_NEONG, 3)
                    } else {
                        p_col(R_WHITE, 4)
                    };
                    out_idx[row + px as usize] = pal.remap_raw(col);
                }
                if sc >= 0 {
                    out_idx[row + px as usize] = pal.remap_raw(sc);
                }
            }
        }
    }
}
