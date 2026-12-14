//! Landmarks and world wonders, and the program 2 dispatcher.
//!
//! Covers churches, chapels, town halls, stadiums, wind turbines, Shinto
//! shrines, Chinese temples, mosques, town Christmas trees, cyber hologram
//! spires, airport terminals, control towers, and all 14 parametric world
//! wonders.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use super::palette::*;
use super::sprites_core::*;
use super::world::*;

#[inline]
fn gl_fract(x: f32) -> f32 {
    x - x.floor()
}

#[inline]
fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn fpti(fs: f32, ft: f32) -> (i32, i32) {
    let v = fpt(fs, ft);
    (v.0 as i32, v.1 as i32)
}

#[inline]
fn sub_i(a: (i32, i32), b: (i32, i32)) -> (i32, i32) {
    (a.0 - b.0, a.1 - b.1)
}

#[inline]
fn len2(x: f32, y: f32) -> f32 {
    (x * x + y * y).sqrt()
}

#[inline]
fn sign_f(x: f32) -> f32 {
    if x > 0.0 {
        1.0
    } else if x < 0.0 {
        -1.0
    } else {
        0.0
    }
}

// ============================================================================
//  Landmarks
// ============================================================================

pub fn draw_church(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    biome: u8,
    squash: i32,
    _sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let snow = biome == B_SNOW;
    let wall = if (s & 2) == 0 { R_STONE } else { R_WHITE };
    let roofc = if (s & 4) == 0 { R_SLATE } else { R_COPPER };
    // tower at the front corner of the lot: footprint 4x4 steps
    let th = (22 + si(s, 170, 10) as i32 - squash).max(10);
    let tq = sub_i(q, fpti(0.0, 0.0));
    let sp_c = shade_roof(tq, 4, 4, th, 12, RF_HIP as i32, roofc, wall, snow);
    let apex_x = -1;
    if q.0 == apex_x && p.1 > (th + 4 + 12) as f32 && p.1 < (th + 4 + 12 + 5) as f32 {
        return p_col(R_GOLD, 3);
    }
    if q.1 == th + 4 + 12 + 3 && (q.0 == apex_x - 1 || q.0 == apex_x + 1) {
        return p_col(R_GOLD, 3);
    }
    if sp_c >= 0 {
        return sp_c;
    }
    let (f, fc) = i_box(tq.0, tq.1, 4, 4, th);
    if f != 0 {
        if f == F_TOP {
            return p_col(wall, 3);
        }
        let r = fc.1;
        let c = fc.0;
        if r > th - 7 && r < th - 2 && (c == 3 || c == 4) {
            return p_col(R_OUT, if r == th - 3 { 2 } else { 1 }); // belfry
        }
        if r > th - 13 && r < th - 9 && (c == 3 || c == 4) {
            return p_col(R_GOLD, 3); // clock
        }
        return shade_box(f, fc, 4, 4, wall);
    }
    // nave behind: footprint 8 (s) x 4 (t) placed at ft 4..8
    let nq = sub_i(q, fpti(0.0, 4.0));
    let nh = (11 - squash / 2).max(5);
    let rc = shade_roof(nq, 8, 4, nh, 6, RF_GABLE_S as i32, roofc, wall, snow);
    if rc >= 0 {
        return rc;
    }
    let (f, fc) = i_box(nq.0, nq.1, 8, 4, nh);
    if f != 0 {
        if f == F_LEFT && fc.1 >= 3 && fc.1 <= 8 && (fc.0 % 4) == 2 {
            return if ctx.win_lit(s, f, fc.0) {
                win_col(s, f, fc.0, 3)
            } else {
                p_col(R_GLASS2, if fc.1 == 8 { 3 } else { 1 })
            };
        }
        return shade_box(f, fc, 8, 4, wall);
    }
    TR
}

// ---------------------------------------------------------------- cemetery chapel
pub fn draw_chapel(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    _s: u32,
    biome: u8,
    squash: i32,
    _sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let snow = biome == B_SNOW;
    let h = (8 - squash / 2).max(4);
    let qa = sub_i(q, fpti(2.0, 2.5));
    // little bell cote with a cross on the front gable
    let fv = fpt(0.0, 1.5);
    let bt = (
        (q.0 - qa.0) as f32 + fv.0,
        (q.1 - qa.1) as f32 + fv.1 + h as f32 + 6.0,
    );
    if (p.0 - bt.0).abs() < 0.6 && p.1 > bt.1 && p.1 < bt.1 + 5.0 {
        return p_col(R_GOLD, 3);
    }
    if (p.1 - bt.1 - 3.5).abs() < 0.5 && (p.0 - bt.0).abs() < 1.6 {
        return p_col(R_GOLD, 3);
    }
    let rc = shade_roof(qa, 5, 3, h, 6, RF_GABLE_S as i32, R_SLATE, R_STONE, snow);
    if rc >= 0 {
        return rc;
    }
    let (f, fc) = i_box(qa.0, qa.1, 5, 3, h);
    if f == 0 {
        return TR;
    }
    if f == F_RIGHT && fc.1 < 5 && fc.0 >= 2 && fc.0 <= 3 {
        return p_col(R_WOOD, if fc.1 == 4 { 1 } else { 0 });
    }
    if f == F_LEFT && fc.1 >= 2 && fc.1 <= 5 && (fc.0 % 3) == 1 {
        return if ctx.night > 0.3 {
            p_col(R_LIGHT, 3)
        } else {
            p_col(R_GLASS2, if fc.1 == 5 { 3 } else { 1 })
        };
    }
    shade_box(f, fc, 5, 3, R_STONE)
}

// ---------------------------------------------------------------- town hall: columns, pediment, clock dome
pub fn draw_townhall(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    biome: u8,
    style: u8,
    squash: i32,
    sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let snow = biome == B_SNOW;
    let h = (18 - squash).max(8);
    let wall = if style == ST_PERSIA {
        R_SANDST
    } else if style == ST_CHINA {
        R_LACQ
    } else {
        R_MARBLE
    };
    let qa = sub_i(q, fpti(0.5, 1.0));
    // drum + dome + flag
    let fv = fpt(3.5, 3.0);
    let dc = (
        (q.0 - qa.0) as f32 + fv.0,
        (q.1 - qa.1) as f32 + fv.1 + h as f32 + 4.0,
    );
    let (in_d, n) = i_dome(p, (dc.0, dc.1 + 6.0), 4.0, 4.5);
    if in_d && p.1 >= dc.1 + 5.5 {
        return p_col(
            if style == ST_PERSIA { R_TURQ } else { R_COPPER },
            ball_shade(n, sp),
        );
    }
    let (cf, nx, hy) = i_cyl(p, dc, 4.0, 6.0);
    if cf != 0 {
        if cf == 1 && nx.abs() < 0.35 && hy > 1.5 && hy < 4.5 {
            return if nx.abs() < 0.12 && hy > 2.5 {
                p_col(R_OUT, 1)
            } else {
                p_col(R_WHITE, 4)
            }; // clock
        }
        return p_col(wall, cyl_shade(nx));
    }
    if (p.0 - dc.0).abs() < 0.6 && p.1 > dc.1 + 10.0 && p.1 < dc.1 + 16.0 {
        return p_col(R_METAL, 3);
    }
    if p.0 > dc.0 && p.0 < dc.0 + 4.0 && p.1 > dc.1 + 13.0 && p.1 < dc.1 + 16.0 {
        return p_col(R_FRED, 3);
    }
    // portico: columns under a pediment on the left face
    let qp = sub_i(qa, fpti(2.0, -1.0));
    let pe0 = ((q.0 - qp.0) as f32, (q.1 - qp.1) as f32 + h as f32 - 2.0);
    let pe1_off = fpt(4.0, 0.0);
    let pe2_off = fpt(2.0, 0.0);
    if in_tri(
        p,
        pe0,
        (pe0.0 + pe1_off.0, pe0.1 + pe1_off.1),
        (pe0.0 + pe2_off.0, pe0.1 + pe2_off.1 + 4.0),
    ) {
        return p_col(wall, 4);
    }
    let (f, fc) = i_box(qp.0, qp.1, 4, 1, h - 2);
    if f != 0 {
        if f == F_TOP {
            return p_col(wall, 3);
        }
        if f == F_LEFT && (fc.0 % 2) == 1 && fc.1 < h - 3 {
            return p_col(R_OUT, 1);
        }
        return p_col(wall, if f == F_LEFT { 4 } else { 2 });
    }
    let rc = shade_roof(qa, 7, 6, h, 3, RF_HIP as i32, R_SLATE, wall, snow);
    if rc >= 0 {
        return rc;
    }
    let (f, fc) = i_box(qa.0, qa.1, 7, 6, h);
    if f == 0 {
        return TR;
    }
    if f == F_TOP {
        return p_col(R_SLATE, 2);
    }
    let len = if f == F_LEFT { 14 } else { 12 };
    let c = fc.0;
    let r = fc.1;
    if c == len - 1 {
        return p_col(wall, 0);
    }
    if (c % 3) == 1 && ((3..=6).contains(&r) || (10..=13).contains(&r)) && c < len - 2 {
        return if ctx.win_lit(s, f, c + r) {
            win_col(s, f, c + r, 3)
        } else {
            p_col(R_GLASS, if f == F_LEFT { 2 } else { 1 })
        };
    }
    if r == 8 {
        return p_col(wall, 4);
    }
    p_col(wall, if f == F_LEFT { 3 } else { 2 })
}

// ---------------------------------------------------------------- stadium: oval stands around a pitch, floodlights
pub fn draw_stadium(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    fp: (u8, u8),
    _biome: u8,
    squash: i32,
    sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let c = fpt(fp.0 as f32 * 4.0, fp.1 as f32 * 4.0);
    let fsum = (fp.0 as i32 + fp.1 as i32) as f32;
    let rx = fsum * 5.6;
    let ry = fsum * 2.8;
    let h = (14 - squash).max(6) as f32;
    let d = (p.0 - c.0, p.1 - c.1);
    let e = (d.0 / rx, d.1 / ry);
    // floodlight masts at four points
    for k in 0..4 {
        let mx = c.0 + if k < 2 { -rx * 0.9 } else { rx * 0.9 };
        let my = c.1 + if k % 2 == 0 { ry * 0.15 } else { -ry * 0.15 };
        if (p.0 - mx).abs() < 0.6 && p.1 > my && p.1 < my + h + 14.0 {
            return p_col(R_METAL, 2);
        }
        if (p.0 - mx).abs() < 2.0 && p.1 > my + h + 12.0 && p.1 < my + h + 15.0 {
            return if ctx.night > 0.3 {
                p_col(R_LED, 4)
            } else {
                p_col(R_WHITE, 3)
            };
        }
    }
    let l = len2(e.0, e.1);
    // stands: a ring band with stepped seating, roof edge on top
    let et = (d.0 / rx, (d.1 - h) / ry);
    let lt = len2(et.0, et.1);
    if lt < 1.0 && lt > 0.62 {
        // stands: rows of seats in the two clubs' colours by sector, a roof rim on top
        let rr = (lt - 0.62) / 0.38;
        if rr > 0.86 {
            return p_col(R_WHITE, 3);
        }
        let c1 = if (s & 1) != 0 { R_FRED } else { R_FBLU };
        let c2 = if (s & 2) != 0 { R_WHITE } else { R_FYEL };
        let ang = et.1.atan2(et.0);
        let sector = ((ang + PI) / TAU * 8.0).floor() as i32;
        let row = (rr * 7.0).floor() as i32;
        let seat = if (sector & 1) == 0 { c1 } else { c2 };
        if pr(sp.0, sp.1, 1501) < 0.06 {
            return p_col(seat, 1); // a scatter of spectators
        }
        return p_col(seat, if (row & 1) == 0 { 3 } else { 2 });
    }
    if lt <= 0.62 {
        // looking down into the bowl: the far stand's inner face, then the pitch on the ground
        let df = (d.0, d.1 - h * 0.72);
        if len2(df.0 / rx, df.1 / ry) > 0.60 {
            return p_col(R_CONC, 1);
        }
        let a = df.0 / 16.0;
        let b = -df.1 / 8.0;
        let wx = (a + b) * 0.5;
        let wy = (b - a) * 0.5;
        let r0 = fp.0.min(fp.1) as f32 * 0.24;
        let hl = r0;
        let hw = r0 * 0.62;
        let mg = (wx.abs() - hl).max(wy.abs() - hw);
        if mg > 0.26 {
            return p_col(R_GRASS, 1);
        }
        if mg > 0.07 {
            // running track: muted brick-red lanes split by faint lines
            let ln = gl_fract((mg - 0.07) / 0.0475);
            if ln < 0.16 {
                return p_col(R_WHITE, 1);
            }
            return p_col(R_BRICK2, if pr(sp.0, sp.1, 1503) < 0.18 { 2 } else { 3 });
        }
        if mg > 0.0 {
            return p_col(R_GRASS, 2);
        }
        let lw = 0.035;
        let line = (wx.abs() - hl).abs() < lw
            || (wy.abs() - hw).abs() < lw
            || wx.abs() < lw * 0.8
            || (len2(wx, wy) - hw * 0.3).abs() < lw * 0.8
            || (wx.abs() > hl * 0.78 && (wx.abs() - hl * 0.78).abs() < lw && wy.abs() < hw * 0.5)
            || (wy.abs() - hw * 0.5 < lw && wy.abs() - hw * 0.5 > -lw && wx.abs() > hl * 0.78);
        if line {
            return p_col(R_WHITE, 4);
        }
        return p_col(
            R_GRASS,
            if ((((wx + hl) * 5.0 / hl).floor() as i32) & 1) == 0 {
                3
            } else {
                2
            },
        );
    }
    // outer wall of the bowl
    if l < 1.0 && d.1 < h && d.1 > -ry * (1.0 - e.0 * e.0).max(0.0).sqrt() - 1.0 && e.0.abs() < 1.0
    {
        let yy = d.1 + ry * (1.0 - e.0 * e.0).max(0.0).sqrt();
        if (yy as i32) % 4 == 3 {
            return p_col(R_OUT, 2);
        }
        return p_col(
            R_CONC,
            if e.0 < -0.3 {
                3
            } else if e.0 < 0.4 {
                2
            } else {
                1
            },
        );
    }
    if e.0.abs() < 1.0 && d.1 < h && d.1 > 0.0 {
        let yb = -ry * (1.0 - e.0 * e.0).max(0.0).sqrt();
        if d.1 > yb && d.1 - h < -yb {
            return p_col(
                R_CONC,
                if e.0 < -0.3 {
                    3
                } else if e.0 < 0.4 {
                    2
                } else {
                    1
                },
            );
        }
    }
    TR
}

// ---------------------------------------------------------------- wind turbine (rotor turns with the music)
pub fn draw_wind(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    _biome: u8,
    squash: i32,
    _sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let b = fpt(4.0, 4.0);
    let h = (52 + si(s, 51, 14) as i32 - squash) as f32;
    // tapered tower
    let w = mix(1.6, 0.8, ((p.1 - b.1) / h).clamp(0.0, 1.0));
    if p.1 > b.1 && p.1 < b.1 + h && (p.0 - b.0).abs() < w {
        return p_col(R_WHITE, if p.0 < b.0 { 4 } else { 2 });
    }
    let hub = (b.0, b.1 + h + 1.0);
    if len2(p.0 - hub.0, p.1 - hub.1) < 1.6 {
        return p_col(R_WHITE, 3);
    }
    if p.1 > hub.1 - 1.0 && p.1 < hub.1 + 1.0 && p.0 > hub.0 && p.0 < hub.0 + 3.5 {
        return p_col(R_WHITE, 2); // nacelle
    }
    let ang = ctx.wall * (1.2 + ctx.bass * 1.5) + (s & 63) as f32;
    for k in 0..3 {
        let a = ang + k as f32 * (TAU / 3.0);
        let dir = (a.cos() * 0.45, a.sin()); // rotor seen from the side: foreshortened
        let tip = (hub.0 + dir.0 * 22.0, hub.1 + dir.1 * 22.0);
        let vx = tip.0 - hub.0;
        let vy = tip.1 - hub.1;
        let t = (((p.0 - hub.0) * vx + (p.1 - hub.1) * vy) / (vx * vx + vy * vy)).clamp(0.0, 1.0);
        let dd = len2(p.0 - hub.0 - vx * t, p.1 - hub.1 - vy * t);
        if dd < 1.1 - t * 0.6 {
            return p_col(R_WHITE, if k == 0 { 4 } else { 3 });
        }
    }
    // red aviation light at night
    if ctx.night > 0.3
        && len2(p.0 - hub.0 - 2.0, p.1 - hub.1 - 1.5) < 0.9
        && gl_fract(ctx.wall * 0.8) < 0.5
    {
        return p_col(R_SIGR, 4);
    }
    TR
}

// ---------------------------------------------------------------- Shinto shrine with a torii, stone lanterns and a sacred tree
pub fn draw_shrine(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    biome: u8,
    squash: i32,
    _sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let snow = biome == B_SNOW;
    // torii gate at the front
    let t0 = fpt(1.2, 0.8);
    let t1 = fpt(1.2, 4.0);
    let th = 14.0;
    if ((p.0 - t0.0).abs() < 0.8 && p.1 > t0.1 && p.1 < t0.1 + th)
        || ((p.0 - t1.0).abs() < 0.8 && p.1 > t1.1 && p.1 < t1.1 + th)
    {
        return p_col(R_LACQ, if p.0 < t0.0 + 0.5 { 3 } else { 2 });
    }
    let kas = (t0.0, t0.1 + th); // top beam (kasagi), flared
    let u = (p.0 - kas.0) / (t1.0 - t0.0);
    let beam_y = kas.1 + u * (t1.1 - t0.1);
    let flare = if (u - 0.5).abs() >= 0.5 { 1.0 } else { 0.0 };
    if u > -0.35
        && u < 1.35
        && p.1 > beam_y - 0.5
        && p.1 < beam_y + 2.0 + (u - 0.5).abs() * 1.6 * flare
    {
        return p_col(R_OUT, if p.1 > beam_y + 1.0 { 2 } else { 1 });
    }
    if u > -0.1 && u < 1.1 && (p.1 - (beam_y - 3.0)).abs() < 0.6 {
        return p_col(R_LACQ, 3); // nuki
    }
    // stone lanterns
    for k in 0..2 {
        let lb = fpt(3.2, if k == 0 { 0.6 } else { 7.0 });
        let r = (p.0 - lb.0, p.1 - lb.1);
        if r.0.abs() < 1.5 && r.1 > 0.0 && r.1 < 1.5 {
            return p_col(R_STONE, 3);
        }
        if r.0.abs() < 0.6 && r.1 > 1.5 && r.1 < 4.0 {
            return p_col(R_STONE, 2);
        }
        if r.0.abs() < 1.5 && r.1 > 4.0 && r.1 < 6.0 {
            return if r.0.abs() < 0.6 && r.1 < 5.5 {
                if ctx.night > 0.3 {
                    p_col(R_LIGHT, 4)
                } else {
                    p_col(R_OUT, 1)
                }
            } else {
                p_col(R_STONE, 3)
            };
        }
        if r.0.abs() < 2.2 && r.1 > 6.0 && r.1 < 7.0 {
            return if snow {
                p_col(R_SNOW, 4)
            } else {
                p_col(R_STONE, 4)
            };
        }
    }
    // hall with a sweeping copper roof and a white rope
    let qa = sub_i(q, fpti(4.0, 2.0));
    let h = (7 - squash / 2).max(4);
    let rc = shade_roof(
        qa,
        4,
        4,
        h,
        6,
        RF_GABLE_T as i32,
        if (s & 1) != 0 { R_COPPER } else { R_THATCH2 },
        R_WOOD,
        snow,
    );
    if rc >= 0 {
        return rc;
    }
    let ef = eave_flicks_l((qa.0 as f32 + 0.5, qa.1 as f32 + 0.5), 4, 4, h);
    if ef >= 0 {
        return ef;
    }
    let (f, fc) = i_box(qa.0, qa.1, 4, 4, h);
    if f == 0 {
        return TR;
    }
    if f == F_TOP {
        return p_col(R_WOOD, 2);
    }
    if fc.1 == h - 2 && f == F_LEFT {
        return p_col(R_WHITE, 4);
    }
    if (fc.0 % 3) == 0 {
        return p_col(R_LACQ, if f == F_LEFT { 3 } else { 2 });
    }
    p_col(R_WOOD, if f == F_LEFT { 3 } else { 2 })
}

// ---------------------------------------------------------------- Chinese temple: stone terrace, red hall, double hip roof
pub fn draw_temple(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    _s: u32,
    biome: u8,
    squash: i32,
    _sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let snow = biome == B_SNOW;
    let h = (9 - squash / 2).max(5);
    let qa = sub_i(q, fpti(1.0, 1.0));
    let base = 3;
    // upper roof
    let q2 = sub_i(sub_i(qa, fpti(1.5, 1.5)), (0, base + h + 6));
    let rc = shade_roof(q2, 3, 3, 3, 5, RF_HIP as i32, R_TILEJ, R_LACQ, snow);
    if rc >= 0 {
        return rc;
    }
    let ef = eave_flicks_l((q2.0 as f32 + 0.5, q2.1 as f32 + 0.5), 3, 3, 3);
    if ef >= 0 {
        return ef;
    }
    let (f, fc) = i_box(q2.0, q2.1, 3, 3, 3);
    if f != 0 {
        return if f == F_TOP {
            p_col(R_TILEJ, 2)
        } else if (fc.0 % 2) == 0 {
            p_col(R_LACQ, 3)
        } else {
            p_col(R_GOLD, 2)
        };
    }
    // lower roof
    let q1 = sub_i(sub_i(qa, fpti(-0.5, -0.5)), (0, base));
    let rc = shade_roof(q1, 7, 7, h, 4, RF_HIP as i32, R_TILEJ, R_LACQ, snow);
    if rc >= 0 {
        return rc;
    }
    let ef = eave_flicks_l((q1.0 as f32 + 0.5, q1.1 as f32 + 0.5), 7, 7, h);
    if ef >= 0 {
        return ef;
    }
    // red hall on the terrace
    let qh = (qa.0, qa.1 - base);
    let (f, fc) = i_box(qh.0, qh.1, 6, 6, h);
    if f != 0 {
        if f == F_TOP {
            return p_col(R_TILEJ, 2);
        }
        if fc.1 == h - 1 {
            return p_col(R_GOLD, 3);
        }
        if (fc.0 % 3) == 0 {
            return p_col(R_LACQ, 4);
        }
        if f == F_LEFT && fc.0 >= 4 && fc.0 <= 7 && fc.1 < 5 {
            return if ctx.night > 0.3 {
                p_col(
                    R_LIGHT,
                    if (fc.0 == 5 || fc.0 == 6) && (1..=3).contains(&fc.1) {
                        4
                    } else {
                        3
                    },
                )
            } else {
                p_col(R_WOOD, 1)
            };
        }
        return p_col(R_LACQ, if f == F_LEFT { 2 } else { 1 });
    }
    let qt = sub_i(q, fpti(0.2, 0.2));
    let (f, fc) = i_box(qt.0, qt.1, 8, 8, base);
    if f != 0 {
        if f == F_TOP {
            return p_col(R_MARBLE, if (fc.0 + fc.1) % 6 == 0 { 3 } else { 4 });
        }
        if f == F_LEFT && fc.0 >= 6 && fc.0 <= 9 {
            return p_col(R_MARBLE, 3 - (fc.1 & 1)); // stairs
        }
        return shade_box(f, fc, 8, 8, R_MARBLE);
    }
    // incense burner
    let ibv = fpt(2.5, 0.6);
    let ib = (ibv.0, ibv.1 + base as f32);
    if len2(p.0 - ib.0, (p.1 - ib.1 - 1.5) * 1.2) < 1.6 {
        return p_col(R_GOLD, 2);
    }
    if (p.0 - ib.0).abs() < 0.5
        && p.1 > ib.1 + 3.0
        && p.1 < ib.1 + 3.0 + gl_fract(ctx.wall) * 6.0
        && ((p.1 as i32 + (ctx.wall * 4.0) as i32) & 1) == 0
    {
        return p_col(R_WHITE, 2);
    }
    TR
}

// ---------------------------------------------------------------- mosque: tiled dome on a drum, two minarets, iwan
pub fn draw_mosque(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    _biome: u8,
    squash: i32,
    sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let wall = if (s & 1) != 0 { R_SANDST } else { R_MARBLE };
    let dome = if (s & 2) != 0 { R_TURQ } else { R_LAPIS };
    let h = (11 - squash / 2).max(6);
    // minarets at two corners
    for k in 0..2 {
        let mb = if k == 0 { fpt(0.8, 7.0) } else { fpt(7.0, 0.8) };
        let mh = h as f32 + 26.0;
        let cn = (mb.0, mb.1 + mh);
        let (in_c, cnx) = i_cone(p, cn, 1.6, 5.0);
        if in_c && p.1 >= cn.1 {
            return p_col(dome, cyl_shade(cnx));
        }
        let (cf, nx, hy) = i_cyl(p, mb, 1.4, mh);
        if cf != 0 {
            let ihy = hy as i32;
            let imh = mh as i32;
            if ihy == imh - 6 || ihy == imh - 7 {
                return p_col(dome, 3); // balcony band
            }
            if nx.abs() < 0.3 && ihy % 6 == 3 {
                return if ctx.night > 0.3 {
                    p_col(R_LIGHT, 3)
                } else {
                    p_col(R_OUT, 1)
                };
            }
            return p_col(wall, cyl_shade(nx));
        }
    }
    // main dome on a drum
    let dcv = fpt(4.0, 4.0);
    let dc = (dcv.0, dcv.1 + h as f32);
    let (in_d, n) = i_dome(p, (dc.0, dc.1 + 4.0), 5.5, 7.0);
    if in_d && p.1 >= dc.1 + 3.5 {
        let mut sh = ball_shade(n, sp);
        if (((p.0 * 0.7 + 50.0) as i32 + (p.1 * 0.5) as i32) % 4) == 0 && sh > 1 {
            sh -= 1; // tile pattern
        }
        return p_col(dome, sh);
    }
    if (p.0 - dc.0).abs() < 0.6 && p.1 > dc.1 + 11.0 && p.1 < dc.1 + 14.0 {
        return p_col(R_GOLD, 4);
    }
    let (cf, nx, hy) = i_cyl(p, dc, 5.5, 4.0);
    if cf != 0 {
        return if nx.abs() < 0.7 && hy as i32 == 2 && ((((nx + 1.0) * 4.0) as i32) & 1) == 0 {
            p_col(R_OUT, 1)
        } else {
            p_col(wall, cyl_shade(nx))
        };
    }
    // iwan: tall arched portal on the front
    let qi = sub_i(q, fpti(2.5, 0.2));
    let (f, fc) = i_box(qi.0, qi.1, 3, 1, h + 4);
    if f != 0 {
        if f == F_TOP {
            return p_col(wall, 4);
        }
        if f == F_LEFT && fc.0 >= 1 && fc.0 <= 4 && fc.1 < h + 2 {
            let c = fc.0;
            let r = fc.1;
            let arch = r < h || (r < h + 2 && (c == 2 || c == 3));
            if arch {
                return if c == 1 || c == 4 || r == h + 1 {
                    p_col(R_TURQ, 3)
                } else if ctx.night > 0.3 {
                    p_col(R_LIGHT, 2)
                } else {
                    p_col(R_LAPIS, 1)
                };
            }
        }
        return shade_box(f, fc, 3, 1, wall);
    }
    let qm = sub_i(q, fpti(1.0, 1.0));
    let (f, fc) = i_box(qm.0, qm.1, 6, 6, h);
    if f == 0 {
        return TR;
    }
    if f == F_TOP {
        return p_col(wall, 3);
    }
    if fc.1 == h - 2 {
        return p_col(dome, 3);
    }
    shade_box(f, fc, 6, 6, wall)
}

// ---------------------------------------------------------------- town Christmas tree on a plaza
pub fn draw_xtree(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    _s: u32,
    _biome: u8,
    squash: i32,
    _sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let bv = fpt(4.0, 4.0);
    let b = (bv.0, bv.1 + 3.0);
    let h = (44 - squash).max(20) as f32;
    // star
    let st = (b.0, b.1 + h + 2.0);
    let ds = (p.0 - st.0, p.1 - st.1);
    let a = ds.1.atan2(ds.0);
    if len2(ds.0, ds.1) < 2.0 + 1.0 * (a * 5.0).cos() {
        return p_col(R_GOLD, if ctx.night > 0.3 { 4 } else { 3 });
    }
    // tiered cone
    let y = p.1 - b.1;
    if y >= 0.0 && y < h {
        let tier = gl_fract(y / (h / 4.0));
        let w = (1.0 - y / h) * 13.0 * (0.75 + 0.25 * (1.0 - tier));
        if (p.0 - b.0).abs() < w {
            let hsh_v = ph(p.0 as i32, p.1 as i32, 1601);
            // garland spiral and bulbs
            let gl = gl_fract((p.0 - b.0) * 0.08 + y * 0.12);
            if gl < 0.08 {
                return p_col(R_GOLD, 3);
            }
            if (hsh_v & 15) == 0 {
                let lc = (hsh_v >> 4) & 3;
                let on = gl_fract(ctx.wall * 1.5 + ((hsh_v >> 6) & 7) as f32 * 0.13) < 0.7;
                let ramp = match lc {
                    0 => R_SIGR,
                    1 => R_LIGHT,
                    2 => R_NEONC,
                    _ => R_NEONG,
                };
                return p_col(ramp, if on { 4 } else { 2 });
            }
            if tier > 0.85 && p.0 < b.0 {
                return p_col(R_SNOW, 4);
            }
            return p_col(R_PINE, if p.0 < b.0 - w * 0.3 { 3 } else { 2 });
        }
    }
    if (p.0 - b.0).abs() < 1.5 && p.1 > b.1 - 3.0 && p.1 < b.1 {
        return p_col(R_WOOD, 1);
    }
    // gifts at the foot
    for k in 0..3 {
        let qg = sub_i(q, fpti(2.0 + k as f32 * 1.5, 1.6 + (k & 1) as f32));
        let (f, fc) = i_box(qg.0, qg.1, 1, 1, 2);
        if f != 0 {
            if fc.0 == 0 || (f == F_TOP && (fc.0 == 1 || fc.1 == 1)) {
                return p_col(R_GOLD, 4);
            }
            let ramp = if k == 0 {
                R_FRED
            } else if k == 1 {
                R_FBLU
            } else {
                R_MINT
            };
            return p_col(ramp, if f == F_TOP { 4 } else { 3 });
        }
    }
    TR
}

// ---------------------------------------------------------------- cyber hologram spire (shape follows the music)
pub fn draw_holo(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    _biome: u8,
    squash: i32,
    _sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let b = fpt(4.0, 4.0);
    let h = (40 - squash).max(20) as f32;
    // dark obelisk projector
    let w = mix(3.5, 1.2, ((p.1 - b.1) / h).clamp(0.0, 1.0));
    if p.1 > b.1 && p.1 < b.1 + h && (p.0 - b.0).abs() < w {
        if ((p.0 - b.0).abs() - w + 0.5).abs() < 0.5 {
            return p_col(R_NEONC, 3);
        }
        return p_col(R_CYBER, if p.0 < b.0 { 2 } else { 1 });
    }
    // hologram: a rotating ring-shape above, scaled by the bass
    let hc = (b.0, b.1 + h + 14.0);
    let d = (p.0 - hc.0, p.1 - hc.1);
    let rot = ctx.wall * 1.5;
    let r = 9.0 + 3.0 * ctx.bass;
    let ex = rot.cos().abs() * 0.9 + 0.1;
    let l = len2(d.0 / (r * ex), d.1 / r);
    let ring = (l - 1.0).abs() < 0.12;
    let core = len2(d.0 / (r * 0.35 * ex), d.1 / (r * 0.35)) < 1.0;
    if (ring || core) && ((p.1 as i32 + (ctx.wall * 2.5) as i32) % 3) != 0 {
        return p_col(
            if (s & 1) != 0 { R_NEONC } else { R_NEON },
            if core { 4 } else { 3 },
        );
    }
    // projection beam
    if p.1 > b.1 + h
        && p.1 < hc.1 - r
        && (p.0 - b.0).abs() < (p.1 - b.1 - h) * 0.25
        && bayer4(p.0 as i32, p.1 as i32) < 0.25
    {
        return p_col(R_NEONC, 2);
    }
    TR
}

// ---------------------------------------------------------------- airport terminal and control tower
pub fn draw_terminal(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    fp: (u8, u8),
    biome: u8,
    squash: i32,
    _sp: (i32, i32),
) -> i32 {
    let snow = biome == B_SNOW;
    let l = fp.0 as i32 * 8 - 2;
    let r = fp.1 as i32 * 8 - 2;
    let qa = sub_i(q, fpti(1.0, 1.0));
    let long_l = l > r;
    let h = (11 - squash).max(5);
    let hc = h + 6;
    // central hall: middle third of the long axis
    let lc = if long_l { l / 3 } else { l };
    let rc_w = if long_l { r } else { r / 3 };
    let qc = sub_i(
        qa,
        if long_l {
            fpti((l / 3) as f32, 0.0)
        } else {
            fpti(0.0, (r / 3) as f32)
        },
    );
    let rtype = if long_l {
        RF_GABLE_S as i32
    } else {
        RF_GABLE_T as i32
    };
    let rc = shade_roof(qc, lc, rc_w, hc, 3, rtype, R_GLASS, R_WHITE, snow);
    if rc >= 0 {
        return rc;
    }
    let (f, fc) = i_box(qc.0, qc.1, lc, rc_w, hc);
    if f != 0 && f != F_TOP && fc.1 >= h {
        let lng = (f == F_LEFT) == long_l;
        let len = if f == F_LEFT { 2 * lc } else { 2 * rc_w };
        if fc.0 == len - 1 {
            return p_col(R_WHITE, 1);
        }
        if lng && fc.1 >= hc - 2 {
            // sign band with a plane pictogram in the middle
            let mid = len / 2;
            let dx = fc.0 - mid;
            let pic = if fc.1 == hc - 2 {
                dx.abs() <= 3
            } else {
                dx.abs() <= 1
            };
            if pic {
                return if ctx.night > 0.3 {
                    p_col(R_LED, 4)
                } else {
                    p_col(R_FBLU, 3)
                };
            }
            return p_col(R_WHITE, if f == F_LEFT { 3 } else { 2 });
        }
        if (fc.0 % 3) == 2 {
            return p_col(R_METAL, if f == F_LEFT { 3 } else { 2 });
        }
        return if ctx.night > 0.3 {
            p_col(R_LIGHT, 3)
        } else {
            p_col(R_GLASS, if f == F_LEFT { 3 } else { 2 })
        };
    }
    let (f, fc) = i_box(qa.0, qa.1, l, r, h);
    if f == 0 {
        return TR;
    }
    if f == F_TOP {
        if snow {
            return p_col(R_SNOW, 3);
        }
        // roof plant: rows of small units
        if ((fc.0 / 6) & 1) == 0 && ((fc.1 / 6) & 1) == 0 && (fc.0 % 6) < 3 && (fc.1 % 6) < 3 {
            return p_col(R_METAL, 2);
        }
        return p_col(R_CONC, if fc.0 < 2 || fc.1 < 2 { 4 } else { 3 });
    }
    let lng = (f == F_LEFT) == long_l;
    let len = if f == F_LEFT { 2 * l } else { 2 * r };
    let c = fc.0;
    let row = fc.1;
    if c == len - 1 {
        return p_col(R_WHITE, 0);
    }
    if row == h - 1 {
        return p_col(R_WHITE, if f == F_LEFT { 4 } else { 2 });
    }
    if row == 0 {
        return p_col(R_CONC, 1);
    }
    if lng {
        // curtain wall: mullions, a transom line, lit departure hall at night
        if (c % 4) == 3 {
            return p_col(R_METAL, if f == F_LEFT { 3 } else { 2 });
        }
        if row == h / 2 {
            return p_col(R_METAL, 2);
        }
        if ctx.night > 0.3 {
            return if ctx.win_lit(s, f, c / 4) || row > h / 2 {
                p_col(R_LIGHT, if row > h / 2 { 2 } else { 3 })
            } else {
                p_col(R_GLASS, 1)
            };
        }
        return p_col(R_GLASS, if row > h / 2 { 3 } else { 2 });
    }
    if (c % 4) == 1 && row >= 2 && row <= h - 3 {
        return if ctx.win_lit(s, f, c) {
            win_col(s, f, c, 3)
        } else {
            p_col(R_GLASS, 2)
        };
    }
    p_col(R_WHITE, if f == F_LEFT { 3 } else { 1 })
}

pub fn draw_ctower(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    _biome: u8,
    squash: i32,
    _sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let c = fpt(4.0, 4.0);
    let h_i = (42 - squash * 3).max(10);
    let h = h_i as f32;
    // antenna mast with a red obstruction light
    let tp = (c.0, c.1 + h + 9.0);
    if (p.0 - c.0).abs() < 0.5 && p.1 > tp.1 - 1.0 && p.1 < tp.1 + 6.0 {
        return p_col(R_METAL, 2);
    }
    if len2(p.0 - tp.0, p.1 - tp.1 - 6.5) < 1.1 {
        return if ctx.night > 0.3 && gl_fract(ctx.wall * 0.75) < 0.5 {
            p_col(R_SIGR, 4)
        } else {
            p_col(R_FRED, 3)
        };
    }
    if (p.0 - c.0 - 3.0).abs() < 0.5 && p.1 > tp.1 - 1.0 && p.1 < tp.1 + 2.5 {
        return p_col(R_METAL, 3); // radar post
    }
    if (p.1 - tp.1 - 2.5).abs() < 0.6
        && (p.0 - c.0 - 3.0 - 1.6 * (ctx.wall * 2.0).sin()).abs() < 1.6
    {
        return p_col(R_WHITE, 3); // rotating radar bar
    }
    // cap over the cab
    let (k, nx, _) = i_cyl(p, (c.0, c.1 + h + 7.0), 7.0, 1.5);
    if k != 0 {
        return p_col(R_WHITE, if k == 2 { 4 } else { cyl_shade(nx) });
    }
    // the glazed cab, leaning out
    let (k, nx, _) = i_cyl(p, (c.0, c.1 + h + 1.0), 6.0, 6.0);
    if k != 0 {
        let seg = ((nx + 1.0) * 3.5).floor() as i32;
        if (gl_fract((nx + 1.0) * 3.5) - 0.5).abs() > 0.40 {
            return p_col(R_METAL, cyl_shade(nx));
        }
        if ctx.night > 0.3 {
            return p_col(R_NEONG, if seg == 3 { 3 } else { 2 });
        }
        return p_col(R_GLASSD, if cyl_shade(nx) >= 3 { 3 } else { 2 });
    }
    // service balcony
    let (k, _, _) = i_cyl(p, (c.0, c.1 + h), 6.6, 1.0);
    if k != 0 {
        return p_col(R_WHITE, if k == 2 { 3 } else { 2 });
    }
    // shaft with a stair slit
    let (k, nx, hy) = i_cyl(p, (c.0, c.1 + 4.0), 2.6, h - 4.0);
    if k != 0 {
        if (nx + 0.35).abs() < 0.18 && (hy as i32 % 4) < 2 {
            return if ctx.night > 0.3 {
                p_col(R_LIGHT, 2)
            } else {
                p_col(R_GLASSD, 2)
            };
        }
        return p_col(R_WHITE, cyl_shade(nx));
    }
    // base block
    let qb = sub_i(q, fpti(1.0, 1.0));
    let (f, fc) = i_box(qb.0, qb.1, 6, 6, 5);
    if f != 0 {
        if f != F_TOP && fc.1 >= 1 && fc.1 <= 3 && (fc.0 % 3) == 1 {
            return if ctx.win_lit(s, f, fc.0) {
                win_col(s, f, fc.0, 3)
            } else {
                p_col(R_GLASS, 2)
            };
        }
        return shade_box(f, fc, 6, 6, R_CONC);
    }
    TR
}

// ============================================================================
//  World wonders
// ============================================================================

/// Palettes that suit each wonder body: `(main, accent, roof)`.
pub fn w_scheme(s: u32, _biome: u8, body: u8) -> (usize, usize, usize) {
    let k = si(s, 300, 4);
    let g = if body == WB_PYRAMID || body == WB_ZIGGURAT {
        0
    } else if body == WB_DOMEHALL || body == WB_ONION {
        1
    } else if body == WB_PAGODA {
        2
    } else if body == WB_LATTICE || body == WB_WHEEL || body == WB_ARCH || body == WB_NEEDLE {
        3
    } else if body == WB_OBELISK || body == WB_COLOSSEUM {
        4
    } else if body == WB_CLOCK {
        5
    } else {
        6
    };
    const T: [(usize, usize, usize); 28] = [
        (R_SANDST, R_GOLD, R_TERRA),
        (R_MARBLE, R_GOLD, R_SANDST),
        (R_ADOBE, R_CREAM, R_TERRA),
        (R_STONE, R_GOLD, R_COPPER),
        (R_MARBLE, R_GOLD, R_COPPER),
        (R_WHITE, R_GOLD, R_ROOFB),
        (R_SANDST, R_GOLD, R_TERRA),
        (R_PINK, R_GOLD, R_COPPER),
        (R_LACQ, R_GOLD, R_SLATE),
        (R_LACQ, R_GOLD, R_COPPER),
        (R_WHITE, R_GOLD, R_SLATE),
        (R_WOOD, R_GOLD, R_SLATE),
        (R_METAL, R_WHITE, R_SLATE),
        (R_BRICK2, R_GOLD, R_SLATE),
        (R_LACQ, R_WHITE, R_SLATE),
        (R_WHITE, R_GOLD, R_FRED),
        (R_SANDST, R_GOLD, R_TERRA),
        (R_MARBLE, R_GOLD, R_STONE),
        (R_STONE, R_GOLD, R_SLATE),
        (R_CREAM, R_GOLD, R_TERRA),
        (R_SANDST, R_GOLD, R_SLATE),
        (R_STONE, R_GOLD, R_COPPER),
        (R_BRICK, R_CREAM, R_SLATE),
        (R_CREAM, R_GOLD, R_COPPER),
        (R_MARBLE, R_GOLD, R_TERRA),
        (R_WHITE, R_GOLD, R_COPPER),
        (R_SANDST, R_CREAM, R_TERRA),
        (R_MARBLE, R_GOLD, R_SLATE),
    ];
    T[g * 4 + k]
}

fn onion(
    p: (f32, f32),
    b: (f32, f32),
    r: f32,
    hd: f32,
    c1: usize,
    c2: usize,
    sp: (i32, i32),
) -> i32 {
    let d = (p.0 - b.0, p.1 - b.1);
    if d.1 < -r * 0.5 || d.1 > hd + 4.0 {
        return TR;
    }
    if d.0.abs() < 0.6 && d.1 >= hd && d.1 < hd + 4.0 {
        return p_col(R_GOLD, 4);
    }
    let ex = d.0 / (r * 1.18);
    let ey = (d.1 - hd * 0.38) / (hd * 0.42);
    let mut inside = ex * ex + ey * ey <= 1.0;
    let y2 = d.1 - hd * 0.5;
    if !inside && y2 >= 0.0 && y2 <= hd * 0.5 {
        let w = r * 0.95 * (1.0 - y2 / (hd * 0.5));
        inside = d.0.abs() <= w;
    }
    if !inside {
        return TR;
    }
    let stripe = ((d.0 * 0.7 + d.1 * 0.9 + 64.0).floor() as i32) & 1;
    let n = (d.0 / (r * 1.18), (d.1 - hd * 0.38) / (hd * 0.6));
    let sh = ball_shade(n, sp);
    p_col(if stripe == 0 { c1 } else { c2 }, sh)
}

// --------------------------------------------------------------- bodies

fn w_pyramid(q: (i32, i32), n: i32, rh: i32, sc: (usize, usize, usize), sp: (i32, i32)) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let f = roof_face(p, n, n, 0, rh, 2);
    if f == 0 {
        return TR;
    }
    let apex_y = (n + rh) as f32;
    if p.1 > apex_y - 5.0 {
        return p_col(R_GOLD, if f == 1 { 4 } else { 2 });
    }
    let up = roof_face((p.0, p.1 + 1.0), n, n, 0, rh, 2) == 0;
    let side = roof_face((p.0 + if f == 1 { -1.0 } else { 1.0 }, p.1), n, n, 0, rh, 2) == 0;
    if up || side {
        return p_col(sc.0, if f == 1 { 2 } else { 0 });
    }
    let mut sh = if f == 1 { 3 } else { 1 };
    if (q.1 % 3) == 0 {
        sh -= 1;
    }
    let w = pr(sp.0, sp.1, 301);
    if w < 0.05 {
        sh += if f == 1 { 1 } else { -1 };
    }
    p_col(sc.0, sh)
}

fn w_ziggurat(q: (i32, i32), n: i32, sc: (usize, usize, usize), s: u32, _sp: (i32, i32)) -> i32 {
    let k_cnt = 4 + si(s, 310, 3) as i32;
    let d = (n / (2 * k_cnt + 2)).max(1);
    let th = 5 + si(s, 311, 3) as i32;
    let nt = (n - 2 * k_cnt * d).max(2);
    // shrine
    let vtop = k_cnt * th + 2 * k_cnt * d;
    let rc = shade_roof(
        (q.0, q.1 - vtop),
        nt,
        nt,
        6,
        nt,
        RF_HIP as i32,
        sc.2,
        sc.0,
        false,
    );
    if rc >= 0 {
        return rc;
    }
    let (f, fc) = i_box(q.0, q.1 - vtop, nt, nt, 6);
    if f != 0 {
        if f != F_TOP && fc.1 < 4 && (fc.0 - nt).abs() <= 1 {
            return p_col(R_OUT, 1);
        }
        return shade_box(f, fc, nt, nt, sc.1);
    }
    for k in (0..=7).rev() {
        if k >= k_cnt {
            continue;
        }
        let nk = n - 2 * k * d;
        let (f, fc) = i_box(q.0, q.1 - (k * th + 2 * k * d), nk, nk, th);
        if f != 0 {
            if f != F_TOP {
                let len = 2 * nk;
                if (fc.0 - len / 2).abs() <= 2 && fc.0 != len - 1 {
                    return p_col(
                        sc.1,
                        if (fc.1 & 1) == 0 {
                            2
                        } else if f == F_LEFT {
                            4
                        } else {
                            3
                        },
                    );
                }
                if fc.1 == th - 1 {
                    return p_col(sc.0, if f == F_LEFT { 3 } else { 2 });
                }
            }
            return shade_box(f, fc, nk, nk, sc.0);
        }
    }
    TR
}

fn w_dome_hall(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    n: i32,
    sc: (usize, usize, usize),
    s: u32,
    sp: (i32, i32),
    onion_dome: bool,
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let hb = (n * 3 / 4).max(10);
    let rd = n as f32 * 0.95;
    let cv = fpt(n as f32 * 0.5, n as f32 * 0.5);
    let cen = (cv.0, cv.1 + hb as f32);
    let minarets = (s & 2) != 0;
    let mh = hb as f32 + n as f32 * 1.8;
    // front minaret
    if minarets {
        let mb = fpt(0.9, 0.9);
        let c = onion(p, (mb.0, mb.1 + mh), 2.3, 4.0, sc.2, sc.1, sp);
        if c >= 0 {
            return c;
        }
        let (cf, nx, hy) = i_cyl(p, mb, 1.8, mh);
        if cf != 0 {
            return if (hy as i32) % 9 == 0 {
                p_col(sc.1, 3)
            } else {
                p_col(sc.0, cyl_shade(nx))
            };
        }
    }
    // dome
    let db = (cen.0, cen.1 + 6.0);
    if onion_dome {
        let c = onion(p, db, rd * 0.92, rd * 1.5, sc.2, sc.2, sp);
        if c >= 0 {
            return c;
        }
    } else {
        if (p.0 - cen.0).abs() < 1.0 && p.1 > db.1 + rd * 0.95 && p.1 < db.1 + rd * 0.95 + 6.0 {
            return p_col(R_GOLD, if p.0 < cen.0 { 4 } else { 2 });
        }
        let (in_d, nn) = i_dome(p, db, rd, rd * 0.95);
        if in_d && p.1 >= db.1 {
            if nn.0.abs() < 0.08 {
                return p_col(sc.1, 3);
            }
            return p_col(sc.2, ball_shade(nn, sp));
        }
    }
    // drum
    let (cf, nx, hy) = i_cyl(p, cen, rd * 0.92, 6.0);
    if cf != 0 {
        if cf == 1
            && hy > 1.5
            && hy < 4.5
            && (((nx.clamp(-1.0, 1.0).asin() * 5.0 + 32.0).floor() as i32) & 1) == 0
        {
            return p_col(R_OUT, 1);
        }
        return p_col(sc.0, cyl_shade(nx));
    }
    // side minarets (left / right corners)
    if minarets {
        for k in 0..2 {
            let mb = if k == 0 {
                fpt(n as f32 - 0.9, 0.9)
            } else {
                fpt(0.9, n as f32 - 0.9)
            };
            let c = onion(p, (mb.0, mb.1 + mh), 2.3, 4.0, sc.2, sc.1, sp);
            if c >= 0 {
                return c;
            }
            let (cm, nx, hy) = i_cyl(p, mb, 1.8, mh);
            if cm != 0 {
                return if (hy as i32) % 9 == 0 {
                    p_col(sc.1, 3)
                } else {
                    p_col(sc.0, cyl_shade(nx))
                };
            }
        }
    }
    // hall with arcade
    let (f, fc) = i_box(q.0, q.1, n, n, hb);
    if f != 0 {
        if f == F_TOP {
            return shade_box(f, fc, n, n, sc.0);
        }
        let len = 2 * n;
        if fc.0 == len - 1 {
            return p_col(sc.0, 0);
        }
        let cc = (fc.0 - 1) % 5;
        if fc.0 >= 2 && fc.0 < len - 3 && fc.1 >= 2 && fc.1 < hb - 4 && cc <= 2 {
            if fc.1 == hb - 5 && cc != 1 {
                return p_col(sc.0, if f == F_LEFT { 2 } else { 1 });
            }
            return if ctx.night > 0.5 {
                p_col(R_LIGHT, 2)
            } else {
                p_col(R_OUT, 1)
            };
        }
        if fc.1 == hb - 1 || fc.1 == hb - 2 {
            return p_col(sc.1, if f == F_LEFT { 3 } else { 2 });
        }
        return shade_box(f, fc, n, n, sc.0);
    }
    TR
}

fn w_pagoda(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    n: i32,
    sc: (usize, usize, usize),
    s: u32,
    _sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let k_cnt = 5 + si(s, 320, 3) as i32;
    let d = (n / (2 * k_cnt + 3)).max(1);
    let wh = 5;
    // finial
    let nt = n - 2 * k_cnt * d;
    let top_y = (k_cnt * (wh + 2) + 2 * k_cnt * d) as f32 + nt.max(2) as f32;
    let c = (0.0, top_y);
    if (p.0 - c.0).abs() < 1.0 && p.1 > c.1 - 2.0 && p.1 < c.1 + 12.0 {
        let ring = (p.1 - c.1) as i32 % 3;
        return p_col(
            R_GOLD,
            if ring == 0 {
                4
            } else if p.0 < c.0 {
                3
            } else {
                2
            },
        );
    }
    for k in (0..=8).rev() {
        if k >= k_cnt {
            continue;
        }
        let nk = n - 2 * k * d;
        let v0 = k * (wh + 2) + 2 * k * d;
        // eave slab: one step wider all round, 2px thick, with upturned tips
        let ne = nk + 2;
        let ea = (0, v0 + wh - 2);
        let r = sub_i(q, ea);
        let (f, fc) = i_box(r.0, r.1, ne, ne, 2);
        // upturned corner tips at left and right extremes
        if (r.0 == -2 * ne || r.0 == 2 * ne - 1) && r.1 == ne + 2 {
            return p_col(sc.1, 3);
        }
        if f != 0 {
            if f == F_TOP {
                return p_col(sc.2, if fc.0 < 2 || fc.1 < 2 { 4 } else { 3 });
            }
            return p_col(sc.2, if f == F_LEFT { 1 } else { 0 });
        }
        if k == k_cnt - 1 {
            let rc = shade_roof(
                (q.0, q.1 - (v0 + wh)),
                nk,
                nk,
                0,
                nk.max(2),
                RF_HIP as i32,
                sc.2,
                sc.0,
                false,
            );
            if rc >= 0 {
                return rc;
            }
        }
        let (f, fc) = i_box(q.0, q.1 - v0, nk, nk, wh);
        if f != 0 {
            if f != F_TOP && fc.1 >= 1 && fc.1 <= 3 && (fc.0 % 4) == 2 {
                return if ctx.night > 0.45 {
                    p_col(R_LIGHT, if fc.1 == 2 { 4 } else { 3 })
                } else {
                    p_col(R_OUT, 1)
                };
            }
            return shade_box(f, fc, nk, nk, sc.0);
        }
    }
    TR
}

fn w_lattice(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    n: i32,
    sc: (usize, usize, usize),
    s: u32,
    _sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let ht = 150.0 + si(s, 330, 16) as f32;
    let bc = fpt(n as f32 * 0.5, n as f32 * 0.5);
    let dx = p.0 - bc.0;
    let y = p.1;
    if y < 0.0 || y > ht + 14.0 {
        return TR;
    }
    let w0 = n as f32 * 2.0 - 1.0;
    let t = (y / ht).clamp(0.0, 1.0);
    let w = w0 * (1.0 - t).powf(1.75) + 1.2;
    let ramp = if sc.0 == R_MARBLE {
        R_BRICK2
    } else if sc.0 == R_LACQ {
        R_LACQ
    } else {
        R_METAL
    };
    // antenna
    if y > ht - 2.0 {
        if (dx + 0.5).abs() < 0.6 {
            return p_col(R_METAL, 3);
        }
        return TR;
    }
    if dx.abs() > w {
        return TR;
    }
    // platforms
    let p1 = ht * 0.2;
    let p2 = ht * 0.47;
    let p3 = ht * 0.86;
    if (y - p1).abs() < 1.5 && dx.abs() < w + 2.0 {
        return p_col(ramp, if y > p1 { 4 } else { 1 });
    }
    if (y - p2).abs() < 1.0 {
        return p_col(ramp, if y > p2 { 4 } else { 1 });
    }
    if y > p3 && y < p3 + 4.0 {
        return p_col(ramp, if dx < 0.0 { 3 } else { 1 });
    }
    // arches between the legs below the first platform
    if y < p1 {
        let leg_w = 3.0 + (p1 - y) / p1 * 2.0;
        let leg = dx.abs() > w - leg_w || dx.abs() < leg_w * 0.6;
        if !leg {
            let ac = w * 0.5;
            let ex = (dx.abs() - ac) / (ac - leg_w * 0.5);
            let arch_top = p1 * 0.85 * (1.0 - ex * ex).max(0.0).sqrt();
            if y < arch_top {
                return TR;
            }
        }
    }
    // lattice: edges solid, interior diagonal X pattern
    let edge = dx.abs() > w - 1.5;
    let ix = (dx + 256.0).floor() as i32;
    let iy = y.floor() as i32;
    let lat = ((ix + iy) % 3 == 0) || ((ix - iy + 300) % 3 == 0);
    if !edge && !lat {
        return TR;
    }
    let mut sh = if dx < -0.5 {
        3
    } else if dx < 0.5 {
        2
    } else {
        1
    };
    if edge {
        sh = if dx < 0.0 { 2 } else { 0 };
    }
    if ctx.night > 0.5 && (ix * 7 + iy * 13) % 11 == 0 {
        return p_col(R_LIGHT, 4);
    }
    p_col(ramp, sh)
}

fn w_obelisk(q: (i32, i32), n: i32, sc: (usize, usize, usize), s: u32, _sp: (i32, i32)) -> i32 {
    let no = 4;
    let a = fpti((n - no) as f32 * 0.5, (n - no) as f32 * 0.5);
    let h = 100 + si(s, 340, 30) as i32;
    let qa = sub_i(q, a);
    let rc = roof_face((qa.0 as f32 + 0.5, qa.1 as f32 + 0.5), no, no, h, 6, 2);
    if rc != 0 {
        return p_col(R_GOLD, if rc == 1 { 4 } else { 2 });
    }
    let (f, fc) = i_box(qa.0, qa.1, no, no, h);
    if f != 0 {
        if f != F_TOP
            && fc.0 > 0
            && fc.0 < 2 * no - 1
            && (fc.1 % 5) < 3
            && (fc.0 % 2) == 1
            && fc.1 < h - 6
            && u01(pcg(((fc.0 * 131 + fc.1 * 7) as u32) ^ s)) < 0.45
        {
            return p_col(sc.0, if f == F_LEFT { 1 } else { 0 });
        }
        return shade_box(f, fc, no, no, sc.0);
    }
    // two step plinth
    let b = fpti((n - 10) as f32 * 0.5, (n - 10) as f32 * 0.5);
    let qb = sub_i(q, b);
    let (f, fc) = i_box(qb.0, qb.1 - 4, 6, 6, 3);
    if f != 0 {
        return shade_box(f, fc, 6, 6, sc.0);
    }
    let (f, fc) = i_box(qb.0, qb.1, 10, 10, 2);
    if f != 0 {
        return shade_box(f, fc, 10, 10, R_STONE);
    }
    TR
}

fn w_colosseum(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    n: i32,
    sc: (usize, usize, usize),
    s: u32,
    sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let bc = fpt(n as f32 * 0.5, n as f32 * 0.5);
    let rx = n as f32 * 1.38;
    let ry = rx * 0.5;
    let hc = n as f32 * 0.55 + 6.0;
    let d = (p.0 - bc.0, p.1 - bc.1);
    if d.0.abs() >= rx {
        return TR;
    }
    let nx = d.0 / rx;
    let e = ry * (1.0 - nx * nx).max(0.0).sqrt();
    // ruined crown on the right half
    let ruin = if nx > 0.25 {
        ((0.5 + 0.5 * (d.0 * 0.9 + (s & 15) as f32).sin()) * 5.0).floor()
            * smoothstep(0.25, 0.6, nx)
    } else {
        0.0
    };
    let hl = hc - ruin;
    let dt = (d.0 / rx, (d.1 - hl) / ry);
    let rt = len2(dt.0, dt.1);
    if rt <= 1.0 {
        if rt > 0.78 {
            return p_col(sc.0, if dt.1 > 0.0 { 2 } else { 4 });
        }
        // inside: arena floor or far inner wall
        let df = (d.0 / (rx * 0.78), (d.1 - 2.0) / (ry * 0.78));
        if len2(df.0, df.1) <= 1.0
            && d.1 < 2.0 + ry * 0.78 * (1.0 - df.0 * df.0).max(0.0).sqrt() - 0.5
        {
            return p_col(R_SAND, if pr(sp.0, sp.1, 351) < 0.1 { 2 } else { 3 });
        }
        let col = (d.0 * 0.5 + 64.0).floor() as i32;
        if (col & 1) == 0 && (d.1.floor() as i32 % 4) != 0 {
            return p_col(R_OUT, 1);
        }
        return p_col(sc.0, 1);
    }
    if d.1 >= -e && d.1 < hl - e {
        let hy = d.1 + e;
        let tier_h = (hc / 3.0) as i32;
        let step_h = tier_h.max(3);
        let tier = hy as i32 / step_h;
        let ang = nx.clamp(-1.0, 1.0).asin();
        let col = (ang * n as f32 * 0.9 + 100.0).floor() as i32;
        let cx = gl_fract(ang * n as f32 * 0.9);
        let iy = hy.rem_euclid(step_h as f32);
        let mut arch = cx > 0.25 && cx < 0.85 && iy > 1.0 && iy < tier_h as f32 - 1.0 && tier < 3;
        if arch && iy > tier_h as f32 - 2.0 && (cx < 0.4 || cx > 0.7) {
            arch = false;
        }
        let sh = cyl_shade(nx);
        if arch {
            return if ctx.night > 0.5 && (col % 3 == 0) {
                p_col(R_LIGHT, 2)
            } else {
                p_col(R_OUT, if sh > 2 { 2 } else { 1 })
            };
        }
        if iy as i32 == 0 {
            return p_col(sc.0, (sh + 1).min(4));
        }
        return p_col(sc.0, sh);
    }
    TR
}

fn w_needle(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    n: i32,
    sc: (usize, usize, usize),
    s: u32,
    _sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let bc = fpt(n as f32 * 0.5, n as f32 * 0.5);
    let h = 140.0 + si(s, 360, 20) as f32;
    let d = (p.0 - bc.0, p.1 - bc.1);
    let waist = h * 0.42;
    let sau = h * 0.74;
    // spire + cap
    if d.1 > sau + 9.0 && d.1 < h && (d.0 + 0.5).abs() < 0.6 {
        return p_col(R_METAL, 3);
    }
    if d.1 > sau + 5.0 && d.1 < sau + 9.0 && d.0.abs() < 3.0 - (d.1 - sau - 5.0) * 0.6 {
        return p_col(R_WHITE, if d.0 < 0.0 { 4 } else { 2 });
    }
    // saucer
    let sr0 = 10.0 + n as f32 * 0.25;
    let (cf, nx, hy) = i_cyl(p, (bc.0, bc.1 + sau), sr0, 4.0);
    if cf == 2 {
        return p_col(
            if sc.1 == R_GOLD { R_GOLD } else { R_FRED },
            if len2(d.0 / sr0, (d.1 - (sau + 4.0)) / (sr0 * 0.5)) < 0.7 {
                3
            } else {
                4
            },
        );
    }
    if cf == 1 {
        if hy > 1.0 && hy < 3.0 {
            return if ctx.night > 0.4 && ((d.0.floor() as i32) & 1) == 0 {
                p_col(R_LIGHT, 4)
            } else {
                p_col(R_GLASS, cyl_shade(nx))
            };
        }
        return p_col(R_WHITE, cyl_shade(nx));
    }
    // shaft above the waist
    if d.1 > waist && d.1 < sau && d.0.abs() < 1.5 {
        return p_col(
            R_WHITE,
            if d.0 < -0.5 {
                3
            } else if d.0 < 0.5 {
                2
            } else {
                1
            },
        );
    }
    // tripod legs converging to the waist
    if d.1 >= 0.0 && d.1 <= waist {
        let t = d.1 / waist;
        let spread = (1.0 - t) * n as f32 * 1.6;
        for k in 0..3 {
            let lx = if k == 0 {
                -spread
            } else if k == 1 {
                spread
            } else {
                0.0
            };
            if (d.0 - lx).abs() < 1.2 {
                return p_col(
                    R_WHITE,
                    if k == 0 {
                        3
                    } else if k == 1 {
                        1
                    } else {
                        2
                    },
                );
            }
        }
    }
    TR
}

fn w_clock(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    n: i32,
    sc: (usize, usize, usize),
    s: u32,
    _sp: (i32, i32),
) -> i32 {
    let nc = 6;
    let a = fpti((n - nc) as f32 * 0.5, (n - nc) as f32 * 0.5);
    let h = 78 + si(s, 370, 20) as i32;
    let rh = 3 * nc;
    let qa = sub_i(q, a);
    // pinnacles at the top corners
    let pa = (qa.0 as f32 + 0.5, qa.1 as f32 + 0.5);
    for k in 0..3 {
        let pc = if k == 0 {
            fpt(0.5, 0.5)
        } else if k == 1 {
            fpt(nc as f32 - 0.5, 0.5)
        } else {
            fpt(0.5, nc as f32 - 0.5)
        };
        let (in_c, nx) = i_cone(pa, (pc.0, pc.1 + h as f32), 1.6, 7.0);
        if in_c && pa.1 >= pc.1 + h as f32 {
            return p_col(sc.1, if nx < 0.0 { 4 } else { 2 });
        }
    }
    let rc = shade_roof(qa, nc, nc, h, rh, RF_HIP as i32, sc.2, sc.0, false);
    if rc >= 0 {
        return rc;
    }
    let (f, fc) = i_box(qa.0, qa.1, nc, nc, h);
    if f != 0 {
        if f == F_TOP {
            return p_col(sc.0, 3);
        }
        let len = 2 * nc;
        let cc = (len as f32 * 0.5, h as f32 - 9.0);
        let dd = (fc.0 as f32 + 0.5 - cc.0, fc.1 as f32 + 0.5 - cc.1);
        let rr = len2(dd.0, dd.1);
        if rr < 3.6 {
            if rr > 2.9 {
                return p_col(R_OUT, 1);
            }
            let tm = ctx.wall;
            let am = -tm * TAU / 60.0 + FRAC_PI_2;
            let ah = -tm * TAU / 720.0 + FRAC_PI_2;
            let hm = (am.cos(), am.sin());
            let hh = (ah.cos(), ah.sin());
            let dm = cr2(hm.0, hm.1, dd.0, dd.1).abs();
            let dh = cr2(hh.0, hh.1, dd.0, dd.1).abs();
            if (dd.0 * hm.0 + dd.1 * hm.1) > 0.0 && dm < 0.5 && rr < 2.8 {
                return p_col(R_OUT, 0);
            }
            if (dd.0 * hh.0 + dd.1 * hh.1) > 0.0 && dh < 0.55 && rr < 1.9 {
                return p_col(R_OUT, 0);
            }
            return if ctx.night > 0.4 {
                p_col(R_LIGHT, 4)
            } else {
                p_col(R_MARBLE, 4)
            };
        }
        if fc.1 > h - 4 && (fc.0 % 3) == 1 {
            return p_col(R_OUT, 1);
        }
        if fc.1 < h - 14 && (fc.0 % 4) == 2 && (fc.1 % 6) > 1 {
            let wid = fc.1 / 6 * 7 + fc.0;
            return if ctx.win_lit(s, f, wid) {
                win_col(s, f, wid, 3)
            } else {
                p_col(R_OUT, 1 + 2 * i32::from(ctx.night > 0.4))
            };
        }
        if (fc.0 % 4) == 0 && fc.0 > 0 {
            return p_col(sc.0, if f == F_LEFT { 3 } else { 2 });
        }
        return shade_box(f, fc, nc, nc, sc.0);
    }
    // base hall
    let bh = 10;
    let ns = n - 4;
    let qb = sub_i(q, fpti(2.0, 2.0));
    let (f, fc) = i_box(qb.0, qb.1, ns, ns, bh);
    if f != 0 {
        if f != F_TOP && fc.1 > 2 && fc.1 < 7 && (fc.0 % 4) == 2 {
            let wid = fc.0 + fc.1 * 7;
            return if ctx.win_lit(s, f, wid) {
                win_col(s, f, wid, 3)
            } else {
                p_col(R_OUT, 1 + 2 * i32::from(ctx.night > 0.4))
            };
        }
        return shade_box(f, fc, ns, ns, sc.0);
    }
    TR
}

fn w_temple(q: (i32, i32), n: i32, sc: (usize, usize, usize), _s: u32, _sp: (i32, i32)) -> i32 {
    let l = n;
    let r = (((n * 2) / 3) & !1).max(8);
    let a = fpti(0.0, (n - r) as f32 * 0.5);
    let qa = sub_i(q, a);
    let h = 14 + n / 3;
    let base = 6;
    let rh = r / 2;
    let qab = (qa.0, qa.1 - base);
    let rc = shade_roof(qab, l, r, h, rh, RF_GABLE_S as i32, sc.2, sc.0, false);
    if rc >= 0 {
        if roof_face((qab.0 as f32 + 0.5, qab.1 as f32 + 0.5), l, r, h, rh, 0) == 3 {
            return p_col(sc.0, 3); // marble pediment
        }
        return rc;
    }
    let (f, fc) = i_box(qab.0, qab.1, l, r, h);
    if f != 0 {
        if f == F_TOP {
            return p_col(sc.0, 3);
        }
        let len = if f == F_LEFT { 2 * l } else { 2 * r };
        if fc.1 >= h - 3 {
            return p_col(
                sc.1,
                if fc.1 == h - 1 {
                    4
                } else if f == F_LEFT {
                    3
                } else {
                    2
                },
            );
        }
        if fc.0 == len - 1 {
            return p_col(sc.0, 1);
        }
        let cc = fc.0 % 3;
        if cc == 2 {
            return p_col(R_OUT, if f == F_LEFT { 1 } else { 0 });
        }
        return p_col(
            sc.0,
            if f == F_LEFT {
                if cc == 0 { 4 } else { 3 }
            } else if cc == 0 {
                2
            } else {
                1
            },
        );
    }
    for k in (0..=2).rev() {
        let ins = 2 - k;
        let ao_f = fpti(-(ins as f32), -(ins as f32));
        let ao = (ao_f.0, ao_f.1 + 2 * k);
        let qs = sub_i(qa, ao);
        let (f, fc) = i_box(qs.0, qs.1, l + 2 * ins, r + 2 * ins, 2);
        if f != 0 {
            return shade_box(f, fc, l + 2 * ins, r + 2 * ins, sc.0);
        }
    }
    TR
}

fn w_onion(q: (i32, i32), n: i32, sc: (usize, usize, usize), s: u32, sp: (i32, i32)) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let bc = fpt(n as f32 * 0.5, n as f32 * 0.5);
    const PAL: [usize; 6] = [R_FRED, R_FBLU, R_COPPER, R_GOLD, R_FYEL, R_WHITE];
    // order: front tower, central tower, left, right, back
    const OXS: [i32; 5] = [0, 0, -110, 110, 0];
    const OYS: [i32; 5] = [-55, 0, 0, 0, 55];
    const HSS: [i32; 5] = [42, 78, 50, 55, 45];
    const RSS: [i32; 5] = [400, 600, 400, 400, 350];
    for k in 0..5 {
        let b = (
            bc.0 + OXS[k] as f32 * 0.01 * n as f32,
            bc.1 + OYS[k] as f32 * 0.01 * n as f32 + 8.0,
        );
        let h = n as f32 * 2.6 * HSS[k] as f32 * 0.01 + 10.0;
        let r = RSS[k] as f32 * 0.01 + n as f32 * 0.05;
        let c1 = PAL[(k + (s & 7) as usize) % 6];
        let c2 = PAL[(k + 2 + ((s >> 3) & 7) as usize) % 6];
        let c = onion(p, (b.0, b.1 + h), r * 1.45, r * 2.6, c1, c2, sp);
        if c >= 0 {
            return c;
        }
        let (cf, nx, hy) = i_cyl(p, b, r, h);
        if cf != 0 {
            let m7 = (hy as i32) % 7;
            if cf == 1 && m7 == 3 {
                return p_col(sc.1, cyl_shade(nx) + 1);
            }
            if cf == 1 && m7 > 3 && nx.abs() < 0.5 && m7 < 6 {
                return p_col(R_OUT, 1);
            }
            return p_col(sc.0, cyl_shade(nx));
        }
    }
    let (f, fc) = i_box(q.0, q.1, n, n, 8);
    if f != 0 {
        if f != F_TOP && fc.1 >= 2 && fc.1 <= 5 && (fc.0 % 4) == 2 {
            return p_col(R_OUT, 1);
        }
        return shade_box(f, fc, n, n, sc.0);
    }
    TR
}

fn w_wheel(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    n: i32,
    sc: (usize, usize, usize),
    _s: u32,
    _sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let bc = fpt(n as f32 * 0.5, n as f32 * 0.5);
    let rw = (n as f32 * 1.25).min(38.0);
    let hub = (bc.0, bc.1 + rw + 5.0);
    let d = (p.0 - hub.0, p.1 - hub.1);
    let rr = len2(d.0, d.1);
    let rot = ctx.time * 0.35;
    // gondolas (stay upright)
    const GC: [usize; 4] = [R_FRED, R_FYEL, R_FBLU, R_MINT];
    for k in 0..12 {
        let a = rot + k as f32 * (TAU / 12.0);
        let g = (hub.0 + a.cos() * rw, hub.1 + a.sin() * rw - 2.5);
        let dg = (p.0 - g.0, p.1 - g.1);
        if dg.0.abs() < 1.6 && dg.1 > -1.5 && dg.1 < 1.5 {
            return p_col(GC[k & 3], if dg.1 > 0.5 { 4 } else { 2 });
        }
    }
    if (rr - rw).abs() < 0.75 {
        return p_col(
            if sc.0 == R_MARBLE { R_WHITE } else { R_METAL },
            if d.1 > 0.0 { 4 } else { 2 },
        );
    }
    if (rr - rw * 0.62).abs() < 0.55 {
        return p_col(R_METAL, 2);
    }
    if rr < rw {
        for k in 0..8 {
            let a = rot + k as f32 * (TAU / 8.0);
            let sd = (a.cos(), a.sin());
            if cr2(sd.0, sd.1, d.0, d.1).abs() < 0.5 && (sd.0 * d.0 + sd.1 * d.1) > 0.0 {
                return if ctx.night > 0.5 && (k & 1) == 0 {
                    p_col(R_NEON, 3)
                } else {
                    p_col(R_METAL, 3)
                };
            }
        }
    }
    if rr < 2.0 {
        return p_col(R_OUT, 2);
    }
    // A frame
    for k in 0..2 {
        let foot = (bc.0 + if k == 0 { -1.0 } else { 1.0 } * rw * 0.45, bc.1);
        if seg_d(p, foot, hub) < 1.0 && p.1 < hub.1 {
            return p_col(R_METAL, if k == 0 { 3 } else { 1 });
        }
    }
    let qb = sub_i(q, fpti(n as f32 * 0.5 - 3.0, n as f32 * 0.5 - 3.0));
    let (f, fc) = i_box(qb.0, qb.1, 6, 6, 3);
    if f != 0 {
        return shade_box(f, fc, 6, 6, R_CONC);
    }
    TR
}

fn w_lighthouse(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    n: i32,
    _sc: (usize, usize, usize),
    s: u32,
    sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let bc = fpt(n as f32 * 0.5, n as f32 * 0.5);
    let h = 92.0 + si(s, 380, 22) as f32;
    let d = (p.0 - bc.0, p.1 - bc.1);
    let r0 = 7.0;
    // beam
    if ctx.night > 0.35 {
        let a = ctx.wall * 1.3;
        let cs = a.cos();
        let yb = h + 3.0;
        let dy = d.1 - yb;
        if cs.abs() > 0.25
            && sign_f(d.0) == sign_f(cs)
            && d.0.abs() > 3.0
            && d.0.abs() < n as f32 * 1.9
            && dy.abs() < 1.0 + d.0.abs() * 0.12 * cs.abs()
            && bayer4(sp.0, sp.1) < 0.6 * cs.abs()
        {
            return p_col(R_LIGHT, 4);
        }
    }
    let (in_d, nn) = i_dome(p, (bc.0, bc.1 + h + 6.0), 3.5, 3.0);
    if in_d && p.1 >= bc.1 + h + 6.0 {
        return p_col(R_FRED, ball_shade(nn, sp));
    }
    let (cf, nx, _) = i_cyl(p, (bc.0, bc.1 + h), 3.2, 6.0);
    if cf != 0 {
        return if ctx.night > 0.35 {
            p_col(R_LIGHT, 4)
        } else {
            p_col(R_GLASS2, cyl_shade(nx) + 1)
        };
    }
    let (cf, _, _) = i_cyl(p, (bc.0, bc.1 + h - 2.0), 5.0, 2.0);
    if cf != 0 {
        return p_col(R_OUT, if cf == 2 { 2 } else { 1 });
    }
    // tapered striped tower
    if d.1 >= -3.0 && d.1 < h - 2.0 {
        let t = (d.1 / h).clamp(0.0, 1.0);
        let r = r0 * (1.0 - 0.45 * t);
        if d.0.abs() < r {
            let e = 0.5 * r * (1.0 - (d.0 / r) * (d.0 / r)).max(0.0).sqrt();
            if d.1 >= -e {
                let band = ((d.1 + e) / 7.0).floor() as i32;
                let sh = cyl_shade(d.0 / r);
                if ((d.1 + e) as i32) % 14 == 9 && d.0.abs() < 1.0 {
                    return if ctx.night > 0.4 {
                        p_col(R_LIGHT, 3)
                    } else {
                        p_col(R_OUT, 1)
                    };
                }
                return p_col(if (band & 1) == 0 { R_WHITE } else { R_FRED }, sh);
            }
        }
    }
    // keeper's house
    let hq = sub_i(q, fpti(1.0, n as f32 - 6.0));
    let rc = shade_roof(hq, 5, 4, 5, 6, RF_GABLE_S as i32, R_ROOFR, R_WHITE, false);
    if rc >= 0 {
        return rc;
    }
    let (f, fc) = i_box(hq.0, hq.1, 5, 4, 5);
    if f != 0 {
        return shade_box(f, fc, 5, 4, R_WHITE);
    }
    TR
}

fn w_arch(q: (i32, i32), n: i32, _sc: (usize, usize, usize), s: u32, _sp: (i32, i32)) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let bc = fpt(n as f32 * 0.5, n as f32 * 0.5);
    let wa = n as f32 * 1.55;
    let ha = 108.0 + si(s, 390, 12) as f32;
    let d = (p.0 - bc.0, p.1 - bc.1);
    if d.0.abs() > wa + 4.0 || d.1 < -2.0 || d.1 > ha + 3.0 {
        return TR;
    }
    let x = (d.0 / wa).clamp(-1.0, 1.0);
    let yc = ha * (1.0 - x * x);
    let slope = -2.0 * ha * x / wa;
    let dist = (d.1 - yc) / (1.0 + slope * slope).sqrt();
    let th = 1.4 + 2.6 * (1.0 - yc / ha);
    if dist.abs() < th && d.0.abs() < wa + th {
        let side = if d.0 < 0.0 { 1.0 } else { -1.0 };
        if dist * side > th - 1.0 && d.0 < 0.0 {
            return p_col(R_WHITE, 4);
        }
        return p_col(R_METAL, if d.0 < 0.0 { 3 } else { 1 });
    }
    TR
}

// --------------------------------------------------------------- satellites

#[allow(clippy::too_many_arguments)]
fn w_satellite(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    at: (f32, f32),
    kind: usize,
    sc: (usize, usize, usize),
    s: u32,
    biome: u8,
    sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let at_fl = (at.0.floor(), at.1.floor());
    let at_i = (at_fl.0 as i32, at_fl.1 as i32);
    if kind == 1 {
        // plaza trees stand in a raised stone planter, never straight on the paving
        let tb = (at_fl.0, at_fl.1 + 2.0);
        let c = super::sprites_nature::draw_tree(
            ctx,
            p,
            tb,
            tree_kind(s, biome, ctx.g_tree_style, 1),
            13,
            1.0,
            biome,
            s,
            1,
            0.5,
            sp,
        );
        if c >= 0 {
            return c;
        }
        let qp = (q.0 - at_i.0, q.1 - at_i.1 + 2);
        let (f, fc) = i_box(qp.0, qp.1, 2, 2, 2);
        if f == F_TOP {
            return if biome == B_SNOW {
                p_col(R_SNOW, 4)
            } else if fc.0 < 2 || fc.1 < 2 || fc.0 > 5 || fc.1 > 5 {
                p_col(R_STONE, 4)
            } else {
                p_col(R_MUD, if pr(sp.0, sp.1, 391) < 0.3 { 1 } else { 2 })
            };
        }
        if f != 0 {
            return shade_box(f, fc, 2, 2, R_STONE);
        }
        return TR;
    }
    if kind == 2 {
        // small obelisk
        let qa = sub_i(q, at_i);
        let rc = roof_face((qa.0 as f32 + 0.5, qa.1 as f32 + 0.5), 1, 1, 14, 2, 2);
        if rc != 0 {
            return p_col(R_GOLD, if rc == 1 { 4 } else { 2 });
        }
        let (f, fc) = i_box(qa.0, qa.1, 1, 1, 14);
        if f != 0 {
            return shade_box(f, fc, 1, 1, sc.0);
        }
        return TR;
    }
    if kind == 3 {
        // ornate lamp
        let r = sub_i(q, at_i);
        if r.0 == 0 && r.1 >= 0 && r.1 < 10 {
            return p_col(R_OUT, 2);
        }
        if r.1 >= 10 && r.1 < 12 && r.0 >= -1 && r.0 <= 1 {
            return if ctx.night > 0.35 {
                p_col(R_LIGHT, 4)
            } else {
                p_col(R_GOLD, 3)
            };
        }
        return TR;
    }
    if kind == 4 {
        // statue on pedestal
        let qa = sub_i(q, at_i);
        let (f, fc) = i_box(qa.0, qa.1, 1, 1, 4);
        if f != 0 {
            return shade_box(f, fc, 1, 1, R_STONE);
        }
        let d = (p.0 - at_i.0 as f32, p.1 - (at_i.1 as f32 + 5.0));
        if len2(d.0, d.1 - 5.0) < 1.2 {
            return p_col(R_COPPER, 3);
        }
        if d.0.abs() < 1.0 && d.1 >= 0.0 && d.1 < 4.5 {
            return p_col(R_COPPER, if d.0 < 0.0 { 3 } else { 1 });
        }
    }
    TR
}

// --------------------------------------------------------------- assembly

pub fn draw_wonder(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    fp: (u8, u8),
    biome: u8,
    squash: i32,
    sp: (i32, i32),
) -> i32 {
    let l = 8 * fp.0 as i32;
    let r = 8 * fp.1 as i32;
    let m = 2 + si(s, 395, 2) as i32;
    let mut n = l.min(r) - 2 * m;
    n -= n & 1;
    let fs0 = (l - n) / 2;
    let ft0 = (r - n) / 2;
    let ba = fpti(fs0 as f32, ft0 as f32);
    let body = wonder_body(s, biome);
    let sc = w_scheme(s, biome, body);
    let base_t = si(s, 396, 3);
    let sat = si(s, 397, 5);
    let plinth_h = if base_t == 0 {
        0
    } else if base_t == 1 {
        2
    } else {
        4
    };
    // satellites on the side corners (drawn first: they stand in front of the body's flanks)
    if sat > 0 {
        let col = w_satellite(ctx, q, fpt(1.5, 1.5), sat, sc, s, biome, sp);
        if col >= 0 {
            return col;
        }
        let col = w_satellite(
            ctx,
            q,
            fpt(l as f32 - 1.5, 1.5),
            sat,
            sc,
            s.wrapping_add(1),
            biome,
            sp,
        );
        if col >= 0 {
            return col;
        }
        let col = w_satellite(
            ctx,
            q,
            fpt(1.5, r as f32 - 1.5),
            sat,
            sc,
            s.wrapping_add(2),
            biome,
            sp,
        );
        if col >= 0 {
            return col;
        }
    }
    let qb = (q.0 - ba.0, q.1 - ba.1 - plinth_h + squash);
    let col = match body {
        WB_PYRAMID => w_pyramid(qb, n, if (s & 16) != 0 { n } else { (3 * n) / 2 }, sc, sp),
        WB_ZIGGURAT => w_ziggurat(qb, n, sc, s, sp),
        WB_DOMEHALL => w_dome_hall(ctx, qb, n, sc, s, sp, (s & 32) != 0),
        WB_PAGODA => w_pagoda(ctx, qb, n, sc, s, sp),
        WB_LATTICE => w_lattice(ctx, qb, n, sc, s, sp),
        WB_OBELISK => w_obelisk(qb, n, sc, s, sp),
        WB_COLOSSEUM => w_colosseum(ctx, qb, n, sc, s, sp),
        WB_NEEDLE => w_needle(ctx, qb, n, sc, s, sp),
        WB_CLOCK => w_clock(ctx, qb, n, sc, s, sp),
        WB_TEMPLE => w_temple(qb, n, sc, s, sp),
        WB_ONION => w_onion(qb, n, sc, s, sp),
        WB_WHEEL => w_wheel(ctx, qb, n, sc, s, sp),
        WB_LIGHTHOUSE => w_lighthouse(ctx, qb, n, sc, s, sp),
        _ => w_arch(qb, n, sc, s, sp),
    };
    if col >= 0 {
        return col;
    }
    // plinth (steps, each 2px tall and one step wider)
    if plinth_h > 0 {
        if base_t == 2 {
            let q1 = sub_i(q, ba);
            let (f, fc) = i_box(q1.0, q1.1, n + 2, n + 2, 2);
            if f != 0 {
                return shade_box(f, fc, n + 2, n + 2, sc.0);
            }
            let q2 = (q.0 - ba.0, q.1 - (ba.1 - 4));
            let (f, fc) = i_box(q2.0, q2.1, n + 4, n + 4, 2);
            if f != 0 {
                return shade_box(f, fc, n + 4, n + 4, R_STONE);
            }
        } else {
            let q1 = (q.0 - ba.0, q.1 - (ba.1 - 2));
            let (f, fc) = i_box(q1.0, q1.1, n + 2, n + 2, 2);
            if f != 0 {
                return shade_box(f, fc, n + 2, n + 2, R_STONE);
            }
        }
    }
    TR
}

// ============================================================================
//  scene_p2: program 2 (landmarks & wonders)
// ============================================================================

/// Dispatch landmark & wonder sprites matching `scene_p2`'s `drawMine`.
pub fn draw_p2(
    ctx: &mut DrawCtx<'_>,
    ci: &CellData,
    _an: (i32, i32),
    q: (i32, i32),
    squash: i32,
    sp: (i32, i32),
) -> i32 {
    ctx.g_tree_style = ST_MODERN;
    match ci.arch {
        A_CHURCH => draw_church(ctx, q, ci.seed, ci.biome, squash, sp),
        A_WONDER => draw_wonder(ctx, q, ci.seed, ci.fp, ci.biome, squash, sp),
        A_CHAPEL => draw_chapel(ctx, q, ci.seed, ci.biome, squash, sp),
        A_TOWNHALL => draw_townhall(ctx, q, ci.seed, ci.biome, ci.style, squash, sp),
        A_STADIUM => draw_stadium(ctx, q, ci.seed, ci.fp, ci.biome, squash, sp),
        A_WIND => draw_wind(ctx, q, ci.seed, ci.biome, squash, sp),
        A_SHRINE => draw_shrine(ctx, q, ci.seed, ci.biome, squash, sp),
        A_TEMPLE => draw_temple(ctx, q, ci.seed, ci.biome, squash, sp),
        A_MOSQUE => draw_mosque(ctx, q, ci.seed, ci.biome, squash, sp),
        A_XTREE => draw_xtree(ctx, q, ci.seed, ci.biome, squash, sp),
        A_HOLO => draw_holo(ctx, q, ci.seed, ci.biome, squash, sp),
        A_TERMINAL => draw_terminal(ctx, q, ci.seed, ci.fp, ci.biome, squash, sp),
        A_CTOWER => draw_ctower(ctx, q, ci.seed, ci.biome, squash, sp),
        _ => TR,
    }
}
