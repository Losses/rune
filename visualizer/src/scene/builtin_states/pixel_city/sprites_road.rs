//! Street and road sprites: street furniture, shrubs, lamps, wires, traffic signals
//! and stop signs, signal-aware platoon traffic, pedestrians, bridges,
//! railway cutting trains & stations, boats & ice skaters, and airfield
//! aprons, parked planes, jet bridges, parked cars, and windsocks.

use std::f32::consts::TAU;

use super::palette::*;
use super::sprites_core::*;
use super::sprites_nature::draw_tree;
use super::world::*;

const SSP: f32 = 26.0;
const AIR_P: f32 = 90.0;
const AIR_PARK0: f32 = 38.0;
const AIR_PARK1: f32 = 58.0;

#[inline]
fn gl_fract(x: f32) -> f32 {
    x - x.floor()
}

#[inline]
fn fpt_i(fs: f32, ft: f32) -> (i32, i32) {
    let v = fpt(fs, ft);
    (v.0 as i32, v.1 as i32)
}

#[inline]
fn s_off(fam: i32) -> f32 {
    if fam == 0 { 13.0 } else { 4.0 }
}

fn meander(seed: u32, t: f32, k: i32, fam: i32) -> f32 {
    let h = hsh(k, 777 + fam as u32 * 13, seed);
    let p1 = u01(h) * TAU;
    let p2 = u01(pcg(h)) * TAU;
    let p3 = u01(pcg(h.wrapping_add(1))) * TAU;
    1.35 * (0.21 * t + p1).sin() + 0.62 * (0.47 * t + p2).sin() + 0.22 * (1.13 * t + p3).sin()
}

#[inline]
fn station_offset(seed: u32, line_idx: i32) -> i32 {
    (hsh(line_idx, 2703, seed) % RS as u32) as i32
}

#[inline]
fn lake_shape(seed: u32, sb: (i32, i32)) -> (f32, f32, f32, f32) {
    let cen_x = sb.0 as f32 * 16.0 + 9.0 + (r01(sb.0, sb.1, 2802, seed) - 0.5) * 2.0;
    let cen_z = sb.1 as f32 * 16.0 + 9.0 + (r01(sb.0, sb.1, 2803, seed) - 0.5) * 2.0;
    let rad_x = 3.6 + r01(sb.0, sb.1, 2804, seed) * 1.8;
    let rad_z = 3.6 + r01(sb.0, sb.1, 2805, seed) * 1.8;
    (cen_x, cen_z, rad_x, rad_z)
}

// ============================================================================
//  Street furniture by district style, shrubs, traffic
//  signals and stop signs, and the signal-aware traffic model.
//  Canonical road frame: along = fs (0..8 per cell), across = ft (0 front edge).
// ============================================================================

// ---------------------------------------------------------------- shrubs

/// Low rounded bush centred at `c` (pixels), radius `r`; snow caps in winter.
pub fn shrub(p: (f32, f32), c: (f32, f32), r: f32, ramp: usize, snow: bool) -> i32 {
    let dx = p.0 - c.0;
    let dy = (p.1 - c.1) * 1.25;
    let l = dx.hypot(dy);
    let wob = 0.35 * (dy.atan2(dx) * 5.0 + c.0).sin();
    if l > r + wob || p.1 < c.1 - r * 0.8 {
        return TR;
    }
    if snow && dy > r * 0.15 {
        return p_col(R_SNOW, if dx < 0.0 { 4 } else { 3 });
    }
    if l > r + wob - 0.9 && dy < 0.0 {
        return p_col(ramp, 0);
    }
    if dx < -r * 0.2 && dy > r * 0.1 {
        return p_col(ramp, 3);
    }
    p_col(ramp, if dy > -r * 0.3 { 2 } else { 1 })
}

/// A clipped hedge box along `fs` (`len` steps) at cross position `ft`, height `h`.
#[allow(dead_code)]
pub fn hedge(
    q: (i32, i32),
    fs0: f32,
    ft: f32,
    len: i32,
    h: i32,
    snow: bool,
    sp: (i32, i32),
) -> i32 {
    let o = fpt_i(fs0, ft);
    let (f, _fc) = i_box(q.0 - o.0, q.1 - o.1, len, 1, h);
    if f == 0 {
        return TR;
    }
    if f == F_TOP {
        return if snow {
            p_col(R_SNOW, 4)
        } else {
            p_col(R_LEAF, if pr(sp.0, sp.1, 1301) < 0.3 { 3 } else { 2 })
        };
    }
    if pr(sp.0, sp.1, 1302) < 0.25 {
        return p_col(R_PINE, if f == F_LEFT { 2 } else { 1 });
    }
    p_col(R_LEAF, if f == F_LEFT { 1 } else { 0 })
}

// ---------------------------------------------------------------- street lamps

fn lamp_glow(ctx: &DrawCtx<'_>, r: (i32, i32), head: (i32, i32), ramp: usize) -> i32 {
    if ctx.night < 0.35 {
        return TR;
    }
    let dx = (r.0 - head.0) as f32 * 0.75;
    let dy = (r.1 - head.1) as f32;
    let l = dx.hypot(dy);
    // just a bright core; the soft halo round it is added in the composite pass
    if l < 1.3 {
        return p_col(ramp, 4);
    }
    TR
}

/// Street lamp; `base` = pole foot (pixels), `arm` = +1 reaches over the road
/// toward +ft (screen up-right), -1 the other way.
pub fn street_lamp(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    base: (i32, i32),
    style: u8,
    arm: i32,
    s: u32,
) -> i32 {
    let r = (q.0 - base.0, q.1 - base.1);
    if r.0 < -8 || r.0 > 8 || r.1 < -1 || r.1 > 20 {
        return TR;
    }
    let lit = ctx.night > 0.35;
    if style == ST_CHINA {
        // lacquered post with a hanging red paper lantern
        let h = (arm * 2, 9);
        if r.0 == 0 && r.1 < 11 {
            return p_col(R_LACQ, if r.1 < 1 { 1 } else { 2 });
        }
        if r.1 == 11 && (r.0 == 0 || r.0 == arm || r.0 == 2 * arm) {
            return p_col(R_LACQ, 3);
        }
        if r.1 == 10 && r.0 == 2 * arm {
            return p_col(R_GOLD, 2);
        }
        if (r.0 - h.0).abs() <= 1 && r.1 >= 7 && r.1 <= 9 {
            return if r.1 == 8 || r.0 == h.0 {
                if lit {
                    p_col(R_SIGR, 3)
                } else {
                    p_col(R_LACQ, 3)
                }
            } else if lit {
                p_col(R_SIGR, 2)
            } else {
                p_col(R_LACQ, 2)
            };
        }
        if r.1 == 6 && r.0 == h.0 {
            return p_col(R_GOLD, 3);
        }
        return lamp_glow(ctx, r, h, R_SIGR);
    }
    if style == ST_EURO || style == ST_XMAS || style == ST_PERSIA {
        // cast-iron (or candy-cane / brass) post with a lantern head
        let h_pole = 10;
        if r.0 == 0 && r.1 < h_pole {
            if style == ST_XMAS {
                return if ((r.1 >> 1) & 1) == 0 {
                    p_col(R_FRED, 3)
                } else {
                    p_col(R_WHITE, 3)
                };
            }
            if style == ST_PERSIA {
                return p_col(R_GOLD, if r.1 < 2 { 1 } else { 2 });
            }
            return p_col(R_OUT, if r.1 < 2 { 2 } else { 1 });
        }
        if r.1 == 0 && r.0.abs() == 1 {
            return p_col(R_OUT, 1);
        }
        let h = (0, h_pole + 1);
        if r.0.abs() <= 1 && r.1 >= h_pole && r.1 <= h_pole + 2 {
            if r.1 == h_pole + 2 && r.0 != 0 {
                return TR;
            }
            if r.0 == 0 && r.1 == h_pole + 1 {
                return if lit {
                    p_col(R_LIGHT, 4)
                } else {
                    p_col(R_GLASS, 3)
                };
            }
            return if style == ST_PERSIA {
                p_col(R_GOLD, 3)
            } else {
                p_col(R_OUT, 2)
            };
        }
        if r.1 == h_pole + 3 && r.0 == 0 {
            return if style == ST_PERSIA {
                p_col(R_GOLD, 4)
            } else {
                p_col(R_OUT, 2)
            };
        }
        if style == ST_XMAS && r.1 == h_pole - 2 && r.0.abs() == 1 {
            return p_col(R_PINE, 2); // wreath
        }
        return lamp_glow(ctx, r, h, R_LIGHT);
    }
    if style == ST_TOKYO || style == ST_JPRURAL {
        // utility pole (concrete in town, timber in the country) with a small street light
        let h_pole = 17;
        let wood = style == ST_JPRURAL;
        if r.0 == 0 && r.1 < h_pole {
            return if wood {
                p_col(R_WOOD, if r.1 < 2 { 0 } else { 1 })
            } else {
                p_col(R_CONC, if r.1 < 2 { 1 } else { 2 })
            };
        }
        if r.1 == h_pole - 2 && r.0.abs() <= 2 {
            return p_col(if wood { R_WOOD } else { R_METAL }, 1);
        }
        if r.1 == h_pole - 1 && r.0.abs() == 2 {
            return p_col(R_WHITE, 3);
        }
        let h = (arm * 2, 10);
        if r.1 == 10 && (r.0 == arm || r.0 == 2 * arm) {
            return if lit {
                p_col(R_LED, 4)
            } else {
                p_col(R_METAL, 3)
            };
        }
        if r.1 == 9 && r.0 == 2 * arm {
            return if lit {
                p_col(R_LED, 3)
            } else {
                p_col(R_WHITE, 2)
            };
        }
        return lamp_glow(ctx, r, h, R_LED);
    }
    if style == ST_AFRICA {
        // a torch on a stick
        if r.0 == 0 && r.1 < 6 {
            return p_col(R_WOOD, 1);
        }
        if r.1 >= 6 && r.1 <= 8 && r.0.abs() <= if r.1 == 8 { 0 } else { 1 } {
            let fl = gl_fract(ctx.wall * 0.9 + (s & 15) as f32 * 0.37);
            if r.1 == 8 && fl < 0.3 {
                return TR;
            }
            return p_col(R_LIGHT, if r.1 == 6 { 2 } else { 4 });
        }
        if lit {
            return lamp_glow(ctx, r, (0, 7), R_LIGHT);
        }
        return TR;
    }
    if style == ST_CYBER {
        // dark pylon with a glowing strip
        let nr = if (s & 1) == 0 { R_NEONC } else { R_NEON };
        if r.0 == 0 && r.1 < 12 {
            return if r.1 > 2 && r.1 < 11 {
                p_col(
                    nr,
                    if ((r.1 + (ctx.wall * 1.5) as i32) & 3) == 0 {
                        4
                    } else {
                        3
                    },
                )
            } else {
                p_col(R_CYBER, 1)
            };
        }
        if r.0 == -1 && r.1 < 12 {
            return p_col(R_CYBER, 0);
        }
        if r.1 == 12 && r.0.abs() <= 1 {
            return p_col(nr, 4);
        }
        return lamp_glow(ctx, r, (0, 12), nr);
    }
    // modern: tapered pole with an arm over the road and an LED head
    let h_pole = 12;
    if r.0 == 0 && r.1 < h_pole {
        return p_col(R_METAL, if r.1 < 2 { 1 } else { 2 });
    }
    if r.1 == 0 && r.0 == -arm {
        return p_col(R_METAL, 1);
    }
    if r.1 == h_pole && (r.0 == 0 || r.0 == arm) {
        return p_col(R_METAL, 2);
    }
    if r.1 == h_pole + 1 && r.0 == 2 * arm {
        return p_col(R_METAL, 2);
    }
    if r.1 == h_pole && (r.0 == 2 * arm || r.0 == 3 * arm) {
        return if lit {
            p_col(R_LED, 4)
        } else {
            p_col(R_GLASSD, 3)
        };
    }
    lamp_glow(ctx, r, (arm * 2, h_pole), R_LED)
}

/// Overhead wires between utility poles along `fs` at cross position `ft` (Japanese streets).
fn wires(q: (i32, i32), ft: f32, h: i32) -> i32 {
    for w in 0..1 {
        let hh = (h - w * 2) as f32;
        let fs = ft - (q.0 as f32 + 0.5) * 0.5;
        if !(0.0..=8.0).contains(&fs) {
            continue;
        }
        let u = fs / 8.0;
        let y = fs + ft + hh - 2.0 * (1.0 - (2.0 * u - 1.0) * (2.0 * u - 1.0));
        if (q.1 as f32 + 0.5 - y).abs() < 0.5 {
            return p_col(R_OUT, 3);
        }
    }
    TR
}

// ---------------------------------------------------------------- street decor

fn decor_kind(style: u8, h: u32) -> i32 {
    let k = (h % 8) as usize;
    match style {
        ST_TOKYO => [7, 7, 1, 5, 14, 0, 15, 3][k],
        ST_JPRURAL => [9, 15, 15, 0, 9, 15, 5, 15][k],
        ST_CHINA => [11, 15, 16, 0, 11, 15, 5, 16][k],
        ST_EURO => [8, 0, 5, 13, 15, 8, 6, 1][k],
        ST_PERSIA => [11, 5, 15, 0, 11, 17, 15, 5][k],
        ST_XMAS => [10, 18, 0, 10, 18, 15, 5, 10][k],
        ST_AFRICA => [11, 15, 11, 0, 15, 11, 15, 15][k],
        ST_CYBER => [12, 7, 6, 12, 1, 7, 12, 6][k],
        _ => [0, 1, 2, 3, 4, 5, 14, 15][k],
    }
}

#[allow(clippy::too_many_arguments)]
fn street_decor(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    base: (i32, i32),
    kind: i32,
    style: u8,
    s: u32,
    snow: bool,
    mir: bool,
    _sp: (i32, i32),
) -> i32 {
    let r = (q.0 - base.0, q.1 - base.1);
    if r.0 < -9 || r.0 > 9 || r.1 < -2 || r.1 > 14 {
        return TR;
    }
    let p = (r.0 as f32 + 0.5, r.1 as f32 + 0.5);
    if kind == 0 {
        // bench
        let (f, _fc) = i_box(r.0, r.1 - 1, 2, 1, 1);
        if f != 0 {
            return if snow && f == F_TOP {
                p_col(R_SNOW, 4)
            } else {
                p_col(
                    if style == ST_CHINA || style == ST_PERSIA {
                        R_STONE
                    } else {
                        R_WOOD
                    },
                    if f == F_TOP { 3 } else { 1 },
                )
            };
        }
        if r.1 == 3 && r.0 >= -4 && r.0 <= -1 {
            return p_col(R_WOOD, 2);
        }
        if r.1 == 0 && (r.0 == -4 || r.0 == 1) {
            return p_col(R_OUT, 1);
        }
        return TR;
    }
    if kind == 1 {
        // litter bin
        if r.0.abs() <= 1 && r.1 >= 0 && r.1 < 4 {
            return if r.1 == 3 {
                p_col(R_OUT, 2)
            } else {
                p_col(
                    if style == ST_CYBER { R_CYBER } else { R_SLATE },
                    if r.0 < 0 { 3 } else { 2 },
                )
            };
        }
        return TR;
    }
    if kind == 2 {
        // fire hydrant
        if r.0 == 0 && r.1 >= 0 && r.1 < 4 {
            return p_col(R_FRED, if r.1 == 3 { 4 } else { 3 });
        }
        if r.1 == 2 && r.0.abs() == 1 {
            return p_col(R_FRED, 2);
        }
        return TR;
    }
    if kind == 3 {
        // post box: blue (modern) or red (Tokyo / Euro)
        let c = if style == ST_TOKYO || style == ST_EURO {
            R_FRED
        } else {
            R_FBLU
        };
        if r.0.abs() <= 1 && r.1 >= 2 && r.1 < 6 {
            return p_col(
                c,
                if r.1 == 5 {
                    4
                } else if r.0 < 0 {
                    3
                } else {
                    2
                },
            );
        }
        if r.0 == 0 && r.1 < 2 {
            return p_col(R_OUT, 2);
        }
        return TR;
    }
    if kind == 4 {
        // bus stop shelter with a bench and a sign
        let (f, _fc) = i_box(r.0, r.1 - 9, 6, 2, 1);
        if f != 0 {
            return if snow && f == F_TOP {
                p_col(R_SNOW, 4)
            } else {
                p_col(R_METAL, if f == F_TOP { 3 } else { 1 })
            };
        }
        if (r.0 == -11 || r.0 == 0) && r.1 >= 0 && r.1 < 10 {
            return p_col(R_METAL, 2);
        }
        if r.0 <= -2 && r.0 >= -10 && r.1 >= 3 && r.1 < 9 && ((r.0 + r.1) & 1) == 0 {
            return p_col(R_GLASS, 3);
        }
        if r.0 == 3 && r.1 < 12 {
            return p_col(R_METAL, 2);
        }
        if r.0 >= 2 && r.0 <= 4 && r.1 >= 10 && r.1 <= 12 {
            return p_col(R_FBLU, if r.1 == 12 { 4 } else { 3 });
        }
        return TR;
    }
    if kind == 5 {
        // planter box with a shrub
        let (f, fc) = i_box(r.0, r.1, 2, 2, 2);
        if f == F_LEFT || f == F_RIGHT {
            return shade_box(
                f,
                fc,
                2,
                2,
                if style == ST_CYBER { R_CYBER } else { R_CONC },
            );
        }
        return shrub(
            p,
            (0.0, 6.0),
            3.2,
            if (s & 2) != 0 { R_LEAF } else { R_PINE },
            snow,
        );
    }
    if kind == 6 {
        // bollards
        for k in 0..3 {
            let b = fpt_i(k as f32 * 2.5, 0.0);
            if r.0 == b.0 && r.1 >= b.1 && r.1 < b.1 + 3 {
                return if style == ST_CYBER {
                    p_col(R_NEONC, if r.1 == b.1 + 2 { 4 } else { 2 })
                } else {
                    p_col(R_OUT, if r.1 == b.1 + 2 { 3 } else { 2 })
                };
            }
        }
        return TR;
    }
    if kind == 7 {
        // vending machine, lit at night
        let (f, fc) = i_box(r.0, r.1, 2, 1, 7);
        if f == 0 {
            return TR;
        }
        if f == F_TOP {
            return p_col(R_WHITE, 2);
        }
        let front = (f == F_LEFT) != mir;
        let body = if (s & 4) != 0 {
            R_FRED
        } else if (s & 8) != 0 {
            R_FBLU
        } else {
            R_WHITE
        };
        if front && fc.1 >= 3 && fc.1 <= 5 && fc.0 >= 1 && fc.0 <= 2 {
            return if ctx.night > 0.3 {
                p_col(R_LED, 4)
            } else {
                p_col(R_GLASS, 3)
            };
        }
        if front && fc.1 == 1 && fc.0 == 1 {
            return p_col(R_OUT, 0);
        }
        return shade_box(f, fc, 2, 1, body);
    }
    if kind == 8 {
        // café table under an umbrella
        let d = (p.0 * 0.5).hypot((p.1 - 8.0) * 1.8);
        if d < 3.0 && p.1 >= 7.0 {
            return if ((p.0 * 0.6).floor() as i32 & 1) == 0 {
                p_col(R_WHITE, 3)
            } else {
                p_col(if (s & 1) != 0 { R_FRED } else { R_COPPER }, 3)
            };
        }
        if r.0 == 0 && r.1 < 8 {
            return p_col(R_WHITE, 2);
        }
        if r.1 == 2 && r.0.abs() <= 2 {
            return p_col(R_WHITE, 3);
        }
        if (r.0 == -3 || r.0 == 3) && r.1 < 3 {
            return p_col(R_WOOD, 1);
        }
        return TR;
    }
    if kind == 9 {
        // stone lantern (toro)
        if r.0.abs() <= 1 && r.1 < 2 {
            return p_col(R_STONE, if r.0 < 0 { 3 } else { 2 });
        }
        if r.0 == 0 && r.1 >= 2 && r.1 < 5 {
            return p_col(R_STONE, 2);
        }
        if r.0.abs() <= 1 && r.1 >= 5 && r.1 < 7 {
            return if r.1 == 5 && r.0 == 0 {
                if ctx.night > 0.3 {
                    p_col(R_LIGHT, 4)
                } else {
                    p_col(R_OUT, 1)
                }
            } else {
                p_col(R_STONE, 3)
            };
        }
        if r.0.abs() <= 2 && r.1 == 7 {
            return if snow {
                p_col(R_SNOW, 4)
            } else {
                p_col(R_STONE, 4)
            };
        }
        if r.0 == 0 && r.1 == 8 {
            return p_col(R_STONE, 3);
        }
        return TR;
    }
    if kind == 10 {
        // snowman
        if p.0.hypot(p.1 - 2.0) < 2.4 {
            return p_col(R_WHITE, if p.0 < 0.0 { 4 } else { 3 });
        }
        if p.0.hypot(p.1 - 5.5) < 1.6 {
            return if r.1 == 5 && r.0 == 1 {
                p_col(R_TERRA, 4)
            } else {
                p_col(R_WHITE, 4)
            };
        }
        if r.1 == 7 && r.0.abs() <= 1 {
            return p_col(R_OUT, 1);
        }
        if r.1 == 8 && r.0 == 0 {
            return p_col(R_OUT, 1);
        }
        return TR;
    }
    if kind == 11 {
        // clay pots / urns
        for k in 0..2 {
            let cx = k as f32 * 3.0 - 1.5;
            let cy = 1.6 + k as f32;
            let dx = p.0 - cx;
            let dy = (p.1 - cy) * 1.15;
            if dx.hypot(dy) < 1.7 {
                return p_col(
                    if style == ST_PERSIA { R_TURQ } else { R_TERRA },
                    if dx < 0.0 { 3 } else { 2 },
                );
            }
            if (p.0 - cx).abs() < 0.8 && p.1 > cy + 1.2 && p.1 < cy + 2.2 {
                return p_col(R_TERRA, 1);
            }
        }
        return TR;
    }
    if kind == 12 {
        // hologram kiosk
        if r.0.abs() <= 1 && r.1 < 3 {
            return p_col(R_CYBER, if r.0 < 0 { 2 } else { 1 });
        }
        if r.1 >= 4 && r.1 < 11 && r.0.abs() <= 2 {
            let ph_v = gl_fract(ctx.wall * 0.7 + (s & 31) as f32 * 0.1);
            let on = ((r.1 + (ctx.wall * 2.5) as i32) % 3) != 0
                && (r.0 as f32 + 0.5 - (ph_v * TAU).sin() * 1.5).abs() < 1.6;
            return if on {
                p_col(if (s & 1) != 0 { R_NEONC } else { R_NEON }, 3)
            } else {
                TR
            };
        }
        return TR;
    }
    if kind == 13 {
        // red phone box
        let (f, fc) = i_box(r.0, r.1, 1, 1, 8);
        if f == 0 {
            return TR;
        }
        if f == F_TOP {
            return p_col(R_FRED, 4);
        }
        if fc.1 >= 2 && fc.1 <= 6 && fc.0 == 0 {
            return p_col(R_GLASS, 3);
        }
        return shade_box(f, fc, 1, 1, R_FRED);
    }
    if kind == 14 {
        // bike rack with two bikes
        for k in 0..2 {
            let o = fpt(k as f32 * 1.6, 0.0);
            let cx = o.0;
            let cy = o.1 + 1.5;
            if ((p.0 - cx + 1.5).hypot(p.1 - cy) - 1.2).abs() < 0.45
                || ((p.0 - cx - 1.5).hypot(p.1 - cy) - 1.2).abs() < 0.45
            {
                return p_col(R_OUT, 1);
            }
            if (p.1 - cy - 1.3).abs() < 0.5 && (p.0 - cx).abs() < 1.5 {
                return p_col(
                    if (s & (1u32 << k)) != 0 {
                        R_FRED
                    } else {
                        R_FBLU
                    },
                    3,
                );
            }
        }
        return TR;
    }
    if kind == 16 {
        // stone lion on a plinth
        let (f, fc) = i_box(r.0, r.1, 1, 1, 2);
        if f != 0 {
            return shade_box(f, fc, 1, 1, R_STONE);
        }
        if p.0.hypot((p.1 - 4.5) * 0.8) < 1.8 {
            return p_col(R_STONE, if p.0 < 0.0 { 4 } else { 3 });
        }
        if (p.0 - 0.4).hypot(p.1 - 6.6) < 1.3 {
            return p_col(R_STONE, 4);
        }
        return TR;
    }
    if kind == 17 {
        // small fountain basin
        let e = (p.0 * 0.5).hypot(p.1 - 1.5);
        if e < 2.2 && p.1 < 2.5 {
            return if e < 1.4 {
                p_col(R_WATER, 3)
            } else {
                p_col(R_TURQ, 3)
            };
        }
        if r.0 == 0 && r.1 >= 2 && r.1 < 5 {
            return p_col(R_WATER, 4);
        }
        return TR;
    }
    if kind == 18 {
        // little decorated fir with a star
        let h = r.1 as f32;
        if (0.0..8.0).contains(&h) && p.0.abs() < (8.0 - h) * 0.45 + 0.5 {
            let b = ph(r.0 + base.0, r.1 + base.1, 1311);
            if (b & 7) == 0 {
                return p_col(if ((b >> 3) & 1) == 0 { R_FRED } else { R_LIGHT }, 4);
            }
            return p_col(R_PINE, if p.0 < 0.0 { 3 } else { 2 });
        }
        if r.1 == 8 && r.0 == 0 {
            return p_col(R_GOLD, 4);
        }
        return TR;
    }
    // 15: a shrub
    shrub(
        p,
        (0.0, 2.6),
        2.6 + (s & 1) as f32 * 0.6,
        if (s & 2) != 0 { R_LEAF } else { R_PINE },
        snow,
    )
}

// ---------------------------------------------------------------- traffic control

const TP: f32 = 8.0; // signal cycle (s): x green, amber, z green, amber
const TG: f32 = 2.6;
const TA: f32 = 1.4; // amber + all-red: the last car of a platoon clears before the cross street goes
const HS: f32 = 0.9; // stop-line headway of released cars (s)
const LC: f32 = 0.55; // queue spacing (cells)
const VJ: f32 = 1.5; // speed when released / through junctions (cells/s)
const VMAX: f32 = 1.7; // cruising cap (cells/s)

#[inline]
fn j_phase(seed: u32, jc: (i32, i32)) -> f32 {
    u01(hsh2(jc.0, jc.1, 6060, seed)) * TP
}

#[inline]
fn green_start(seed: u32, jc: (i32, i32), axis: i32) -> f32 {
    j_phase(seed, jc) + if axis == 1 { TP * 0.5 } else { 0.0 }
}

#[inline]
fn sig_state(seed: u32, jc: (i32, i32), axis: i32, t: f32) -> i32 {
    let ph_v = (t - green_start(seed, jc, axis)).rem_euclid(TP);
    if ph_v < TG {
        0
    } else if ph_v < TG + TA {
        1
    } else {
        2
    }
}

/// Canonical corner cell of the junction block containing cell `c`.
#[inline]
fn junction_canon(c: (i32, i32)) -> (i32, i32) {
    (
        if WorldConfig::raw_avenue(c.0) {
            fdiv(c.0, 16) * 16
        } else {
            c.0
        },
        if WorldConfig::raw_avenue(c.1) {
            fdiv(c.1, 16) * 16
        } else {
            c.1
        },
    )
}

/// Cars per platoon on a lane (constant along the whole line so platoons stay intact).
#[inline]
fn platoon_n(seed: u32, line_idx: i32, lane: i32) -> i32 {
    1 + (hsh(line_idx * 4 + lane, 6161, seed) % 3) as i32
}

/// Signal head on a pole: `state` 0 green, 1 amber, 2 red.
fn signal_pole(q: (i32, i32), base: (i32, i32), state: i32, ped: bool) -> i32 {
    let r = (q.0 - base.0, q.1 - base.1);
    if r.0 == 0 && r.1 >= 0 && r.1 < 10 {
        return p_col(R_OUT, if r.1 < 2 { 1 } else { 2 });
    }
    if r.0 >= -1 && r.0 <= 0 && r.1 >= 10 && r.1 < 14 {
        if r.1 == 13 || r.0 == -1 {
            return p_col(R_OUT, 1);
        }
        let lamp = r.1 - 10; // 0 green (bottom), 1 amber, 2 red (top)
        if lamp == 0 {
            return if state == 0 {
                p_col(R_NEONG, 4)
            } else {
                p_col(R_OUT, 0)
            };
        }
        if lamp == 1 {
            return if state == 1 {
                p_col(R_LIGHT, 4)
            } else {
                p_col(R_OUT, 0)
            };
        }
        return if state == 2 {
            p_col(R_SIGR, 4)
        } else {
            p_col(R_OUT, 0)
        };
    }
    if ped && r.0 == 1 && r.1 >= 6 && r.1 <= 7 {
        return if state == 0 {
            p_col(R_NEONG, 3)
        } else {
            p_col(R_SIGR, 3)
        };
    }
    TR
}

fn stop_sign(q: (i32, i32), base: (i32, i32)) -> i32 {
    let r = (q.0 - base.0, q.1 - base.1);
    if r.0 == 0 && r.1 >= 0 && r.1 < 6 {
        return p_col(R_METAL, 2);
    }
    if r.0.abs() <= 1 && r.1 >= 6 && r.1 <= 8 {
        if r.0.abs() == 1 && r.1 != 7 {
            return TR;
        }
        return if r.0 == 0 && r.1 == 7 {
            p_col(R_WHITE, 4)
        } else {
            p_col(R_FRED, 3)
        };
    }
    TR
}

// ============================================================================
//  Street furniture, traffic, pedestrians, bridges.
//  Written once in a canonical frame (road along x: along = fs, across = ft);
//  roads along z use the mirrored frame (screen x -> -x-1 swaps fs and ft).
// ============================================================================

pub const BR_STONE: i32 = 0;
pub const BR_WOOD: i32 = 1;
pub const BR_STEEL: i32 = 2;
pub const BR_CONC: i32 = 3;
pub const BR_COVERED: i32 = 4;
pub const BR_MOON: i32 = 5;

/// Bridge structural style for a road cell crossing water or railway.
pub fn bridge_type(seed: u32, cell: (i32, i32), dir: i32, biome: u8, u: f32) -> i32 {
    let mut line_idx = if dir == 1 { cell.1 } else { cell.0 };
    let ave = WorldConfig::raw_avenue(line_idx);
    if ave {
        line_idx = fdiv(line_idx, 16) * 16;
    }
    let along = if dir == 1 { cell.0 } else { cell.1 };
    let k = if dir == 1 {
        fdiv(along - 7, 26)
    } else {
        fdiv(along + 9, 26)
    };
    let r = u01(hsh2(line_idx, k, 4242, seed));
    if ave {
        return if u > 0.55 {
            if r < 0.45 {
                BR_STEEL
            } else if r < 0.8 {
                BR_CONC
            } else {
                BR_STONE
            }
        } else if r < 0.6 {
            BR_STONE
        } else {
            BR_CONC
        };
    }
    if biome == B_SNOW {
        return if r < 0.5 && u < 0.5 {
            BR_COVERED
        } else if r < 0.8 {
            BR_WOOD
        } else {
            BR_STONE
        };
    }
    if u > 0.62 {
        return if r < 0.4 {
            BR_STEEL
        } else if r < 0.75 {
            BR_CONC
        } else {
            BR_STONE
        };
    }
    if u < 0.42 {
        return if r < 0.6 { BR_WOOD } else { BR_STONE };
    }
    if r < 0.35 {
        BR_STONE
    } else if r < 0.55 {
        BR_MOON
    } else if r < 0.8 {
        BR_STEEL
    } else {
        BR_WOOD
    }
}

/// Deterministic per-bridge seed shared between bridge deck, railings, and piers.
pub fn bridge_seed(seed: u32, cell: (i32, i32), dir: i32) -> u32 {
    let mut line_idx = if dir == 1 { cell.1 } else { cell.0 };
    if WorldConfig::raw_avenue(line_idx) {
        line_idx = fdiv(line_idx, 16) * 16;
    }
    let along = if dir == 1 { cell.0 } else { cell.1 };
    let k = if dir == 1 {
        fdiv(along - 7, 26)
    } else {
        fdiv(along + 9, 26)
    };
    hsh2(line_idx, k, 4343, seed)
}

/// Box shading in a possibly mirrored frame (mirrored left face is the real right face).
#[inline]
fn shade_box_m(f: i32, fc: (i32, i32), l: i32, r: i32, ramp: usize, mir: bool) -> i32 {
    if !mir || f == F_TOP {
        return shade_box(f, fc, l, r, ramp);
    }
    if f == F_LEFT {
        if fc.0 == 2 * l - 1 {
            return p_col(ramp, 0);
        }
        return p_col(ramp, if fc.1 == 0 { 0 } else { 1 });
    }
    if fc.0 == 2 * r - 1 {
        return p_col(ramp, 0);
    }
    if fc.0 == 0 {
        return p_col(ramp, 3);
    }
    p_col(ramp, if fc.1 == 0 { 1 } else { 2 })
}

/// Anchor for something centred at `(fs_c, ft)` moving along `fs`: half-step stair quantisation.
#[inline]
fn along_anchor(fs_c: f32, ft: f32) -> (i32, i32) {
    let k = (fs_c * 2.0 + 0.5).floor() as i32; // half steps
    let base = fpt_i(0.0, ft);
    (base.0 - k, base.1 + (k >> 1))
}

/// Headlight beams at night: a car marks the ground ahead of it via `ctx.g_beam`.
#[allow(clippy::too_many_arguments)]
fn head_beam(
    ctx: &mut DrawCtx<'_>,
    q: (i32, i32),
    fs_c: f32,
    ft: f32,
    half_l: f32,
    fwd: bool,
    beam_on: bool,
    sp: (i32, i32),
) {
    if ctx.night < 0.3 || !beam_on || ctx.g_beam == 2 {
        return;
    }
    let px = q.0 as f32 + 0.5;
    let py = q.1 as f32 + 0.5;
    let fs = (py - px * 0.5) * 0.5;
    let ftp = (py + px * 0.5) * 0.5; // ground point in steps
    let dist = if fwd {
        (fs_c - half_l) - fs
    } else {
        fs - (fs_c + half_l)
    };
    if dist <= 0.2 || dist > 11.0 {
        return;
    }
    let hw = 0.7 + dist * 0.17;
    let off = (ftp - ft).abs();
    if off > hw {
        return;
    }
    let intensity = (1.0 - dist / 11.0) * (1.0 - 0.7 * off / hw);
    let lv = if intensity > 0.5 {
        2
    } else if intensity > 0.2 || bayer4(sp.0, sp.1) < intensity / 0.2 {
        1
    } else {
        0
    };
    ctx.g_beam = ctx.g_beam.max(lv);
}

/// A vehicle centred at `(fs_c, ft)`, facing `fs` decreasing when `fwd`.
#[allow(clippy::too_many_arguments)]
fn car_at(
    ctx: &mut DrawCtx<'_>,
    q: (i32, i32),
    fs_c: f32,
    ft: f32,
    cs: u32,
    fwd: bool,
    mir: bool,
    style: u8,
    beam_on: bool,
    sp: (i32, i32),
) -> i32 {
    if style != ST_CHINA && style != ST_AFRICA && style != ST_XMAS {
        head_beam(
            ctx,
            q,
            fs_c,
            ft,
            if cs.is_multiple_of(23) { 2.5 } else { 1.5 },
            fwd,
            beam_on,
            sp,
        );
    }
    car_body(ctx, q, fs_c, ft, cs, fwd, mir, style)
}

/// The body of a vehicle without its headlight beam (the beam is stamped
/// separately over its wider reach); identical pixels to [`car_at`]'s body.
#[allow(clippy::too_many_arguments)]
fn car_body(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    fs_c: f32,
    ft: f32,
    cs: u32,
    fwd: bool,
    mir: bool,
    style: u8,
) -> i32 {
    if style == ST_CHINA || style == ST_AFRICA || style == ST_XMAS {
        // small two-wheeled carts / bikes / sleighs: L 3, low box
        let a = along_anchor(fs_c - 1.5, ft - 0.5);
        let r = (q.0 - a.0, q.1 - a.1);
        if r.0 < -8 || r.0 > 4 || r.1 < -2 || r.1 > 10 {
            return TR;
        }
        let p = (r.0 as f32 + 0.5, r.1 as f32 + 0.5);
        if style == ST_XMAS {
            // red sleigh with a gift sack, gliding (no wheels)
            let (f, fc) = i_box(r.0, r.1 - 1, 3, 1, 2);
            if f != 0 {
                return if f == F_TOP {
                    p_col(R_FRED, 4)
                } else if fc.1 == 0 {
                    p_col(R_GOLD, 3)
                } else {
                    p_col(R_FRED, if f == F_LEFT { 3 } else { 2 })
                };
            }
            let _sk = fpt(if fwd { 0.0 } else { 3.0 }, 0.5);
            if (p.1 - 1.0).abs() < 0.5 && (p.0 + 3.0).abs() < 4.5 && r.1 == 0 {
                return p_col(R_GOLD, 2);
            }
            let gpos = fpt(1.5, 0.5);
            if (p.0 - gpos.0).hypot(p.1 - gpos.1 - 4.5) < 1.6 {
                return p_col(R_BRICK2, 3);
            }
            return TR;
        }
        let bike = style == ST_AFRICA && (cs & 1) == 0;
        if bike {
            // bicycle with a rider
            let f0 = fpt(0.4, 0.5);
            let f1 = fpt(2.6, 0.5);
            let w0 = (f0.0, f0.1 + 1.2);
            let w1 = (f1.0, f1.1 + 1.2);
            if ((p.0 - w0.0).hypot(p.1 - w0.1) - 1.1).abs() < 0.45
                || ((p.0 - w1.0).hypot(p.1 - w1.1) - 1.1).abs() < 0.45
            {
                return p_col(R_OUT, 1);
            }
            let m = ((w0.0 + w1.0) * 0.5, (w0.1 + w1.1) * 0.5);
            if (p.0 - m.0).abs() < 0.6 && p.1 > m.1 + 1.0 && p.1 < m.1 + 4.0 {
                return p_col(if (cs & 6) == 0 { R_FYEL } else { R_FRED }, 3);
            }
            if (p.0 - m.0).abs() < 0.6 && p.1 >= m.1 + 4.0 && p.1 < m.1 + 5.0 {
                return p_col(R_SKIN, 1);
            }
            return TR;
        }
        // cart / rickshaw: wooden box on a big wheel, a figure pulling or riding
        let (f, _fc) = i_box(r.0, r.1 - 2, 3, 1, 2);
        if f != 0 {
            return if f == F_TOP {
                p_col(if style == ST_CHINA { R_LACQ } else { R_WOOD }, 3)
            } else {
                p_col(R_WOOD, if f == F_LEFT { 2 } else { 1 })
            };
        }
        let wf = fpt(1.5, 0.0);
        let w = (wf.0, wf.1 + 1.5);
        if ((p.0 - w.0).hypot(p.1 - w.1) - 1.4).abs() < 0.5 {
            return p_col(R_OUT, 1);
        }
        let pu = fpt(if fwd { -0.8 } else { 3.8 }, 0.5);
        if (p.0 - pu.0).abs() < 0.6 && p.1 > pu.1 && p.1 < pu.1 + 3.5 {
            return p_col(if style == ST_CHINA { R_FBLU } else { R_OCHRE }, 2);
        }
        if (p.0 - pu.0).abs() < 0.6 && p.1 >= pu.1 + 3.5 && p.1 < pu.1 + 4.5 {
            return p_col(R_SKIN, 2);
        }
        if style == ST_CHINA && (p.0 - pu.0).abs() < 1.6 && (p.1 - pu.1 - 4.8).abs() < 0.5 {
            return p_col(R_THATCH, 3); // straw hat
        }
        return TR;
    }
    let bus = cs.is_multiple_of(23) && style != ST_CYBER;
    let l = if bus { 5 } else { 3 };
    let r_w = 2;
    let h = if bus { 4 } else { 2 };
    let lift = if style == ST_CYBER { 2 } else { 0 };
    let a0 = along_anchor(fs_c - l as f32 * 0.5, ft - 1.0);
    let a = (a0.0, a0.1 + lift);
    let r = (q.0 - a.0, q.1 - a.1);
    if r.0 < -2 * l - 1 || r.0 > 2 * r_w + 1 || r.1 < -1 - lift || r.1 > l + r_w + h + 4 {
        return TR;
    }
    const COLS: [usize; 7] = [R_FRED, R_FBLU, R_FYEL, R_WHITE, R_SLATE, R_MINT, R_ROOFR];
    let mut body = if bus { R_FYEL } else { COLS[(cs % 7) as usize] };
    if style == ST_TOKYO {
        const TK: [usize; 5] = [R_WHITE, R_WHITE, R_OUT, R_PINE, R_FYEL];
        body = if bus { R_PINE } else { TK[(cs % 5) as usize] };
    }
    if style == ST_CYBER {
        const CK: [usize; 4] = [R_CYBER, R_GLASSD, R_SLATE, R_CYBER];
        body = CK[(cs % 4) as usize];
    }
    if style == ST_EURO && bus {
        body = R_FRED;
    }
    // hovercar glow underneath
    if lift > 0 && r.1 < 0 && r.1 >= -lift {
        let (f0, fc) = i_box(r.0, r.1 + lift, l, r_w, 1);
        if f0 == F_TOP && ((fc.0 + fc.1 + (ctx.wall * 6.0) as i32) & 3) != 0 {
            return p_col(if (cs & 1) != 0 { R_NEONC } else { R_NEON }, 3);
        }
    }
    if !bus {
        // cabin: glass sides, roof in body colour
        let co = fpt_i(if fwd { 0.0 } else { 1.0 }, 0.0);
        let (f, fc) = i_box(r.0 - co.0, r.1 - h - co.1, 2, 2, 2);
        if f != 0 {
            if f == F_TOP {
                if style == ST_TOKYO
                    && (cs % 5) == 4
                    && fc.0 >= 3
                    && fc.0 <= 4
                    && fc.1 >= 3
                    && fc.1 <= 4
                {
                    return p_col(R_LIGHT, 4); // taxi sign
                }
                return p_col(body, 3);
            }
            let lit = (f == F_LEFT) != mir;
            if fc.1 == 1 {
                return p_col(R_GLASSD, if lit { 4 } else { 3 });
            }
            return p_col(R_GLASSD, if lit { 3 } else { 2 });
        }
    }
    let (f, fc) = i_box(r.0, r.1, l, r_w, h);
    if f == 0 {
        return TR;
    }
    if f == F_TOP {
        if bus && (fc.0 & 3) == 1 {
            return p_col(R_WHITE, 3);
        }
        return p_col(body, 3);
    }
    let real_right = (f == F_RIGHT) != mir;
    if real_right && fc.1 == h - 1 && (fc.0 == 0 || fc.0 == 2 * r_w - 2) {
        if fwd {
            return if ctx.night > 0.3 {
                p_col(if style == ST_CYBER { R_NEONC } else { R_LIGHT }, 4)
            } else {
                p_col(R_WHITE, 4)
            };
        }
        return p_col(R_SIGR, if ctx.night > 0.3 { 3 } else { 2 }); // tail lights read red, not white
    }
    if style == ST_CYBER && fc.1 == 0 {
        return p_col(if (cs & 1) != 0 { R_NEONC } else { R_NEON }, 3);
    }
    if bus && f == F_LEFT && fc.1 == 2 && (fc.0 & 1) == 1 && fc.0 > 0 && fc.0 < 2 * l - 2 {
        return if ctx.night > 0.4 {
            p_col(R_LIGHT, 3)
        } else {
            p_col(R_GLASSD, 2)
        };
    }
    if fc.1 == 0
        && ((f == F_LEFT && (fc.0 == 1 || fc.0 == 2 * l - 3)) || (f == F_RIGHT && fc.0 == 1))
    {
        return p_col(R_OUT, 0);
    }
    shade_box_m(f, fc, l, r_w, body, mir)
}

fn person(q: (i32, i32), a: (i32, i32), ps: u32, walk: f32) -> i32 {
    let r = (q.0 - a.0, q.1 - a.1);
    if r.0 != 0 && !(r.1 == 0 && r.0 == 1) {
        return TR;
    }
    const SHIRTS: [usize; 6] = [R_FRED, R_FBLU, R_FYEL, R_MINT, R_WHITE, R_FVIO];
    if r.0 == 0 {
        if r.1 == 3 {
            return p_col(R_SKIN, 3);
        }
        if r.1 == 2 || r.1 == 1 {
            return p_col(SHIRTS[(ps % 6) as usize], if r.1 == 2 { 3 } else { 2 });
        }
        if r.1 == 0 {
            return if gl_fract(walk) < 0.5 {
                p_col(R_OUT, 1)
            } else {
                TR
            };
        }
    }
    if r.1 == 0 && r.0 == 1 {
        return if gl_fract(walk) >= 0.5 {
            p_col(R_OUT, 1)
        } else {
            TR
        };
    }
    TR
}

/// Railings / superstructure along an edge at cross position `ft` (canonical), length 8 steps.
fn railing(q: (i32, i32), btype: i32, ft: f32, bs: u32, back: bool, _sp: (i32, i32)) -> i32 {
    let a = fpt_i(0.0, ft);
    let r = (q.0 - a.0, q.1 - a.1);
    if r.0 >= 0 || r.0 < -16 {
        return TR;
    }
    let b = 2 * r.1 + r.0 + 1; // left-face lattice along fs
    let row = b >> 1;
    if b < 0 {
        return TR;
    }
    let c = -r.0 - 1;
    if btype == BR_STONE || btype == BR_CONC {
        let ramp = if btype == BR_STONE { R_STONE } else { R_CONC };
        if row < 2 {
            return p_col(
                ramp,
                if back {
                    2
                } else if row == 1 {
                    4
                } else {
                    3
                },
            );
        }
        if row == 2 && btype == BR_CONC && (c % 8) == 3 {
            return p_col(R_METAL, 3);
        }
        return TR;
    }
    if btype == BR_WOOD || btype == BR_MOON {
        let ramp = if btype == BR_WOOD {
            R_WOOD
        } else if (bs & 1) == 0 {
            R_LACQ
        } else {
            R_MARBLE
        };
        if row == 3 {
            return p_col(ramp, if back { 2 } else { 3 });
        }
        if row < 3 && (c % 4) == 1 {
            return p_col(ramp, 1);
        }
        if btype == BR_MOON && row == 4 && (c % 4) == 1 {
            return p_col(R_GOLD, 3);
        }
        return TR;
    }
    if btype == BR_STEEL {
        let paint = if bs.is_multiple_of(3) {
            R_ROOFR
        } else if (bs % 3) == 1 {
            R_COPPER
        } else {
            R_METAL
        };
        if row > 8 {
            return TR;
        }
        let mem = row == 8
            || row == 0
            || (c % 8) == 0
            || ((c + row) % 8) == 0
            || ((c - row + 64) % 8) == 0;
        if mem {
            return p_col(
                paint,
                if back {
                    1
                } else if row == 8 {
                    3
                } else {
                    2
                },
            );
        }
        return TR;
    }
    TR
}

/// The second lane of a one-way carriageway runs a little behind the first,
/// so cars on the two lanes are staggered instead of driving glued side by side.
#[inline]
fn lane_lag(lane_id: i32) -> f32 {
    if (lane_id & 1) == 1 { 0.35 } else { 0.0 }
}

#[inline]
fn arms_of(ctx: &DrawCtx<'_>, c: (i32, i32)) -> u8 {
    ctx.cell_info(c.0, c.1).arms
}

/// Can a car go straight through the junction block holding cell `c` along `axis`?
fn j_through(ctx: &DrawCtx<'_>, c: (i32, i32), axis: i32) -> bool {
    let j = junction_canon(c);
    if axis == 0 {
        let b0 = j.0;
        let b1 = j.0 + i32::from(WorldConfig::raw_avenue(j.0));
        let a0 = arms_of(ctx, (b0, c.1));
        let a1 = arms_of(ctx, (b1, c.1));
        return (a0 & 2) != 0 && (a1 & 1) != 0 && (b1 == b0 || (a0 & 1) != 0);
    }
    let b0 = j.1;
    let b1 = j.1 + i32::from(WorldConfig::raw_avenue(j.1));
    let a0 = arms_of(ctx, (c.0, b0));
    let a1 = arms_of(ctx, (c.0, b1));
    (a0 & 8) != 0 && (a1 & 4) != 0 && (b1 == b0 || (a0 & 4) != 0)
}

// ---------------------------------------------------------------- traffic on one lane

#[allow(clippy::too_many_arguments)]
fn lane_cars(
    ctx: &mut DrawCtx<'_>,
    q: (i32, i32),
    ci: &CellData,
    cell: (i32, i32),
    mir: bool,
    lane_id: i32,
    ft: f32,
    s: i32,
    sp: (i32, i32),
) -> i32 {
    let seed = ctx.cfg.seed;
    let axis = i32::from(mir);
    let along = if mir { cell.1 } else { cell.0 };
    let line_idx = if mir { cell.0 } else { cell.1 };
    let m_info = (ci.seg & 255) as i32;
    let p_info = ((ci.seg >> 8) & 255) as i32;
    let (u_info, d_info) = if s > 0 {
        (m_info, p_info)
    } else {
        (p_info, m_info)
    };
    let k_u = u_info & 31;
    let w_u = (u_info >> 5) & 1;
    let t_u = (u_info >> 6) & 3;
    let k_d = d_info & 31;
    let w_d = (d_info >> 5) & 1;
    let t_d = (d_info >> 6) & 3;
    let fa = along as f32;
    // a street whose junction at either end lets nobody straight through (a T) carries no
    // through traffic either: it gets parked cars, like a dead end
    let t_m = (m_info >> 6) & 3;
    let t_p = (p_info >> 6) & 3;
    let jm = along - (m_info & 31);
    let jp = along + (p_info & 31);
    let blocked = ((t_m == 1 || t_m == 2)
        && !j_through(
            ctx,
            if axis == 0 {
                (jm, line_idx)
            } else {
                (line_idx, jm)
            },
            axis,
        ))
        || ((t_p == 1 || t_p == 2)
            && !j_through(
                ctx,
                if axis == 0 {
                    (jp, line_idx)
                } else {
                    (line_idx, jp)
                },
                axis,
            ));
    if t_u == 3 || t_d == 3 || blocked {
        // dead-end street: a parked car or two at the kerb, no through traffic
        let pc = hsh2(cell.0, cell.1, 812 + lane_id as u32, seed);
        if (pc & 3) == 0 {
            return car_at(
                ctx,
                q,
                4.0 + ((pc >> 8) & 3) as f32 - 1.5,
                ft,
                pc >> 4,
                s > 0,
                mir,
                ci.style,
                false,
                sp,
            );
        }
        return TR;
    }
    let n_plat = platoon_n(seed, line_idx, lane_id);
    if k_u > 0 && k_d > 0 && t_u != 0 && t_d != 0 {
        // local coordinate x = s * world along, motion toward +x
        let (e_u, s_u, s_d, j_ua, j_da) = if s > 0 {
            (
                fa - k_u as f32 + 1.0,
                fa - (k_u + w_u) as f32 - 0.05,
                fa + k_d as f32 - 0.05,
                along - k_u - w_u,
                along + k_d,
            )
        } else {
            (
                -(fa + k_u as f32),
                -(fa + (k_u + w_u) as f32 + 1.0) - 0.05,
                -(fa - k_d as f32 + 1.0) - 0.05,
                along + k_u,
                along - k_d - w_d,
            )
        };
        let ju = junction_canon(if axis == 0 {
            (j_ua, line_idx)
        } else {
            (line_idx, j_ua)
        });
        let jd = junction_canon(if axis == 0 {
            (j_da, line_idx)
        } else {
            (line_idx, j_da)
        });
        let g_u = green_start(seed, ju, axis);
        let g_d = green_start(seed, jd, axis);
        let dist = (s_d - e_u).max(0.3);
        let r_red = TP - TG - TA;
        let wc = -(r_red + (n_plat - 1) as f32 * HS) * 0.5;
        let t_j = (e_u - s_u) / VJ;
        let tau = dist / VMAX + (g_d + wc - (g_u + t_j) - dist / VMAX).rem_euclid(TP);
        let vs = dist / tau;
        let x0 = if s > 0 { fa } else { -(fa + 1.0) }; // our cell spans [x0, x0 + 1)
        let t = ctx.wall;
        let cmax = ((t - g_u) / TP).floor();
        let ncyc = 1 + ((tau + r_red + 6.0) / TP) as i32;
        for ci2 in 0..6 {
            if ci2 > ncyc {
                break;
            }
            let c = cmax - ci2 as f32;
            let t_e0 = g_u + c * TP + t_j;
            let arr0 = t_e0 + tau;
            let g_dp = arr0 + (g_d - arr0).rem_euclid(TP);
            let mut prev = 1e9f32;
            for m in 0..3 {
                if m >= n_plat {
                    break;
                }
                let t_e = t_e0 + m as f32 * HS + lane_lag(lane_id);
                let qm = s_d - m as f32 * LC;
                let t_r = g_dp + m as f32 * (HS - LC / VJ) + lane_lag(lane_id);
                let mut x = if t < t_e {
                    e_u - VJ * (t_e - t)
                } else if t < t_r {
                    (e_u + vs * (t - t_e)).min(qm)
                } else {
                    qm + VJ * (t - t_r)
                };
                x = x.min(prev - LC);
                prev = x;
                if x < x0 - if ctx.night > 0.3 { 1.8 } else { 0.6 } || x > x0 + 1.6 {
                    continue;
                }
                let aw = s as f32 * x;
                let fs_c = (fa + 1.0 - aw) * 8.0;
                let cs = hsh2(m, line_idx * 4 + lane_id, 813, seed); // same car in lane and junction models
                let col = car_at(ctx, q, fs_c, ft, cs, s > 0, mir, ci.style, true, sp);
                if col >= 0 {
                    return col;
                }
            }
        }
        return TR;
    }
    // free flow (country roads without controlled junctions in reach)
    let spd = 0.42 + 0.18 * u01(hsh(line_idx * 2 + lane_id, 77, seed));
    let spacing = 1.7;
    let off = ctx.wall * spd * s as f32;
    let base = fa - off;
    let slot = (base / spacing).floor();
    for n in -1..=1 {
        let sl = slot + n as f32;
        let cs = hsh2(sl as i32, line_idx * 4 + lane_id, 812, seed);
        if u01(cs) > 0.5 {
            continue;
        }
        let xw = sl * spacing + u01(pcg(cs)) * 0.6 + off;
        let fs_c = (fa + 1.0 - xw) * 8.0;
        let bx = if ctx.night > 0.3 { 11.0 } else { 0.0 };
        if fs_c < -4.0 - bx || fs_c > 12.0 + bx {
            continue;
        }
        let col = car_at(ctx, q, fs_c, ft, cs, s > 0, mir, ci.style, true, sp);
        if col >= 0 {
            return col;
        }
    }
    TR
}

/// Cars crossing a junction block along one axis (only while their direction has green).
fn junction_cars(
    ctx: &mut DrawCtx<'_>,
    q: (i32, i32),
    cell: (i32, i32),
    mir: bool,
    style: u8,
    sp: (i32, i32),
) -> (i32, f32) {
    let mut dep = -1e9f32;
    let axis = i32::from(mir);
    if !j_through(ctx, cell, axis) {
        return (TR, dep);
    }
    let seed = ctx.cfg.seed;
    let along = if mir { cell.1 } else { cell.0 };
    let line_idx = if mir { cell.0 } else { cell.1 };
    let ave = WorldConfig::raw_avenue(line_idx);
    let jc = junction_canon(cell);
    let b_a0 = if axis == 0 { jc.0 } else { jc.1 };
    let b_a1 = b_a0 + i32::from(WorldConfig::raw_avenue(along));
    let g = green_start(seed, jc, axis);
    let t = ctx.wall;
    let fa = along as f32;
    for lane in 0..2 {
        let ft = if lane == 0 { 3.0 } else { 5.0 };
        let mut s = (if lane == 0 { 1 } else { -1 }) * if mir { -1 } else { 1 };
        if ave {
            s = (if (line_idx - fdiv(line_idx, 16) * 16) == 1 {
                1
            } else {
                -1
            }) * if mir { -1 } else { 1 };
        }
        let lane_id = lane + if s > 0 { 0 } else { 2 };
        let n_plat = platoon_n(seed, line_idx, lane_id);
        let xin = if s > 0 {
            b_a0 as f32 - 0.05
        } else {
            -(b_a1 + 1) as f32 - 0.05
        };
        let x0 = if s > 0 { fa } else { -(fa + 1.0) };
        let cmax = ((t - g) / TP).floor();
        for ci2 in 0..2 {
            let c = cmax - ci2 as f32;
            for m in 0..3 {
                if m >= n_plat {
                    break;
                }
                let tc = g + c * TP + m as f32 * HS + lane_lag(lane_id);
                let x = xin + VJ * (t - tc);
                if t < tc || x > xin + (b_a1 - b_a0 + 1) as f32 + 0.7 {
                    continue;
                }
                if x < x0 - if ctx.night > 0.3 { 1.8 } else { 0.6 } || x > x0 + 1.6 {
                    continue;
                }
                let fs_c = (fa + 1.0 - s as f32 * x) * 8.0;
                let cs = hsh2(m, line_idx * 4 + lane_id, 813, seed); // same car in lane and junction models
                let col = car_at(ctx, q, fs_c, ft, cs, s > 0, mir, style, true, sp);
                // depth (world x + z of the car) so the crossing streams occlude each other correctly
                if col >= 0 {
                    dep = s as f32 * x + line_idx as f32 + 1.0 - ft / 8.0;
                    return (col, dep);
                }
            }
        }
    }
    (TR, dep)
}

/// Boulevard tree / shrub species by district style.
#[inline]
fn median_tree_kind(style: u8, biome: u8) -> u8 {
    if biome == B_SNOW || style == ST_XMAS {
        return T_CONE;
    }
    if style == ST_PERSIA || biome == B_SAND {
        return T_PALM;
    }
    if style == ST_CHINA {
        return T_WILLOW;
    }
    T_ROUND
}

fn road_layer(
    ctx: &mut DrawCtx<'_>,
    q: (i32, i32),
    ci: &CellData,
    cell: (i32, i32),
    mir: bool,
    inter: bool,
    sp: (i32, i32),
) -> i32 {
    let seed = ctx.cfg.seed;
    let along_cell = if mir { cell.1 } else { cell.0 };
    let line_idx = if mir { cell.0 } else { cell.1 };
    let built = ctx.cell_impact_t(ci) < ctx.time;
    let snow = ci.biome == B_SNOW;
    let st = ci.style;
    let ave = ci.avenue && !inter;
    let mut side0 = 0.9f32;
    let mut side1 = 7.1f32;
    let has_walk = ci.sidewalk;
    if ave {
        side0 = if ci.variant == 1 { 0.9 } else { -9.0 };
        side1 = if ci.variant == 0 { 7.1 } else { -9.0 };
    }
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let hs = hsh2(cell.0, cell.1, 1401, seed);
    // ---- boulevard median (drawn by the back carriageway, whose front edge it is):
    // one row of trees on the centre line every other cell, clipped shrubs between them
    if ave && ci.variant == 0 && built && ci.sidewalk && !ci.bridge {
        if (along_cell & 1) == 0 {
            let fp0 = fpt(4.0, 0.0);
            let bp = (fp0.0.floor(), fp0.1.floor() + 1.0);
            let col = draw_tree(
                ctx,
                p,
                bp,
                median_tree_kind(st, ci.biome),
                12,
                1.0,
                ci.biome,
                hsh2(cell.0, cell.1, 3, seed),
                0,
                if st == ST_TOKYO { 0.85 } else { 0.5 },
                sp,
            );
            if col >= 0 {
                return col;
            }
        }
        for k in 0..2 {
            let fs = if (along_cell & 1) == 0 {
                if k == 0 { 1.2 } else { 6.8 }
            } else if k == 0 {
                2.2
            } else {
                5.8
            };
            let f0 = fpt(fs, 0.0);
            let col = shrub(
                p,
                (f0.0, f0.1 + 2.0),
                2.1,
                if st == ST_PERSIA { R_GRASSDRY } else { R_PINE },
                snow,
            );
            if col >= 0 {
                return col;
            }
        }
    }
    // ---- front sidewalk: decor, lamp, pedestrians (and Japanese overhead wires)
    if has_walk && built && !inter && side0 > 0.0 {
        if (along_cell & 1) == 0 {
            let col = street_lamp(ctx, q, fpt_i(4.0, side0 - 0.2), st, 1, hs);
            if col >= 0 {
                return col;
            }
        }
        if (hs & 3) != 0 {
            let kind = decor_kind(st, hs >> 2);
            if !(kind == 4 && (ci.seg & 31) < 2) {
                let col = street_decor(
                    ctx,
                    q,
                    fpt_i(if (hs & 4) != 0 { 1.6 } else { 6.4 }, side0 - 0.3),
                    kind,
                    st,
                    hs >> 8,
                    snow,
                    mir,
                    sp,
                );
                if col >= 0 {
                    return col;
                }
            }
        }
        if st == ST_TOKYO || st == ST_JPRURAL {
            let col = wires(q, side0 - 0.2, 15);
            if col >= 0 {
                return col;
            }
        }
        if q.1 <= 24 {
            for k in 0..2 {
                let spd = 0.13 + 0.05 * k as f32;
                let dirn = if k == 0 { 1.0 } else { -1.0 };
                let pos = along_cell as f32 + ctx.wall * spd * dirn;
                let slot = (pos / 0.9).floor();
                for n in -1..=1 {
                    let sl = slot + n as f32;
                    let ps = hsh2(sl as i32, line_idx * 4 + k, 811, seed);
                    if u01(ps) > 0.55 {
                        continue;
                    }
                    let xw = sl * 0.9 + u01(pcg(ps)) * 0.4 - ctx.wall * spd * dirn;
                    let fs_c = (along_cell as f32 + 1.0 - xw) * 8.0;
                    if !(-1.0..=9.0).contains(&fs_c) {
                        continue;
                    }
                    let ft = if k == 0 { side0 - 0.3 } else { side1 + 0.2 };
                    if ft < 0.0 {
                        continue;
                    }
                    let col = person(q, along_anchor(fs_c, ft), ps, ctx.wall * 3.0 + u01(ps));
                    if col >= 0 {
                        return col;
                    }
                }
            }
        }
    }
    // ---- traffic (runs on every road, built or not, so cars never vanish at a cell edge;
    // vehicles & beams never extend above q.1 == 26)
    if q.1 <= 26 {
        if inter {
            let (c0, d0) = junction_cars(ctx, q, cell, false, st, sp);
            let qm = (-q.0 - 1, q.1);
            let (c1, d1) = junction_cars(ctx, qm, cell, true, st, sp);
            if c0 >= 0 && (c1 < 0 || d0 >= d1) {
                return c0;
            }
            if c1 >= 0 {
                return c1;
            }
        } else {
            for lane in 0..2 {
                let ft = if lane == 0 { 3.0 } else { 5.0 };
                let mut s = (if lane == 0 { 1 } else { -1 }) * if mir { -1 } else { 1 };
                if ave {
                    s = (if ci.variant == 1 { 1 } else { -1 }) * if mir { -1 } else { 1 };
                }
                let col = lane_cars(
                    ctx,
                    q,
                    ci,
                    cell,
                    mir,
                    lane + if s > 0 { 0 } else { 2 },
                    ft,
                    s,
                    sp,
                );
                if col >= 0 {
                    return col;
                }
            }
        }
    }
    // ---- back sidewalk
    if has_walk && built && !inter && side1 > 0.0 {
        if (along_cell & 1) == 1 {
            let col = street_lamp(ctx, q, fpt_i(4.0, side1 + 0.2), st, -1, hs);
            if col >= 0 {
                return col;
            }
        }
        if (hs & 0x300) != 0 {
            let kind = decor_kind(st, hs >> 10);
            if kind != 4 {
                let col = street_decor(
                    ctx,
                    q,
                    fpt_i(if (hs & 0x400) != 0 { 1.6 } else { 6.4 }, side1 + 0.3),
                    kind,
                    st,
                    hs >> 12,
                    snow,
                    mir,
                    sp,
                );
                if col >= 0 {
                    return col;
                }
            }
        }
        if (st == ST_TOKYO || st == ST_JPRURAL) && ave {
            let col = wires(q, side1 + 0.2, 15);
            if col >= 0 {
                return col;
            }
        }
    }
    TR
}

fn bridge_layer(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    ci: &CellData,
    cell: (i32, i32),
    mir: bool,
    front: bool,
    sp: (i32, i32),
) -> i32 {
    let seed = ctx.cfg.seed;
    let dir = if mir { 2 } else { 1 };
    let btype = bridge_type(seed, cell, dir, ci.biome, ci.urbanity);
    let bs = bridge_seed(seed, cell, dir);
    if btype == BR_COVERED {
        if !front {
            return TR;
        }
        let rc = shade_roof(
            q,
            8,
            8,
            8,
            4,
            RF_GABLE_S as i32,
            R_SLATE,
            R_ROOFR,
            ci.biome == B_SNOW,
        );
        if rc >= 0 {
            return rc;
        }
        let (f, fc) = i_box(q.0, q.1, 8, 8, 8);
        if f == 0 {
            return TR;
        }
        let real_right = (f == F_RIGHT) != mir;
        if f != F_TOP && real_right && fc.0 >= 3 && fc.0 <= 12 && fc.1 < 6 {
            return p_col(R_OUT, if fc.1 == 5 { 1 } else { 0 });
        }
        if f != F_TOP && !real_right && fc.1 >= 4 && fc.1 <= 5 && (fc.0 % 5) == 2 {
            return if ctx.night > 0.4 {
                p_col(R_LIGHT, 3)
            } else {
                p_col(R_OUT, 1)
            };
        }
        if f != F_TOP && (fc.0 & 1) == 0 {
            return darker(shade_box_m(f, fc, 8, 8, R_ROOFR, mir));
        }
        return shade_box_m(f, fc, 8, 8, R_ROOFR, mir);
    }
    railing(q, btype, if front { 0.4 } else { 7.6 }, bs, !front, sp)
}

// ---------------------------------------------------------------- railway: trains in the cutting

const TRM: f32 = 7.0;
const TRD: f32 = 3.5;
const TRSP: f32 = 48.0;
const TCAR: f32 = 1.3; // car length (cells)

#[inline]
fn in_cutting(ctx: &DrawCtx<'_>, sp: (i32, i32)) -> bool {
    let g = gsample(ctx, sp.0, sp.1);
    g.level == -1 && g.ci.kind == K_RAIL
}

#[inline]
fn train_ease(x: f32) -> f32 {
    x * x * (3.0 - 2.0 * x)
}

/// Head position (world along) of the train whose body may cover along coordinate `ap`;
/// also returns its `id`.
fn train_head(ctx: &DrawCtx<'_>, line_idx: i32, s: i32, ap: f32) -> (f32, i32) {
    let seed = ctx.cfg.seed;
    let c0 = station_offset(seed, line_idx) as f32 + 0.5;
    let ph_v = u01(hsh(line_idx * 2 + if s > 0 { 0 } else { 1 }, 2712, seed)) * (TRM + TRD) * 3.0;
    let u = (ctx.wall + ph_v) / (TRM + TRD);
    let n = u.floor();
    let tau = gl_fract(u) * (TRM + TRD);
    let e = if tau < TRM {
        train_ease(tau / TRM)
    } else {
        1.0
    };
    let len = 4.0 * TCAR;
    if s > 0 {
        let base = c0 + RS as f32 * (n + e) + len * 0.5;
        let m = ((base - ap) / TRSP).floor();
        return (base - TRSP * m, m as i32);
    }
    let base = c0 - RS as f32 * (n + e) - len * 0.5;
    let m = ((ap - base) / TRSP).floor();
    (base + TRSP * m, m as i32)
}

#[allow(clippy::too_many_arguments)]
fn train_car(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    fs_c: f32,
    ft: f32,
    k: i32,
    kind: i32,
    fwd: bool,
    mir: bool,
    ts: u32,
    _sp: (i32, i32),
) -> i32 {
    // car body: TCAR cells long (fs), 2 steps wide, 4 px tall on 1 px of bogies, WD px down in the cutting
    let ls = (TCAR * 8.0) as i32 - 1;
    let a0 = along_anchor(fs_c - ls as f32 * 0.5, ft - 1.0);
    let a = (a0.0, a0.1 - (WD - 1));
    let r = (q.0 - a.0, q.1 - a.1);
    if r.0 < -2 * ls - 1 || r.0 > 5 || r.1 < -2 || r.1 > ls + 8 {
        return TR;
    }
    let (body, band) = if kind == 0 {
        (if k == 0 { R_OUT } else { R_BRICK2 }, R_CREAM)
    } else if kind == 1 {
        (R_METAL, if (ts & 1) != 0 { R_PINE } else { R_AUTUMN })
    } else if kind == 2 {
        (R_WHITE, R_FBLU)
    } else {
        const CC: [usize; 4] = [R_FRED, R_FBLU, R_MINT, R_AUTUMN];
        let b = if k == 0 {
            R_FYEL
        } else {
            CC[((ts.wrapping_add(k as u32)) % 4) as usize]
        };
        (b, b)
    };
    let h = 4;
    // bullet nose: the front car's roof tapers
    let (f, fc) = i_box(r.0, r.1 - 1, ls, 2, h);
    if f == 0 {
        if r.1 >= 0 && r.1 < 1 {
            let (g2, _) = i_box(r.0, r.1, ls, 2, 1);
            if g2 == F_LEFT || g2 == F_RIGHT {
                return p_col(R_OUT, 0); // bogies
            }
        }
        if kind == 0 && k == 0 {
            // steam loco chimney and its smoke
            let ch0 = fpt(if fwd { 2.0 } else { ls as f32 - 2.0 }, 1.0);
            let ch = (ch0.0, ch0.1 + (h + 1) as f32);
            let pr2 = (r.0 as f32 + 0.5, r.1 as f32 + 0.5);
            if (pr2.0 - ch.0).abs() < 1.0 && pr2.1 > ch.1 && pr2.1 < ch.1 + 2.0 {
                return p_col(R_OUT, 1);
            }
            let sm = smoke(pr2, (ch.0, ch.1 + 2.5), ctx.wall * 1.6, ts);
            if sm >= 0 {
                return sm;
            }
        }
        return TR;
    }
    if f == F_TOP {
        if kind == 2 && k == 0 && if fwd { fc.0 < 8 } else { fc.0 > 4 * ls - 9 } {
            return p_col(band, 3);
        }
        if kind == 3 && k > 0 && (fc.0 & 7) == 0 {
            return p_col(body, 1); // container seams
        }
        return p_col(body, 4);
    }
    let real_right = (f == F_RIGHT) != mir;
    let c = fc.0;
    let row = fc.1;
    let len = if f == F_LEFT { 2 * ls } else { 4 };
    if c == len - 1 {
        return p_col(body, 0);
    }
    if real_right {
        // end faces: lamps at the front, tail lamps at the back of the last car
        if row == 1 && (c == 0 || c == 2) {
            return if fwd == (k == 0) {
                if ctx.night > 0.3 {
                    p_col(R_LIGHT, 4)
                } else {
                    p_col(R_WHITE, 4)
                }
            } else {
                p_col(R_SIGR, 3)
            };
        }
        return shade_box_m(f, fc, ls, 2, body, mir);
    }
    if kind != 3 || k == 0 {
        if row == 2 && c > 0 && c < len - 2 && (c % 3) != 0 {
            return if ctx.night > 0.3 {
                p_col(R_LIGHT, 3)
            } else {
                p_col(R_GLASSD, 3)
            }; // windows
        }
        if row == 1 {
            return p_col(band, 3);
        }
    } else if (c % 6) == 0 {
        return p_col(body, 1);
    }
    shade_box_m(f, fc, ls, 2, body, mir)
}

fn draw_rail(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    ci: &CellData,
    cell: (i32, i32),
    sp: (i32, i32),
) -> i32 {
    let dir = ci.road_dir;
    if dir == 3 {
        return TR;
    }
    let seed = ctx.cfg.seed;
    let mir = dir == 2;
    let qq = if mir { (-q.0 - 1, q.1) } else { q };
    let line_idx = if mir { cell.0 } else { cell.1 };
    let along = if mir { cell.1 } else { cell.0 };
    // station: canopies over both platforms and a footbridge at the platform centre
    if ci.variant > 0 {
        for side in 0..2 {
            let o = fpt_i(0.0, if side == 0 { 0.0 } else { 6.9 });
            let (f, fc) = i_box(qq.0 - o.0, qq.1 - o.1 - 3, 8, 1, 1);
            if f != 0 {
                return if f == F_TOP {
                    p_col(
                        if ci.style == ST_CYBER {
                            R_NEONC
                        } else {
                            R_ROOFB
                        },
                        if (fc.0 & 7) == 0 { 2 } else { 3 },
                    )
                } else {
                    p_col(R_METAL, 1)
                };
            }
        }
        if ci.variant == 2 {
            let o = fpt_i(3.0, 0.0);
            let (f, fc) = i_box(qq.0 - o.0, qq.1 - o.1 - 1, 2, 8, 3);
            if f != 0 {
                if f == F_TOP {
                    return p_col(R_CONC, 3);
                }
                let real_right = (f == F_RIGHT) != mir;
                if !real_right && fc.1 == 1 {
                    return if ctx.night > 0.3 {
                        p_col(R_LIGHT, 3)
                    } else {
                        p_col(R_GLASS, 3)
                    };
                }
                return shade_box_m(f, fc, 2, 8, R_CONC, mir);
            }
        }
        // waiting passengers on the platforms (down in the cutting)
        if in_cutting(ctx, sp) {
            for k in 0..3 {
                let ps = hsh2(cell.0, cell.1, 1900 + k as u32, seed);
                if (ps & 3) == 0 {
                    continue;
                }
                let fs_c = 1.0 + ((ps >> 8) & 7) as f32 * 0.9;
                let ft = if (ps & 4) != 0 { 0.6 } else { 7.4 };
                let a = along_anchor(fs_c, ft);
                let col = person(qq, (a.0, a.1 - (WD - 2)), ps, 0.0);
                if col >= 0 {
                    return col;
                }
            }
        }
    }
    // trains on both tracks
    if !in_cutting(ctx, sp) {
        return TR;
    }
    let kind = (hsh(line_idx, 2711, seed) % 4) as i32;
    let fa = along as f32;
    for lane in 0..2 {
        let ft = if lane == 0 { 2.6 } else { 5.4 };
        let s = (if lane == 0 { 1 } else { -1 }) * if mir { -1 } else { 1 };
        let (head, id) = train_head(ctx, line_idx, s, fa + 0.5);
        for k in 0..4 {
            let cc = s as f32 * (k as f32 + 0.5) * TCAR;
            let ac = head - cc; // car centre (world along)
            if (ac - (fa + 0.5)).abs() > 1.6 {
                continue;
            }
            let fs_c = (fa + 1.0 - ac) * 8.0;
            let col = train_car(
                ctx,
                qq,
                fs_c,
                ft,
                k,
                kind,
                s > 0,
                mir,
                hsh(line_idx * 131 + id * 7 + lane, 2713, seed),
                sp,
            );
            if col >= 0 {
                return col;
            }
        }
    }
    TR
}

// ---------------------------------------------------------------- boats on rivers and lakes

#[inline]
fn on_water(ctx: &DrawCtx<'_>, sp: (i32, i32)) -> bool {
    let g = gsample(ctx, sp.0, sp.1);
    g.level == -1 && g.ci.kind == K_WATER
}

/// One boat sprite centred at screen point `c` (cell-relative pixels);
/// `kind` 0 rowboat, 1 sailboat, 2 swan, 3 sampan.
fn boat_at(
    ctx: &DrawCtx<'_>,
    p: (f32, f32),
    c: (f32, f32),
    kind: i32,
    fwd: bool,
    bs: u32,
    _sp: (i32, i32),
) -> i32 {
    let dx = p.0 - c.0;
    let dy = p.1 - c.1;
    if dx.abs() > 9.0 || dy < -3.0 || dy > 12.0 {
        return TR;
    }
    let dir = if fwd { 1.0 } else { -1.0 };
    // hull: a short iso lozenge, slightly pointed at the bow
    let hx = dx * dir;
    let hw = if kind == 2 {
        3.2
    } else if kind == 3 {
        5.5
    } else {
        4.5
    };
    let hull = hx.abs() < hw - hx.max(0.0) * 0.25 && dy >= -1.0 && dy < 1.5 - hx.abs() * 0.05;
    if hull {
        if kind == 2 {
            return p_col(R_WHITE, if dy > 0.5 { 4 } else { 3 });
        }
        let hc = if kind == 3 {
            R_WOOD
        } else if (bs & 1) != 0 {
            R_FRED
        } else if (bs & 2) != 0 {
            R_WHITE
        } else {
            R_FBLU
        };
        return p_col(hc, if dy > 0.4 { 3 } else { 1 });
    }
    if kind == 2 {
        // swan pedal boat: neck and head at the bow
        if (hx - 2.2).abs() < 0.6 && (1.0..5.0).contains(&dy) {
            return p_col(R_WHITE, 4);
        }
        if (hx - 2.9).abs() < 0.7 && (4.0..5.0).contains(&dy) {
            return p_col(R_FYEL, 3);
        }
        return TR;
    }
    if kind == 1 {
        // mast and a sail that leans with the breeze
        if dx.abs() < 0.5 && (1.0..10.0).contains(&dy) {
            return p_col(R_WOOD, 1);
        }
        let sx = dx * dir;
        if sx > 0.5 && sx < 4.5 - (dy - 2.0) * 0.45 && dy > 2.0 && dy < 10.0 {
            return p_col(
                if (bs & 4) != 0 { R_WHITE } else { R_CREAM },
                if sx < 2.0 { 4 } else { 3 },
            );
        }
        return TR;
    }
    if kind == 3 {
        // sampan with a woven arched cover
        if hx.abs() < 2.5 && dy >= 1.0 && dy < 3.0 + 0.5 * (1.0 - hx.abs() / 2.5) {
            return p_col(R_THATCH2, if dy > 2.0 { 3 } else { 2 });
        }
        return TR;
    }
    // rowboat: a rower
    if dx.abs() < 0.6 && (1.0..3.0).contains(&dy) {
        return p_col(R_FYEL, 3);
    }
    if dx.abs() < 0.6 && (3.0..4.0).contains(&dy) {
        return p_col(R_SKIN, 3);
    }
    let oar = (ctx.wall * 3.0 + (bs & 7) as f32).sin();
    if (dy - 1.0 - oar * 0.6).abs() < 0.5 && dx.abs() > 1.0 && dx.abs() < 4.0 {
        return p_col(R_WOOD, 2);
    }
    TR
}

/// A skater on frozen water: blades, a pushing stride, swinging arms, coat, beanie.
fn skater_at(ctx: &DrawCtx<'_>, p: (f32, f32), c: (f32, f32), s: u32) -> i32 {
    let dx = p.0 - c.0;
    let dy = p.1 - c.1;
    if dx.abs() > 3.5 || dy < -1.0 || dy > 8.0 {
        return TR;
    }
    let qx = dx.floor() as i32;
    let qy = dy.floor() as i32;
    let sw = (ctx.wall * 3.2 + (s & 15) as f32).sin();
    let st = if sw > 0.0 { 1 } else { -1 };
    let coat = match s & 3 {
        0 => R_FRED,
        1 => R_FBLU,
        2 => R_PINE,
        _ => R_FVIO,
    };
    if qy == -1 && qx.abs() <= 1 {
        return p_col(R_ICE, 1); // shadow on the ice
    }
    if qy == 0 && (qx == 0 || qx == st) {
        return p_col(R_METAL, 4); // blades
    }
    if (qy == 1 || qy == 2) && (qx == 0 || (qy == 1 && qx == st)) {
        return p_col(R_OUT, 2);
    }
    if (qy == 3 || qy == 4) && (qx == 0 || qx == -1) {
        return p_col(coat, if qy == 4 { 3 } else { 2 });
    }
    if qy == 4 && qx == if sw > 0.0 { -2 } else { 1 } {
        return p_col(coat, 2); // arm
    }
    if qy == 5 && qx == 0 {
        return p_col(R_SKIN, 3);
    }
    if qy == 5 && qx == -1 {
        return p_col(R_WHITE, 3); // scarf
    }
    if qy == 6 && (qx == 0 || qx == -1) {
        return p_col(if (s & 4) != 0 { R_FRED } else { R_WHITE }, 3);
    }
    TR
}

fn draw_water_layer(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    ci: &CellData,
    cell: (i32, i32),
    sp: (i32, i32),
) -> i32 {
    let seed = ctx.cfg.seed;
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let fx = (16 * (cell.0 - cell.1)) as f32;
    let fy = (-8 * (cell.0 + cell.1 + 2)) as f32;
    let water = on_water(ctx, sp);
    // boats sit on the surface WD px down; parts higher than the banks show over them
    if (ci.extra & 2) != 0 {
        // lake: a few boats cruising round ellipses inside the shore
        let sb = WorldConfig::super_of(cell.0, cell.1);
        let (lx, ly, lz, lw) = lake_shape(seed, sb);
        // a frozen lake gets skaters instead of boats (smooth macro climate, matching `water_color`)
        let ice = WorldConfig::biome_w(ctx.cfg.climate(lx, ly))[0] > 0.62;
        for k in 0..5 {
            if !ice && k >= 3 {
                break;
            }
            let bs = hsh2(sb.0, sb.1, 2820 + k as u32, seed);
            let spd = (0.05 + 0.04 * u01(bs)) * if (bs & 8) != 0 { 1.0 } else { -1.0 };
            let a = ctx.wall * spd * if ice { 2.5 } else { 1.0 } + u01(pcg(bs)) * TAU;
            let rr = (0.35 + 0.25 * u01(pcg(bs.wrapping_add(1)))) * if ice { 0.8 } else { 1.0 };
            let wx = lx + a.cos() * lz * rr;
            let wy = ly + a.sin() * lw * rr;
            if (wx - cell.0 as f32 - 0.5).abs() > 1.3 || (wy - cell.1 as f32 - 0.5).abs() > 1.3 {
                continue;
            }
            let sc = (16.0 * (wx - wy) - fx, -8.0 * (wx + wy) - fy - WD as f32);
            if ice {
                let col = skater_at(ctx, p, sc, bs);
                if col >= 0 && (water || p.1 - sc.1 > WD as f32) {
                    return col;
                }
                continue;
            }
            let kind = if ci.style == ST_CHINA {
                3
            } else {
                (bs % 3) as i32
            };
            let vel_x = -a.sin() * lz * spd;
            let vel_y = a.cos() * lw * spd;
            let fwd = (vel_x - vel_y) > 0.0;
            let col = boat_at(ctx, p, sc, kind, fwd, bs, sp);
            if col >= 0 && (water || p.1 - sc.1 > WD as f32) {
                return col;
            }
        }
        return TR;
    }
    // river: boats drift along the stream at intervals
    let sq = ctx
        .cfg
        .stream_query(cell.0 as f32 + 0.5, cell.1 as f32 + 0.5);
    if sq.fam < 0 || sq.w < 0.42 {
        return TR;
    }
    let spd = 0.25
        * if u01(hsh(sq.k, 2830 + sq.fam as u32, seed)) < 0.5 {
            1.0
        } else {
            -1.0
        };
    let pos = sq.along - ctx.wall * spd;
    let slot = (pos / 22.0).floor();
    for n in -1..=1 {
        let sl = slot + n as f32;
        let bs = hsh2(sl as i32, sq.k * 2 + sq.fam, 2831, seed);
        if (bs & 3) == 0 {
            continue;
        }
        let al = sl * 22.0 + u01(bs) * 10.0 + ctx.wall * spd;
        if (al - sq.along).abs() > 1.5 {
            continue;
        }
        let m = meander(seed, al, sq.k, sq.fam);
        let cr = SSP * sq.k as f32 + s_off(sq.fam) + m;
        let (wx, wy) = if sq.fam == 0 { (cr, al) } else { (al, cr) };
        let sc = (16.0 * (wx - wy) - fx, -8.0 * (wx + wy) - fy - WD as f32);
        if WorldConfig::biome_w(ctx.cfg.climate(wx, wy))[0] > 0.62 {
            let col = skater_at(ctx, p, sc, bs);
            if col >= 0 && (water || p.1 - sc.1 > WD as f32) {
                return col;
            }
            continue;
        }
        let kind = if ci.style == ST_CHINA || ci.style == ST_JPRURAL {
            3
        } else if (bs & 4) != 0 {
            1
        } else {
            0
        };
        let fwd = (if sq.fam == 0 { -spd } else { spd }) > 0.0;
        let col = boat_at(ctx, p, sc, kind, fwd, bs, sp);
        if col >= 0 && (water || p.1 - sc.1 > WD as f32) {
            return col;
        }
    }
    TR
}

// ---------------------------------------------------------------- airfield sprites

/// Screen offset of world point `w` from a cell's anchor (its front corner).
#[inline]
fn w_off(w: (f32, f32), cell: (i32, i32)) -> (f32, f32) {
    let dx = w.0 - cell.0 as f32;
    let dy = w.1 - cell.1 as f32;
    (16.0 * (dx - dy), -8.0 * (dx + dy - 2.0))
}

#[inline]
fn air_w(sb: (i32, i32), r1: bool, l: (f32, f32)) -> (f32, f32) {
    let ox = (sb.0 * 16 + 2) as f32;
    let oz = (sb.1 * 16 + 2) as f32;
    if r1 {
        (ox + l.1, oz + l.0)
    } else {
        (ox + l.0, oz + l.1)
    }
}

fn parked_car(r: (i32, i32), cs: u32, along_z: bool) -> i32 {
    let l = if along_z { 2 } else { 4 };
    let rw = if along_z { 4 } else { 2 };
    const COLS: [usize; 7] = [R_FRED, R_FBLU, R_FYEL, R_WHITE, R_SLATE, R_MINT, R_WHITE];
    let body = COLS[(cs % 7) as usize];
    let co = if along_z {
        fpt_i(0.0, 1.0)
    } else {
        fpt_i(1.0, 0.0)
    };
    let (f, _fc) = i_box(r.0 - co.0, r.1 - 2 - co.1, 2, 2, 1);
    if f == F_TOP {
        return p_col(body, 4);
    }
    if f != 0 {
        return p_col(R_GLASSD, if f == F_LEFT { 3 } else { 2 });
    }
    let (f, fc) = i_box(r.0, r.1, l, rw, 2);
    if f == F_TOP {
        return p_col(body, 3);
    }
    if f != 0 {
        return if fc.1 == 0 {
            p_col(R_OUT, 1)
        } else {
            p_col(body, if f == F_LEFT { 2 } else { 1 })
        };
    }
    TR
}

fn draw_air(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    ci: &CellData,
    cell: (i32, i32),
    _sp: (i32, i32),
) -> i32 {
    let seed = ctx.cfg.seed;
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let sb = WorldConfig::super_of(cell.0, cell.1);
    let r1 = ci.road_dir == 2;
    let l = ctx.cfg.air_local(cell.0, cell.1);
    let part = ci.variant;
    if part == 3 {
        // airliners at the three stands, nose in to the terminal, each with its jet bridge
        let wd = if r1 { (-1.0, 0.0) } else { (0.0, -1.0) };
        for k in 0..3 {
            let sx = 4.0 + 2.0 * k as f32;
            if (l.0 as f32 + 0.5 - sx).abs() > 1.6 {
                continue;
            }
            let ps = hsh2(sb.0 * 4 + k, sb.1 * 4, 1961, seed);
            // the stand served by the arrival / departure cycle holds its plane only while parked
            let dyn_stand = if ctx.cfg.air_dir(sb.0, sb.1) == 0 {
                1
            } else {
                2
            };
            let mut li = ((ps >> 2) % 5) as usize;
            if k == dyn_stand {
                let ph_v = ctx.cfg.air_phase(sb.0, sb.1, ctx.wall);
                if !(AIR_PARK0..AIR_PARK1).contains(&ph_v) {
                    continue;
                }
                // same airline as the plane the sky layer brought in
                let cyc =
                    ((ctx.wall + ctx.cfg.air_offset(sb.0, sb.1) * AIR_P) / AIR_P).floor() as i32;
                li = fmodi(cyc * 7 + sb.0 * 3 + sb.1 * 5, 5) as usize;
            } else if (ps & 3) == 0 {
                continue;
            }
            let c = w_off(air_w(sb, r1, (sx, 5.5)), cell);
            const LIVS: [usize; 5] = [R_FRED, R_FBLU, R_PINE, R_AUTUMN, R_TURQ];
            let col = plane_full((p.0 - c.0, p.1 - c.1), wd, 1.8, LIVS[li], 0, 6.0);
            if col >= 0 {
                return col;
            }
            // jet bridge on raised legs from the facade to the forward door
            let bw = air_w(sb, r1, (sx - 0.125, 4.75));
            let bo = w_off(bw, cell);
            let ba = (bo.0.round() as i32, bo.1.round() as i32);
            let bl = if r1 { 6 } else { 2 };
            let br = if r1 { 2 } else { 6 };
            let (f, fc) = i_box(q.0 - ba.0, q.1 - ba.1 - 3, bl, br, 3);
            if f == F_TOP {
                return p_col(R_METAL, 3);
            }
            if f != 0 {
                if fc.1 == 1 && (fc.0 & 1) == 0 {
                    return if ctx.night > 0.3 {
                        p_col(R_LIGHT, 2)
                    } else {
                        p_col(R_GLASSD, 2)
                    };
                }
                return p_col(R_METAL, if f == F_LEFT { 2 } else { 1 });
            }
            if (p.0 - ba.0 as f32).abs() < 0.6 && p.1 > ba.1 as f32 && p.1 < ba.1 as f32 + 3.0 {
                return p_col(R_OUT, 2);
            }
            // the plane's shadow on the concrete
            if plane_shape((p.0 - c.0 - 2.0, p.1 - c.1 + 1.0), wd, 1.8, 0, 0) >= 0 {
                return p_col(R_CONC, 1);
            }
        }
        // a light plane parked in front of the hangar
        if l.0 <= 2 {
            let wd2 = if r1 { (1.0, 0.0) } else { (0.0, 1.0) };
            let c = w_off(air_w(sb, r1, (1.0, 5.0)), cell);
            let col = plane_full((p.0 - c.0, p.1 - c.1 - 1.0), wd2, 0.95, R_FRED, 1, 0.0);
            if col >= 0 {
                return col;
            }
            if plane_shape((p.0 - c.0 - 1.5, p.1 - c.1), wd2, 0.95, 0, 1) >= 0 {
                return p_col(R_CONC, 1);
            }
        }
        return TR;
    }
    if part == 8 {
        // parked cars: two bays per cell along each row
        for k in 0..2 {
            let cs = hsh2(cell.0 * 2 + k, cell.1 * 2, 1971, seed);
            if (cs & 3) == 0 {
                continue;
            }
            let x0 = l.0 as f32 + 0.125 + 0.5 * k as f32;
            // car front corner: max x, max z of its footprint (local x0..x0+.25, z .1..0.6)
            let w = air_w(sb, r1, (x0 + 0.25, l.1 as f32 + 0.625));
            let wo = w_off(w, cell);
            let a = (wo.0.round() as i32, wo.1.round() as i32);
            let col = parked_car((q.0 - a.0, q.1 - a.1), cs, !r1);
            if col >= 0 {
                return col;
            }
        }
        return TR;
    }
    if part == 9 {
        // windsock on a mast, streaming downwind and fluttering
        let b = fpt(4.0, 4.0);
        if (p.0 - b.0).abs() < 0.5 && p.1 > b.1 && p.1 < b.1 + 10.0 {
            return p_col(R_METAL, 3);
        }
        let wav = (ctx.wall * 2.3 + (p.0 - b.0) * 0.9).sin() * 0.5;
        let dx = p.0 - b.0;
        if dx > 0.0 && dx < 6.0 && (p.1 - b.1 - 9.0 + dx * 0.2 - wav).abs() < 1.4 - dx * 0.12 {
            return if ((dx as i32) / 2) % 2 == 0 {
                p_col(R_AUTUMN, 4)
            } else {
                p_col(R_WHITE, 4)
            };
        }
        return TR;
    }
    TR
}

/// Top-level road / rail / water / airfield sprite entry point (`drawRoad`).
pub fn draw_road(
    ctx: &mut DrawCtx<'_>,
    q: (i32, i32),
    ci: &CellData,
    an: (i32, i32),
    sp: (i32, i32),
) -> i32 {
    let cell = an;
    if ci.kind == K_RAIL {
        return draw_rail(ctx, q, ci, cell, sp);
    }
    if ci.kind == K_WATER {
        return draw_water_layer(ctx, q, ci, cell, sp);
    }
    if ci.kind == K_AIR {
        return draw_air(ctx, q, ci, cell, sp);
    }
    let dir = ci.road_dir;
    let qm = (-q.0 - 1, q.1);
    if ci.bridge {
        let mir = dir == 2;
        let qq = if mir { qm } else { q };
        let col = bridge_layer(ctx, qq, ci, cell, mir, true, sp);
        if col >= 0 {
            return col;
        }
        let col = road_layer(ctx, qq, ci, cell, mir, false, sp);
        if col >= 0 {
            return col;
        }
        let col = bridge_layer(ctx, qq, ci, cell, mir, false, sp);
        if col >= 0 {
            return col;
        }
        return TR;
    }
    if dir == 3 {
        // junction: signal heads (town) or stop signs at the outer corners of the junction block
        let ctl = (ci.seg >> 16) & 3;
        if ctx.cell_impact_t(ci) < ctx.time && !old_style(ci.style) {
            let jc = junction_canon(cell);
            let bx1 = jc.0 + i32::from(WorldConfig::raw_avenue(cell.0));
            let bz1 = jc.1 + i32::from(WorldConfig::raw_avenue(cell.1));
            for k in 0..4 {
                // corner (fs, ft): 0 (0,0) world (i+1, j+1); 1 (8,8) world (i, j); 2 (0,8) world (i+1, j); 3 (8,0) world (i, j+1)
                let hi_x = k == 0 || k == 2;
                let hi_z = k == 0 || k == 3;
                let outer = (if hi_x { cell.0 == bx1 } else { cell.0 == jc.0 })
                    && (if hi_z { cell.1 == bz1 } else { cell.1 == jc.1 });
                if !outer {
                    continue;
                }
                let cfs = if hi_x { 0.7 } else { 7.3 };
                let cft = if hi_z { 0.7 } else { 7.3 };
                let b = fpt_i(cfs, cft);
                if ctl == 2 {
                    let axis = i32::from(k >= 2);
                    let col = signal_pole(
                        q,
                        b,
                        sig_state(ctx.cfg.seed, jc, axis, ctx.wall),
                        ci.sidewalk,
                    );
                    if col >= 0 {
                        return col;
                    }
                } else if ci.sidewalk || ci.urbanity > 0.3 {
                    let col = stop_sign(q, b);
                    if col >= 0 {
                        return col;
                    }
                }
            }
        }
        let col = road_layer(ctx, q, ci, cell, false, true, sp);
        if col >= 0 {
            return col;
        }
        return TR;
    }
    if dir == 2 {
        return road_layer(ctx, qm, ci, cell, true, false, sp);
    }
    road_layer(ctx, q, ci, cell, false, false, sp)
}

// ============================================================================
//  Lossless cell-level precomputation & static/dynamic road split
//  (100% pixel-identical to `draw_road`, avoiding per-pixel platoon/boat/train scans)
// ============================================================================

#[derive(Clone, Copy)]
struct DynWaterObj {
    sc: (f32, f32),
    bs: u32,
    kind: i32,
    fwd: bool,
    ice: bool,
    qx0: i32,
    qx1: i32,
    qy0: i32,
    qy1: i32,
}

/// Precomputed per-cell dynamic boats / ice skaters for one `A_WATER` cell
/// plus their tight union bounding box in cell-local `q` space.
pub struct WaterCellPlan {
    objs: [DynWaterObj; 6],
    n_objs: usize,
    pub qx0: i32,
    pub qx1: i32,
    pub qy0: i32,
    pub qy1: i32,
}

impl WaterCellPlan {
    fn empty() -> Self {
        let z = DynWaterObj {
            sc: (0.0, 0.0),
            bs: 0,
            kind: 0,
            fwd: false,
            ice: false,
            qx0: 0,
            qx1: -1,
            qy0: 0,
            qy1: -1,
        };
        Self {
            objs: [z; 6],
            n_objs: 0,
            qx0: i32::MAX,
            qx1: i32::MIN,
            qy0: i32::MAX,
            qy1: i32::MIN,
        }
    }

    fn push(&mut self, sc: (f32, f32), bs: u32, kind: i32, fwd: bool, ice: bool) {
        if self.n_objs >= self.objs.len() {
            return;
        }
        let (rx, ry_lo, ry_hi) = if ice { (4, -2, 9) } else { (11, -3, 14) };
        let qx0 = sc.0.floor() as i32 - rx;
        let qx1 = sc.0.ceil() as i32 + rx;
        let qy0 = sc.1.floor() as i32 + ry_lo;
        let qy1 = sc.1.ceil() as i32 + ry_hi;
        self.objs[self.n_objs] = DynWaterObj {
            sc,
            bs,
            kind,
            fwd,
            ice,
            qx0,
            qx1,
            qy0,
            qy1,
        };
        self.n_objs += 1;
        self.qx0 = self.qx0.min(qx0);
        self.qx1 = self.qx1.max(qx1);
        self.qy0 = self.qy0.min(qy0);
        self.qy1 = self.qy1.max(qy1);
    }
}

/// Precompute all boats/skaters overlapping `cell` ONCE (avoids per-pixel FBM & stream queries).
pub fn build_water_plan(ctx: &DrawCtx<'_>, ci: &CellData, cell: (i32, i32)) -> WaterCellPlan {
    let mut plan = WaterCellPlan::empty();
    let seed = ctx.cfg.seed;
    let fx = (16 * (cell.0 - cell.1)) as f32;
    let fy = (-8 * (cell.0 + cell.1 + 2)) as f32;
    if (ci.extra & 2) != 0 {
        let sb = WorldConfig::super_of(cell.0, cell.1);
        let (lx, ly, lz, lw) = lake_shape(seed, sb);
        let ice = WorldConfig::biome_w(ctx.cfg.climate(lx, ly))[0] > 0.62;
        let max_k = if ice { 5 } else { 3 };
        for k in 0..max_k {
            let bs = hsh2(sb.0, sb.1, 2820 + k as u32, seed);
            let spd = (0.05 + 0.04 * u01(bs)) * if (bs & 8) != 0 { 1.0 } else { -1.0 };
            let a = ctx.wall * spd * if ice { 2.5 } else { 1.0 } + u01(pcg(bs)) * TAU;
            let rr = (0.35 + 0.25 * u01(pcg(bs.wrapping_add(1)))) * if ice { 0.8 } else { 1.0 };
            let wx = lx + a.cos() * lz * rr;
            let wy = ly + a.sin() * lw * rr;
            if (wx - cell.0 as f32 - 0.5).abs() > 1.3 || (wy - cell.1 as f32 - 0.5).abs() > 1.3 {
                continue;
            }
            let sc = (16.0 * (wx - wy) - fx, -8.0 * (wx + wy) - fy - WD as f32);
            let kind = if ci.style == ST_CHINA {
                3
            } else {
                (bs % 3) as i32
            };
            let vel_x = -a.sin() * lz * spd;
            let vel_y = a.cos() * lw * spd;
            let fwd = (vel_x - vel_y) > 0.0;
            plan.push(sc, bs, kind, fwd, ice);
        }
        return plan;
    }
    let sq = ctx
        .cfg
        .stream_query(cell.0 as f32 + 0.5, cell.1 as f32 + 0.5);
    if sq.fam < 0 || sq.w < 0.42 {
        return plan;
    }
    let spd = 0.25
        * if u01(hsh(sq.k, 2830 + sq.fam as u32, seed)) < 0.5 {
            1.0
        } else {
            -1.0
        };
    let pos = sq.along - ctx.wall * spd;
    let slot = (pos / 22.0).floor();
    for n in -1..=1 {
        let sl = slot + n as f32;
        let bs = hsh2(sl as i32, sq.k * 2 + sq.fam, 2831, seed);
        if (bs & 3) == 0 {
            continue;
        }
        let al = sl * 22.0 + u01(bs) * 10.0 + ctx.wall * spd;
        if (al - sq.along).abs() > 1.5 {
            continue;
        }
        let m = meander(seed, al, sq.k, sq.fam);
        let cr = SSP * sq.k as f32 + s_off(sq.fam) + m;
        let (wx, wy) = if sq.fam == 0 { (cr, al) } else { (al, cr) };
        let sc = (16.0 * (wx - wy) - fx, -8.0 * (wx + wy) - fy - WD as f32);
        let ice = WorldConfig::biome_w(ctx.cfg.climate(wx, wy))[0] > 0.62;
        let kind = if ci.style == ST_CHINA || ci.style == ST_JPRURAL {
            3
        } else if (bs & 4) != 0 {
            1
        } else {
            0
        };
        let fwd = (if sq.fam == 0 { -spd } else { spd }) > 0.0;
        plan.push(sc, bs, kind, fwd, ice);
    }
    plan
}

/// Evaluate precomputed boats/skaters at pixel `q` inside `plan`'s tight bbox.
pub fn eval_water_dynamic(
    ctx: &DrawCtx<'_>,
    plan: &WaterCellPlan,
    q: (i32, i32),
    sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let mut water_checked = false;
    let mut water = false;
    for i in 0..plan.n_objs {
        let o = &plan.objs[i];
        if q.0 < o.qx0 || q.0 > o.qx1 || q.1 < o.qy0 || q.1 > o.qy1 {
            continue;
        }
        let col = if o.ice {
            skater_at(ctx, p, o.sc, o.bs)
        } else {
            boat_at(ctx, p, o.sc, o.kind, o.fwd, o.bs, sp)
        };
        if col >= 0 {
            if p.1 - o.sc.1 > WD as f32 {
                return col;
            }
            if !water_checked {
                water = on_water(ctx, sp);
                water_checked = true;
            }
            if water {
                return col;
            }
        }
    }
    TR
}

/// Fast cell-level check: does this rail cell have a station or a train car within reach?
pub fn rail_cell_has_content(ctx: &DrawCtx<'_>, ci: &CellData, cell: (i32, i32)) -> bool {
    let dir = ci.road_dir;
    if dir == 3 {
        return false;
    }
    if ci.variant > 0 {
        return true;
    }
    let mir = dir == 2;
    let line_idx = if mir { cell.0 } else { cell.1 };
    let along = if mir { cell.1 } else { cell.0 };
    let fa = along as f32;
    for lane in 0..2 {
        let s = (if lane == 0 { 1 } else { -1 }) * if mir { -1 } else { 1 };
        let (head, _) = train_head(ctx, line_idx, s, fa + 0.5);
        for k in 0..4 {
            let cc = s as f32 * (k as f32 + 0.5) * TCAR;
            let ac = head - cc;
            if (ac - (fa + 0.5)).abs() <= 1.6 {
                return true;
            }
        }
    }
    false
}

/// Fast cell-level check: does this airfield cell have parked planes, cars, or a windsock?
#[inline]
pub fn air_cell_has_content(ci: &CellData) -> bool {
    matches!(ci.variant, 3 | 8 | 9)
}

#[derive(Clone, Copy)]
struct DynCar {
    fs_c: f32,
    ft: f32,
    cs: u32,
    fwd: bool,
    mir: bool,
    beam_on: bool,
    dep: f32,
    /// Full bbox including the night headlight-beam reach (for the beam pass).
    qx0: i32,
    qx1: i32,
    qy0: i32,
    qy1: i32,
    /// Tight body-only bbox (for the body pass).
    bx0: i32,
    bx1: i32,
    by0: i32,
    by1: i32,
}

#[derive(Clone, Copy)]
struct DynPed {
    anchor: (i32, i32),
    ps: u32,
    phase: f32,
    mir: bool,
    qx0: i32,
    qx1: i32,
    qy0: i32,
    qy1: i32,
}

#[derive(Clone, Copy)]
struct DynSig {
    b: (i32, i32),
    state: i32,
    sidewalk: bool,
    qx0: i32,
    qx1: i32,
    qy0: i32,
    qy1: i32,
}

/// Precomputed per-cell dynamic road entities (cars, pedestrians, signal poles)
/// plus their tight union bounding box in cell-local `q` space.
pub struct RoadCellPlan {
    cars: [DynCar; 16],
    n_cars: usize,
    peds: [DynPed; 8],
    n_peds: usize,
    sigs: [DynSig; 4],
    n_sigs: usize,
    inter: bool,
    style: u8,
    pub qx0: i32,
    pub qx1: i32,
    pub qy0: i32,
    pub qy1: i32,
}

impl RoadCellPlan {
    fn empty(inter: bool, style: u8) -> Self {
        let zc = DynCar {
            fs_c: 0.0,
            ft: 0.0,
            cs: 0,
            fwd: false,
            mir: false,
            beam_on: false,
            dep: -1e9,
            qx0: 0,
            qx1: -1,
            qy0: 0,
            qy1: -1,
            bx0: 0,
            bx1: -1,
            by0: 0,
            by1: -1,
        };
        let zp = DynPed {
            anchor: (0, 0),
            ps: 0,
            phase: 0.0,
            mir: false,
            qx0: 0,
            qx1: -1,
            qy0: 0,
            qy1: -1,
        };
        let zs = DynSig {
            b: (0, 0),
            state: 0,
            sidewalk: false,
            qx0: 0,
            qx1: -1,
            qy0: 0,
            qy1: -1,
        };
        Self {
            cars: [zc; 16],
            n_cars: 0,
            peds: [zp; 8],
            n_peds: 0,
            sigs: [zs; 4],
            n_sigs: 0,
            inter,
            style,
            qx0: i32::MAX,
            qx1: i32::MIN,
            qy0: i32::MAX,
            qy1: i32::MIN,
        }
    }

    #[inline]
    fn expand(&mut self, x0: i32, x1: i32, y0: i32, y1: i32) {
        self.qx0 = self.qx0.min(x0);
        self.qx1 = self.qx1.max(x1);
        self.qy0 = self.qy0.min(y0);
        self.qy1 = self.qy1.max(y1);
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn push_car(
        &mut self,
        fs_c: f32,
        ft: f32,
        cs: u32,
        fwd: bool,
        mir: bool,
        beam_on: bool,
        dep: f32,
        night: f32,
    ) {
        if self.n_cars >= self.cars.len() {
            return;
        }
        let c = fpt_i(fs_c, ft);
        // Headlight beams only reach ahead of the car (`dist > 0.2` in `head_beam`),
        // so the wide night margin is needed only on the forward side; the rear
        // keeps the exact day body extent.
        let (rx_l, rx_r, ry_d, ry_u) = if night > 0.3 && beam_on {
            if fwd {
                (16, 28, 14, 18)
            } else {
                (28, 10, 14, 18)
            }
        } else {
            (16, 10, 6, 14)
        };
        let qq_x0 = c.0 - rx_l;
        let qq_x1 = c.0 + rx_r;
        let (qx0, qx1) = if mir {
            (-qq_x1 - 1, -qq_x0 - 1)
        } else {
            (qq_x0, qq_x1)
        };
        let qy0 = c.1 - ry_d;
        let qy1 = (c.1 + ry_u).min(26);
        // Tight body-only extent (the day margins): the beam never adds body pixels.
        let bb_x0 = c.0 - 16;
        let bb_x1 = c.0 + 10;
        let (bx0, bx1) = if mir {
            (-bb_x1 - 1, -bb_x0 - 1)
        } else {
            (bb_x0, bb_x1)
        };
        let by0 = c.1 - 6;
        let by1 = (c.1 + 14).min(26);
        self.cars[self.n_cars] = DynCar {
            fs_c,
            ft,
            cs,
            fwd,
            mir,
            beam_on,
            dep,
            qx0,
            qx1,
            qy0,
            qy1,
            bx0,
            bx1,
            by0,
            by1,
        };
        self.n_cars += 1;
        self.expand(qx0, qx1, qy0, qy1);
    }

    #[inline]
    fn push_ped(&mut self, anchor: (i32, i32), ps: u32, phase: f32, mir: bool) {
        if self.n_peds >= self.peds.len() {
            return;
        }
        let qq_x0 = anchor.0 - 2;
        let qq_x1 = anchor.0 + 2;
        let (qx0, qx1) = if mir {
            (-qq_x1 - 1, -qq_x0 - 1)
        } else {
            (qq_x0, qq_x1)
        };
        let qy0 = anchor.1 - 1;
        let qy1 = anchor.1 + 7;
        self.peds[self.n_peds] = DynPed {
            anchor,
            ps,
            phase,
            mir,
            qx0,
            qx1,
            qy0,
            qy1,
        };
        self.n_peds += 1;
        self.expand(qx0, qx1, qy0, qy1);
    }

    #[inline]
    fn push_sig(&mut self, b: (i32, i32), state: i32, sidewalk: bool) {
        if self.n_sigs >= self.sigs.len() {
            return;
        }
        let qx0 = b.0 - 4;
        let qx1 = b.0 + 4;
        let qy0 = b.1 - 1;
        let qy1 = b.1 + 16;
        self.sigs[self.n_sigs] = DynSig {
            b,
            state,
            sidewalk,
            qx0,
            qx1,
            qy0,
            qy1,
        };
        self.n_sigs += 1;
        self.expand(qx0, qx1, qy0, qy1);
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_lane_cars(
    ctx: &DrawCtx<'_>,
    ci: &CellData,
    cell: (i32, i32),
    mir: bool,
    lane_id: i32,
    ft: f32,
    s: i32,
    plan: &mut RoadCellPlan,
) {
    let seed = ctx.cfg.seed;
    let axis = i32::from(mir);
    let along = if mir { cell.1 } else { cell.0 };
    let line_idx = if mir { cell.0 } else { cell.1 };
    let m_info = (ci.seg & 255) as i32;
    let p_info = ((ci.seg >> 8) & 255) as i32;
    let (u_info, d_info) = if s > 0 {
        (m_info, p_info)
    } else {
        (p_info, m_info)
    };
    let k_u = u_info & 31;
    let w_u = (u_info >> 5) & 1;
    let t_u = (u_info >> 6) & 3;
    let k_d = d_info & 31;
    let w_d = (d_info >> 5) & 1;
    let t_d = (d_info >> 6) & 3;
    let fa = along as f32;
    let t_m = (m_info >> 6) & 3;
    let t_p = (p_info >> 6) & 3;
    let jm = along - (m_info & 31);
    let jp = along + (p_info & 31);
    let blocked = ((t_m == 1 || t_m == 2)
        && !j_through(
            ctx,
            if axis == 0 {
                (jm, line_idx)
            } else {
                (line_idx, jm)
            },
            axis,
        ))
        || ((t_p == 1 || t_p == 2)
            && !j_through(
                ctx,
                if axis == 0 {
                    (jp, line_idx)
                } else {
                    (line_idx, jp)
                },
                axis,
            ));
    if t_u == 3 || t_d == 3 || blocked {
        let pc = hsh2(cell.0, cell.1, 812 + lane_id as u32, seed);
        if (pc & 3) == 0 {
            plan.push_car(
                4.0 + ((pc >> 8) & 3) as f32 - 1.5,
                ft,
                pc >> 4,
                s > 0,
                mir,
                false,
                0.0,
                ctx.night,
            );
        }
        return;
    }
    let n_plat = platoon_n(seed, line_idx, lane_id);
    if k_u > 0 && k_d > 0 && t_u != 0 && t_d != 0 {
        let (e_u, s_u, s_d, j_ua, j_da) = if s > 0 {
            (
                fa - k_u as f32 + 1.0,
                fa - (k_u + w_u) as f32 - 0.05,
                fa + k_d as f32 - 0.05,
                along - k_u - w_u,
                along + k_d,
            )
        } else {
            (
                -(fa + k_u as f32),
                -(fa + (k_u + w_u) as f32 + 1.0) - 0.05,
                -(fa - k_d as f32 + 1.0) - 0.05,
                along + k_u,
                along - k_d - w_d,
            )
        };
        let ju = junction_canon(if axis == 0 {
            (j_ua, line_idx)
        } else {
            (line_idx, j_ua)
        });
        let jd = junction_canon(if axis == 0 {
            (j_da, line_idx)
        } else {
            (line_idx, j_da)
        });
        let g_u = green_start(seed, ju, axis);
        let g_d = green_start(seed, jd, axis);
        let dist = (s_d - e_u).max(0.3);
        // Cap platoon size on short city blocks so cars don't jam bumper-to-bumper.
        let n_eff = if dist < 3.5 {
            1
        } else if dist < 5.5 {
            n_plat.min(2)
        } else {
            n_plat
        };
        let r_red = TP - TG - TA;
        let wc = -(r_red + (n_eff - 1) as f32 * HS) * 0.5;
        let t_j = (e_u - s_u) / VJ;
        let tau = dist / VMAX + (g_d + wc - (g_u + t_j) - dist / VMAX).rem_euclid(TP);
        let vs = dist / tau;
        let x0 = if s > 0 { fa } else { -(fa + 1.0) };
        let t = ctx.wall;
        let cmax = ((t - g_u) / TP).floor();
        let ncyc = 1 + ((tau + r_red + 6.0) / TP) as i32;
        let lag = lane_lag(lane_id);
        let x_lo = x0 - if ctx.night > 0.3 { 1.8 } else { 0.6 };
        let x_hi = x0 + 1.6;
        // Iterate oldest-to-newest cycle with a shared `prev` so two queued cycles
        // can never overlap on top of each other at the same stop line `s_d`.
        let mut prev = 1e9f32;
        for ci2 in (0..=ncyc.min(5)).rev() {
            let c = cmax - ci2 as f32;
            let t_e0 = g_u + c * TP + t_j;
            let arr0 = t_e0 + tau;
            let g_dp = arr0 + (g_d - arr0).rem_euclid(TP);
            for m in 0..3 {
                if m >= n_eff {
                    break;
                }
                let t_e = t_e0 + m as f32 * HS + lag;
                let qm = s_d - m as f32 * LC;
                let t_r = g_dp + m as f32 * (HS - LC / VJ) + lag;
                let mut x = if t < t_e {
                    e_u - VJ * (t_e - t)
                } else if t < t_r {
                    (e_u + vs * (t - t_e)).min(qm)
                } else {
                    qm + VJ * (t - t_r)
                };
                x = x.min(prev - LC);
                prev = x;
                if x < x_lo || x > x_hi {
                    continue;
                }
                let aw = s as f32 * x;
                let fs_c = (fa + 1.0 - aw) * 8.0;
                let cs = hsh2(m, line_idx * 4 + lane_id, 813, seed);
                plan.push_car(fs_c, ft, cs, s > 0, mir, true, 0.0, ctx.night);
            }
        }
        return;
    }
    let spd = 0.42 + 0.18 * u01(hsh(line_idx * 2 + lane_id, 77, seed));
    let spacing = 1.7;
    let off = ctx.wall * spd * s as f32;
    let base = fa - off;
    let slot = (base / spacing).floor();
    let bx = if ctx.night > 0.3 { 11.0 } else { 0.0 };
    for n in -1..=1 {
        let sl = slot + n as f32;
        let cs = hsh2(sl as i32, line_idx * 4 + lane_id, 812, seed);
        if u01(cs) > 0.5 {
            continue;
        }
        let xw = sl * spacing + u01(pcg(cs)) * 0.6 + off;
        let fs_c = (fa + 1.0 - xw) * 8.0;
        if fs_c < -4.0 - bx || fs_c > 12.0 + bx {
            continue;
        }
        plan.push_car(fs_c, ft, cs, s > 0, mir, true, 0.0, ctx.night);
    }
}

fn collect_junction_cars(ctx: &DrawCtx<'_>, cell: (i32, i32), mir: bool, plan: &mut RoadCellPlan) {
    let axis = i32::from(mir);
    if !j_through(ctx, cell, axis) {
        return;
    }
    let seed = ctx.cfg.seed;
    let along = if mir { cell.1 } else { cell.0 };
    let line_idx = if mir { cell.0 } else { cell.1 };
    let ave = WorldConfig::raw_avenue(line_idx);
    let jc = junction_canon(cell);
    let b_a0 = if axis == 0 { jc.0 } else { jc.1 };
    let b_a1 = b_a0 + i32::from(WorldConfig::raw_avenue(along));
    let g = green_start(seed, jc, axis);
    let t = ctx.wall;
    let fa = along as f32;
    let x_pad = if ctx.night > 0.3 { 1.8 } else { 0.6 };
    for lane in 0..2 {
        let ft = if lane == 0 { 3.0 } else { 5.0 };
        let mut s = (if lane == 0 { 1 } else { -1 }) * if mir { -1 } else { 1 };
        if ave {
            s = (if (line_idx - fdiv(line_idx, 16) * 16) == 1 {
                1
            } else {
                -1
            }) * if mir { -1 } else { 1 };
        }
        let lane_id = lane + if s > 0 { 0 } else { 2 };
        let n_plat = platoon_n(seed, line_idx, lane_id);
        let xin = if s > 0 {
            b_a0 as f32 - 0.05
        } else {
            -(b_a1 + 1) as f32 - 0.05
        };
        let x0 = if s > 0 { fa } else { -(fa + 1.0) };
        let cmax = ((t - g) / TP).floor();
        let lag = lane_lag(lane_id);
        for ci2 in 0..2 {
            let c = cmax - ci2 as f32;
            for m in 0..3 {
                if m >= n_plat {
                    break;
                }
                let tc = g + c * TP + m as f32 * HS + lag;
                let x = xin + VJ * (t - tc);
                if t < tc || x > xin + (b_a1 - b_a0 + 1) as f32 + 0.7 {
                    continue;
                }
                if x < x0 - x_pad || x > x0 + 1.6 {
                    continue;
                }
                let fs_c = (fa + 1.0 - s as f32 * x) * 8.0;
                let cs = hsh2(m, line_idx * 4 + lane_id, 813, seed);
                let dep = s as f32 * x + line_idx as f32 + 1.0 - ft / 8.0;
                plan.push_car(fs_c, ft, cs, s > 0, mir, true, dep, ctx.night);
            }
        }
    }
}

/// Precompute all dynamic entities (cars, pedestrians, signal poles) for one `A_ROAD` cell ONCE.
pub fn build_road_plan(ctx: &DrawCtx<'_>, ci: &CellData, cell: (i32, i32)) -> RoadCellPlan {
    let dir = ci.road_dir;
    let inter = !ci.bridge && dir == 3;
    let mir = dir == 2;
    let mut plan = RoadCellPlan::empty(inter, ci.style);
    let seed = ctx.cfg.seed;
    let built = ctx.cell_impact_t(ci) < ctx.time;

    if inter {
        let ctl = (ci.seg >> 16) & 3;
        if built && !old_style(ci.style) && ctl == 2 {
            let jc = junction_canon(cell);
            let bx1 = jc.0 + i32::from(WorldConfig::raw_avenue(cell.0));
            let bz1 = jc.1 + i32::from(WorldConfig::raw_avenue(cell.1));
            for k in 0..4 {
                let hi_x = k == 0 || k == 2;
                let hi_z = k == 0 || k == 3;
                let outer = (if hi_x { cell.0 == bx1 } else { cell.0 == jc.0 })
                    && (if hi_z { cell.1 == bz1 } else { cell.1 == jc.1 });
                if !outer {
                    continue;
                }
                let cfs = if hi_x { 0.7 } else { 7.3 };
                let cft = if hi_z { 0.7 } else { 7.3 };
                let axis = i32::from(k >= 2);
                plan.push_sig(
                    fpt_i(cfs, cft),
                    sig_state(seed, jc, axis, ctx.wall),
                    ci.sidewalk,
                );
            }
        }
        collect_junction_cars(ctx, cell, false, &mut plan);
        collect_junction_cars(ctx, cell, true, &mut plan);
        return plan;
    }

    let along_cell = if mir { cell.1 } else { cell.0 };
    let line_idx = if mir { cell.0 } else { cell.1 };
    let ave = ci.avenue;
    let mut side0 = 0.9f32;
    let mut side1 = 7.1f32;
    if ave {
        side0 = if ci.variant == 1 { 0.9 } else { -9.0 };
        side1 = if ci.variant == 0 { 7.1 } else { -9.0 };
    }
    if ci.sidewalk && built && side0 > 0.0 {
        for k in 0..2 {
            let spd = 0.13 + 0.05 * k as f32;
            let dirn = if k == 0 { 1.0 } else { -1.0 };
            let pos = along_cell as f32 + ctx.wall * spd * dirn;
            let slot = (pos / 0.9).floor();
            for n in -1..=1 {
                let sl = slot + n as f32;
                let ps = hsh2(sl as i32, line_idx * 4 + k, 811, seed);
                if u01(ps) > 0.55 {
                    continue;
                }
                let xw = sl * 0.9 + u01(pcg(ps)) * 0.4 - ctx.wall * spd * dirn;
                let fs_c = (along_cell as f32 + 1.0 - xw) * 8.0;
                if !(-1.0..=9.0).contains(&fs_c) {
                    continue;
                }
                let ft = if k == 0 { side0 - 0.3 } else { side1 + 0.2 };
                if ft < 0.0 {
                    continue;
                }
                plan.push_ped(along_anchor(fs_c, ft), ps, ctx.wall * 3.0 + u01(ps), mir);
            }
        }
    }
    for lane in 0..2 {
        let ft = if lane == 0 { 3.0 } else { 5.0 };
        let mut s = (if lane == 0 { 1 } else { -1 }) * if mir { -1 } else { 1 };
        if ave {
            s = (if ci.variant == 1 { 1 } else { -1 }) * if mir { -1 } else { 1 };
        }
        collect_lane_cars(
            ctx,
            ci,
            cell,
            mir,
            lane + if s > 0 { 0 } else { 2 },
            ft,
            s,
            &mut plan,
        );
    }
    plan
}

/// Rasterize the precomputed dynamic entities (signal poles, pedestrians, cars)
/// into per-cell scratch buffers by stamping each entity over its OWN tight
/// bounding box, rather than testing every entity at every pixel of the union
/// box. Pixel-for-pixel identical to the former per-pixel `eval_road_dynamic`:
///
/// * priority `sigs > peds > cars` is kept by painting cars first, then peds,
///   then sigs, each overwriting only where it has an opaque pixel;
/// * within a group the first hit wins, so entities are painted in reverse
///   index order — except junction cars, which are painted by ascending
///   `(dep, index)` so the deepest car (later index breaks ties) lands on top;
/// * `g_beam` is accumulated as the max over ALL cars covering a pixel (each
///   evaluated from a clean `g_beam = 0`, so the `== 2` early-out never changes
///   the max). The caller writes a beam flag only where no body pixel hit.
///
/// `col_buf`/`beam_buf` tile the clipped union rect `(gx0..gx0+gw, gy0..gy0+gh)`
/// in cell-local `q` space; `(fx, fy)` is the cell's world-pixel origin so each
/// entity sees the same screen pixel `sp` as under per-pixel evaluation.
#[allow(clippy::too_many_arguments)]
pub fn stamp_road_dynamic(
    ctx: &mut DrawCtx<'_>,
    plan: &RoadCellPlan,
    col_buf: &mut [i32],
    beam_buf: &mut [u8],
    gx0: i32,
    gy0: i32,
    gw: i32,
    gh: i32,
    fx: i32,
    fy: i32,
) {
    col_buf.fill(TR);
    beam_buf.fill(0);
    let gx1 = gx0 + gw - 1;
    let gy1 = gy0 + gh - 1;

    // Cars (lowest priority): paint order resolves occlusion, so each car just
    // overwrites where opaque. Junction cars ascend by (dep, index); lane cars
    // descend by index so the first hit ends up on top.
    let n = plan.n_cars;
    let mut order = [0usize; 16];
    for (k, slot) in order[..n].iter_mut().enumerate() {
        *slot = k;
    }
    if plan.inter {
        order[..n].sort_by(|&a, &b| {
            plan.cars[a]
                .dep
                .partial_cmp(&plan.cars[b].dep)
                .unwrap()
                .then(a.cmp(&b))
        });
    } else {
        order[..n].reverse();
    }
    // Headlight beams: a cheap `head_beam` over each car's full (night-expanded)
    // reach, accumulated as a max. Only lit cars at night in a beam-casting style
    // contribute; `head_beam` itself early-outs otherwise.
    let beam_style = plan.style != ST_CHINA && plan.style != ST_AFRICA && plan.style != ST_XMAS;
    if ctx.night > 0.3 && beam_style {
        for c in &plan.cars[..n] {
            if !c.beam_on {
                continue;
            }
            let half_l = if c.cs.is_multiple_of(23) { 2.5 } else { 1.5 };
            let x0 = c.qx0.max(gx0);
            let x1 = c.qx1.min(gx1);
            let y0 = c.qy0.max(gy0);
            let y1 = c.qy1.min(gy1);
            for qy in y0..=y1 {
                let sy = fy + qy;
                let row = (qy - gy0) * gw;
                for qx in x0..=x1 {
                    let idx = (row + (qx - gx0)) as usize;
                    let qq = if c.mir { (-qx - 1, qy) } else { (qx, qy) };
                    ctx.g_beam = 0;
                    head_beam(ctx, qq, c.fs_c, c.ft, half_l, c.fwd, true, (fx + qx, sy));
                    let b = ctx.g_beam as u8;
                    if b > beam_buf[idx] {
                        beam_buf[idx] = b;
                    }
                }
            }
        }
    }

    // Car bodies over their tight body bbox (lowest priority): paint order
    // resolves occlusion, so each car just overwrites where opaque.
    for &ci in &order[..n] {
        let c = &plan.cars[ci];
        let x0 = c.bx0.max(gx0);
        let x1 = c.bx1.min(gx1);
        let y0 = c.by0.max(gy0);
        let y1 = c.by1.min(gy1);
        for qy in y0..=y1 {
            let row = (qy - gy0) * gw;
            for qx in x0..=x1 {
                let idx = (row + (qx - gx0)) as usize;
                let qq = if c.mir { (-qx - 1, qy) } else { (qx, qy) };
                let col = car_body(ctx, qq, c.fs_c, c.ft, c.cs, c.fwd, c.mir, plan.style);
                if col >= 0 {
                    col_buf[idx] = col;
                }
            }
        }
    }

    // Pedestrians over cars: first hit wins, so paint in reverse index order.
    for pi in (0..plan.n_peds).rev() {
        let p = &plan.peds[pi];
        let x0 = p.qx0.max(gx0);
        let x1 = p.qx1.min(gx1);
        let y0 = p.qy0.max(gy0);
        let y1 = p.qy1.min(gy1);
        for qy in y0..=y1 {
            let row = (qy - gy0) * gw;
            for qx in x0..=x1 {
                let idx = (row + (qx - gx0)) as usize;
                let qq = if p.mir { (-qx - 1, qy) } else { (qx, qy) };
                let col = person(qq, p.anchor, p.ps, p.phase);
                if col >= 0 {
                    col_buf[idx] = col;
                }
            }
        }
    }

    // Signal poles over everything: first hit wins, reverse index order.
    for si in (0..plan.n_sigs).rev() {
        let s = &plan.sigs[si];
        let x0 = s.qx0.max(gx0);
        let x1 = s.qx1.min(gx1);
        let y0 = s.qy0.max(gy0);
        let y1 = s.qy1.min(gy1);
        for qy in y0..=y1 {
            let row = (qy - gy0) * gw;
            for qx in x0..=x1 {
                let idx = (row + (qx - gx0)) as usize;
                let col = signal_pole((qx, qy), s.b, s.state, s.sidewalk);
                if col >= 0 {
                    col_buf[idx] = col;
                }
            }
        }
    }
}

/// Evaluate ONLY the static road furniture drawn IN FRONT of traffic (cached once per cell).
pub fn draw_road_static_front(
    ctx: &mut DrawCtx<'_>,
    q: (i32, i32),
    ci: &CellData,
    cell: (i32, i32),
    sp: (i32, i32),
) -> i32 {
    let dir = ci.road_dir;
    let qm = (-q.0 - 1, q.1);
    if ci.bridge {
        let mir = dir == 2;
        let qq = if mir { qm } else { q };
        let col = bridge_layer(ctx, qq, ci, cell, mir, true, sp);
        if col >= 0 {
            return col;
        }
        return draw_road_sidewalk_front(ctx, qq, ci, cell, mir, sp);
    }
    if dir == 3 {
        let ctl = (ci.seg >> 16) & 3;
        if !old_style(ci.style) && ctl != 2 && (ci.sidewalk || ci.urbanity > 0.3) {
            let jc = junction_canon(cell);
            let bx1 = jc.0 + i32::from(WorldConfig::raw_avenue(cell.0));
            let bz1 = jc.1 + i32::from(WorldConfig::raw_avenue(cell.1));
            for k in 0..4 {
                let hi_x = k == 0 || k == 2;
                let hi_z = k == 0 || k == 3;
                let outer = (if hi_x { cell.0 == bx1 } else { cell.0 == jc.0 })
                    && (if hi_z { cell.1 == bz1 } else { cell.1 == jc.1 });
                if !outer {
                    continue;
                }
                let cfs = if hi_x { 0.7 } else { 7.3 };
                let cft = if hi_z { 0.7 } else { 7.3 };
                let col = stop_sign(q, fpt_i(cfs, cft));
                if col >= 0 {
                    return col;
                }
            }
        }
        return TR;
    }
    let mir = dir == 2;
    let qq = if mir { qm } else { q };
    draw_road_sidewalk_front(ctx, qq, ci, cell, mir, sp)
}

fn draw_road_sidewalk_front(
    ctx: &mut DrawCtx<'_>,
    q: (i32, i32),
    ci: &CellData,
    cell: (i32, i32),
    mir: bool,
    sp: (i32, i32),
) -> i32 {
    let seed = ctx.cfg.seed;
    let along_cell = if mir { cell.1 } else { cell.0 };
    let snow = ci.biome == B_SNOW;
    let st = ci.style;
    let ave = ci.avenue;
    let side0 = if ave {
        if ci.variant == 1 { 0.9 } else { -9.0 }
    } else {
        0.9
    };
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let hs = hsh2(cell.0, cell.1, 1401, seed);
    if ave && ci.variant == 0 && ci.sidewalk && !ci.bridge {
        if (along_cell & 1) == 0 {
            let fp0 = fpt(4.0, 0.0);
            let bp = (fp0.0.floor(), fp0.1.floor() + 1.0);
            let col = draw_tree(
                ctx,
                p,
                bp,
                median_tree_kind(st, ci.biome),
                12,
                1.0,
                ci.biome,
                hsh2(cell.0, cell.1, 3, seed),
                0,
                if st == ST_TOKYO { 0.85 } else { 0.5 },
                sp,
            );
            if col >= 0 {
                return col;
            }
        }
        for k in 0..2 {
            let fs = if (along_cell & 1) == 0 {
                if k == 0 { 1.2 } else { 6.8 }
            } else if k == 0 {
                2.2
            } else {
                5.8
            };
            let f0 = fpt(fs, 0.0);
            let col = shrub(
                p,
                (f0.0, f0.1 + 2.0),
                2.1,
                if st == ST_PERSIA { R_GRASSDRY } else { R_PINE },
                snow,
            );
            if col >= 0 {
                return col;
            }
        }
    }
    if ci.sidewalk && side0 > 0.0 {
        if (along_cell & 1) == 0 {
            let col = street_lamp(ctx, q, fpt_i(4.0, side0 - 0.2), st, 1, hs);
            if col >= 0 {
                return col;
            }
        }
        if (hs & 3) != 0 {
            let kind = decor_kind(st, hs >> 2);
            if !(kind == 4 && (ci.seg & 31) < 2) {
                let col = street_decor(
                    ctx,
                    q,
                    fpt_i(if (hs & 4) != 0 { 1.6 } else { 6.4 }, side0 - 0.3),
                    kind,
                    st,
                    hs >> 8,
                    snow,
                    mir,
                    sp,
                );
                if col >= 0 {
                    return col;
                }
            }
        }
        if st == ST_TOKYO || st == ST_JPRURAL {
            let col = wires(q, side0 - 0.2, 15);
            if col >= 0 {
                return col;
            }
        }
    }
    TR
}

/// Evaluate ONLY the static road furniture drawn BEHIND traffic (cached once per cell).
pub fn draw_road_static_back(
    ctx: &mut DrawCtx<'_>,
    q: (i32, i32),
    ci: &CellData,
    cell: (i32, i32),
    sp: (i32, i32),
) -> i32 {
    let dir = ci.road_dir;
    if !ci.bridge && dir == 3 {
        return TR;
    }
    let mir = dir == 2;
    let qq = if mir { (-q.0 - 1, q.1) } else { q };
    let seed = ctx.cfg.seed;
    let along_cell = if mir { cell.1 } else { cell.0 };
    let snow = ci.biome == B_SNOW;
    let st = ci.style;
    let ave = ci.avenue;
    let side1 = if ave {
        if ci.variant == 0 { 7.1 } else { -9.0 }
    } else {
        7.1
    };
    let hs = hsh2(cell.0, cell.1, 1401, seed);
    if ci.sidewalk && side1 > 0.0 {
        if (along_cell & 1) == 1 {
            let col = street_lamp(ctx, qq, fpt_i(4.0, side1 + 0.2), st, -1, hs);
            if col >= 0 {
                return col;
            }
        }
        if (hs & 0x300) != 0 {
            let kind = decor_kind(st, hs >> 10);
            if kind != 4 {
                let col = street_decor(
                    ctx,
                    qq,
                    fpt_i(if (hs & 0x400) != 0 { 1.6 } else { 6.4 }, side1 + 0.3),
                    kind,
                    st,
                    hs >> 12,
                    snow,
                    mir,
                    sp,
                );
                if col >= 0 {
                    return col;
                }
            }
        }
        if (st == ST_TOKYO || st == ST_JPRURAL) && ave {
            let col = wires(qq, side1 + 0.2, 15);
            if col >= 0 {
                return col;
            }
        }
    }
    if ci.bridge {
        return bridge_layer(ctx, qq, ci, cell, mir, false, sp);
    }
    TR
}
