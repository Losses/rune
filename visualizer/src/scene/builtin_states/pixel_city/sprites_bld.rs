//! Buildings: district styles, civic buildings, parametric buildings, and the
//! program 1 dispatcher.

use super::palette::*;
use super::sprites_core::*;
use super::world::*;

#[inline]
fn iv2(v: (f32, f32)) -> (i32, i32) {
    (v.0 as i32, v.1 as i32)
}

#[inline]
fn add_f(a: (f32, f32), b: (f32, f32)) -> (f32, f32) {
    (a.0 + b.0, a.1 + b.1)
}

#[inline]
fn sub_i(a: (i32, i32), b: (i32, i32)) -> (i32, i32) {
    (a.0 - b.0, a.1 - b.1)
}

#[inline]
fn glsl_fract(x: f32) -> f32 {
    x - x.floor()
}

// ============================================================================
//  District styles for the everyday buildings (program 1).
// ============================================================================

/// Upturned eave tips and ridge horns for East Asian tile roofs (on top of a hip roof).
fn eave_flicks(p: (f32, f32), l: i32, r: i32, h: i32, _rh: i32, ramp: usize) -> i32 {
    let lt = add_f(fpt(l as f32, 0.0), (0.0, h as f32));
    let rt = add_f(fpt(0.0, r as f32), (0.0, h as f32));
    let ft = (0.0, h as f32);
    let d1 = (p.0 - lt.0, p.1 - lt.1);
    let d2 = (p.0 - rt.0, p.1 - rt.1);
    let d3 = (p.0 - ft.0, p.1 - ft.1);
    if d1.0 < -0.5 && d1.0 > -2.6 && d1.1 > -0.5 && d1.1 < 1.5 + (-d1.0 - 0.5) * 0.6 {
        return p_col(ramp, 2);
    }
    if d2.0 > 0.5 && d2.0 < 2.6 && d2.1 > -0.5 && d2.1 < 1.5 + (d2.0 - 0.5) * 0.6 {
        return p_col(ramp, 1);
    }
    if d3.0.abs() < 0.6 && d3.1 > -1.5 && d3.1 < 0.5 {
        return p_col(ramp, 2);
    }
    TR
}

/// Painted geometric band (Ndebele-like) for African walls: `c` column, `r` row.
fn paint_band(c: i32, r: i32, s: u32, wall: usize) -> i32 {
    let k = (c + (r >> 1)) % 6;
    if r == 1 || r == 4 {
        return p_col(R_OUT, 1);
    }
    if r == 2 || r == 3 {
        return if k < 2 {
            p_col(R_FRED, 3)
        } else if k < 4 {
            p_col(R_WHITE, 4)
        } else {
            p_col(if (s & 1) != 0 { R_FBLU } else { R_OCHRE }, 3)
        };
    }
    p_col(wall, 3)
}

/// Houses by cultural district style.
pub fn style_house(
    ctx: &DrawCtx<'_>,
    style: u8,
    q: (i32, i32),
    s: u32,
    biome: u8,
    squash: i32,
    sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let snow = biome == B_SNOW || style == ST_XMAS;

    if style == ST_TOKYO {
        // compact two-storey house: tiled hip roof, siding, balcony, air-con unit
        let l = 5 + si(s, 21, 2) as i32;
        let r = 5;
        let h = (11 + si(s, 23, 3) as i32 - squash).max(5);
        let qa = sub_i(q, iv2(fpt((8 - l) as f32 * 0.5, 1.5)));
        let roofc = if (s & 8) != 0 {
            R_TILEJ
        } else if (s & 16) != 0 {
            R_SLATE
        } else {
            R_TERRA
        };
        let wall = if (s & 32) != 0 {
            R_CREAM
        } else if (s & 64) != 0 {
            R_WHITE
        } else {
            R_PEACH
        };
        let rc = shade_roof(qa, l, r, h, l, RF_HIP as i32, roofc, wall, snow);
        if rc >= 0 {
            return rc;
        }
        // AC unit hung on the right wall
        let ac_off = iv2(fpt(0.0, r as f32 - 2.0));
        let (f, fc) = i_box(qa.0 - ac_off.0, qa.1 - ac_off.1 - 3, 1, 1, 2);
        if f != 0 && q.0 >= qa.0 && (f == F_RIGHT || f == F_TOP) {
            return shade_box(f, fc, 1, 1, R_WHITE);
        }
        let (f, fc) = i_box(qa.0, qa.1, l, r, h);
        if f == 0 {
            return TR;
        }
        if f == F_TOP {
            return shade_box(f, fc, l, r, roofc);
        }
        let len = if f == F_LEFT { 2 * l } else { 2 * r };
        let (c, row) = fc;
        let ws = if f == F_LEFT { 2 } else { 1 };
        if c == len - 1 {
            return p_col(wall, 0);
        }
        if f == F_LEFT && row == 6 && c >= 1 && c <= len - 3 {
            return p_col(R_METAL, 3); // balcony rail
        }
        if f == F_LEFT && row == 5 && c >= 1 && c <= len - 3 && (c & 1) == 0 {
            return p_col(R_METAL, 1);
        }
        if f == F_LEFT && row < 4 && (2..=3).contains(&c) {
            return p_col(R_WOOD, if row == 3 { 1 } else { 0 }); // door
        }
        let win = c >= 1
            && c <= len - 3
            && ((c - 1) % 4) <= 1
            && (row == 2 || row == 3 || row == 8 || row == 9)
            && !(f == F_LEFT && c <= 4 && row < 4);
        if win {
            let wid = (c - 1) / 4 + (row / 5) * 13;
            let core = (c - 1) % 4 == 0 && (row == 2 || row == 8);
            return if ctx.win_lit(s, f, wid) {
                win_col(s, f, wid, if core { 4 } else { 3 })
            } else {
                p_col(R_GLASS, ws + i32::from(row == 3 || row == 9))
            };
        }
        if (row % 2) == 0 && c > 0 {
            return p_col(wall, ws); // siding lines
        }
        return p_col(wall, if c == 0 && f == F_LEFT { 3 } else { ws });
    }

    if style == ST_JPRURAL {
        // minka: low timber-and-plaster walls under a thick thatched hip roof with a ridge cap
        let l = 7;
        let r = 5;
        let h = (6 - squash / 2).max(3);
        let qa = sub_i(q, iv2(fpt(0.5, 1.5)));
        let tile = (s & 4) != 0;
        let roofc = if tile { R_TILEJ } else { R_THATCH2 };
        let rh = if tile { 7 } else { 11 };
        // eave overhang: the roof footprint is one step larger and its anchor 1 px lower
        let qr = (qa.0, qa.1 + 1);
        let pr = (qr.0 as f32 + 0.5, qr.1 as f32 + 0.5);
        let rc = shade_roof(qr, l + 1, r + 1, h, rh, RF_HIP as i32, roofc, R_WOOD, snow);
        if rc >= 0 {
            if !snow && roof_face((pr.0, pr.1 + 2.0), l + 1, r + 1, h, rh, RF_HIP as i32) == 0 {
                return p_col(if tile { R_OUT } else { R_TILEJ }, 2); // ridge cap
            }
            if !tile && !snow && shade_of(rc) >= 2 && ((q.1 + (q.0 >> 2)) % 4) == 0 {
                return p_col(R_THATCH2, 1); // thatch layers
            }
            return rc;
        }
        if tile {
            let ef = eave_flicks(pr, l + 1, r + 1, h, rh, R_TILEJ);
            if ef >= 0 {
                return ef;
            }
        }
        let (f, fc) = i_box(qa.0, qa.1, l, r, h);
        if f == 0 {
            return TR;
        }
        if f == F_TOP {
            return p_col(R_WOOD, 1);
        }
        let len = if f == F_LEFT { 2 * l } else { 2 * r };
        let (c, row) = fc;
        if c == len - 1 || (c % 4) == 0 || row == 0 || row == h - 1 {
            return p_col(R_WOOD, if f == F_LEFT { 1 } else { 0 }); // timber frame
        }
        if f == F_LEFT && row < h - 1 && (5..=10).contains(&c) {
            if row == 2 || (c & 1) == 0 {
                return if ctx.night > 0.4 {
                    p_col(R_WOOD, 1)
                } else {
                    p_col(R_OUT, 1)
                };
            }
            return if ctx.night > 0.4 {
                p_col(R_LIGHT, if row == 1 || row == 3 { 4 } else { 3 })
            } else {
                p_col(R_CREAM, 4)
            }; // shoji
        }
        if f == F_RIGHT && (2..=3).contains(&c) && (2..=3).contains(&row) {
            return if ctx.win_lit(s, f, 1) {
                win_col(s, f, 1, if c == 2 && row == 2 { 4 } else { 3 })
            } else {
                p_col(R_WOOD, 0)
            };
        }
        return p_col(R_WHITE, if f == F_LEFT { 3 } else { 2 });
    }

    if style == ST_CHINA {
        // courtyard house: grey brick wall ring with a red gate, a tiled main hall inside
        let h = (8 - squash / 2).max(4);
        let qa = sub_i(q, iv2(fpt(2.0, 2.0)));
        let rc = shade_roof(qa, 5, 4, h, 4, RF_HIP as i32, R_TILEJ, R_CONC, snow);
        if rc >= 0 {
            if !snow
                && roof_face(
                    (qa.0 as f32 + 0.5, qa.1 as f32 + 1.5),
                    5,
                    4,
                    h,
                    4,
                    RF_HIP as i32,
                ) == 0
            {
                return p_col(R_OUT, 2); // dark ridge
            }
            return rc;
        }
        let ef = eave_flicks((qa.0 as f32 + 0.5, qa.1 as f32 + 0.5), 5, 4, h, 4, R_TILEJ);
        if ef >= 0 {
            return ef;
        }
        let (f, fc) = i_box(qa.0, qa.1, 5, 4, h);
        if f != 0 {
            if f == F_TOP {
                return p_col(R_TILEJ, 2);
            }
            let (c, row) = fc;
            if row == h - 1 {
                return p_col(R_LACQ, 1); // red beam under the eave
            }
            if (c % 3) == 0 {
                return p_col(R_LACQ, if f == F_LEFT { 3 } else { 2 }); // red columns
            }
            if f == F_LEFT && row < 4 && (4..=5).contains(&c) {
                return p_col(R_LACQ, 2);
            }
            let bay = c / 3;
            return if row >= 2 && row <= h - 2 && ctx.win_lit(s, f, bay) {
                win_col(s, f, bay, if row == 3 && (c % 3) == 1 { 4 } else { 3 })
            } else {
                p_col(R_CREAM, if f == F_LEFT { 2 } else { 1 })
            };
        }
        // courtyard wall (front two sides) with a gate and hanging lanterns
        let (f, fc) = i_box(q.0, q.1, 8, 8, 3);
        if f == F_LEFT || f == F_RIGHT {
            let (c, row) = fc;
            if f == F_LEFT && (6..=9).contains(&c) && row < 3 {
                return p_col(R_LACQ, if c == 7 || c == 8 { 3 } else { 1 });
            }
            if row == 2 {
                return p_col(R_TILEJ, if f == F_LEFT { 3 } else { 2 });
            }
            return p_col(
                R_CONC,
                if (c + row) % 3 == 0 {
                    1
                } else if f == F_LEFT {
                    3
                } else {
                    2
                },
            );
        }
        if f == F_TOP {
            // inside the ring only the wall top shows (2 px wide)
            if fc.0 < 2 || fc.1 < 2 {
                return p_col(R_TILEJ, 3);
            }
            return TR;
        }
        let lg = add_f(fpt(4.0, 0.0), (-3.0, 4.0));
        let ld = (p.0 - lg.0).hypot((p.1 - lg.1) * 0.8);
        if ld < 1.3 {
            return if ctx.night > 0.35 {
                p_col(R_SIGR, if ld < 0.7 { 4 } else { 3 })
            } else {
                p_col(R_LACQ, 3)
            };
        }
        return TR;
    }

    if style == ST_EURO {
        // half-timbered house: plaster panels in dark timber, steep tiled gable, window boxes
        let l = 5;
        let r = 5 + si(s, 22, 2) as i32;
        let h = (13 + si(s, 23, 3) as i32 - squash).max(5);
        let qa = sub_i(q, iv2(fpt(1.5, (8 - r) as f32 * 0.5)));
        let roofc = if (s & 8) != 0 { R_ROOFR } else { R_TERRA };
        let rc = shade_roof(
            qa,
            l,
            r,
            h,
            (3 * r) / 2 + 1,
            RF_GABLE_S as i32,
            roofc,
            R_CREAM,
            snow,
        );
        if rc >= 0 {
            return rc;
        }
        // chimney on the ridge
        let cb = fpt(l as f32 - 1.5, r as f32 * 0.5 - 0.5);
        let cb_i = iv2(cb);
        let (f, fc) = i_box(qa.0 - cb_i.0, qa.1 - cb_i.1, 1, 1, h + (3 * r) / 2 + 4);
        if f != 0 && fc.1 >= h + (3 * r) / 2 - 1 {
            if f == F_TOP || fc.1 >= h + (3 * r) / 2 + 3 {
                return if snow {
                    p_col(R_SNOW, 4)
                } else {
                    p_col(R_STONE, 4)
                };
            }
            return shade_box(f, fc, 1, 1, R_BRICK);
        }
        if (s & 48) != 0 {
            let so = (
                (q.0 - qa.0) as f32 + cb.0,
                (q.1 - qa.1) as f32 + cb.1 + (h + (3 * r) / 2 + 5) as f32,
            );
            let sm = smoke(p, so, ctx.wall, s);
            if sm >= 0 {
                return sm;
            }
        }
        let (f, fc) = i_box(qa.0, qa.1, l, r, h);
        if f == 0 {
            return TR;
        }
        if f == F_TOP {
            return p_col(roofc, 2);
        }
        let len = if f == F_LEFT { 2 * l } else { 2 * r };
        let (c, row) = fc;
        let pc = if (s & 1) != 0 { R_CREAM } else { R_WHITE };
        if c == len - 1 {
            return p_col(R_WOOD, 0);
        }
        if row < 5 {
            // stone ground floor
            if f == F_LEFT && row < 4 && (4..=5).contains(&c) {
                return p_col(R_WOOD, if row == 3 { 1 } else { 0 });
            }
            if ((c - 1) % 4) <= 1 && (2..=3).contains(&row) && c > 0 && c < len - 2 {
                return if ctx.win_lit(s, f, c) {
                    win_col(s, f, c, 3)
                } else {
                    p_col(R_GLASS, 2)
                };
            }
            return p_col(
                R_STONE,
                if (row + (c >> 1)) % 3 == 0 {
                    2
                } else if f == F_LEFT {
                    3
                } else {
                    2
                },
            );
        }
        if row == 5 || row == h - 1 || (c % 4) == 0 {
            return p_col(R_WOOD, if f == F_LEFT { 1 } else { 0 }); // timbers
        }
        let pr0 = c % 4;
        let rr = row - 6;
        if (1..=2).contains(&pr0) && (1..=3).contains(&rr) && c < len - 2 {
            // windows + flower box
            return if ctx.win_lit(s, f, c + 40) {
                win_col(s, f, c + 40, 3)
            } else {
                p_col(R_GLASS, if f == F_LEFT { 3 } else { 2 })
            };
        }
        if (1..=2).contains(&pr0) && rr == 0 && c < len - 2 {
            return p_col(if (c & 1) == 0 { R_FRED } else { R_LEAF }, 3);
        }
        if (pr0 == 1 && rr == 4 - (c & 1)) || (pr0 == 3 && rr == 2) {
            return p_col(R_WOOD, 1); // braces
        }
        return p_col(pc, if f == F_LEFT { 3 } else { 2 });
    }

    if style == ST_PERSIA {
        // flat-roofed courtyard house with a wind catcher and a small tiled dome
        let l = 6;
        let r = 6;
        let h = (8 + si(s, 23, 3) as i32 - squash).max(4);
        let qa = sub_i(q, iv2(fpt(1.0, 1.0)));
        let wall = if (s & 2) != 0 { R_ADOBE } else { R_SANDST };
        // wind catcher (badgir) at the back corner
        let qb = sub_i(qa, iv2(fpt(l as f32 - 2.0, r as f32 - 2.0)));
        let (f, fc) = i_box(qb.0, qb.1, 2, 2, h + 8);
        if f != 0 && (f == F_TOP || fc.1 >= h) {
            if f == F_TOP {
                return p_col(wall, 4);
            }
            if fc.1 >= h + 4 && fc.1 <= h + 6 && (fc.0 & 1) == 1 {
                return p_col(R_OUT, 1);
            }
            if fc.1 == h + 7 {
                return p_col(wall, 4);
            }
            return shade_box(f, fc, 2, 2, wall);
        }
        if (s & 4) != 0 {
            let f2 = fpt(2.0, 2.0);
            let dc = (
                (q.0 - qa.0) as f32 + f2.0,
                (q.1 - qa.1) as f32 + f2.1 + h as f32 + 1.0,
            );
            let (hit, n) = i_dome(p, dc, 3.0, 3.2);
            if hit && p.1 >= dc.1 - 0.5 {
                return p_col(R_TURQ, ball_shade(n, sp));
            }
            if (p.0 - dc.0).abs() < 0.6 && p.1 >= dc.1 + 3.0 && p.1 < dc.1 + 4.5 {
                return p_col(R_GOLD, 4);
            }
        }
        let (f, fc) = i_box(qa.0, qa.1, l, r, h);
        if f == 0 {
            return TR;
        }
        if f == F_TOP {
            if fc.0 < 2 || fc.1 < 2 || fc.0 >= 4 * l - 2 || fc.1 >= 4 * r - 2 {
                return p_col(wall, 4); // parapet
            }
            return p_col(wall, 2);
        }
        let len = if f == F_LEFT { 2 * l } else { 2 * r };
        let (c, row) = fc;
        if c == len - 1 {
            return p_col(wall, 0);
        }
        // arched door framed in turquoise tile
        if f == F_LEFT && (4..=7).contains(&c) && row < 6 {
            let frame = c == 4 || c == 7 || row == 5;
            if frame {
                return p_col(R_TURQ, 3);
            }
            return if row == 4 && (c == 5 || c == 6) {
                p_col(R_TURQ, 2)
            } else {
                p_col(R_WOOD, 1)
            };
        }
        if ((c - 1) % 4) == 1 && (3..=5).contains(&row) && c > 0 && c < len - 2 {
            return if ctx.win_lit(s, f, c) {
                win_col(s, f, c, 3)
            } else if row == 5 {
                p_col(R_TURQ, 2)
            } else {
                p_col(R_OUT, 1 + 2 * i32::from(ctx.night > 0.5))
            };
        }
        if row == h - 2 && ((c + 1) % 3) == 0 {
            return p_col(R_WOOD, 0); // beam ends
        }
        return p_col(
            wall,
            if c == 0 && f == F_LEFT {
                4
            } else if f == F_LEFT {
                3
            } else {
                2
            },
        );
    }

    if style == ST_XMAS {
        // gingerbread cottage: candy walls, iced snowy roof, blinking light string, smoking chimney
        let l = 5;
        let r = 5 + si(s, 22, 2) as i32;
        let h = (9 + si(s, 23, 3) as i32 - squash).max(4);
        let qa = sub_i(q, iv2(fpt(1.5, (8 - r) as f32 * 0.5)));
        const COLS: [usize; 5] = [R_GINGER, R_FRED, R_MINT, R_YELLOW, R_PINK];
        let wall = COLS[si(s, 24, 5)];
        let rh = (3 * r) / 2 + 1;
        let pr = (qa.0 as f32 + 0.5, qa.1 as f32 + 0.5);
        let rf = roof_face(pr, l, r, h, rh, RF_GABLE_S as i32);
        if rf != 0 {
            let eave = roof_face((pr.0, pr.1 - 1.0), l, r, h, rh, RF_GABLE_S as i32) == 0;
            if eave && rf != 3 {
                // string of lights along the eave
                let k = (q.0 + 64) % 3;
                if k == 0 {
                    let lc = (q.0 / 3 + (ctx.wall * 2.0) as i32) & 3;
                    let ramp = match lc {
                        0 => R_SIGR,
                        1 => R_NEONG,
                        2 => R_LIGHT,
                        _ => R_NEONC,
                    };
                    return p_col(ramp, if ctx.night > 0.3 { 4 } else { 3 });
                }
                return p_col(R_WHITE, 4); // icing
            }
        }
        let rc = shade_roof(qa, l, r, h, rh, RF_GABLE_S as i32, R_BRICK2, wall, true);
        if rc >= 0 {
            return rc;
        }
        let cb = fpt(l as f32 - 1.5, r as f32 * 0.5 - 0.5);
        let cb_i = iv2(cb);
        let (f, fc) = i_box(qa.0 - cb_i.0, qa.1 - cb_i.1, 1, 1, h + rh + 4);
        if f != 0 && fc.1 >= h + rh - 1 {
            if f == F_TOP || fc.1 >= h + rh + 3 {
                return p_col(R_SNOW, 4);
            }
            return shade_box(f, fc, 1, 1, R_BRICK);
        }
        {
            let so = (
                (q.0 - qa.0) as f32 + cb.0,
                (q.1 - qa.1) as f32 + cb.1 + (h + rh + 5) as f32,
            );
            let sm = smoke(p, so, ctx.wall, s);
            if sm >= 0 {
                return sm;
            }
        }
        let (f, fc) = i_box(qa.0, qa.1, l, r, h);
        if f == 0 {
            return TR;
        }
        if f == F_TOP {
            return p_col(R_SNOW, 4);
        }
        let len = if f == F_LEFT { 2 * l } else { 2 * r };
        let (c, row) = fc;
        if c == len - 1 {
            return p_col(wall, 0);
        }
        if f == F_LEFT && row < 5 && (4..=5).contains(&c) {
            return if row == 3 && c == 4 {
                p_col(R_PINE, 3)
            } else {
                p_col(R_WOOD, if row == 4 { 1 } else { 0 })
            }; // door + wreath
        }
        if ((c - 1) % 4) <= 1 && (2..=4).contains(&row) && c > 0 && c < len - 2 {
            return if ctx.night > 0.2 || ctx.win_lit(s, f, c) {
                p_col(R_LIGHT, 3)
            } else {
                p_col(R_GLASS, 3)
            };
        }
        if row == h - 1 {
            return if (c & 1) == 0 {
                p_col(R_WHITE, 4)
            } else {
                p_col(wall, 4)
            }; // iced trim
        }
        if row == 0 {
            return p_col(R_WHITE, 3);
        }
        return p_col(
            wall,
            if c == 0 && f == F_LEFT {
                4
            } else if f == F_LEFT {
                3
            } else {
                2
            },
        );
    }

    if style == ST_AFRICA {
        // round huts with conical thatch inside a stick fence ring
        let n = 2 + si(s, 25, 2) as i32;
        for k in 0..3 {
            if k >= n {
                break;
            }
            let c = if k == 0 {
                fpt(2.6, 2.6)
            } else if k == 1 {
                fpt(5.6, 2.8)
            } else {
                fpt(3.2, 5.6)
            };
            let r = (if k == 0 { 4.2 } else { 3.4 }) + si(s, 26 + k as u32, 2) as f32 * 0.5;
            let hh = (5 - squash / 3).max(3) as f32;
            let (cone_hit, cnx) = i_cone(p, (c.0, c.1 + hh - 0.5), r + 1.2, r * 1.5);
            if cone_hit && p.1 >= c.1 + hh - 1.0 {
                let mut sh = cyl_shade(cnx);
                if (((p.1 as i32) + ((p.0 as i32) >> 1)) & 3) == 0 {
                    sh = (sh - 1).max(0);
                }
                return p_col(R_THATCH, sh);
            }
            let (cf, nx, hy) = i_cyl(p, c, r, hh);
            if cf != 0 {
                if cf == 2 {
                    return p_col(R_THATCH, 1);
                }
                if (nx + 0.1).abs() < 0.22 && hy < 3.5 {
                    return p_col(R_OUT, 1); // door
                }
                let band = paint_band(
                    ((nx + 1.0) * r).floor() as i32,
                    hy as i32,
                    s.wrapping_add(k as u32),
                    R_ADOBE,
                );
                let sh = cyl_shade(nx);
                if hy as i32 == 2 || hy as i32 == 3 {
                    return band;
                }
                return p_col(R_ADOBE, sh);
            }
        }
        // fence ring of sticks around the compound
        let (in_d, fb) = in_diamond(q.0, q.1, 8, 8);
        if in_d {
            let rim = fb.0 < 2 || fb.1 < 2 || fb.0 >= 30 || fb.1 >= 30;
            if rim {
                return TR;
            }
        }
        for side in 0..2 {
            for k in 0..9 {
                let b = if side == 0 {
                    fpt(k as f32 * 0.95 + 0.2, 0.3)
                } else {
                    fpt(0.3, k as f32 * 0.95 + 0.2)
                };
                if (p.0 - b.0).abs() < 0.5 && p.1 > b.1 && p.1 < b.1 + 3.5 + (k & 1) as f32 {
                    return p_col(R_WOOD, if (k & 1) == 0 { 1 } else { 2 });
                }
            }
        }
        return TR;
    }

    if style == ST_CYBER {
        // modular box with neon edges, holo sign and an antenna
        let l = 5;
        let r = 5;
        let h = (10 + si(s, 23, 6) as i32 - squash).max(5);
        let qa = sub_i(q, iv2(fpt(1.5, 1.5)));
        let nr = if (s & 1) != 0 { R_NEONC } else { R_NEON };
        let qax = qa.0 as f32 + 0.5;
        let qay = qa.1 as f32 + 0.5;
        if (qax - 2.0).abs() < 0.6 && qay > (h + l + r) as f32 && qay < (h + l + r + 6) as f32 {
            return p_col(R_METAL, 2);
        }
        let (f, fc) = i_box(qa.0, qa.1, l, r, h);
        if f == 0 {
            return TR;
        }
        if f == F_TOP {
            return if fc.0 < 2 || fc.1 < 2 {
                p_col(nr, 3)
            } else {
                p_col(R_CYBER, 2)
            };
        }
        let len = if f == F_LEFT { 2 * l } else { 2 * r };
        let (c, row) = fc;
        if c == 0 || c == len - 1 {
            return p_col(nr, if ctx.night > 0.2 { 4 } else { 3 });
        }
        if row == h - 1 {
            return p_col(nr, 3);
        }
        if ((c - 1) % 4) <= 1 && (row % 4) >= 1 && (row % 4) <= 2 && c < len - 2 {
            return if ctx.win_lit(s, f, c + row) || ctx.night > 0.6 {
                p_col(R_NEONC, 2)
            } else {
                p_col(R_GLASSD, 3)
            };
        }
        if f == F_RIGHT && (4..=6).contains(&row) && (2..=6).contains(&c) {
            return p_col(
                R_NEON,
                if ((c + row + (ctx.wall * 4.0) as i32) & 3) == 0 {
                    4
                } else {
                    2
                },
            ); // holo sign
        }
        return p_col(R_CYBER, if f == F_LEFT { 2 } else { 1 });
    }

    TR
}

/// Row houses / shophouses by cultural district style.
pub fn style_row(
    ctx: &DrawCtx<'_>,
    style: u8,
    q: (i32, i32),
    s: u32,
    biome: u8,
    squash: i32,
    sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let snow = biome == B_SNOW || style == ST_XMAS;
    let mut a = 0;

    for k in 0..3 {
        let w = 2 + if si(s, 140 + k as u32, 3) == 0 {
            0
        } else if k == 1 {
            2
        } else {
            0
        };
        let us = pcg(s.wrapping_add((k as u32).wrapping_mul(31)));
        let qa = sub_i(q, iv2(fpt(a as f32, 1.0)));
        let r_dim = 6;

        if style == ST_TOKYO || style == ST_CYBER {
            // narrow mixed-use towers with vertical sign boards
            let h = (14 + si(us, 1, 12) as i32 - squash).max(6);
            let wall = if style == ST_CYBER {
                R_CYBER
            } else if (us & 4) != 0 {
                R_WHITE
            } else if (us & 8) != 0 {
                R_CONC
            } else {
                R_CREAM
            };
            // vertical sign on the front face, sticking out by 1
            let sign = if (us & 1) != 0 {
                if style == ST_CYBER { R_NEONC } else { R_NEON }
            } else if style == ST_CYBER {
                R_NEON
            } else {
                R_LIGHT
            };
            let (f, fc) = i_box(qa.0 + 1, qa.1 - 6, 1, 1, (h - 8).max(4));
            if f == F_LEFT && w >= 2 {
                let sr_y = fc.1;
                let glyph = ((sr_y + (us >> 4) as i32) % 3) != 0 && fc.0 == 0;
                return if glyph {
                    p_col(sign, if ctx.night > 0.3 { 4 } else { 3 })
                } else {
                    p_col(sign, if ctx.night > 0.3 { 3 } else { 2 })
                };
            }
            let (f, fc) = i_box(qa.0, qa.1, w, r_dim, h);
            if f != 0 {
                if f == F_TOP {
                    return if fc.0 < 2 || fc.1 < 2 {
                        p_col(wall, 4)
                    } else {
                        p_col(R_CONC, 2)
                    };
                }
                let len = if f == F_LEFT { 2 * w } else { 2 * r_dim };
                let (c, row) = fc;
                let ws = if f == F_LEFT { 2 } else { 1 };
                if c == len - 1 {
                    return p_col(wall, 0);
                }
                if row < 4 {
                    // shop front + awning
                    if row == 3 {
                        return p_col(
                            if (us & 2) != 0 { R_FRED } else { R_FBLU },
                            if f == F_LEFT { 3 } else { 2 },
                        );
                    }
                    if c == 0 {
                        return p_col(wall, ws);
                    }
                    return if ctx.night > 0.3 {
                        p_col(R_LIGHT, if row == 2 { 3 } else { 2 })
                    } else {
                        p_col(R_GLASS, ws + 1)
                    };
                }
                if (row % 3) != 0 && c > 0 && c < len - 2 && (c & 1) == 1 {
                    let wid = c + (row / 3) * 17;
                    return if ctx.win_lit(us, f, wid) {
                        p_col(
                            if style == ST_CYBER { R_NEONC } else { R_LIGHT },
                            if (row % 3) == 1 { 4 } else { 3 },
                        )
                    } else {
                        p_col(R_GLASS, ws)
                    };
                }
                return p_col(wall, ws);
            }
        } else if style == ST_CHINA {
            // two-storey shophouse: tiled roof with flicked eaves, red pillars, lanterns, gold sign
            let h = (9 + si(us, 1, 3) as i32 - squash / 2).max(5);
            let rh = 4;
            let rc = shade_roof(
                qa,
                w,
                r_dim,
                h,
                rh,
                RF_GABLE_T as i32,
                R_TILEJ,
                R_CREAM,
                snow,
            );
            if rc >= 0 {
                return rc;
            }
            let ef = eave_flicks(
                (qa.0 as f32 + 0.5, qa.1 as f32 + 0.5),
                w,
                r_dim,
                h,
                rh,
                R_TILEJ,
            );
            if ef >= 0 {
                return ef;
            }
            let (f, fc) = i_box(qa.0, qa.1, w, r_dim, h);
            if f != 0 {
                if f == F_TOP {
                    return p_col(R_TILEJ, 2);
                }
                let len = if f == F_LEFT { 2 * w } else { 2 * r_dim };
                let (c, row) = fc;
                if c == len - 1 {
                    return p_col(R_LACQ, 0);
                }
                if c == 0 || (f == F_RIGHT && (c % 4) == 0) {
                    return p_col(R_LACQ, if f == F_LEFT { 3 } else { 2 });
                }
                if row == 4 {
                    return p_col(R_TILEJ, 3); // lower eave line
                }
                if f == F_LEFT && (5..=6).contains(&row) && c >= 1 && c < len - 1 {
                    return p_col(R_GOLD, if (c & 1) == 0 { 4 } else { 3 }); // sign board
                }
                if row < 4 {
                    if row == 0 && (c & 1) == 0 {
                        return p_col(R_WOOD, 1);
                    }
                    return if ctx.night > 0.3 {
                        p_col(R_LIGHT, if row == 2 { 4 } else { 3 })
                    } else {
                        p_col(R_WOOD, if (c & 1) == 0 { 2 } else { 1 })
                    };
                }
                let bay = c / 2;
                return if row <= h - 2 && ctx.win_lit(us, f, bay) {
                    win_col(us, f, bay, if row == 6 && (c & 1) == 1 { 4 } else { 3 })
                } else {
                    p_col(R_CREAM, if f == F_LEFT { 3 } else { 2 })
                };
            }
            let f0 = fpt(w as f32 * 0.5, 0.0);
            let lg = ((q.0 - qa.0) as f32 + f0.0, (q.1 - qa.1) as f32 + f0.1 + 3.5);
            let ld = (p.0 - lg.0).hypot((p.1 - lg.1) * 0.8);
            if ld < 1.2 {
                return if ctx.night > 0.35 {
                    p_col(R_SIGR, if ld < 0.65 { 4 } else { 3 })
                } else {
                    p_col(R_LACQ, 3)
                };
            }
        } else if style == ST_PERSIA {
            // bazaar row: arcaded ground floor, flat roofs, the odd small dome
            let h = (8 + si(us, 1, 4) as i32 - squash / 2).max(5);
            let wall = if (us & 2) != 0 { R_SANDST } else { R_ADOBE };
            if (us & 12) == 0 {
                let f0 = fpt(w as f32 * 0.5, 3.0);
                let dc = (
                    (q.0 - qa.0) as f32 + f0.0,
                    (q.1 - qa.1) as f32 + f0.1 + h as f32,
                );
                let (hit, n) = i_dome(p, dc, w as f32 + 0.8, 2.6);
                if hit && p.1 >= dc.1 - 0.5 {
                    return p_col(R_TURQ, ball_shade(n, sp));
                }
            }
            let (f, fc) = i_box(qa.0, qa.1, w, r_dim, h);
            if f != 0 {
                if f == F_TOP {
                    return if fc.0 < 2 || fc.1 < 2 {
                        p_col(wall, 4)
                    } else {
                        p_col(wall, 2)
                    };
                }
                let len = if f == F_LEFT { 2 * w } else { 2 * r_dim };
                let (c, row) = fc;
                if c == len - 1 {
                    return p_col(wall, 0);
                }
                let cc = c % 4;
                if row < 5 && (1..=2).contains(&cc) {
                    if row == 4 {
                        return p_col(R_TURQ, 3);
                    }
                    return if ctx.night > 0.3 {
                        p_col(R_LIGHT, 2)
                    } else {
                        p_col(R_OUT, 1)
                    };
                }
                if row == h - 1 {
                    return p_col(wall, 4);
                }
                return p_col(wall, if f == F_LEFT { 3 } else { 2 });
            }
        } else if style == ST_XMAS {
            let h = (11 + si(us, 1, 4) as i32 - squash).max(5);
            const COLS: [usize; 5] = [R_FRED, R_MINT, R_YELLOW, R_PINK, R_GINGER];
            let wall = COLS[si(us, 2, 5)];
            let rh = (3 * w) / 2 + 1;
            let rc = shade_roof(qa, w, r_dim, h, rh, RF_GABLE_T as i32, R_BRICK2, wall, true);
            if rc >= 0 {
                return rc;
            }
            let (f, fc) = i_box(qa.0, qa.1, w, r_dim, h);
            if f != 0 {
                if f == F_TOP {
                    return p_col(R_SNOW, 4);
                }
                let len = if f == F_LEFT { 2 * w } else { 2 * r_dim };
                let (c, row) = fc;
                if c == len - 1 {
                    return p_col(wall, 0);
                }
                if row == h - 1 && (c % 3) == 0 {
                    let lc = (c / 3 + (ctx.wall * 2.0) as i32) & 3;
                    let ramp = match lc {
                        0 => R_SIGR,
                        1 => R_NEONG,
                        2 => R_LIGHT,
                        _ => R_NEONC,
                    };
                    return p_col(ramp, 4);
                }
                if ((c - 1) % 4) <= 1 && (row % 5) >= 2 && (row % 5) <= 3 && c > 0 && c < len - 2 {
                    return p_col(R_LIGHT, 3);
                }
                return p_col(wall, if f == F_LEFT { 3 } else { 2 });
            }
        } else {
            // European terrace: brick or pastel stucco, three storeys, steep gables
            let h = (15 + si(us, 1, 5) as i32 - squash).max(6);
            const COLS: [usize; 5] = [R_BRICK, R_CREAM, R_PEACH, R_MINT, R_BRICK2];
            let wall = COLS[si(us, 2, 5)];
            let rh = (3 * w) / 2 + 2;
            let rc = shade_roof(
                qa,
                w,
                r_dim,
                h,
                rh,
                RF_GABLE_T as i32,
                if (us & 16) != 0 { R_SLATE } else { R_ROOFR },
                wall,
                snow,
            );
            if rc >= 0 {
                return rc;
            }
            let (f, fc) = i_box(qa.0, qa.1, w, r_dim, h);
            if f != 0 {
                if f == F_TOP {
                    return p_col(R_SLATE, 2);
                }
                let len = if f == F_LEFT { 2 * w } else { 2 * r_dim };
                let (c, row) = fc;
                let ws = if f == F_LEFT { 2 } else { 1 };
                if c == len - 1 {
                    return p_col(wall, 0);
                }
                if f == F_LEFT && row < 4 && c == w - 1 {
                    return p_col(R_WOOD, 0);
                }
                if ((c - 1) % 3) == 0 && (row % 5) >= 2 && (row % 5) <= 3 && c < len - 1 && row > 4
                {
                    return if ctx.win_lit(us, f, c + row) {
                        win_col(us, f, c + row, 3)
                    } else {
                        p_col(R_GLASS, ws)
                    };
                }
                if ((c - 1) % 3) == 0 && (row % 5) == 1 && c < len - 1 && row > 4 {
                    return p_col(R_WHITE, 3);
                }
                return p_col(wall, ws);
            }
        }

        a += w;
        if a >= 8 {
            break;
        }
    }
    TR
}

/// Shop / midrise accents by style, called by `draw_bld` for every facade pixel.
#[allow(clippy::too_many_arguments)]
fn style_facade(
    ctx: &DrawCtx<'_>,
    style: u8,
    face: i32,
    c: i32,
    r: i32,
    len: i32,
    _h: i32,
    base: i32,
    s: u32,
    _win: u8,
) -> i32 {
    let r0 = r + base;
    if style == ST_TOKYO {
        // a vertical sign board down the front corner, lit at night
        if face == F_LEFT && (1..=2).contains(&c) && r0 >= 6 && r0 < 6 + 4 * (2 + (s % 4) as i32) {
            let sign = if (s & 1) != 0 {
                R_NEON
            } else if (s & 2) != 0 {
                R_LIGHT
            } else {
                R_NEONC
            };
            return if (r0 + (s >> 3) as i32) % 3 != 0 && c == 1 {
                p_col(sign, if ctx.night > 0.3 { 4 } else { 3 })
            } else {
                p_col(sign, if ctx.night > 0.3 { 3 } else { 2 })
            };
        }
    }
    if style == ST_CYBER {
        if c == 0 || c == len - 1 {
            return p_col(
                if (s & 1) != 0 { R_NEONC } else { R_NEON },
                if ctx.night > 0.2 { 4 } else { 3 },
            );
        }
        if face == F_RIGHT && r0 % 12 == 6 {
            return p_col(
                R_NEON,
                if ((c + (ctx.wall * 1.2) as i32) % 5) == 0 {
                    4
                } else {
                    2
                },
            );
        }
    }
    TR
}

#[inline]
fn style_wall(style: u8, wall: usize) -> usize {
    if style == ST_CYBER {
        return R_CYBER;
    }
    if style == ST_EURO {
        return if wall == R_GLASS || wall == R_GLASS2 {
            wall
        } else {
            R_CREAM
        };
    }
    if style == ST_PERSIA {
        return R_SANDST;
    }
    if style == ST_TOKYO && wall == R_BRICK {
        return R_WHITE;
    }
    wall
}

// ============================================================================
//  Public buildings drawn by program 1.
// ============================================================================

fn civic_flag(
    ctx: &DrawCtx<'_>,
    p: (f32, f32),
    pole: (f32, f32),
    h: i32,
    c1: usize,
    c2: usize,
) -> i32 {
    if (p.0 - pole.0).abs() < 0.5 && p.1 > pole.1 && p.1 < pole.1 + h as f32 {
        return p_col(R_METAL, 3);
    }
    let dx = p.0 - pole.0 - 1.0;
    let dy = p.1 - pole.1 - (h as f32 - 3.0);
    if (0.0..4.0).contains(&dx) && dy >= 0.0 && dy < 3.0 + (dx * 1.3 + ctx.wall * 6.0).sin() * 0.6 {
        return p_col(if dy < 1.5 { c1 } else { c2 }, 3);
    }
    TR
}

/// School: two-storey brick block with a clock gable, a flag and a bus bay.
pub fn draw_school(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    biome: u8,
    style: u8,
    squash: i32,
    _sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let snow = biome == B_SNOW;
    let l = 8;
    let r = 5;
    let h = (12 - squash).max(6);
    let wall = if style == ST_JPRURAL || style == ST_TOKYO {
        R_CREAM
    } else if style == ST_PERSIA {
        R_SANDST
    } else {
        R_BRICK
    };
    let qa = sub_i(q, iv2(fpt(0.0, 1.5)));
    let f_pole = fpt(1.0, -1.0);
    let fl = civic_flag(
        ctx,
        p,
        (
            (q.0 - qa.0) as f32 + f_pole.0,
            (q.1 - qa.1) as f32 + f_pole.1,
        ),
        16,
        R_FRED,
        R_WHITE,
    );
    if fl >= 0 {
        return fl;
    }
    // clock gable over the entrance
    let qg = sub_i(qa, iv2(fpt(3.0, 0.0)));
    let rc = shade_roof(qg, 2, 2, h + 3, 3, RF_GABLE_T as i32, R_SLATE, wall, snow);
    if rc >= 0 {
        return rc;
    }
    let (f, fc) = i_box(qg.0, qg.1, 2, 2, h + 3);
    if f != 0 && fc.1 >= h - 1 {
        if f == F_LEFT && fc.1 >= h && fc.1 <= h + 2 && (1..=2).contains(&fc.0) {
            return if fc.1 == h + 1 && fc.0 == 1 {
                p_col(R_OUT, 1)
            } else {
                p_col(R_WHITE, 4)
            };
        }
        return shade_box(f, fc, 2, 2, wall);
    }
    let rc = shade_roof(qa, l, r, h, 3, RF_HIP as i32, R_SLATE, wall, snow);
    if rc >= 0 {
        return rc;
    }
    let (f, fc) = i_box(qa.0, qa.1, l, r, h);
    if f == 0 {
        return TR;
    }
    if f == F_TOP {
        return p_col(R_SLATE, 2);
    }
    let len = if f == F_LEFT { 2 * l } else { 2 * r };
    let (c, row) = fc;
    let ws = if f == F_LEFT { 2 } else { 1 };
    if c == len - 1 {
        return p_col(wall, 0);
    }
    if f == F_LEFT && row < 4 && (6..=9).contains(&c) {
        return if row == 3 {
            p_col(R_WHITE, 3)
        } else {
            p_col(R_GLASS, 2)
        };
    }
    let win = c >= 1
        && c <= len - 3
        && ((c - 1) % 3) <= 1
        && ((2..=3).contains(&row) || (7..=9).contains(&row));
    if win {
        let wid = (c - 1) / 3 + (row / 5) * 17;
        let core = (c - 1) % 3 == 0 && (row == 2 || row == 8);
        return if ctx.win_lit(s, f, wid) {
            win_col(s, f, wid, if core { 4 } else { 3 })
        } else {
            p_col(R_GLASS, ws + i32::from((c - 1) % 3 == 0))
        };
    }
    if row == 5 {
        return p_col(R_WHITE, ws + 1);
    }
    p_col(wall, if c == 0 && f == F_LEFT { 3 } else { ws })
}

/// Hospital: white slab with a red cross, an entrance canopy and a helipad on the roof.
pub fn draw_hospital(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    _biome: u8,
    squash: i32,
    _sp: (i32, i32),
) -> i32 {
    let l = 7;
    let r = 6;
    let h = (24 + si(s, 41, 8) as i32 - squash).max(8);
    let qa = sub_i(q, iv2(fpt(0.5, 1.0)));
    let can_q = sub_i(qa, iv2(fpt(2.0, -1.0)));
    let (f, fc) = i_box(can_q.0, can_q.1, 3, 1, 4); // canopy over the entrance
    if f != 0 && fc.1 >= 3 {
        return if f == F_TOP {
            p_col(R_WHITE, 4)
        } else {
            p_col(R_FRED, if f == F_LEFT { 3 } else { 2 })
        };
    }
    if f != 0 && f != F_TOP && (fc.0 == 0 || fc.0 == 2 * (if f == F_LEFT { 3 } else { 1 }) - 1) {
        return p_col(R_METAL, 2);
    }
    let (f, fc) = i_box(qa.0, qa.1, l, r, h);
    if f == 0 {
        return TR;
    }
    if f == F_TOP {
        // helipad: circle with an H
        let c = ((4 * l) as f32 * 0.5, (4 * r) as f32 * 0.5);
        let d = (fc.0 as f32 - c.0, fc.1 as f32 - c.1);
        let dist = d.0.hypot(d.1 * (l as f32 / r as f32));
        if (dist - 7.5).abs() < 1.0 {
            return p_col(R_FYEL, 4);
        }
        if dist < 6.0
            && ((d.0.abs() > 2.0 && d.0.abs() < 3.4) || (d.1.abs() < 0.8 && d.0.abs() < 3.4))
            && d.1.abs() < 4.0
        {
            return p_col(R_WHITE, 4);
        }
        return shade_box(f, fc, l, r, R_CONC);
    }
    let len = if f == F_LEFT { 2 * l } else { 2 * r };
    let (c, row) = fc;
    let ws = if f == F_LEFT { 2 } else { 1 };
    if c == len - 1 {
        return p_col(R_WHITE, 0);
    }
    // red cross high on the left face
    let cx = len / 2;
    let cy = h - 6;
    if f == F_LEFT
        && (((c - cx).abs() <= 1 && (row - cy).abs() <= 3)
            || ((row - cy).abs() <= 1 && (c - cx).abs() <= 3))
    {
        return p_col(
            if ctx.night > 0.3 { R_SIGR } else { R_FRED },
            if ctx.night > 0.3 { 4 } else { 3 },
        );
    }
    if row < 4 {
        if c == 0 || (c % 3) == 0 {
            return p_col(R_WHITE, ws);
        }
        return if ctx.night > 0.3 {
            p_col(R_LIGHT, if row == 2 { 3 } else { 2 })
        } else {
            p_col(R_GLASS, ws + 1)
        };
    }
    if (row % 4) >= 1 && (row % 4) <= 2 && c >= 1 && c < len - 2 && ((c - 1) % 3) <= 1 {
        let wid = (c - 1) / 3 + (row / 4) * 19;
        return if ctx.win_lit(s, f, wid) {
            let cool = (pcg(s ^ (wid as u32).wrapping_mul(2654435761)) & 1) == 0;
            let sh = if (c - 1) % 3 == 0 && (row % 4) == 1 {
                4
            } else {
                3
            };
            p_col(if cool { R_LED } else { R_LIGHT }, sh)
        } else {
            p_col(R_GLASS2, ws)
        };
    }
    p_col(R_WHITE, ws)
}

/// Fire station: red doors under a hose tower.
pub fn draw_fire(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    biome: u8,
    squash: i32,
    _sp: (i32, i32),
) -> i32 {
    let snow = biome == B_SNOW;
    let h = (10 - squash).max(5);
    let qa = sub_i(q, iv2(fpt(0.0, 1.0)));
    // hose-drying tower at the back
    let qt = sub_i(qa, iv2(fpt(5.5, 3.5)));
    let (f, fc) = i_box(qt.0, qt.1, 2, 2, h + 12);
    if f != 0 && (f == F_TOP || fc.1 >= h) {
        if f == F_TOP {
            return p_col(R_BRICK, 4);
        }
        if fc.1 >= h + 8 && fc.1 <= h + 10 && (fc.0 % 2) == 1 {
            return p_col(R_OUT, 1);
        }
        return shade_box(f, fc, 2, 2, R_BRICK);
    }
    let rc = shade_roof(qa, 8, 5, h, 2, RF_GABLE_S as i32, R_SLATE, R_BRICK, snow);
    if rc >= 0 {
        return rc;
    }
    let (f, fc) = i_box(qa.0, qa.1, 8, 5, h);
    if f == 0 {
        return TR;
    }
    if f == F_TOP {
        return p_col(R_SLATE, 2);
    }
    let len = if f == F_LEFT { 16 } else { 10 };
    let (c, row) = fc;
    if c == len - 1 {
        return p_col(R_BRICK, 0);
    }
    if f == F_LEFT && row < 6 && (1..=14).contains(&c) && (c % 5) != 0 {
        if row == 5 {
            return p_col(R_WHITE, 3);
        }
        return p_col(R_FRED, if (row & 1) == 0 { 3 } else { 2 }); // roller doors
    }
    if f == F_LEFT && row == h - 2 && (2..=13).contains(&c) {
        return p_col(R_WHITE, 4); // name band
    }
    if f == F_RIGHT && (3..=5).contains(&row) && (c % 3) == 1 && c < len - 2 {
        return if ctx.win_lit(s, f, c) {
            win_col(s, f, c, 3)
        } else {
            p_col(R_GLASS, 1)
        };
    }
    p_col(R_BRICK, if f == F_LEFT { 2 } else { 1 })
}

/// Police station: grey block, blue band, a light bar, a patrol car out front.
pub fn draw_police(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    _biome: u8,
    squash: i32,
    _sp: (i32, i32),
) -> i32 {
    let l = 7;
    let r = 6;
    let h = (13 - squash).max(6);
    let qa = sub_i(q, iv2(fpt(0.5, 1.5)));
    let car_q = sub_i(q, iv2(fpt(2.0, 0.3)));
    let (f, fc) = i_box(car_q.0, car_q.1, 3, 2, 2); // patrol car
    if f != 0 {
        if f == F_TOP {
            return if (4..=7).contains(&fc.0) && (2..=5).contains(&fc.1) {
                p_col(
                    if (((ctx.wall * 2.0) as i32) & 1) == 0 {
                        R_SIGR
                    } else {
                        R_FBLU
                    },
                    4,
                )
            } else {
                p_col(R_WHITE, 4)
            };
        }
        return if fc.1 == 0 {
            p_col(R_OUT, 1)
        } else {
            p_col(if f == F_LEFT { R_WHITE } else { R_FBLU }, 3)
        };
    }
    let (f, fc) = i_box(qa.0, qa.1, l, r, h);
    if f == 0 {
        return TR;
    }
    if f == F_TOP {
        return shade_box(f, fc, l, r, R_CONC);
    }
    let len = if f == F_LEFT { 2 * l } else { 2 * r };
    let (c, row) = fc;
    let ws = if f == F_LEFT { 2 } else { 1 };
    if c == len - 1 {
        return p_col(R_CONC, 0);
    }
    if row == 5 {
        return p_col(R_FBLU, ws + 1);
    }
    if f == F_LEFT && row < 4 && (5..=8).contains(&c) {
        return if ctx.night > 0.3 {
            p_col(R_LIGHT, 2)
        } else {
            p_col(R_GLASS, 2)
        };
    }
    if f == F_LEFT && row == 4 && (6..=7).contains(&c) {
        return p_col(R_LED, if ctx.night > 0.3 { 4 } else { 2 });
    }
    if ((c - 1) % 3) <= 1
        && ((2..=3).contains(&row) || (7..=10).contains(&row))
        && c >= 1
        && c < len - 2
    {
        let wid = (c - 1) / 3 + (row / 5) * 17;
        return if ctx.win_lit(s, f, wid) {
            win_col(
                s,
                f,
                wid,
                if (c - 1) % 3 == 0 && (row == 2 || row == 8) {
                    4
                } else {
                    3
                },
            )
        } else {
            p_col(R_GLASS, ws)
        };
    }
    p_col(R_CONC, if c == 0 && f == F_LEFT { 4 } else { ws + 1 })
}

/// Petrol station: canopy on columns over pumps, a small shop, a price pylon.
pub fn draw_gas(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    _biome: u8,
    squash: i32,
    _sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let brand = if (s & 1) != 0 {
        R_FRED
    } else if (s & 2) != 0 {
        R_PINE
    } else {
        R_FBLU
    };
    // price pylon at the front corner
    if p.0.abs() < 1.2 && p.1 > 2.0 && p.1 < 15.0 {
        if p.1 > 9.0 {
            return p_col(brand, if p.1 > 13.0 { 4 } else { 3 });
        }
        if p.1 > 6.0 {
            return if ctx.night > 0.3 {
                p_col(R_LED, 3)
            } else {
                p_col(R_WHITE, 3)
            };
        }
        return p_col(R_METAL, 2);
    }
    // canopy slab
    let qc = sub_i(q, iv2(fpt(1.0, 2.0)));
    let h = (9 - squash / 2).max(4);
    let (f, fc) = i_box(qc.0, qc.1 - h, 5, 4, 2);
    if f != 0 {
        if f == F_TOP {
            return p_col(R_WHITE, 3);
        }
        if fc.1 == 1 {
            return p_col(brand, 3);
        }
        return if ctx.night > 0.3 {
            p_col(R_LED, 4)
        } else {
            p_col(R_WHITE, 2)
        };
    }
    for k in 0..4 {
        let fp0 = fpt(
            if k == 0 || k == 2 { 0.5 } else { 4.5 },
            if k < 2 { 0.5 } else { 3.5 },
        );
        let cp = ((q.0 - qc.0) as f32 + fp0.0, (q.1 - qc.1) as f32 + fp0.1);
        if (p.0 - cp.0).abs() < 0.6 && p.1 > cp.1 && p.1 < cp.1 + h as f32 {
            return p_col(R_METAL, 3);
        }
    }
    for k in 0..2 {
        let pq = sub_i(qc, iv2(fpt(1.5 + k as f32 * 2.0, 2.0)));
        let (f, fc) = i_box(pq.0, pq.1, 1, 1, 3);
        if f != 0 {
            return if f == F_TOP {
                p_col(brand, 4)
            } else if fc.1 == 2 {
                p_col(R_LED, 3)
            } else {
                shade_box(f, fc, 1, 1, R_WHITE)
            };
        }
    }
    // shop at the back
    let qs = sub_i(q, iv2(fpt(5.0, 5.0)));
    let (f, fc) = i_box(qs.0, qs.1, 3, 3, 6);
    if f == 0 {
        return TR;
    }
    if f == F_TOP {
        return p_col(R_CONC, 3);
    }
    if fc.1 == 5 {
        return p_col(brand, 3);
    }
    if f == F_LEFT && fc.1 < 4 && (1..=4).contains(&fc.0) {
        return if ctx.night > 0.3 {
            p_col(R_LIGHT, 3)
        } else {
            p_col(R_GLASS, 2)
        };
    }
    shade_box(f, fc, 3, 3, R_WHITE)
}

/// Market: rows of stalls with striped awnings and crates of produce.
pub fn draw_market(
    _ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    _biome: u8,
    style: u8,
    _squash: i32,
    _sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    for k in 0..2 {
        let us = pcg(s.wrapping_add((k as u32).wrapping_mul(17)));
        let qa = sub_i(q, iv2(fpt(1.0 + k as f32 * 3.5, 1.0 + k as f32 * 3.0)));
        let ac = if style == ST_PERSIA {
            R_TURQ
        } else if style == ST_CHINA {
            R_LACQ
        } else if (us & 1) != 0 {
            R_FRED
        } else if (us & 2) != 0 {
            R_FBLU
        } else {
            R_PINE
        };
        let (f, fc) = i_box(qa.0, qa.1 - 5, 3, 2, 1);
        if f != 0 {
            return if f == F_TOP {
                if ((fc.0 >> 1) & 1) == 0 {
                    p_col(ac, 3)
                } else {
                    p_col(R_WHITE, 4)
                }
            } else {
                p_col(ac, 2)
            };
        }
        for c in 0..2 {
            let fp0 = fpt(if c == 0 { 0.3 } else { 2.7 }, 0.3);
            let cp = ((q.0 - qa.0) as f32 + fp0.0, (q.1 - qa.1) as f32 + fp0.1);
            if (p.0 - cp.0).abs() < 0.5 && p.1 > cp.1 && p.1 < cp.1 + 5.0 {
                return p_col(R_WOOD, 1);
            }
        }
        let (f, fc) = i_box(qa.0, qa.1, 3, 2, 2);
        if f != 0 {
            if f == F_TOP {
                let h = ph(fc.0 >> 1, fc.1 >> 1, us);
                const PROD: [usize; 4] = [R_FRED, R_FYEL, R_LEAF, R_AUTUMN];
                return p_col(PROD[(h & 3) as usize], 3 + ((h >> 2) & 1) as i32);
            }
            return shade_box(f, fc, 3, 2, R_WOOD);
        }
    }
    TR
}

/// Solar field: tilted panel rows on legs.
pub fn draw_solar(_ctx: &DrawCtx<'_>, q: (i32, i32), _s: u32, _sp: (i32, i32)) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    for k in 0..3 {
        let ft0 = 1.0 + k as f32 * 2.4;
        let a = fpt(0.5, ft0);
        let b = fpt(7.5, ft0);
        let a2 = add_f(fpt(0.5, ft0 + 1.4), (0.0, 3.0));
        let b2 = add_f(fpt(7.5, ft0 + 1.4), (0.0, 3.0));
        let a1 = (a.0, a.1 + 1.0);
        let b1 = (b.0, b.1 + 1.0);
        if in_quad(p, a1, b1, b2, a2) {
            let grid = ((((p.0 - a1.0) * 0.5).floor() as i32) % 3) == 0;
            return if grid {
                p_col(R_METAL, 3)
            } else {
                p_col(R_GLASS, if ((p.1 as i32) & 1) == 0 { 2 } else { 1 })
            };
        }
        for c in 0..3 {
            let lp = fpt(1.0 + c as f32 * 3.0, ft0);
            if (p.0 - lp.0).abs() < 0.5 && p.1 > lp.1 && p.1 < lp.1 + 2.0 {
                return p_col(R_METAL, 1);
            }
        }
    }
    TR
}

/// Railway station building (style varies).
pub fn draw_station(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    biome: u8,
    style: u8,
    squash: i32,
    sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let snow = biome == B_SNOW || style == ST_XMAS;
    let l = 7;
    let r = 5;
    let h = (if style == ST_JPRURAL || style == ST_AFRICA {
        7
    } else {
        11
    } - squash)
        .max(5);
    let qa = sub_i(q, iv2(fpt(0.5, 1.5)));
    let mut wall = R_CREAM;
    let mut roof = R_SLATE;
    if style == ST_EURO || style == ST_XMAS || style == ST_MODERN {
        wall = if (s & 1) != 0 { R_BRICK } else { R_SANDST };
        roof = R_SLATE;
    }
    if style == ST_TOKYO {
        wall = R_WHITE;
        roof = R_CONC;
    }
    if style == ST_CYBER {
        wall = R_CYBER;
        roof = R_GLASSD;
    }
    if style == ST_JPRURAL {
        wall = R_WOOD;
        roof = R_TILEJ;
    }
    if style == ST_CHINA {
        wall = R_LACQ;
        roof = R_TILEJ;
    }
    if style == ST_PERSIA {
        wall = R_SANDST;
        roof = R_TURQ;
    }
    if style == ST_AFRICA {
        wall = R_ADOBE;
        roof = R_THATCH;
    }

    // clock tower (European / Christmas / modern towns)
    if style == ST_EURO || style == ST_XMAS || style == ST_MODERN {
        let qt = qa;
        let rc = shade_roof(qt, 2, 2, h + 9, 5, RF_HIP as i32, R_COPPER, wall, snow);
        if rc >= 0 {
            return rc;
        }
        let (f, fc) = i_box(qt.0, qt.1, 2, 2, h + 9);
        if f != 0 && fc.1 >= h - 1 {
            if f == F_LEFT && fc.1 >= h + 4 && fc.1 <= h + 6 && (1..=2).contains(&fc.0) {
                return if fc.1 == h + 5 && fc.0 == 1 {
                    p_col(R_OUT, 1)
                } else {
                    p_col(R_WHITE, 4)
                };
            }
            return shade_box(f, fc, 2, 2, wall);
        }
    }
    if style == ST_PERSIA {
        let f0 = fpt(3.5, 2.5);
        let dc = (
            (q.0 - qa.0) as f32 + f0.0,
            (q.1 - qa.1) as f32 + f0.1 + h as f32,
        );
        let (hit, n) = i_dome(p, dc, 4.0, 4.0);
        if hit && p.1 >= dc.1 - 0.5 {
            return p_col(R_TURQ, ball_shade(n, sp));
        }
    }
    if style == ST_AFRICA {
        let f0 = fpt(3.5, 2.5);
        let cc = (
            (q.0 - qa.0) as f32 + f0.0,
            (q.1 - qa.1) as f32 + f0.1 + h as f32,
        );
        let (hit, cnx) = i_cone(p, cc, 9.0, 8.0);
        if hit && p.1 >= cc.1 - 2.0 {
            return p_col(R_THATCH, cyl_shade(cnx));
        }
    }
    let modern_roof = style == ST_MODERN || style == ST_TOKYO || style == ST_CYBER;
    let rtype = if modern_roof { RF_GABLE_S } else { RF_HIP };
    let rh = if modern_roof { 3 } else { 4 };
    if style != ST_PERSIA && style != ST_AFRICA {
        let rc = shade_roof(qa, l, r, h, rh, rtype as i32, roof, wall, snow);
        if rc >= 0 {
            if style == ST_MODERN && !snow && ((q.0 + 64) % 3) == 0 {
                return p_col(R_GLASS, 3); // glazed hall roof
            }
            return rc;
        }
        if style == ST_CHINA || style == ST_JPRURAL {
            let ef = eave_flicks((qa.0 as f32 + 0.5, qa.1 as f32 + 0.5), l, r, h, rh, R_TILEJ);
            if ef >= 0 {
                return ef;
            }
        }
    }
    let (f, fc) = i_box(qa.0, qa.1, l, r, h);
    if f == 0 {
        return TR;
    }
    if f == F_TOP {
        return p_col(roof, 3);
    }
    let len = if f == F_LEFT { 2 * l } else { 2 * r };
    let (c, row) = fc;
    let ws = if f == F_LEFT { 2 } else { 1 };
    if c == len - 1 {
        return p_col(wall, 0);
    }
    // name band with a sign
    if row == h - 2 && c >= 2 && c <= len - 3 {
        let sc = if style == ST_CYBER {
            R_NEONC
        } else if style == ST_TOKYO {
            if ctx.night > 0.3 { R_LED } else { R_FBLU }
        } else if style == ST_CHINA {
            R_GOLD
        } else {
            R_WHITE
        };
        return p_col(
            sc,
            if (style == ST_CYBER || style == ST_TOKYO) && ctx.night > 0.3 {
                4
            } else {
                3
            },
        );
    }
    // entrance arches / doors and windows
    if f == F_LEFT && row < 6 && (5..=8).contains(&c) {
        return if row == 5 && (c == 5 || c == 8) {
            p_col(wall, ws)
        } else if ctx.night > 0.3 {
            p_col(R_LIGHT, 3)
        } else {
            p_col(R_GLASS, 2)
        };
    }
    if (c % 3) == 1 && (2..=5).contains(&row) && c < len - 2 {
        return if ctx.win_lit(s, f, c) {
            win_col(s, f, c, 3)
        } else {
            p_col(if style == ST_CYBER { R_GLASSD } else { R_GLASS }, ws)
        };
    }
    if style == ST_CHINA && (c % 3) == 0 {
        return p_col(R_LACQ, 4);
    }
    if style == ST_JPRURAL && (c % 4) == 0 {
        return p_col(R_WOOD, 0);
    }
    p_col(wall, if c == 0 && f == F_LEFT { 4 } else { ws })
}

/// Aircraft hangar (2×2): shallow gabled shed whose gable end with sliding doors faces the apron.
#[allow(clippy::too_many_arguments)]
pub fn draw_hangar(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    _s: u32,
    fp: (u8, u8),
    door_left: bool,
    biome: u8,
    squash: i32,
    _sp: (i32, i32),
) -> i32 {
    let snow = biome == B_SNOW;
    let l = fp.0 as i32 * 8 - 2;
    let r = fp.1 as i32 * 8 - 2;
    let qa = sub_i(q, iv2(fpt(1.0, 1.0)));
    let h = (10 - squash).max(5);
    let rtype = if door_left { RF_GABLE_T } else { RF_GABLE_S };
    let rc = shade_roof(qa, l, r, h, 6, rtype as i32, R_METAL, R_METAL, snow);
    if rc >= 0 {
        return rc;
    }
    let (f, fc) = i_box(qa.0, qa.1, l, r, h);
    if f == 0 {
        return TR;
    }
    if f == F_TOP {
        return p_col(R_METAL, 3);
    }
    let len = if f == F_LEFT { 2 * l } else { 2 * r };
    let (c, row) = fc;
    if c == len - 1 {
        return p_col(R_METAL, 0);
    }
    let doors = (f == F_LEFT) == door_left;
    if doors && c >= 2 && c <= len - 3 && row < h - 1 {
        // two leaves slid apart: a dark opening with the nose of a plane inside
        let mid = len / 2;
        if (c - mid).abs() <= 4 {
            if row <= 2 && (c - mid).abs() <= 1 {
                return p_col(R_WHITE, 3);
            }
            return if ctx.night > 0.3 {
                p_col(R_LIGHT, 2)
            } else {
                p_col(R_OUT, 2)
            };
        }
        return p_col(
            R_METAL,
            if (c & 3) == 0 {
                1
            } else if f == F_LEFT {
                3
            } else {
                2
            },
        );
    }
    if (c % 4) == 2 && row == h - 2 {
        return p_col(R_GLASS, 2);
    }
    p_col(
        R_METAL,
        i32::from((c & 1) == 0) + if f == F_LEFT { 2 } else { 1 },
    )
}

// ============================================================================
//  Parametric buildings drawn as 2D iso pixel sprites.
// ============================================================================

fn win_at(style: u8, c: i32, r_abs: i32, len: i32, fl: i32) -> (i32, i32, i32) {
    if style == W_GRID || style == W_BALC {
        if c < 1 || c > len - 3 {
            return (-1, 0, 0);
        }
        let cc = (c - 1) % 4;
        if cc > 1 {
            return (-1, 0, 0);
        }
        let f = r_abs % fl;
        let wh = (fl - 2).max(1);
        if f < 1 || f > wh {
            return (-1, 0, 0);
        }
        return (((c - 1) / 4) * 97 + r_abs / fl, cc, f - 1);
    }
    if style == W_SMALL {
        if c < 1 || c > len - 3 || (c & 1) == 0 {
            return (-1, 0, 0);
        }
        let f = r_abs % fl;
        if f != 1 {
            return (-1, 0, 0);
        }
        return ((c / 2) * 97 + r_abs / fl, 0, 0);
    }
    if style == W_RIBBON {
        if c < 1 || c > len - 3 || (c % 4) == 0 {
            return (-1, 0, 0);
        }
        let f = r_abs % fl;
        if f < 1 || f > fl - 2 {
            return (-1, 0, 0);
        }
        return ((c / 3) * 97 + r_abs / fl, c, f - 1);
    }
    if style == W_VERT {
        if c < 1 || c > len - 2 || c % 3 == 0 {
            return (-1, 0, 0);
        }
        if r_abs % fl == 0 {
            return (-1, 0, 0);
        }
        return ((c / 3) * 97 + r_abs / fl, (c % 3) - 1, (r_abs % fl) - 1);
    }
    if style == W_CURTAIN {
        if c > len - 2 {
            return (-1, 0, 0);
        }
        if c % 4 == 0 && c > 0 {
            return (-1, 0, 0);
        }
        if r_abs % fl == 0 {
            return (-1, 0, 0);
        }
        return (
            (c / 4) * 97 + r_abs / fl,
            if c == 0 { 0 } else { (c % 4) - 1 },
            (r_abs % fl) - 1,
        );
    }
    if style == W_ARCH {
        if c < 1 || c > len - 3 {
            return (-1, 0, 0);
        }
        let cc = (c - 1) % 4;
        if cc > 1 {
            return (-1, 0, 0);
        }
        let f = r_abs % fl;
        let wh = (fl - 1).max(1);
        if f < 1 || f > wh {
            return (-1, 0, 0);
        }
        if f == wh && cc == 1 {
            return (-1, 0, 0);
        }
        return (((c - 1) / 4) * 97 + r_abs / fl, cc, f - 1);
    }
    (-1, 0, 0)
}

fn ground_floor(
    ctx: &DrawCtx<'_>,
    face: i32,
    c: i32,
    r: i32,
    len: i32,
    b: &BldSpec,
    s: u32,
) -> i32 {
    let sh = if face == F_LEFT { 2 } else { 1 };
    if b.gf == 1 {
        if r == 5 {
            return p_col(b.trim, sh + 1);
        }
        if c >= 1 && c <= len - 3 && (1..=4).contains(&r) {
            let mid = len / 2;
            if (c - mid).abs() <= 1 && r <= 3 {
                return p_col(R_OUT, if r == 3 { 2 } else { 1 });
            }
            if ctx.night > 0.5 {
                return p_col(R_LIGHT, if (c + r) % 3 == 0 { 3 } else { 2 });
            }
            return p_col(b.glass, sh + i32::from((c + r) % 5 == 0));
        }
        return p_col(b.wall, sh - 1);
    }
    const AW_R: [usize; 5] = [R_FRED, R_COPPER, R_ROOFB, R_YELLOW, R_PINK];
    let aw = si(s, 101, 5);
    if (r == 4 || r == 5) && c >= 1 && c <= len - 2 {
        let st = ((c >> 1) & 1) == 0;
        return if st {
            p_col(AW_R[aw], if r == 5 { sh + 1 } else { sh })
        } else {
            p_col(R_WHITE, if r == 5 { 3 } else { 2 })
        };
    }
    if (1..=3).contains(&r) && c >= 1 && c <= len - 3 {
        if c == len / 2 || c == len / 2 + 1 {
            return p_col(R_OUT, if r == 3 { 2 } else { 1 });
        }
        if ctx.night > 0.5 {
            return p_col(R_LIGHT, if r == 3 { 3 } else { 2 });
        }
        return p_col(R_GLASS, sh + i32::from(r == 3));
    }
    p_col(b.wall, sh - 1)
}

#[allow(clippy::too_many_arguments)]
fn facade(
    ctx: &DrawCtx<'_>,
    face: i32,
    fc: (i32, i32),
    len: i32,
    h: i32,
    base: i32,
    b: &BldSpec,
    s: u32,
    top_tier: bool,
) -> i32 {
    let (c, r) = fc;
    let ws = if face == F_LEFT { 2 } else { 1 };
    let w = style_wall(ctx.g_style, b.wall);
    if ctx.g_style != ST_MODERN {
        let sf = style_facade(ctx, ctx.g_style, face, c, r, len, h, base, s, b.win);
        if sf >= 0 {
            return sf;
        }
    }
    if c == len - 1 {
        return p_col(w, 0);
    }
    if r == h - 1 && top_tier {
        return p_col(w, ws + 1); // cornice (roof line only)
    }
    if c == 0 && face == F_LEFT {
        return p_col(w, 3); // lit corner
    }
    let r_abs = r + base;
    if base == 0 && b.gf != 0 && r < 6 {
        return ground_floor(ctx, face, c, r, len, b, s);
    }
    let (id, wx, wy) = win_at(b.win, c, r_abs, len, b.fl);
    // balconies: a short slab under every other window, never a continuous line
    if b.win == W_BALC
        && id < 0
        && r_abs % b.fl == 0
        && c >= 1
        && c <= len - 3
        && (c - 1) % 4 <= 2
        && ((c - 1) / 4 + r_abs / b.fl) % 2 == 0
    {
        return p_col(b.trim, ws + 1);
    }
    // Night reads dark glass as glass and lifts unlit panes a shade, leaving room to step.
    let nl = i32::from(ctx.night > 0.5);
    let g = if nl > 0 && b.glass == R_GLASSD {
        R_GLASS
    } else {
        b.glass
    };
    // curtain / vertical walls: mullions and transoms are glass frames, not pale bands
    if id < 0 && (b.win == W_CURTAIN || b.win == W_VERT) && c < len - 1 && r_abs >= 6 {
        return p_col(g, (ws - 1).max(0) + nl);
    }
    if id < 0 {
        return p_col(w, ws);
    }
    if ctx.win_lit(s, face, id) {
        return win_col(s, face, id, if wx == 0 && wy == 0 { 4 } else { 3 });
    }
    if b.win == W_CURTAIN || b.win == W_VERT {
        let streak = (c + r_abs * 2 + (s & 15) as i32) % 19;
        let pane_nl = i32::from(nl > 0 && ws == 1);
        if streak < 2 {
            return p_col(g, ws + 1 + pane_nl);
        }
        return p_col(g, ws + i32::from(wy == 0) + pane_nl);
    }
    if b.win == W_RIBBON {
        return p_col(g, ws + i32::from(wy == 0) + nl);
    }
    p_col(g, ws + i32::from(wx == 0 && wy == 0) + nl)
}

fn roof_top(fc: (i32, i32), l: i32, r: i32, crown: u8, b: &BldSpec, sp: (i32, i32)) -> i32 {
    let rr = R_CONC;
    if fc.0 >= 4 * l - 2 || fc.1 >= 4 * r - 2 {
        return p_col(b.wall, 1);
    }
    if fc.0 < 2 || fc.1 < 2 {
        return p_col(b.wall, 4);
    }
    if fc.0 < 4 || fc.1 < 4 {
        return p_col(rr, 1);
    }
    if crown == C_HELI {
        let f = (fc.0 as f32 / 4.0, fc.1 as f32 / 4.0); // steps
        let hl = l as f32 * 0.5;
        let hr = r as f32 * 0.5;
        let d = ((f.0 - hl) / hl, (f.1 - hr) / hr);
        let rd = d.0.hypot(d.1);
        if rd > 0.62 && rd < 0.78 {
            return p_col(R_YELLOW, 3);
        }
        if d.1.abs() < 0.36 && ((d.0 + 0.22).abs() < 0.07 || (d.0 - 0.22).abs() < 0.07) {
            return p_col(R_WHITE, 4);
        }
        if d.0.abs() < 0.22 && d.1.abs() < 0.06 {
            return p_col(R_WHITE, 4);
        }
        return p_col(R_SLATE, 2);
    }
    if crown == C_GARDEN {
        let g = pr(sp.0, sp.1, 13);
        return p_col(
            R_GRASS,
            if g < 0.2 {
                2
            } else if g < 0.3 {
                4
            } else {
                3
            },
        );
    }
    let g = pr(sp.0, sp.1, 9);
    p_col(rr, if g < 0.10 { 2 } else { 3 })
}

/// Crowns (`q` relative to the top face front vertex of the top tier).
#[allow(clippy::too_many_arguments)]
fn draw_crown(
    ctx: &DrawCtx<'_>,
    crown: u8,
    q: (i32, i32),
    lt: i32,
    rt: i32,
    crown_h: i32,
    b: &BldSpec,
    s: u32,
    sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let cen = fpt(lt as f32 * 0.5, rt as f32 * 0.5);

    if crown == C_FLAT || crown == C_ANTENNA {
        // stair hut + ac units
        let a1 = iv2(fpt((lt / 2) as f32, 1.0));
        let (f, fc) = i_box(q.0 - a1.0, q.1 - a1.1, 2, 2, 3);
        if f != 0 {
            return shade_box(f, fc, 2, 2, R_CONC);
        }
        let a2 = iv2(fpt(2.0, (rt - 3) as f32));
        let (f, fc) = i_box(q.0 - a2.0, q.1 - a2.1, 1, 2, 2);
        if f != 0 {
            return shade_box(f, fc, 1, 2, R_METAL);
        }
        if crown == C_ANTENNA {
            let mx = cen.0 as i32 - 1;
            if q.0 == mx && p.1 > cen.1 && p.1 < cen.1 + crown_h as f32 {
                if p.1 > cen.1 + crown_h as f32 - 1.5 {
                    return p_col(
                        R_FRED,
                        if ctx.night > 0.3 && glsl_fract(ctx.wall * 0.9) < 0.5 {
                            4
                        } else {
                            2
                        },
                    );
                }
                return p_col(R_METAL, if (q.1 & 3) == 0 { 3 } else { 1 });
            }
            // guy wire base
            let a3 = (cen.0 as i32 - 1, cen.1 as i32 - 1);
            let (f, fc) = i_box(q.0 - a3.0, q.1 - a3.1 + 1, 1, 1, 2);
            if f != 0 {
                return shade_box(f, fc, 1, 1, R_METAL);
            }
        }
        return TR;
    }

    if crown == C_SPIRE || crown == C_PYRAMID {
        let rh = if crown == C_SPIRE { 3 * lt } else { 2 * lt };
        let rc = if crown == C_SPIRE {
            if (s & 1) == 0 { R_METAL } else { R_COPPER }
        } else {
            b.roofc
        };
        let mx = cen.0 as i32 - 1;
        let apex = cen.1 + rh as f32;
        if crown == C_SPIRE && (q.0 == mx || q.0 == mx + 1) && p.1 > apex - 1.0 && p.1 < apex + 10.0
        {
            return p_col(R_METAL, if q.0 == mx { 3 } else { 1 });
        }
        let r = shade_roof(q, lt, rt, 0, rh, 2, rc, b.wall, false);
        if r >= 0 {
            return r;
        }
        return TR;
    }

    if crown == C_DOME {
        let rd = lt as f32 * 1.05;
        let dc = (cen.0, cen.1 + 4.0);
        // lantern + finial
        if (p.0 - cen.0).abs() < 1.0 && p.1 > dc.1 + rd * 0.9 && p.1 < dc.1 + rd * 0.9 + 6.0 {
            return p_col(R_GOLD, if p.0 < cen.0 { 4 } else { 2 });
        }
        let (hit, n) = i_dome(p, dc, rd, rd * 0.92);
        if hit && p.1 >= dc.1 {
            return p_col(
                if b.roofc == R_TERRA {
                    R_COPPER
                } else {
                    b.roofc
                },
                ball_shade(n, sp),
            );
        }
        let (cf, nx, hy) = i_cyl(p, cen, rd, 4.0);
        if cf != 0 {
            if hy as i32 == 2 && ((p.0 + 64.0) as i32 % 3) == 0 {
                return p_col(R_OUT, 1 + 2 * i32::from(ctx.night > 0.5));
            }
            return p_col(b.wall, cyl_shade(nx));
        }
        return TR;
    }

    if crown == C_STEP {
        const HH: [i32; 3] = [6, 5, 4];
        let l1 = lt - 2;
        let l2 = lt - 4;
        let l3 = lt - 6;
        // test from the top tier down
        let base1 = 2;
        let base2 = HH[0] + 4;
        let base3 = HH[0] + HH[1] + 6;
        let mx = cen.0 as i32 - 1;
        let top_y = (base3 + HH[2]) as f32 + l3 as f32;
        if l3 > 0 && (q.0 == mx || q.0 == mx + 1) && p.1 > top_y && p.1 < top_y + 9.0 {
            return p_col(R_METAL, if q.0 == mx { 3 } else { 1 });
        }
        if l3 > 0 {
            let (f, fc) = i_box(q.0, q.1 - base3, l3, l3, HH[2]);
            if f != 0 {
                return if f == F_TOP {
                    p_col(R_GOLD, 3)
                } else {
                    shade_box(f, fc, l3, l3, b.wall)
                };
            }
        }
        if l2 > 0 {
            let (f, fc) = i_box(q.0, q.1 - base2, l2, l2, HH[1]);
            if f != 0 {
                return if f == F_TOP {
                    p_col(b.wall, 3)
                } else {
                    shade_box(f, fc, l2, l2, b.wall)
                };
            }
        }
        if l1 > 0 {
            let (f, fc) = i_box(q.0, q.1 - base1, l1, l1, HH[0]);
            if f != 0 {
                if f != F_TOP && fc.1 > 1 && fc.1 < 5 && (fc.0 % 3) == 1 {
                    return if ctx.win_lit(s, f, fc.0) {
                        win_col(s, f, fc.0, 3)
                    } else {
                        p_col(R_OUT, 1 + 2 * i32::from(ctx.night > 0.5))
                    };
                }
                return if f == F_TOP {
                    p_col(b.wall, 3)
                } else {
                    shade_box(f, fc, l1, l1, b.wall)
                };
            }
        }
        return TR;
    }

    if crown == C_TANK {
        let tc = fpt(lt as f32 * 0.62, rt as f32 * 0.38);
        let base = (tc.0, tc.1 + 4.0);
        let (cone, nx) = i_cone(p, (base.0, base.1 + 6.0), 4.0, 3.5);
        if cone && p.1 >= base.1 + 6.0 {
            return p_col(R_SLATE, if nx < 0.0 { 3 } else { 1 });
        }
        let (cf, nx, hy) = i_cyl(p, base, 3.5, 6.0);
        if cf != 0 {
            return p_col(R_WOOD, i32::from((hy as i32 % 2) != 0) + cyl_shade(nx) - 1);
        }
        if p.1 > tc.1
            && p.1 < base.1
            && ((p.0 - tc.0 - 2.5).abs() < 0.6
                || (p.0 - tc.0 + 2.5).abs() < 0.6
                || (p.0 - tc.0).abs() < 0.6)
        {
            return p_col(R_OUT, 2);
        }
        return TR;
    }

    if crown == C_BILL {
        // billboard along s on the back half of the roof; shows the live spectrum
        let ftp = rt as f32 - 1.5;
        let a = fpt(0.5, ftp);
        let e = fpt(lt as f32 - 0.5, ftp);
        if p.0 < e.0 || p.0 > a.0 {
            return TR;
        }
        let tt = (a.0 - p.0) / (a.0 - e.0);
        let by = a.1 + (e.1 - a.1) * tt + 3.0;
        let yy = p.1 - by;
        if !(-3.0..=7.0).contains(&yy) {
            return TR;
        }
        if yy < 0.0 {
            return if (tt - 0.2).abs() < 0.05 || (tt - 0.8).abs() < 0.05 {
                p_col(R_OUT, 2)
            } else {
                TR
            };
        }
        if yy < 1.0 || yy > 6.0 || tt < 0.04 || tt > 0.96 {
            return p_col(R_METAL, if yy > 6.0 { 4 } else { 2 });
        }
        let band = (tt * 14.0) as i32;
        let lv = ctx.spec[(band * 4 + 3).clamp(0, 63) as usize];
        let bar_h = 0.5 + lv * 5.0;
        if yy - 1.0 < bar_h {
            let ramp = if band < 5 {
                R_NEON
            } else if band < 10 {
                R_LIGHT
            } else {
                R_FBLU
            };
            return p_col(ramp, if yy - 1.0 > bar_h - 1.0 { 4 } else { 3 });
        }
        return p_col(R_OUT, 1);
    }

    if crown == C_GARDEN {
        let tc = fpt(lt as f32 * 0.6, rt as f32 * 0.4);
        let (hit, n) = blob(
            p,
            (tc.0, tc.1 + 6.0),
            3.2,
            (tc.0 - 2.0, tc.1 + 4.5),
            2.2,
            (tc.0 + 2.0, tc.1 + 4.8),
            2.0,
            1.0,
        );
        if hit {
            return p_col(R_LEAF, ball_shade(n, sp));
        }
        if (p.0 - tc.0).abs() < 1.0 && p.1 > tc.1 && p.1 < tc.1 + 4.0 {
            return p_col(R_WOOD, 1);
        }
        return TR;
    }

    TR
}

#[allow(clippy::too_many_arguments)]
fn bld_face(
    ctx: &DrawCtx<'_>,
    f: i32,
    fc: (i32, i32),
    l: i32,
    r: i32,
    h: i32,
    base: i32,
    b: &BldSpec,
    s: u32,
    sp: (i32, i32),
    is_top: bool,
) -> i32 {
    if f == F_TOP {
        return roof_top(fc, l, r, if is_top { b.crown } else { C_FLAT }, b, sp);
    }
    let len = if f == F_LEFT { 2 * l } else { 2 * r };
    facade(ctx, f, fc, len, h, base, b, s, is_top)
}

/// Box building (shop, midrise, tower, skyscraper).
#[allow(clippy::too_many_arguments)]
pub fn draw_bld(
    ctx: &DrawCtx<'_>,
    arch: u8,
    q0: (i32, i32),
    s: u32,
    _fp: (u8, u8),
    u: f32,
    biome: u8,
    squash: i32,
    sp: (i32, i32),
) -> i32 {
    let b = decode_bld(arch, s, u, biome);
    let q = (q0.0, q0.1 - 2 * b.off);
    let ks = ((b.h - squash) as f32 / b.h.max(1) as f32).clamp(0.55, 1.4);
    let h0 = ((b.h0 as f32 * ks + 0.5) as i32).max(3);
    let h1 = (b.h1 as f32 * ks + 0.5) as i32;
    let h2 = (b.h2 as f32 * ks + 0.5) as i32;
    let l1 = b.l - 2 * b.i1;
    let r1 = b.r - 2 * b.i1;
    let l2 = b.l - 2 * b.i2;
    let r2 = b.r - 2 * b.i2;
    let lt = if b.nt == 1 {
        b.l
    } else if b.nt == 2 {
        l1
    } else {
        l2
    };
    let rt = if b.nt == 1 {
        b.r
    } else if b.nt == 2 {
        r1
    } else {
        r2
    };
    let it = if b.nt == 1 {
        0
    } else if b.nt == 2 {
        b.i1
    } else {
        b.i2
    };
    let ht = h0 + h1 + h2;
    let col = draw_crown(
        ctx,
        b.crown,
        (q.0, q.1 - (ht + 2 * it)),
        lt,
        rt,
        b.crown_h,
        &b,
        s,
        sp,
    );
    if col >= 0 {
        return col;
    }
    if b.nt == 3 {
        let (f, fc) = i_box(q.0, q.1 - (h0 + h1 + 2 * b.i2), l2, r2, h2);
        if f != 0 {
            return bld_face(ctx, f, fc, l2, r2, h2, h0 + h1, &b, s, sp, true);
        }
    }
    if b.nt >= 2 {
        let (f, fc) = i_box(q.0, q.1 - (h0 + 2 * b.i1), l1, r1, h1);
        if f != 0 {
            return bld_face(ctx, f, fc, l1, r1, h1, h0, &b, s, sp, b.nt == 2);
        }
    }
    let (f, fc) = i_box(q.0, q.1, b.l, b.r, h0);
    if f != 0 {
        return bld_face(ctx, f, fc, b.l, b.r, h0, 0, &b, s, sp, b.nt == 1);
    }
    TR
}

// ---------------------------------------------------------------- house walls
#[allow(clippy::too_many_arguments)]
fn house_wall(
    ctx: &DrawCtx<'_>,
    f: i32,
    fc: (i32, i32),
    l: i32,
    r: i32,
    h: i32,
    wall: usize,
    arch: u8,
    s: u32,
    snow: bool,
    door_left: bool,
) -> i32 {
    let len = if f == F_LEFT { 2 * l } else { 2 * r };
    let (c, row) = fc;
    let ws = if f == F_LEFT { 2 } else { 1 };
    if c == len - 1 {
        return p_col(wall, 0);
    }
    if c == 0 && f == F_LEFT {
        return p_col(wall, 3);
    }
    if snow && row == h - 1 && (c % 3) == 1 {
        return p_col(R_ICE, 3); // icicles
    }
    if arch == A_CABIN && (row % 3) == 2 && c > 0 {
        return p_col(wall, ws - 1); // log seams
    }
    if arch == A_CABIN && (c == 1 || c == len - 2) && (row & 1) == 0 {
        return p_col(wall, ws + 1); // log ends
    }
    if arch == A_ADOBE && row == h - 2 && (c % 3) == 1 {
        return p_col(R_WOOD, 0); // vigas
    }
    let door_face = (f == F_LEFT) == door_left;
    let dc = len / 2 - 1;
    if door_face && row < 4 && (c == dc || c == dc + 1) {
        if arch == A_ADOBE && row == 3 && c == dc + 1 {
            return p_col(wall, ws);
        }
        return p_col(R_WOOD, if row == 3 { 1 } else { 0 });
    }
    // windows 2x2 on each floor
    let fl = 5;
    let fr = row % fl;
    let cc = (c - 1) % 4;
    let win = c >= 1
        && c <= len - 3
        && cc <= 1
        && (2..=3).contains(&fr)
        && !(door_face && (c - dc).abs() <= 2 && row < fl);
    if win {
        let wid = c / 4 + (row / fl) * 13;
        if ctx.win_lit(s, f, wid) {
            return win_col(s, f, wid, 3);
        }
        if fr == 3 && cc == 0 {
            return p_col(R_GLASS, ws + 2);
        }
        return p_col(R_GLASS, ws);
    }
    if !win && fr == 1 && cc <= 1 && c >= 1 && c <= len - 3 && !(door_face && (c - dc).abs() <= 2) {
        return p_col(R_WHITE, ws); // sill
    }
    p_col(wall, ws)
}

/// Modern house / cabin / adobe.
pub fn draw_house(
    ctx: &DrawCtx<'_>,
    arch: u8,
    q: (i32, i32),
    s: u32,
    biome: u8,
    squash: i32,
    _sp: (i32, i32),
) -> i32 {
    let h = decode_house(s, biome, arch);
    let qa = sub_i(q, iv2(fpt(h.fs0 as f32, h.ft0 as f32)));
    let hh = (h.h - squash).max(3);
    let snow = biome == B_SNOW;
    let p = (qa.0 as f32 + 0.5, qa.1 as f32 + 0.5);
    let door_left = (s & 4) == 0;
    // chimney: on the ridge near one gable end (hip roofs: through the left slope);
    // only the part above the roof surface shows, with a cap matched to the house
    if h.chim {
        let (cf0, ct0, zr) = if h.roof == RF_GABLE_S {
            let cf0 = h.l - 2;
            let ct0 = h.r / 2 - 1;
            let zr = h.rh as f32 * ct0 as f32 / (h.r as f32 * 0.5);
            (cf0, ct0, zr)
        } else if h.roof == RF_GABLE_T {
            let cf0 = h.l / 2 - 1;
            let ct0 = h.r - 2;
            let zr = h.rh as f32 * cf0 as f32 / (h.l as f32 * 0.5);
            (cf0, ct0, zr)
        } else {
            let cf0 = h.l - 3;
            let ct0 = 1;
            let zr = h.rh as f32 / (h.l as f32 * 0.5);
            (cf0, ct0, zr)
        };
        let cb = fpt(cf0 as f32, ct0 as f32);
        let cb_i = iv2(cb);
        let ch = if h.roof == RF_HIP {
            hh + zr as i32 + 6
        } else {
            hh + h.rh + 4
        };
        let cm = if arch == A_CABIN {
            R_STONE
        } else if h.wall == R_BRICK || h.wall == R_BRICK2 {
            h.wall
        } else {
            R_BRICK2
        };
        let (f, fc) = i_box(qa.0 - cb_i.0, qa.1 - cb_i.1, 1, 1, ch);
        if f != 0 && (f == F_TOP || fc.1 as f32 >= hh as f32 + zr - 0.5) {
            if f == F_TOP {
                return if snow {
                    p_col(R_SNOW, 4)
                } else if fc.0 < 2 || fc.1 < 2 {
                    p_col(R_STONE, 4)
                } else {
                    p_col(R_OUT, 0)
                };
            }
            if fc.1 >= ch - 1 {
                return if snow {
                    p_col(R_SNOW, 3)
                } else {
                    p_col(R_STONE, if f == F_LEFT { 3 } else { 2 })
                };
            }
            return shade_box(f, fc, 1, 1, cm);
        }
        if (s & 48) == 0 {
            let sm = smoke(p, (cb.0, cb.1 + ch as f32 + 1.0), ctx.wall, s);
            if sm >= 0 {
                return sm;
            }
        }
    }
    if h.roof != RF_FLAT {
        let rc = shade_roof(qa, h.l, h.r, hh, h.rh, h.roof as i32, h.roofc, h.wall, snow);
        if rc >= 0 {
            return rc;
        }
    } else if arch == A_ADOBE && (s & 8) != 0 {
        // stacked pueblo block
        let l2 = (h.l - 2).max(2);
        let r2 = (h.r - 2).max(2);
        let (f, fc) = i_box(qa.0, qa.1 - (hh + 2), l2, r2, 5);
        if f != 0 {
            if f == F_TOP {
                return shade_box(f, fc, l2, r2, h.wall);
            }
            if fc.1 == 3 && (fc.0 % 3) == 1 {
                return p_col(R_WOOD, 0);
            }
            if f == F_LEFT && fc.1 < 3 && (fc.0 == l2 || fc.0 == l2 - 1) {
                return p_col(R_OUT, 1);
            }
            return shade_box(f, fc, l2, r2, h.wall);
        }
    }
    let (f, fc) = i_box(qa.0, qa.1, h.l, h.r, hh);
    if f == 0 {
        return TR;
    }
    if f == F_TOP {
        let t = shade_box(f, fc, h.l, h.r, h.wall);
        if snow {
            return p_col(R_SNOW, if shade_of(t) >= 3 { 4 } else { 3 });
        }
        if fc.0 >= 4 && fc.1 >= 4 && fc.0 < 4 * h.l - 2 && fc.1 < 4 * h.r - 2 {
            return p_col(h.wall, 2);
        }
        return t;
    }
    house_wall(ctx, f, fc, h.l, h.r, hh, h.wall, arch, s, snow, door_left)
}

/// Townhouses (modern row).
pub fn draw_townhouse(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    biome: u8,
    squash: i32,
    _sp: (i32, i32),
) -> i32 {
    let mut a = 0;
    let snow = biome == B_SNOW;
    for k in 0..3 {
        let mut w = if k == 1 { 4 } else { 2 };
        if si(s, 140 + k as u32, 3) == 0 && k != 1 {
            w = 2;
        }
        let us = pcg(s.wrapping_add((k as u32).wrapping_mul(31)));
        let h = (9 + si(us, 1, 7) as i32 - squash).max(4);
        let r_dim = 6;
        let wall = pick_wall(us, biome, A_HOUSE);
        let roofc = pick_roof(us, biome);
        let rh = (3 * w) / 2 + i32::from(w != 4);
        let qa = sub_i(q, iv2(fpt(a as f32, 1.0)));
        let rc = shade_roof(qa, w, r_dim, h, rh, RF_GABLE_T as i32, roofc, wall, snow);
        if rc >= 0 {
            return rc;
        }
        let (f, fc) = i_box(qa.0, qa.1, w, r_dim, h);
        if f != 0 {
            if f == F_TOP {
                return shade_box(f, fc, w, r_dim, roofc);
            }
            let len = if f == F_LEFT { 2 * w } else { 2 * r_dim };
            let (c, row) = fc;
            let ws = if f == F_LEFT { 2 } else { 1 };
            if c == len - 1 {
                return p_col(wall, 0);
            }
            if f == F_LEFT {
                if row < 4 && c == w - 1 && w == 2 {
                    return p_col(R_WOOD, 0);
                }
                if row < 4 && (c == w - 1 || c == w) && w == 4 {
                    return p_col(R_WOOD, if row == 3 { 1 } else { 0 });
                }
                if (row % 5) >= 2
                    && (row % 5) <= 3
                    && row >= 5
                    && c >= 1
                    && c <= len - 2
                    && (c % 2) == 1
                {
                    let wid = row / 5 + c;
                    if ctx.win_lit(us, f, wid) {
                        return win_col(us, f, wid, 3);
                    }
                    return p_col(R_GLASS, ws + i32::from(row % 5 == 3));
                }
            } else {
                let cc = (c - 1) % 4;
                if c >= 1 && c <= len - 3 && cc <= 1 && (row % 5) >= 2 && (row % 5) <= 3 {
                    let wid = (row / 5) * 17 + (c - 1) / 4;
                    if ctx.win_lit(us, f, wid) {
                        return win_col(us, f, wid, if cc == 0 && (row % 5) == 2 { 4 } else { 3 });
                    }
                    return p_col(R_GLASS, ws);
                }
            }
            if snow && row == h - 1 && (c % 3) == 1 {
                return p_col(R_ICE, 3);
            }
            return p_col(wall, if c == 0 && f == F_LEFT { 3 } else { ws });
        }
        a += w;
    }
    TR
}

/// Round cylindrical tower on a podium with dome, cone, or spire crown.
pub fn draw_round(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    u: f32,
    biome: u8,
    squash: i32,
    sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let c = (0.0, 8.0);
    let r = 7.0 + si(s, 150, 3) as f32;
    let fl = 4;
    let h =
        ((6 + si(s, 151, 8) as i32 + (smoothstep(0.6, 0.95, u) * 8.0) as i32) * fl - squash) as f32;
    let wall = pick_wall(s, biome, A_TOWER);
    let top = si(s, 152, 3);
    // crown
    if top == 0 {
        // glass dome
        let (hit, n) = i_dome(p, (c.0, c.1 + h), r - 0.5, r * 0.7);
        if hit && p.1 >= c.1 + h {
            return p_col(R_GLASS2, ball_shade(n, sp));
        }
    } else if top == 1 {
        // cone roof
        let (hit, nx) = i_cone(p, (c.0, c.1 + h), r + 1.0, r * 1.4);
        if hit && p.1 >= c.1 + h {
            return p_col(
                R_SLATE,
                if nx < -0.1 {
                    3
                } else if nx < 0.4 {
                    2
                } else {
                    1
                },
            );
        }
    } else if (p.0 - c.0 + 0.5).abs() < 0.6 && p.1 > c.1 + h && p.1 < c.1 + h + 14.0 {
        return p_col(R_METAL, 2);
    }
    let (f, nx, hy) = i_cyl(p, c, r, h);
    if f == 0 {
        // podium
        let (bf, fc) = i_box(q.0, q.1, 8, 8, 3);
        if bf != 0 {
            return shade_box(bf, fc, 8, 8, R_CONC);
        }
        return TR;
    }
    if f == 2 {
        let dx = (p.0 - c.0) / r;
        let dy = (p.1 - (c.1 + h)) / (r * 0.5);
        return p_col(R_CONC, if dx.hypot(dy) > 0.75 { 4 } else { 3 });
    }
    let sh = cyl_shade(nx);
    let row = (hy as i32) % fl;
    if hy > h - 2.0 {
        return p_col(wall, (sh + 1).min(4));
    }
    let angw = nx.clamp(-1.0, 1.0).asin() * 5.0;
    if (1..=2).contains(&row) && nx.abs() < 0.92 && glsl_fract(angw) > 0.28 {
        let col = angw.floor() as i32;
        let wid = col + (hy as i32) / fl * 17;
        if ctx.win_lit(s, 1, wid) {
            return win_col(s, 1, wid, 3);
        }
        return p_col(
            R_GLASS,
            (sh - 1).max(0) + i32::from(row == 2) + i32::from(ctx.night > 0.5),
        );
    }
    p_col(wall, sh)
}

/// Factory: sawtooth-roofed hall with optional boiler house & smokestack.
pub fn draw_factory(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    _biome: u8,
    squash: i32,
    _sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let l = 8;
    let r = 6;
    let h = (10 + si(s, 160, 4) as i32 - squash).max(4);
    let wall = if (s & 1) == 0 { R_BRICK } else { R_CONC };
    // boiler house behind the hall, smokestack standing on it
    let bb = fpt(5.0, 6.0);
    let bh = (8 - squash / 2).max(3);
    let cb = add_f(fpt(6.5, 7.0), (0.0, bh as f32));
    let ch = (20 + si(s, 161, 12)) as f32;
    // only some works have a tall stack (and not every stack is smoking)
    let has_stack = ((s >> 2) & 1) == 0;
    let sm = if has_stack && (s & 3) != 0 {
        smoke(p, (cb.0, cb.1 + ch + 2.0), ctx.wall * 1.3, s)
    } else {
        TR
    };
    if sm >= 0 {
        return sm;
    }
    // the hall stands in front of the stack: test it first
    let ft = (0.0, h as f32);
    for k in 0..4 {
        let s0 = (k * 2) as f32;
        let a = add_f(fpt(s0, 0.0), ft);
        let b = add_f(fpt(s0, r as f32), ft);
        let a2 = add_f(fpt(s0 + 2.0, 0.0), ft);
        let b2 = add_f(fpt(s0 + 2.0, r as f32), ft);
        let au = (a2.0, a2.1 + 3.0);
        let bu = (b2.0, b2.1 + 3.0);
        if in_quad(p, a2, au, bu, b2) {
            return p_col(R_GLASS, if ((q.0 + q.1) & 1) == 0 { 2 } else { 1 });
        }
        if in_quad(p, a, b, bu, au) {
            return p_col(
                R_SLATE,
                if in_quad((p.0, p.1 + 1.0), a, b, bu, au) {
                    3
                } else {
                    4
                },
            );
        }
    }
    let (f, fc) = i_box(q.0, q.1, l, r, h);
    if f != 0 {
        if f == F_TOP {
            return p_col(R_SLATE, 2);
        }
        let len = if f == F_LEFT { 2 * l } else { 2 * r };
        let (c, row) = fc;
        let ws = if f == F_LEFT { 2 } else { 1 };
        if c == len - 1 {
            return p_col(wall, 0);
        }
        if f == F_RIGHT && row < 6 && (3..=8).contains(&c) {
            return p_col(R_METAL, if (row & 1) == 0 { 1 } else { 2 });
        }
        if row >= h - 4 && row <= h - 3 && c >= 1 && c <= len - 2 && (c % 3) != 0 {
            return if ctx.win_lit(s, f, c) {
                win_col(s, f, c, 3)
            } else {
                p_col(R_GLASS, ws)
            };
        }
        if wall == R_BRICK && (row % 3) == 0 {
            return p_col(wall, ws - 1);
        }
        return p_col(wall, if c == 0 && f == F_LEFT { 3 } else { ws });
    }
    if has_stack {
        let (cf, nx, hy) = i_cyl(p, cb, 2.0, ch);
        if cf != 0 {
            if cf == 2 {
                return p_col(R_OUT, 0);
            }
            let conc = (s & 8) != 0;
            if hy > ch - 7.0 && (hy as i32 % 4) < 2 {
                return p_col(if conc { R_FRED } else { R_WHITE }, cyl_shade(nx));
            }
            return p_col(if conc { R_CONC } else { R_BRICK2 }, cyl_shade(nx));
        }
        let bb_i = iv2(bb);
        let (f, fc) = i_box(q.0 - bb_i.0, q.1 - bb_i.1, 3, 2, bh);
        if f != 0 {
            return shade_box(f, fc, 3, 2, wall);
        }
    } else {
        // rooftop plant instead of a stack: two small vent boxes on the flat end of the hall
        for k in 0..2 {
            let vo = iv2(fpt(1.0 + k as f32 * 3.0, 4.0));
            let (f, fc) = i_box(q.0 - vo.0, q.1 - vo.1 - h, 1, 1, 3);
            if f != 0 {
                return shade_box(f, fc, 1, 1, R_METAL);
            }
        }
    }
    TR
}

/// Warehouse: corrugated metal/concrete shed with company stripe and loading bays.
pub fn draw_warehouse(
    _ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    _biome: u8,
    squash: i32,
    _sp: (i32, i32),
) -> i32 {
    let l = 8;
    let r = 6 + 2 * si(s, 190, 2) as i32;
    let h = (9 + si(s, 191, 4) as i32 - squash).max(4);
    const COLS: [usize; 4] = [R_METAL, R_CONC, R_ROOFB, R_COPPER];
    let wall = COLS[si(s, 192, 4)];
    let band = if (s & 16) != 0 { R_FRED } else { R_FYEL };
    let qa = sub_i(q, iv2(fpt(0.0, (8 - r) as f32 * 0.5)));
    let (f, fc) = i_box(qa.0, qa.1, l, r, h);
    if f == 0 {
        return TR;
    }
    if f == F_TOP {
        if fc.0 >= 4 * l - 2 || fc.1 >= 4 * r - 2 {
            return p_col(R_SLATE, 1);
        }
        if fc.0 < 2 || fc.1 < 2 {
            return p_col(R_CONC, 4);
        }
        return p_col(R_CONC, if ((fc.1 >> 2) & 1) == 0 { 3 } else { 2 }); // ribbed roof
    }
    let len = if f == F_LEFT { 2 * l } else { 2 * r };
    let (c, row) = fc;
    let ws = if f == F_LEFT { 2 } else { 1 };
    if c == len - 1 {
        return p_col(wall, 0);
    }
    if row == h - 2 {
        return p_col(band, ws + 1); // company stripe
    }
    // roller doors with a little dock
    let door_face = f == F_LEFT;
    if door_face && row < 6 && c >= 2 && c < len - 2 && ((c - 2) % 5) < 3 {
        return p_col(R_METAL, if (row & 1) == 0 { ws - 1 } else { ws });
    }
    if !door_face && row < 3 && (2..=3).contains(&c) {
        return p_col(R_OUT, 1); // side door
    }
    p_col(
        wall,
        (if (c & 1) == 0 { ws } else { ws - 1 }) + i32::from(c == 0 && f == F_LEFT),
    ) // corrugated sheet
}

/// Storage tanks with domed tops, stripes, ladders and connecting pipe rack.
pub fn draw_tanks(
    _ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    _biome: u8,
    squash: i32,
    sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let n = 2 + si(s, 195, 2) as i32;
    let bandc = if (s & 4) != 0 { R_FRED } else { R_ROOFB };
    for k in 0..3 {
        if k >= n {
            break;
        }
        let r = (if k == 0 {
            5.0
        } else if k == 1 {
            4.0
        } else {
            4.5
        }) - si(s, 196 + k as u32, 2) as f32;
        let h = (8 + si(s, 198 + k as u32, 6) as i32 - squash / 2) as f32;
        let c = if k == 0 {
            fpt(2.5, 2.5)
        } else if k == 1 {
            fpt(5.5, 2.5)
        } else {
            fpt(4.0, 5.5)
        };
        let (hit, nn) = i_dome(p, (c.0, c.1 + h), r, r * 0.45);
        if hit && p.1 >= c.1 + h {
            return p_col(R_WHITE, ball_shade(nn, sp));
        }
        let (cf, nx, hy) = i_cyl(p, c, r, h);
        if cf != 0 {
            if hy > h - 4.0 && hy < h - 2.5 {
                return p_col(bandc, cyl_shade(nx));
            }
            if (nx - 0.55).abs() < 0.12 && (hy as i32 % 2) == 0 {
                return p_col(R_OUT, 2); // ladder
            }
            return p_col(R_WHITE, cyl_shade(nx));
        }
    }
    // pipe rack between the tanks
    let a = add_f(fpt(2.5, 2.5), (0.0, 4.0));
    let e = add_f(fpt(5.5, 2.5), (0.0, 4.0));
    if seg_d(p, a, e) < 0.6 {
        return p_col(R_METAL, 3);
    }
    TR
}

#[inline]
fn i_ell_hay(p: (f32, f32), c: (f32, f32)) -> bool {
    in_ell(p, (c.0, c.1 + 1.5), (2.5, 2.0))
}

/// Farm: red barn with X-braced door, metal-capped silo, and hay bale.
pub fn draw_farm(
    _ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    biome: u8,
    squash: i32,
    sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let snow = biome == B_SNOW;
    // silo at the back
    let sc = fpt(6.0, 6.0);
    let sh = (11 + si(s, 180, 5)) as f32;
    let (hit, n) = i_dome(p, (sc.0, sc.1 + sh), 3.5, 3.0);
    if hit && p.1 >= sc.1 + sh {
        return p_col(R_METAL, ball_shade(n, sp));
    }
    let (cf, nx, hy) = i_cyl(p, sc, 3.5, sh);
    if cf != 0 {
        return p_col(
            if (hy as i32 % 6) < 1 {
                R_METAL
            } else {
                R_WHITE
            },
            cyl_shade(nx),
        );
    }
    // barn
    let bq = q;
    let h = (7 - squash / 2).max(4);
    let rc = shade_roof(bq, 6, 4, h, 6, RF_GABLE_S as i32, R_SLATE, R_ROOFR, snow);
    if rc >= 0 {
        // white trim on the gable edges
        if shade_of(rc) == 1 && roof_face(p, 6, 4, h, 6, 0) == 3 {
            return p_col(R_WHITE, 3);
        }
        return rc;
    }
    let (f, fc) = i_box(bq.0, bq.1, 6, 4, h);
    if f != 0 {
        if f == F_RIGHT && (2..=5).contains(&fc.0) && fc.1 < 5 {
            let x = (fc.0 - 2 == fc.1) || (5 - fc.0 == fc.1) || fc.0 == 2 || fc.0 == 5 || fc.1 == 4;
            return if x {
                p_col(R_WHITE, 2)
            } else {
                p_col(R_ROOFR, 0)
            };
        }
        return shade_box(f, fc, 6, 4, R_ROOFR);
    }
    // hay bale
    let hay = fpt(2.0, 6.0);
    if i_ell_hay(p, hay) {
        return p_col(R_THATCH, if p.1 > hay.1 + 1.5 { 4 } else { 2 });
    }
    TR
}

/// Stilt house: thatched wooden cabin on stilts with a ladder.
pub fn draw_stilt(
    _ctx: &DrawCtx<'_>,
    q: (i32, i32),
    _s: u32,
    _biome: u8,
    squash: i32,
    _sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let off = iv2(fpt(2.0, 2.0));
    let hq = (q.0 - off.0, q.1 - off.1 - 5);
    let h = (6 - squash / 2).max(3);
    let rc = shade_roof(hq, 4, 4, h, 5, RF_HIP as i32, R_THATCH, R_WOOD, false);
    if rc >= 0 {
        return rc;
    }
    let (f, fc) = i_box(hq.0, hq.1, 4, 4, h);
    if f != 0 {
        if f == F_LEFT && (3..=4).contains(&fc.0) && fc.1 < 4 {
            return p_col(R_OUT, 1);
        }
        if (fc.0 & 1) == 0 && f != F_TOP {
            return p_col(R_WOOD, if f == F_LEFT { 1 } else { 0 });
        }
        return shade_box(f, fc, 4, 4, R_WOOD);
    }
    // stilts
    let b0 = fpt(2.0, 2.0);
    for k in 0..3 {
        let lg = if k == 0 {
            b0
        } else if k == 1 {
            fpt(6.0, 2.0)
        } else {
            fpt(2.0, 6.0)
        };
        let tweak = if k == 1 {
            -0.5
        } else if k == 2 {
            0.5
        } else {
            0.0
        };
        if (p.0 - lg.0 - tweak).abs() < 0.6 && p.1 > lg.1 && p.1 < lg.1 + 5.0 {
            return p_col(R_WOOD, 0);
        }
    }
    // ladder
    if p.0 > b0.0 - 5.0 && p.0 < b0.0 - 3.0 && p.1 > b0.1 + 1.0 && p.1 < b0.1 + 6.0 {
        return if (q.1 & 1) == 0 { p_col(R_WOOD, 2) } else { TR };
    }
    TR
}

// ============================================================================
//  Program 1 dispatcher
// ============================================================================

/// Program 1 (buildings) sprite dispatcher.
pub fn draw_p1(
    ctx: &mut DrawCtx<'_>,
    ci: &CellData,
    _an: (i32, i32),
    q: (i32, i32),
    squash: i32,
    sp: (i32, i32),
) -> i32 {
    let a = ci.arch;
    let st = ci.style;
    ctx.g_style = st;
    if a == A_SHOP && (st == ST_CHINA || st == ST_XMAS || st == ST_PERSIA) {
        return style_row(ctx, st, q, ci.seed, ci.biome, squash, sp);
    }
    if a == A_SHOP && (st == ST_JPRURAL || st == ST_AFRICA) {
        return draw_market(ctx, q, ci.seed, ci.biome, st, squash, sp);
    }
    if a == A_SHOP || a == A_MIDRISE || a == A_TOWER || a == A_SKY {
        return draw_bld(ctx, a, q, ci.seed, ci.fp, ci.urbanity, ci.biome, squash, sp);
    }
    if a == A_HUTS {
        return style_house(ctx, ST_AFRICA, q, ci.seed, ci.biome, squash, sp);
    }
    if a == A_HOUSE || a == A_CABIN || a == A_ADOBE {
        if st != ST_MODERN {
            return style_house(ctx, st, q, ci.seed, ci.biome, squash, sp);
        }
        return draw_house(ctx, a, q, ci.seed, ci.biome, squash, sp);
    }
    if a == A_TOWNHOUSE {
        if st == ST_JPRURAL || st == ST_AFRICA {
            return style_house(ctx, st, q, ci.seed, ci.biome, squash, sp);
        }
        if st != ST_MODERN {
            return style_row(ctx, st, q, ci.seed, ci.biome, squash, sp);
        }
        return draw_townhouse(ctx, q, ci.seed, ci.biome, squash, sp);
    }
    if a == A_SCHOOL {
        return draw_school(ctx, q, ci.seed, ci.biome, st, squash, sp);
    }
    if a == A_HOSPITAL {
        return draw_hospital(ctx, q, ci.seed, ci.biome, squash, sp);
    }
    if a == A_FIRE {
        return draw_fire(ctx, q, ci.seed, ci.biome, squash, sp);
    }
    if a == A_POLICE {
        return draw_police(ctx, q, ci.seed, ci.biome, squash, sp);
    }
    if a == A_GAS {
        return draw_gas(ctx, q, ci.seed, ci.biome, squash, sp);
    }
    if a == A_MARKET {
        return draw_market(ctx, q, ci.seed, ci.biome, st, squash, sp);
    }
    if a == A_SOLAR {
        return draw_solar(ctx, q, ci.seed, sp);
    }
    if a == A_STATION {
        return draw_station(ctx, q, ci.seed, ci.biome, st, squash, sp);
    }
    if a == A_HANGAR {
        return draw_hangar(
            ctx,
            q,
            ci.seed,
            ci.fp,
            ci.road_dir == 1,
            ci.biome,
            squash,
            sp,
        );
    }
    if a == A_ROUND {
        return draw_round(ctx, q, ci.seed, ci.urbanity, ci.biome, squash, sp);
    }
    if a == A_FACTORY {
        return draw_factory(ctx, q, ci.seed, ci.biome, squash, sp);
    }
    if a == A_WAREHOUSE {
        return draw_warehouse(ctx, q, ci.seed, ci.biome, squash, sp);
    }
    if a == A_TANKS {
        return draw_tanks(ctx, q, ci.seed, ci.biome, squash, sp);
    }
    if a == A_FARM {
        return draw_farm(ctx, q, ci.seed, ci.biome, squash, sp);
    }
    if a == A_STILT {
        return draw_stilt(ctx, q, ci.seed, ci.biome, squash, sp);
    }
    TR
}
