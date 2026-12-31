#![allow(dead_code, clippy::type_complexity)]
//! Pixel-space composite over the merged scene buffers, in RGB:
//! - drifting cloud shadows and airborne object shadows
//! - street-lamp, park-lantern and shop-front light pools, vehicle headlight beams
//! - water reflections with animated sine wobble
//! - windows, neon, signs and car lights lighting the surfaces round them
//! - time-of-day aerial perspective haze
//! - the halo round every lamp head
//! - night cemetery ghosts
//! - flying objects (airliners with contrails & nav/landing lights, bird flocks,
//!   hot-air balloons, and UFO with tractor beam & rising cow)
//!
//! The light map comes first: every light-emitting pixel in its own colour.
//! The glow spread from it decides how the surfaces round each light are lit.

use std::f32::consts::TAU;

use fearless_simd::{Level, dispatch, prelude::*};

use super::glow::{Glow, SIGMA_GHOST, sigma_index};
use super::light::{PoolMap, build_lamp_halos, build_lamp_head_mask, build_lamp_pools, pool_level};
use super::palette::*;
use super::parallel::ThreadPool;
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
pub const fn emissive_ramp(r: usize) -> bool {
    r == R_LIGHT || r == R_NEON || r == R_NEONC || r == R_NEONG || r == R_SIGR || r == R_LED
}

/// Ramp, shade and emissive flag of every palette index, so the per-pixel
/// loops never divide by 5.
const RAMP_OF: [u8; PALETTE_LEN] = {
    let mut t = [0; PALETTE_LEN];
    let mut i = 0;
    while i < PALETTE_LEN {
        t[i] = (i / 5) as u8;
        i += 1;
    }
    t
};
const SHADE_OF: [u8; PALETTE_LEN] = {
    let mut t = [0; PALETTE_LEN];
    let mut i = 0;
    while i < PALETTE_LEN {
        t[i] = (i % 5) as u8;
        i += 1;
    }
    t
};
const EMISSIVE_OF: [bool; PALETTE_LEN] = {
    let mut t = [false; PALETTE_LEN];
    let mut i = 0;
    while i < PALETTE_LEN {
        t[i] = emissive_ramp(i / 5);
        i += 1;
    }
    t
};

#[inline]
pub fn iso_v(w: (f32, f32)) -> (f32, f32) {
    (16.0 * (w.0 - w.1), -8.0 * (w.0 + w.1))
}

/// Size of a plane with a propeller, in the measure of [`plane_shape`].
const PROPELLER_LEN: f32 = 1.35;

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
            SkyKind::Propeller => plane_shape(d, (obj.hx, obj.hz), PROPELLER_LEN, 0, 1) >= 0,
            SkyKind::Airship => airship_shape(d, (obj.hx, obj.hz), 0) >= 0,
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
        SkyKind::Propeller => {
            let wd = (obj.hx, obj.hz);
            if d.0.abs() > 26.0 || d.1.abs() > 18.0 {
                return (TR, false);
            }
            let at = |ahead: f32, aside: f32| {
                iso_v((
                    (wd.0 * ahead - wd.1 * aside) * PROPELLER_LEN,
                    (wd.1 * ahead + wd.0 * aside) * PROPELLER_LEN,
                ))
            };
            let near = |q: (f32, f32), r: f32| len2(d.0 - q.0, d.1 - q.1) < r;
            if obj.nav {
                if near(at(0.115, 0.5), 0.8) {
                    return (p_col(R_NEONG, 4), true);
                }
                if near(at(0.115, -0.5), 0.8) {
                    return (p_col(R_SIGR, 4), true);
                }
            }
            // The blades turn too fast to see: a pale disc with a blade that flickers in it.
            let turn = gl_fract(wall * 7.3 + k as f32 * 0.31) * TAU;
            let blade = 0.2 * turn.sin();
            if seg_d(d, at(0.5, -blade), at(0.5, blade)) < 0.6 {
                return (p_col(R_OUT, 2), false);
            }
            if 0.45 > *blend_a && seg_d(d, at(0.5, -0.2), at(0.5, 0.2)) < 1.2 {
                *blend_a = 0.45;
                *blend_c = [0.86, 0.88, 0.94];
            }
            (
                plane_full(d, wd, PROPELLER_LEN, obj.liv_ramp, 1, 0.0),
                false,
            )
        }
        SkyKind::Airship => {
            let wd = (obj.hx, obj.hz);
            if d.0.abs() > 28.0 || d.1.abs() > 22.0 {
                return (TR, false);
            }
            if obj.nav {
                let nose = iso_v(wd);
                let far = len2(nose.0, nose.1).max(1e-3);
                let tail = -AIRSHIP.0 * 1.05 / far;
                if gl_fract(wall * 0.8) < 0.3
                    && len2(d.0 - nose.0 * tail, d.1 - nose.1 * tail) < 1.1
                {
                    return (p_col(R_SIGR, 4), true);
                }
            }
            let hull = airship_shape(d, wd, obj.liv_ramp);
            if hull >= 0 {
                return (hull, false);
            }
            if let Some(window) = airship_cabin(d) {
                return if window && obj.nav {
                    (p_col(R_LIGHT, 4), true)
                } else if window {
                    (p_col(R_GLASSD, 3), false)
                } else {
                    (p_col(R_METAL, 1), false)
                };
            }
            let edge = [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)]
                .iter()
                .any(|o| airship_shape((d.0 + o.0, d.1 + o.1), wd, 0) >= 0);
            (if edge { p_col(R_OUT, 1) } else { TR }, false)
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

// ---------------------------------------------------------------- full-frame composite

/// Merged per-pixel scene buffers (origin bottom-left, `y` up, row-major `y * w + x`).
pub struct SceneBuffers<'a> {
    pub w: usize,
    pub h: usize,
    /// Palette indices (`ramp * 5 + shade`).
    pub col: &'a [i32],
    /// Depth value (`1` = ground, `> 1` = sprite).
    pub depth: &'a [u16],
    /// Bitflags (`FLAG_WATER`, `FLAG_BEAM_LV1`, `FLAG_BEAM_LV2`).
    pub flags: &'a [u8],
    /// Anchor cell `(i, j)` of the sprite a `depth > 1` pixel shows.
    pub anchor: &'a [[i32; 2]],
}

/// A `w * h` image as three planar `f32` channels (row-major, `y` up).
#[derive(Default)]
pub struct Planes {
    pub w: usize,
    pub h: usize,
    pub c: [Vec<f32>; 3],
}

impl Planes {
    pub fn resize(&mut self, w: usize, h: usize) {
        self.w = w;
        self.h = h;
        for ch in &mut self.c {
            ch.resize(w * h, 0.0);
        }
    }

    #[inline]
    pub fn get(&self, i: usize) -> [f32; 3] {
        [self.c[0][i], self.c[1][i], self.c[2][i]]
    }

    #[inline]
    pub fn set(&mut self, i: usize, v: [f32; 3]) {
        self.c[0][i] = v[0];
        self.c[1][i] = v[1];
        self.c[2][i] = v[2];
    }

    pub fn copy_from(&mut self, other: &Planes) {
        self.resize(other.w, other.h);
        for (dst, src) in self.c.iter_mut().zip(&other.c) {
            dst.copy_from_slice(src);
        }
    }

    /// Disjoint row bands of `chunk` rows: one `[&mut [f32]; 3]` per band,
    /// lining up with the bands of `ThreadPool::par_rows`.
    pub fn bands_mut(&mut self, chunk: usize) -> Vec<[&mut [f32]; 3]> {
        let stride = chunk * self.w;
        let [r, g, b] = self.c.each_mut();
        r.chunks_mut(stride)
            .zip(g.chunks_mut(stride))
            .zip(b.chunks_mut(stride))
            .map(|((r, g), b)| [r, g, b])
            .collect()
    }
}

/// A cemetery ghost over one pixel.
#[derive(Clone, Copy)]
struct GhostPx {
    idx: u32,
    rgba: [f32; 4],
}

/// What flies over one pixel: a translucent layer (contrail, beam) under the
/// object, then the object's own colour if it covers the pixel.
#[derive(Clone, Copy)]
struct SkyPx {
    idx: u32,
    layer_a: f32,
    layer_rgb: [f32; 3],
    object: Option<[f32; 3]>,
}

/// Reusable per-frame buffers of [`composite_frame`].
#[derive(Default)]
pub struct CompositeScratch {
    sky_shadow: Vec<u8>,
    pool_best: Vec<f32>,
    pool_rgb: Planes,
    lamp_halo: Planes,
    /// Pixels of a street or park lamp head (`1`): they keep their hand-drawn
    /// halo and pool out of the light map.
    lamp_head: Vec<u8>,
    /// Discrete halo size index of every light-map pixel.
    light_sigma: Vec<u8>,
    ghosts: Vec<GhostPx>,
    flyers: Vec<SkyPx>,
    cloud_grid: Vec<f32>,
    /// Rows up to the first non-water pixel above each water pixel
    /// (`0` = none within 28), for the reflections.
    water_up: Vec<u8>,
    /// Per-column distance to the nearest non-water row above, capped at 29.
    water_dist: Vec<u8>,
    /// Per-pixel pass stamp, so a pixel inside several overlapping boxes is
    /// shaded once per pass.
    visit: Vec<u32>,
    visit_mark: u32,
    /// One row pipeline scratch per pool worker.
    workers: Vec<RowBuf>,
}

/// One art row of the two-stage composite pipeline: stage A gathers the
/// discrete palette indices and sparse reads into these contiguous weights
/// and colours, stage B shades them with a branch-free SIMD kernel. Small
/// enough to stay in L1 while a row flows through both stages.
#[derive(Default)]
struct RowBuf {
    /// Palette colour after the shadow and lighting index steps.
    base: [Vec<f32>; 3],
    lamp_k: Vec<f32>,
    lamp_add: Vec<f32>,
    lamp_rgb: [Vec<f32>; 3],
    win_k: Vec<f32>,
    win_rgb: [Vec<f32>; 3],
    refl_k: Vec<f32>,
    refl_rgb: [Vec<f32>; 3],
    haze_k: Vec<f32>,
    hot_k: Vec<f32>,
}

impl RowBuf {
    fn resize(&mut self, w: usize) {
        let [b0, b1, b2] = self.base.each_mut();
        let [l0, l1, l2] = self.lamp_rgb.each_mut();
        let [n0, n1, n2] = self.win_rgb.each_mut();
        let [r0, r1, r2] = self.refl_rgb.each_mut();
        for v in [
            b0,
            b1,
            b2,
            &mut self.lamp_k,
            &mut self.lamp_add,
            l0,
            l1,
            l2,
            &mut self.win_k,
            n0,
            n1,
            n2,
            &mut self.refl_k,
            r0,
            r1,
            r2,
            &mut self.haze_k,
            &mut self.hot_k,
        ] {
            v.resize(w, 0.0);
        }
    }
}

impl CompositeScratch {
    fn next_mark(&mut self, n: usize) -> u32 {
        if self.visit.len() != n {
            self.visit.clear();
            self.visit.resize(n, 0);
            self.visit_mark = 0;
        }
        self.visit_mark = self.visit_mark.wrapping_add(1);
        if self.visit_mark == 0 {
            self.visit.fill(0);
            self.visit_mark = 1;
        }
        self.visit_mark
    }
}

/// Per-frame inputs of [`composite_frame`].
pub struct CompositeParams<'a> {
    /// World pixel of the art buffer's bottom-left pixel.
    pub cam: (i32, i32),
    pub sky: &'a [SkyObj],
    pub cloud: f32,
    pub reflections: bool,
    /// Strength of the light glow (`0` = none, by day).
    pub glow: f32,
    /// Graded colour of every palette index.
    pub palette: &'a [[f32; 3]; PALETTE_LEN],
    /// Height on screen of each art row's centre (`0` = bottom edge, `1` = top edge).
    pub row_up: &'a [f32],
}

/// Clip a world-pixel box to the art buffer; returns art-pixel bounds.
#[inline]
fn clip_px(
    (x0, x1, y0, y1): (i32, i32, i32, i32),
    cam: (i32, i32),
    w: usize,
    h: usize,
) -> Option<(i32, i32, i32, i32)> {
    let px0 = (x0 - cam.0).max(0);
    let px1 = (x1 - cam.0).min(w as i32 - 1);
    let py0 = (y0 - cam.1).max(0);
    let py1 = (y1 - cam.1).min(h as i32 - 1);
    (px0 <= px1 && py0 <= py1).then_some((px0, px1, py0, py1))
}

#[inline]
fn max3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])]
}

#[inline]
fn scale3(a: [f32; 3], k: f32) -> [f32; 3] {
    [a[0] * k, a[1] * k, a[2] * k]
}

/// Light map entry of a light-emitting palette index: its ramp's shade-3
/// colour, stronger for brighter shades.
#[inline]
fn emissive_light(col: i32, palette: &[[f32; 3]; PALETTE_LEN]) -> [f32; 3] {
    let ramp = RAMP_OF[col as usize] as usize;
    let k = match SHADE_OF[col as usize] {
        4 => 1.0,
        3 => 0.7,
        2 => 0.38,
        _ => 0.0,
    };
    scale3(palette[ramp * 5 + 3], k)
}

/// Halo size index of the lit pixel at `(px, py)`: how many lit emissive
/// pixels sit in its 3×3 neighbourhood, clamped to the buffer as `pick` does.
fn light_sigma_at(bufs: &SceneBuffers<'_>, px: usize, py: usize) -> u8 {
    let (w, h) = (bufs.w as i32, bufs.h as i32);
    let mut n = 0u32;
    for dy in -1..=1 {
        let y = (py as i32 + dy).clamp(0, h - 1) as usize;
        for dx in -1..=1 {
            let x = (px as i32 + dx).clamp(0, w - 1) as usize;
            let c = bufs.col[y * w as usize + x].max(0) as usize;
            n += u32::from(EMISSIVE_OF[c] && SHADE_OF[c] >= 2);
        }
    }
    sigma_index(n)
}

/// Composite the scene buffers into `rgb` (the picture before tilt-shift and
/// the glow in the air) and `light` (the light map), and spread the light
/// into `glow`. The main pixel loop runs as a two-stage row pipeline spread
/// over `pool`'s row bands.
#[allow(clippy::too_many_arguments)]
pub fn composite_frame(
    ctx: &DrawCtx<'_>,
    bufs: &SceneBuffers<'_>,
    params: &CompositeParams<'_>,
    scratch: &mut CompositeScratch,
    glow: &mut Glow,
    rgb: &mut Planes,
    light: &mut Planes,
    level: Level,
    pool: &ThreadPool,
) {
    let (w, h) = (bufs.w, bufs.h);
    let n = w * h;
    let cam = params.cam;
    let palette = params.palette;
    rgb.resize(w, h);
    light.resize(w, h);
    let sky = &params.sky[..params.sky.len().min(12)];

    const HAZE_DAY: [f32; 3] = [0.72, 0.82, 0.95];
    const HAZE_DUSK: [f32; 3] = [0.98, 0.62, 0.45];
    const HAZE_DAWN: [f32; 3] = [0.98, 0.80, 0.70];
    const HAZE_NIGHT: [f32; 3] = [0.10, 0.12, 0.25];
    let mut haze = mix3(HAZE_DAY, HAZE_DAWN, ctx.dawn);
    haze = mix3(haze, HAZE_DUSK, ctx.dusk);
    haze = mix3(haze, HAZE_NIGHT, ctx.night);
    let haze_k = (0.10 + 0.10 * ctx.dusk.max(ctx.dawn)) * (1.0 - 0.5 * ctx.night);
    let hk_of = |py: usize| smoothstep(0.35, 1.0, params.row_up[py]) * haze_k;

    // The light map: light-emitting scene pixels, ghosts and lit flyers.
    // Lamp heads keep their hand-drawn halo and pool, so they stay out of it.
    // By day (`glow` = 0) `Glow::build` returns at once, so nothing reads the
    // light map and filling it would be wasted work.
    let glow_on = params.glow > 0.0;
    if glow_on {
        scratch.lamp_head.resize(n, 0);
        build_lamp_head_mask(ctx, cam, w, h, &mut scratch.lamp_head);
        scratch.light_sigma.resize(n, 0);
        // Each row band owns disjoint slices of the light planes and sigma;
        // the 3×3 sigma neighbourhood reads only the immutable scene buffers.
        let lamp_head = &scratch.lamp_head[..];
        let (_, chunk) = pool.row_bands(h);
        let mut work: Vec<_> = light
            .bands_mut(chunk)
            .into_iter()
            .zip(scratch.light_sigma.chunks_mut(chunk * w))
            .collect();
        pool.par_rows(&mut work, h, |_, (lm, sig), y0, y1| {
            for py in y0..y1 {
                let head = &lamp_head[py * w..(py + 1) * w];
                let o = (py - y0) * w;
                for px in 0..w {
                    let col = bufs.col[py * w + px].max(0);
                    let mut s = 0;
                    let c = if EMISSIVE_OF[col as usize] && head[px] == 0 {
                        if SHADE_OF[col as usize] >= 2 {
                            s = light_sigma_at(bufs, px, py);
                        }
                        emissive_light(col, palette)
                    } else {
                        [0.0; 3]
                    };
                    lm[0][o + px] = c[0];
                    lm[1][o + px] = c[1];
                    lm[2][o + px] = c[2];
                    sig[o + px] = s;
                }
            }
        });
    }
    find_ghosts(ctx, cam, w, h, scratch);
    if glow_on {
        for g in &scratch.ghosts {
            let i = g.idx as usize;
            light.set(i, max3(light.get(i), scale3([0.5, 0.6, 0.8], g.rgba[3])));
            scratch.light_sigma[i] = SIGMA_GHOST;
        }
    }
    find_flyers(
        ctx, cam, w, h, sky, palette, haze, &hk_of, scratch, light, glow_on,
    );
    glow.build(light, &scratch.light_sigma, cam, params.glow, pool);

    // Airborne object shadows: how many shades darker each pixel gets.
    scratch.sky_shadow.clear();
    scratch.sky_shadow.resize(n, 0);
    for obj in sky {
        let Some((px0, px1, py0, py1)) =
            sky_shadow_bbox(obj, ctx.shadow).and_then(|b| clip_px(b, cam, w, h))
        else {
            continue;
        };
        for py in py0..=py1 {
            let sy = py + cam.1;
            for px in px0..=px1 {
                let sx = px + cam.0;
                let p = (sx as f32 + 0.5, sy as f32 + 0.5);
                scratch.sky_shadow[py as usize * w + px as usize] =
                    sky_shadow(sky, ctx.shadow, p, (sx, sy)) as u8;
            }
        }
    }

    let night_on = ctx.night > 0.3;
    // resized by day too so the row pipeline can always slice it; the day
    // kernel never reads it
    scratch.lamp_halo.resize(w, h);
    if night_on {
        scratch.pool_best.resize(n, 0.0);
        scratch.pool_rgb.resize(w, h);
        build_lamp_pools(
            ctx,
            cam,
            w,
            h,
            &mut PoolMap {
                best: &mut scratch.pool_best,
                rgb: &mut scratch.pool_rgb,
            },
            pool,
        );
        build_lamp_halos(ctx, bufs, cam, &mut scratch.lamp_halo, pool);
    }
    let surfaces_lit = night_on && glow.on;
    let lamp_k = smoothstep(0.3, 0.8, ctx.night);
    let halo_k = smoothstep(0.3, 0.85, ctx.night);
    let cloud_grid = if params.cloud > 0.01 {
        Some(build_cloud_grid(
            ctx.cfg.seed,
            ctx.wall,
            cam,
            w,
            h,
            &mut scratch.cloud_grid,
        ))
    } else {
        None
    };

    // Rows up to the first non-water pixel above each pixel, one top-down
    // pass instead of a per-water-pixel scan of up to 28 rows. Matches that
    // scan exactly, including its clamp at the top row: a non-water top row
    // stops every water pixel within 28 rows of it, a water top row stops none.
    if params.reflections {
        scratch.water_up.resize(n, 0);
        scratch.water_dist.clear();
        scratch.water_dist.resize(w, 29);
        for py in (0..h).rev() {
            let row = py * w;
            for px in 0..w {
                let idx = row + px;
                let d = scratch.water_dist[px];
                scratch.water_up[idx] = if d <= 28 { d } else { 0 };
                let water = (bufs.flags[idx] & FLAG_WATER) != 0 && bufs.depth[idx] == 1;
                scratch.water_dist[px] = if water { (d + 1).min(29) } else { 1 };
            }
        }
    }

    // Two-stage row pipeline over disjoint row bands: stage A gathers the
    // discrete indices and sparse reads into a small L1-resident RowBuf,
    // stage B shades it with a branch-free SIMD kernel.
    let (bands, chunk) = pool.row_bands(h);
    let mut workers = std::mem::take(&mut scratch.workers);
    workers.resize_with(bands, RowBuf::default);
    let rf = RowFrame {
        bufs,
        palette,
        scratch,
        glow,
        cam,
        wall: ctx.wall,
        grid: cloud_grid,
        cloud: params.cloud,
        reflections: params.reflections,
        surfaces_lit,
        lamp_k,
        halo_k,
        haze,
        haze_k,
        row_up: params.row_up,
    };
    {
        let mut work: Vec<_> = workers.iter_mut().zip(rgb.bands_mut(chunk)).collect();
        pool.par_rows(&mut work, h, |_, (rb, out), y0, y1| {
            let halo7 = rf.halo_k * 0.7;
            for py in y0..y1 {
                let span = (py - y0) * w..(py - y0 + 1) * w;
                let [o0, o1, o2] = out;
                let out_row = [
                    &mut o0[span.clone()],
                    &mut o1[span.clone()],
                    &mut o2[span.clone()],
                ];
                let hspan = py * w..(py + 1) * w;
                let halo = [
                    &rf.scratch.lamp_halo.c[0][hspan.clone()],
                    &rf.scratch.lamp_halo.c[1][hspan.clone()],
                    &rf.scratch.lamp_halo.c[2][hspan.clone()],
                ];
                if night_on {
                    gather_row::<true>(&rf, py, rb);
                    dispatch!(level, simd => shade_composite_row::<_, true>(
                        simd, rb, halo, rf.haze, halo7, out_row
                    ));
                } else {
                    gather_row::<false>(&rf, py, rb);
                    dispatch!(level, simd => shade_composite_row::<_, false>(
                        simd, rb, halo, rf.haze, halo7, out_row
                    ));
                }
            }
        });
    }
    scratch.workers = workers;

    // night cemetery ghosts, then everything in the air, highest last
    for g in &scratch.ghosts {
        let i = g.idx as usize;
        let [r, gg, b, a] = g.rgba;
        rgb.set(i, mix3(rgb.get(i), [r, gg, b], a));
    }
    for f in &scratch.flyers {
        let i = f.idx as usize;
        if f.layer_a > 0.0 {
            rgb.set(i, mix3(rgb.get(i), f.layer_rgb, f.layer_a));
        }
        if let Some(c) = f.object {
            rgb.set(i, c);
        }
    }
}

/// Per-frame shared inputs of the composite row pipeline.
struct RowFrame<'a> {
    bufs: &'a SceneBuffers<'a>,
    palette: &'a [[f32; 3]; PALETTE_LEN],
    scratch: &'a CompositeScratch,
    glow: &'a Glow,
    cam: (i32, i32),
    wall: f32,
    grid: Option<CloudGrid>,
    cloud: f32,
    reflections: bool,
    surfaces_lit: bool,
    lamp_k: f32,
    halo_k: f32,
    haze: [f32; 3],
    haze_k: f32,
    row_up: &'a [f32],
}

/// Stage A of one art row: the discrete palette index steps, the sparse lamp,
/// window and reflection reads, and the per-pixel mix weights, gathered into
/// `rb` for the branch-free SIMD stage B. `NIGHT` folds the whole night
/// lighting path away by day at compile time.
fn gather_row<const NIGHT: bool>(rf: &RowFrame<'_>, py: usize, rb: &mut RowBuf) {
    let (w, h) = (rf.bufs.w, rf.bufs.h);
    let cam = rf.cam;
    let sy = py as i32 + cam.1;
    let row = py * w;
    let hk = smoothstep(0.35, 1.0, rf.row_up[py]) * rf.haze_k;
    // the reflection wobble only depends on the row, not on the pixel
    let wob_dx = if rf.reflections {
        let wob = (sy as f32 * 0.9 + rf.wall * 2.3).sin() * 0.8
            + (sy as f32 * 0.37 - rf.wall * 1.3).sin() * 0.6;
        wob.round() as i32
    } else {
        0
    };
    rb.resize(w);
    for px in 0..w {
        let idx = row + px;
        let sx = px as i32 + cam.0;
        let sp = (sx, sy);
        let mut col = rf.bufs.col[idx].max(0);
        let depth = rf.bufs.depth[idx];
        let flags = rf.bufs.flags[idx];
        let emissive = EMISSIVE_OF[col as usize];
        let water = (flags & FLAG_WATER) != 0 && depth == 1;

        if !emissive {
            if let Some(grid) = rf.grid
                && sample_cloud_grid(&rf.scratch.cloud_grid, grid, sx, sy, rf.cloud)
            {
                col = darker(col);
            }
            for _ in 0..rf.scratch.sky_shadow[idx] {
                col = darker(col);
            }
        }

        // street lamps light the ground (and, more faintly, whatever stands on it)
        let mut lamp_lv = 0;
        let mut lamp_c = [0.0f32; 3];
        let mut beam_px = false;
        // windows, neon, signs and car lights light the surfaces round them
        let mut win_lv = 0;
        let mut win_i = 0.0f32;
        if NIGHT && !emissive {
            lamp_lv = pool_level(rf.scratch.pool_best[idx], sp);
            lamp_c = rf.scratch.pool_rgb.get(idx);
            // headlight beams marked on the road ahead of each car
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
            if rf.surfaces_lit {
                // up its own palette ramp (texture kept), in stepped, dithered bands
                win_i = rf.glow.lit[idx];
                win_lv = if win_i > 0.66 {
                    2
                } else if win_i > 0.36 {
                    1
                } else {
                    0
                };
                let b = bayer4(sx, sy);
                if win_lv == 0 && win_i > 0.10 && b < (win_i - 0.10) / 0.26 {
                    win_lv = 1;
                } else if win_lv == 1 && b < (win_i - 0.36) / 0.30 * 0.5 {
                    win_lv = 2;
                }
            }
            for _ in 0..lamp_lv.max(win_lv) {
                col = lighter(col);
            }
        }

        let c = rf.palette[col as usize];
        rb.base[0][px] = c[0];
        rb.base[1][px] = c[1];
        rb.base[2][px] = c[2];

        if NIGHT {
            rb.lamp_k[px] = if lamp_lv > 0 {
                (if lamp_lv == 2 { 0.78 } else { 0.42 }) * rf.lamp_k
            } else {
                0.0
            };
            rb.lamp_add[px] = if beam_px { 0.09 } else { 0.03 };
            rb.lamp_rgb[0][px] = lamp_c[0];
            rb.lamp_rgb[1][px] = lamp_c[1];
            rb.lamp_rgb[2][px] = lamp_c[2];
            // where a street lamp's own light is as strong, the pixel stays
            // exactly as the lamp paints it
            let win_on = win_i > 0.02 && (lamp_lv == 0 || win_lv > lamp_lv);
            rb.win_k[px] = if win_on {
                (match win_lv {
                    2 => 0.76,
                    1 => 0.48,
                    _ => 0.20 * win_i / 0.36,
                }) * rf.lamp_k
            } else {
                0.0
            };
            let wc = if win_on {
                rf.glow.tint.get(idx)
            } else {
                [0.0; 3]
            };
            rb.win_rgb[0][px] = wc[0];
            rb.win_rgb[1][px] = wc[1];
            rb.win_rgb[2][px] = wc[2];
            // the hottest pixel of a light goes nearly white, the rest stay coloured
            rb.hot_k[px] = if emissive && SHADE_OF[col as usize] >= 4 {
                0.4 * rf.halo_k
            } else {
                0.0
            };
        }

        // water reflections: mirror what stands on the far bank about the waterline
        let mut refl_k = 0.0;
        let mut refl_c = [0.0f32; 3];
        if water && rf.reflections {
            let up = rf.scratch.water_up[idx] as usize;
            if up > 0 {
                let src_x = (px as i32 + wob_dx).clamp(0, w as i32 - 1) as usize;
                let src_y = (py + 2 * up - 1).min(h - 1);
                let ridx = src_y * w + src_x;
                let rcol = rf.bufs.col[ridx];
                if rf.bufs.depth[ridx] > 0 && rcol >= 0 {
                    let rc = rf.palette[rcol as usize];
                    refl_k = 0.42 * (1.0 - up as f32 / 32.0);
                    refl_c = [rc[0] * 0.82, rc[1] * 0.9, rc[2]];
                }
            }
        }
        rb.refl_k[px] = refl_k;
        rb.refl_rgb[0][px] = refl_c[0];
        rb.refl_rgb[1][px] = refl_c[1];
        rb.refl_rgb[2][px] = refl_c[2];

        // aerial perspective haze toward the top of the screen; lights stay clear
        rb.haze_k[px] = if emissive { 0.0 } else { hk };
    }
}

/// Stage B of one art row: the branch-free SIMD shading core. Every mix is
/// `c + (lit - c) * k` with the weight gathered by stage A (a zero weight is
/// an exact identity), so day and night share one kernel, monomorphized by
/// `NIGHT`. The last vector overlaps the one before it instead of leaving a
/// scalar tail, so every pixel goes through the same instructions wherever
/// the row starts.
#[inline(always)]
fn shade_composite_row<S: Simd, const NIGHT: bool>(
    simd: S,
    rb: &RowBuf,
    halo: [&[f32]; 3],
    haze: [f32; 3],
    halo7: f32,
    out: [&mut [f32]; 3],
) {
    let n = S::f32s::LEN;
    let w = out[0].len();
    assert!(w >= n, "rows are at least one vector wide");
    let v = |x: f32| S::f32s::splat(simd, x);
    let one = v(1.0);
    let haze_v = rgb!(k => v(haze[k]));
    let hot_v = [v(1.0), v(0.97), v(0.88)];
    let mut x = 0;
    loop {
        let i = x.min(w - n);
        let ld = |s: &[f32]| S::f32s::from_slice(simd, &s[i..i + n]);
        let mut c = rgb!(k => ld(&rb.base[k]));
        if NIGHT {
            let lk = ld(&rb.lamp_k);
            let la = ld(&rb.lamp_add);
            let lc = rgb!(k => ld(&rb.lamp_rgb[k]));
            let lit = rgb!(k => (c[k] * lc[k] * v(1.6) + lc[k] * la).min(one));
            c = rgb!(k => c[k] + (lit[k] - c[k]) * lk);
            let wk = ld(&rb.win_k);
            let wc = rgb!(k => ld(&rb.win_rgb[k]));
            // Mix surface colour toward its luminance before tinting so cool night
            // ramps (blue/teal glass with near-zero red) reflect warm window light
            // cleanly while preserving pixel-art surface texture.
            let lum = c[0] * v(0.299) + c[1] * v(0.587) + c[2] * v(0.114);
            let lit = rgb!(k => {
                let base = c[k] + (lum - c[k]) * v(0.82);
                (base * wc[k] * v(1.55) + wc[k] * v(0.06)).min(one)
            });
            c = rgb!(k => c[k] + (lit[k] - c[k]) * wk);
        }
        let rk = ld(&rb.refl_k);
        let rc = rgb!(k => ld(&rb.refl_rgb[k]));
        c = rgb!(k => c[k] + (rc[k] - c[k]) * rk);
        let hk = ld(&rb.haze_k);
        c = rgb!(k => c[k] + (haze_v[k] - c[k]) * hk);
        if NIGHT {
            let hot = ld(&rb.hot_k);
            c = rgb!(k => c[k] + (hot_v[k] - c[k]) * hot);
            let h7 = v(halo7);
            c = rgb!(k => c[k] + ld(halo[k]) * h7);
        }
        for k in 0..3 {
            c[k].store_slice(&mut out[k][i..i + n]);
        }
        if i + n >= w {
            break;
        }
        x += n;
    }
}

/// The night cemetery ghosts over the art buffer, each pixel once.
fn find_ghosts(
    ctx: &DrawCtx<'_>,
    cam: (i32, i32),
    w: usize,
    h: usize,
    scratch: &mut CompositeScratch,
) {
    scratch.ghosts.clear();
    if ctx.night < 0.55 {
        return;
    }
    let mark = scratch.next_mark(w * h);
    let wi = w as i32;
    let hi = h as i32;
    let (mut min_i, mut max_i, mut min_j, mut max_j) = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
    for (sx, sy) in [
        (cam.0, cam.1),
        (cam.0 + wi, cam.1),
        (cam.0, cam.1 + hi),
        (cam.0 + wi, cam.1 + hi),
    ] {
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
            let bbox = (
                (gc.0 - 6.0).floor() as i32,
                (gc.0 + 6.0).ceil() as i32,
                (gc.1 - 8.0).floor() as i32,
                (gc.1 + 8.0).ceil() as i32,
            );
            let Some((px0, px1, py0, py1)) = clip_px(bbox, cam, w, h) else {
                continue;
            };
            for py in py0..=py1 {
                let sy = py + cam.1;
                for px in px0..=px1 {
                    let idx = py as usize * w + px as usize;
                    if scratch.visit[idx] == mark {
                        continue;
                    }
                    scratch.visit[idx] = mark;
                    let sx = px + cam.0;
                    let gh = ghost(ctx, (sx as f32 + 0.5, sy as f32 + 0.5));
                    if gh[3] > 0.0 {
                        scratch.ghosts.push(GhostPx {
                            idx: idx as u32,
                            rgba: gh,
                        });
                    }
                }
            }
        }
    }
}

/// Everything in the air over the art buffer, highest last, each pixel once.
/// A flyer replaces the light map under it with its own lights.
#[allow(clippy::too_many_arguments)]
fn find_flyers(
    ctx: &DrawCtx<'_>,
    cam: (i32, i32),
    w: usize,
    h: usize,
    sky: &[SkyObj],
    palette: &[[f32; 3]; PALETTE_LEN],
    haze: [f32; 3],
    hk_of: &dyn Fn(usize) -> f32,
    scratch: &mut CompositeScratch,
    light: &mut Planes,
    glow_on: bool,
) {
    scratch.flyers.clear();
    let boxes: Vec<Option<(i32, i32, i32, i32)>> = sky
        .iter()
        .map(|obj| clip_px(sky_obj_bbox(obj), cam, w, h))
        .collect();
    let mark = scratch.next_mark(w * h);
    for bbox in boxes.iter().flatten() {
        let (px0, px1, py0, py1) = *bbox;
        for py in py0..=py1 {
            let sy = py + cam.1;
            for px in px0..=px1 {
                let idx = py as usize * w + px as usize;
                if scratch.visit[idx] == mark {
                    continue;
                }
                scratch.visit[idx] = mark;
                let sx = px + cam.0;
                let p = (sx as f32 + 0.5, sy as f32 + 0.5);
                let mut b_a = 0.0f32;
                let mut b_c = [1.0f32; 3];
                let mut sc = TR;
                let mut s_em = false;
                let mut s_alt = 0.0f32;
                for (k, (obj, b)) in sky.iter().zip(&boxes).enumerate() {
                    let Some((bx0, bx1, by0, by1)) = *b else {
                        continue;
                    };
                    if px < bx0 || px > bx1 || py < by0 || py > by1 {
                        continue;
                    }
                    let (c, e) =
                        sky_obj(obj, k, ctx.wall, ctx.dusk, p, (sx, sy), &mut b_a, &mut b_c);
                    if c >= 0 {
                        sc = c;
                        s_em = e;
                        s_alt = obj.alt;
                    }
                }
                let mut object = None;
                if sc >= 0 {
                    let mut c = palette[sc as usize];
                    let mut lm = [0.0f32; 3];
                    if s_em {
                        let ramp = RAMP_OF[sc as usize] as usize;
                        lm = scale3(
                            palette[ramp * 5 + 3],
                            0.35 + 0.16 * SHADE_OF[sc as usize] as f32,
                        );
                    } else {
                        // high flyers sit a little into the haze
                        let k = hk_of(py as usize) * 0.5 + smoothstep(150.0, 320.0, s_alt) * 0.28;
                        c = mix3(c, haze, k);
                    }
                    if glow_on {
                        let gh = ghost(ctx, p);
                        if gh[3] > 0.0 {
                            lm = max3(lm, scale3([0.5, 0.6, 0.8], gh[3]));
                        }
                        light.set(idx, lm);
                        // a flyer's own lights are pinpoints; a ghost under it
                        // still sets the size
                        scratch.light_sigma[idx] = if gh[3] > 0.0 { SIGMA_GHOST } else { 0 };
                    }
                    object = Some(c);
                }
                if b_a > 0.0 || object.is_some() {
                    scratch.flyers.push(SkyPx {
                        idx: idx as u32,
                        layer_a: b_a,
                        layer_rgb: b_c,
                        object,
                    });
                }
            }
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
        SkyKind::Propeller => (27.0, 19.0),
        SkyKind::Airship => (29.0, 23.0),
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
        SkyKind::Propeller | SkyKind::Airship => (
            (cx - 29.0).floor() as i32,
            (cx + 29.0).ceil() as i32,
            (cy - 23.0).floor() as i32,
            (cy + 23.0).ceil() as i32,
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

/// Origin (world pixel) and row length of the cloud noise grid, and the noise
/// it samples.
#[derive(Clone, Copy)]
pub struct CloudGrid {
    origin: (i32, i32),
    gw: usize,
    seed: u32,
    wall: f32,
}

/// Bound on how far the bilinear grid strays from the cloud noise. The second
/// derivatives of both octaves along a pixel axis sum to under `0.0028`, so a
/// 4-pixel cell strays by at most `0.0028 * 4² / 8 = 0.0056`.
const CLOUD_GRID_ERR: f32 = 0.008;

/// Drifting cloud density over world pixel `(sx, sy)` at wall time `wall`.
fn cloud_noise(seed: u32, wall: f32, sx: i32, sy: i32) -> f32 {
    let k = sx - 2 * sy;
    let m = -sx - 2 * sy;
    let wx = (k as f32 - 0.5) / 32.0;
    let wz = (m as f32 - 1.5) / 32.0;
    vnoise(
        (wx + wall * 0.35) * 0.09,
        (wz + wall * 0.12) * 0.09,
        901,
        seed,
    ) * 0.65
        + vnoise((wx + wall * 0.5) * 0.25, wz * 0.25, 902, seed) * 0.35
}

/// Cloud noise on a 4-pixel grid whose nodes sit on world pixels that are
/// multiples of 4, so a pixel reads the same value whatever the camera does.
fn build_cloud_grid(
    seed: u32,
    wall: f32,
    cam: (i32, i32),
    w: usize,
    h: usize,
    grid: &mut Vec<f32>,
) -> CloudGrid {
    let origin = (cam.0.div_euclid(4) * 4, cam.1.div_euclid(4) * 4);
    let gw = w.div_ceil(4) + 2;
    let gh = h.div_ceil(4) + 2;
    grid.resize(gw * gh, 0.0);
    for gy in 0..gh {
        let sy = origin.1 + (gy * 4) as i32;
        for gx in 0..gw {
            let sx = origin.0 + (gx * 4) as i32;
            grid[gy * gw + gx] = cloud_noise(seed, wall, sx, sy);
        }
    }
    CloudGrid {
        origin,
        gw,
        seed,
        wall,
    }
}

/// Whether world pixel `(sx, sy)` lies under a drifting cloud shadow.
#[inline]
fn sample_cloud_grid(grid: &[f32], g: CloudGrid, sx: i32, sy: i32, cloud: f32) -> bool {
    let lx = (sx - g.origin.0) as usize;
    let ly = (sy - g.origin.1) as usize;
    let (gx, gy) = (lx >> 2, ly >> 2);
    let fx = (lx & 3) as f32 * 0.25;
    let fy = (ly & 3) as f32 * 0.25;
    let r0 = gy * g.gw + gx;
    let r1 = r0 + g.gw;
    let a = grid[r0] + (grid[r0 + 1] - grid[r0]) * fx;
    let b = grid[r1] + (grid[r1 + 1] - grid[r1]) * fx;
    let cl = a + (b - a) * fy;
    let thr = cloud_threshold(sx, sy, cloud);
    if (cl - thr).abs() < CLOUD_GRID_ERR {
        // Close to the edge of a shadow: the exact noise decides.
        return cloud_noise(g.seed, g.wall, sx, sy) > thr;
    }
    cl > thr
}

/// The cloud density above which world pixel `(sx, sy)` is shaded under cover
/// `cloud`, dithered by its position.
#[inline]
fn cloud_threshold(sx: i32, sy: i32, cloud: f32) -> f32 {
    let dith = (((((sx & 3) * 4 + (sy & 3)) * 7) % 16) as f32 / 16.0 - 0.5) * 0.05;
    0.78 - cloud * 0.22 + dith
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The 4-pixel cloud grid shades the same pixels as evaluating the cloud
    /// noise at every pixel, over a whole drifting minute.
    #[test]
    fn cloud_grid_shades_the_pixels_per_pixel_noise_shades() {
        let (w, h) = (481usize, 271usize);
        let mut grid = Vec::new();
        let (mut shaded, mut wrong, mut err) = (0usize, 0usize, 0.0f32);
        for step in 0..60 {
            let wall = step as f32 * 1.0;
            let cam = (-240 + step * 7, -900 - step * 3);
            let g = build_cloud_grid(1337, wall, cam, w, h, &mut grid);
            for y in 0..h {
                for x in 0..w {
                    let (sx, sy) = (cam.0 + x as i32, cam.1 + y as i32);
                    let cl = cloud_noise(1337, wall, sx, sy);
                    let exact = cl > cloud_threshold(sx, sy, 0.55);
                    let fast = sample_cloud_grid(&grid, g, sx, sy, 0.55);
                    // the grid's own value, to check the error bound
                    let (lx, ly) = ((sx - g.origin.0) as usize, (sy - g.origin.1) as usize);
                    let r0 = (ly >> 2) * g.gw + (lx >> 2);
                    let (fx, fy) = ((lx & 3) as f32 * 0.25, (ly & 3) as f32 * 0.25);
                    let a = grid[r0] + (grid[r0 + 1] - grid[r0]) * fx;
                    let b = grid[r0 + g.gw] + (grid[r0 + g.gw + 1] - grid[r0 + g.gw]) * fx;
                    err = err.max((a + (b - a) * fy - cl).abs());
                    shaded += usize::from(exact);
                    wrong += usize::from(exact != fast);
                }
            }
        }
        eprintln!("cloud shadow: {shaded} shaded, {wrong} differ, grid error {err}");
        assert!(shaded > 0);
        assert!(err < CLOUD_GRID_ERR * 0.75, "grid error {err}");
        assert_eq!(wrong, 0);
    }
}
