//! 1:1 port of `sprites_tree` and `sprites_nature` from `像素城节拍.html`.
//!
//! Covers all 16 procedural tree species (with wind sway and seasonal leaf
//! palettes), flower beds, parks (fountains, statues, gazebos, benches, lamps),
//! farm fields, water-edge reeds, cemeteries, sports grounds, playgrounds, and
//! rice paddies.

use std::f32::consts::TAU;

use super::palette::*;
use super::sprites_core::*;
use super::world::*;

#[inline]
fn fract_glsl(x: f32) -> f32 {
    x - x.floor()
}

#[inline]
fn fpt_i(fs: f32, ft: f32) -> (i32, i32) {
    let v = fpt(fs, ft);
    (v.0 as i32, v.1 as i32)
}

// ---------------------------------------------------------------- sprites_tree.glsl

fn leaf_ramp(biome: u8, s: u32, slot: u32, season: f32) -> usize {
    let r = sr(s, 200 + slot);
    if biome == B_SNOW {
        return R_PINE;
    }
    if biome == B_SAND {
        return if r < 0.7 { R_LEAF } else { R_GRASSDRY };
    }
    if season > 0.70 && r < 0.75 {
        return if r < 0.4 { R_AUTUMN } else { R_YELLOW };
    }
    if season < 0.28 && r < 0.65 {
        return R_BLOSSOM;
    }
    if biome == B_MUD {
        return if r < 0.5 { R_LEAF } else { R_PINE };
    }
    if r < 0.08 { R_AUTUMN } else { R_LEAF }
}

/// Draw a single parametric tree (16 species) at base point `bp`.
#[allow(clippy::too_many_arguments)]
pub fn draw_tree(
    ctx: &DrawCtx<'_>,
    mut p: (f32, f32),
    bp: (f32, f32),
    mut kind: u8,
    ht: i32,
    g: f32,
    biome: u8,
    s: u32,
    slot: u32,
    season: f32,
    sp: (i32, i32),
) -> i32 {
    if g <= 0.03 {
        return TR;
    }
    let h = ht as f32 * g;
    let mut d = (p.0 - bp.0, p.1 - bp.1);
    if d.0.abs() > h * 0.85 + 4.0 || d.1 < -1.0 || d.1 > h + 3.0 {
        return TR;
    }
    let mut ramp = leaf_ramp(biome, s, slot, season);
    let snow = biome == B_SNOW;
    let ph = u01(pcg(s.wrapping_add(slot.wrapping_mul(7)))) * TAU;
    // breeze: the crown sways in whole pixels, more toward the top, never the trunk foot
    if ctx.wind > 0.0 {
        let sw = (ctx.wall * 1.7 + ph + bp.0 * 0.13).sin() * 0.65
            + (ctx.wall * 4.1 + ph * 2.0).sin() * 0.25;
        let hf = ((d.1 - h * 0.35) / (h * 0.65)).clamp(0.0, 1.0);
        let off = (sw * hf * 1.6 + 0.5).floor();
        p.0 -= off;
        d.0 -= off;
    }
    if kind == T_SAKURA {
        kind = T_ROUND;
        ramp = R_BLOSSOM;
    }
    if kind == T_GINKGO {
        kind = T_ROUND;
        ramp = if season > 0.5 { R_YELLOW } else { R_LEAF };
    }
    if kind == T_CYPRESS {
        // tall dark flame
        let w = h * 0.16 * ((d.1 / h).clamp(0.0, 1.0) * 3.0).sin() + 0.6;
        if d.1 > 1.5 && d.1 < h && d.0.abs() < w {
            let edge = d.0.abs() > w - 1.0;
            if snow && d.0 < 0.0 && edge {
                return p_col(R_SNOW, 4);
            }
            let mut sh = if edge {
                if d.0 < 0.0 { 1 } else { 0 }
            } else if d.0 < 0.0 {
                3
            } else {
                2
            };
            if (((p.1 as i32) + (p.0 as i32)) & 3) == 0 && !edge {
                sh = (sh - 1).max(0);
            }
            return p_col(R_PINE, sh);
        }
        if d.0 >= -0.5 && d.0 < 0.5 && d.1 >= 0.0 && d.1 < 2.0 {
            return p_col(R_WOOD, 1);
        }
        return TR;
    }
    if kind == T_ACACIA {
        // thin forked trunk, wide flat umbrella crown
        let cy = h * 0.78;
        let cd = (d.0 / (h * 0.72), (d.1 - cy) / (h * 0.16));
        let l = cd.0 * cd.0 + cd.1 * cd.1;
        if l < 1.0 && d.1 > cy - h * 0.06 {
            if l > 0.72 && cd.1 < 0.0 {
                return p_col(R_PINE, 1);
            }
            return p_col(R_GRASSDRY, if cd.1 > 0.3 { 3 } else { 2 });
        }
        if d.1 >= 0.0 && d.1 < cy {
            let t = d.1 / cy;
            let x1 = t * t * h * 0.25;
            let x2 = -t * t * h * 0.18;
            if (d.0 - if t > 0.45 { x1 } else { 0.0 }).abs() < 0.8
                || (t > 0.45 && (d.0 - x2).abs() < 0.7)
            {
                return p_col(R_WOOD, 1);
            }
        }
        return TR;
    }
    if kind == T_BAOBAB {
        // swollen bottle trunk, stubby branches, small crown tufts
        let t = (d.1 / (h * 0.7)).clamp(0.0, 1.0);
        let w = h * (0.20 - 0.08 * t * t);
        if d.1 >= 0.0 && d.1 < h * 0.7 && d.0.abs() < w {
            return p_col(
                R_STONE,
                if d.0 < -w * 0.3 {
                    3
                } else if d.0 < w * 0.4 {
                    2
                } else {
                    1
                },
            );
        }
        for k in 0..4 {
            let a = -1.1 + k as f32 * 0.73;
            let b0 = (bp.0, bp.1 + h * 0.68);
            let b1 = (b0.0 + a.sin() * h * 0.3, b0.1 + a.cos() * 0.8 * h * 0.3);
            if seg_d(p, b0, b1) < 0.8 {
                return p_col(R_STONE, 2);
            }
            if (p.0 - b1.0).hypot(p.1 - b1.1) < 2.2 {
                return p_col(R_LEAF, if p.1 > b1.1 { 3 } else { 1 });
            }
        }
        return TR;
    }
    if kind == T_BAMBOO {
        for k in 0..5 {
            let kf = k as f32;
            let x = (kf - 2.0) * 1.6 + (ph + kf).sin() * 0.4;
            let bh = h * (0.75 + 0.25 * fract_glsl(kf * 0.61 + ph));
            let lean = (d.1 / h) * (kf - 2.0) * 0.6;
            if (d.0 - x - lean).abs() < 0.55 && d.1 >= 0.0 && d.1 < bh {
                return if (d.1 as i32) % 4 == 0 {
                    p_col(R_BAMBOO, 1)
                } else {
                    p_col(R_BAMBOO, if k < 2 { 3 } else { 2 })
                };
            }
            let tip = (bp.0 + x + (kf - 2.0) * 0.6, bp.1 + bh);
            let dd = (p.0 - tip.0, p.1 - tip.1);
            if dd.1 < 0.5
                && dd.1 > -3.0
                && (dd.0 + dd.1 * 0.8 * if k < 2 { 1.0 } else { -1.0 }).abs() < 1.6
            {
                return p_col(R_LEAF, if dd.1 > -1.5 { 3 } else { 2 });
            }
        }
        return TR;
    }
    if kind == T_PINEJ {
        // Japanese pine: leaning trunk, flat cloud pads
        let lean = (if (s & 1) == 0 { 1.0 } else { -1.0 }) * h * 0.25;
        let t = (d.1 / h).clamp(0.0, 1.0);
        let tx = lean * t * (2.0 - t);
        for k in 0..3 {
            let kf = k as f32;
            let py = h * (0.45 + 0.24 * kf);
            let px = lean * (py / h) * (2.0 - py / h)
                + (if k == 1 { -2.0 } else { 1.5 }) * (if lean > 0.0 { 1.0 } else { -1.0 });
            let pc = (
                (d.0 - px) / (h * (0.42 - 0.08 * kf)),
                (d.1 - py) / (h * 0.11),
            );
            let l = pc.0 * pc.0 + pc.1 * pc.1;
            if l < 1.0 {
                if snow && pc.1 > 0.1 {
                    return p_col(R_SNOW, 4);
                }
                return p_col(
                    R_PINE,
                    if pc.1 > 0.25 {
                        3
                    } else if l > 0.7 {
                        0
                    } else {
                        1
                    },
                );
            }
        }
        if (d.0 - tx).abs() < 0.9 && d.1 >= 0.0 && d.1 < h * 0.85 {
            return p_col(R_WOOD, if d.0 < tx { 1 } else { 0 });
        }
        return TR;
    }
    if kind == T_XFIR {
        // decorated fir with blinking bulbs and a star
        if d.0.hypot(d.1 - (h + 0.5)) < 1.3 {
            return p_col(R_GOLD, 4);
        }
        let w = (1.0 - d.1 / h) * h * 0.34;
        if d.1 > 1.0 && d.1 < h && d.0.abs() < w {
            let hh = pcg(hsh2(p.0.floor() as i32, p.1.floor() as i32, 1701, ctx.cfg.seed) ^ s);
            if (hh & 7) == 0 {
                let lc = (hh >> 3) & 3;
                let on = fract_glsl(ctx.wall * 1.3 + ((hh >> 5) & 7) as f32 * 0.19) < 0.65;
                let lr = match lc {
                    0 => R_SIGR,
                    1 => R_LIGHT,
                    2 => R_NEONC,
                    _ => R_NEONG,
                };
                return p_col(lr, if on { 4 } else { 2 });
            }
            if snow && d.0 < 0.0 && d.0.abs() > w - 1.2 {
                return p_col(R_SNOW, 4);
            }
            return p_col(R_PINE, if d.0 < -w * 0.2 { 3 } else { 2 });
        }
        if d.0.abs() < 0.8 && d.1 >= 0.0 && d.1 <= 1.0 {
            return p_col(R_WOOD, 1);
        }
        return TR;
    }
    if kind == T_NEON {
        // holographic tree: glowing outline crown with scan lines
        let cd = (d.0 / (h * 0.34), (d.1 - h * 0.62) / (h * 0.36));
        let l = cd.0.hypot(cd.1);
        let nr = if (s & 1) != 0 { R_NEONC } else { R_NEON };
        if (l - 1.0).abs() < 0.12 {
            return p_col(nr, 4);
        }
        if l < 1.0 && ((p.1 as i32) + (ctx.wall * 1.5) as i32) % 3 == 0 {
            return p_col(nr, 2);
        }
        if d.0.abs() < 0.8 && d.1 >= 0.0 && d.1 < h * 0.3 {
            return p_col(R_CYBER, 1);
        }
        return TR;
    }
    if kind == T_ROUND || kind == T_WILLOW || kind == T_BIRCH {
        let trunk_h = h * if kind == T_BIRCH { 0.42 } else { 0.32 };
        let cr = h * if kind == T_BIRCH { 0.27 } else { 0.34 };
        let c0 = (bp.0, bp.1 + trunk_h + cr * 0.9);
        let c1 = (c0.0 - cr * 0.55, c0.1 - cr * 0.30);
        let c2 = (c0.0 + cr * 0.55, c0.1 - cr * 0.22);
        let (r1, r2) = if kind == T_BIRCH {
            (cr * 0.55, 0.0)
        } else {
            (cr * 0.68, cr * 0.64)
        };
        let (in_c, n) = blob(p, c0, cr, c1, r1, c2, r2, ph);
        if kind == T_WILLOW && !in_c {
            // hanging strands
            let dx = p.0 - c0.0;
            let fpx = p.0.floor() as i32;
            if dx.abs() < cr * 1.05 && p.1 < c0.1 && (fpx & 1) == 0 {
                let len = cr * 0.9 + u01(pcg((fpx.wrapping_add(977) as u32) ^ s)) * cr * 0.8;
                if p.1 > c0.1 - cr * 0.2 - len {
                    return p_col(ramp, if (p.1 as i32) % 3 == 0 { 3 } else { 2 });
                }
            }
        }
        if in_c {
            if kind == T_BIRCH && pr(sp.0, sp.1, 31) < 0.10 {
                return TR;
            }
            // outline: near the union boundary (cheap: recheck slightly shrunken blob)
            let (core, _) = blob(
                p,
                c0,
                cr - 1.0,
                c1,
                (r1 - 1.0).max(0.0),
                c2,
                if r2 > 0.0 { (r2 - 1.0).max(0.01) } else { 0.0 },
                ph,
            );
            if !core {
                return p_col(ramp, if n.1 < 0.15 || n.0 > 0.25 { 0 } else { 1 });
            }
            let mut sh = ball_shade(n, sp);
            let hh = pr(sp.0, sp.1, 77);
            if sh >= 3 && hh < 0.12 {
                sh = 4;
            }
            if sh <= 2 && hh < 0.10 {
                sh = (sh - 1).max(0);
            }
            if snow && n.1 > 0.2 && sh >= 3 {
                return p_col(R_SNOW, sh);
            }
            if ramp == R_BLOSSOM && hh > 0.93 {
                return p_col(R_WHITE, 4);
            }
            return p_col(ramp, sh);
        }
        // trunk
        if kind == T_BIRCH {
            if d.0 >= -1.0 && d.0 < 0.0 && d.1 >= 0.0 && d.1 < trunk_h + 2.0 {
                return if (d.1 as i32) % 3 == 1 {
                    p_col(R_OUT, 1)
                } else {
                    p_col(R_WHITE, 3)
                };
            }
        } else if d.0 >= -1.0 && d.0 < 1.0 && d.1 >= 0.0 && d.1 < trunk_h + 2.0 {
            return p_col(R_WOOD, if d.0 < 0.0 { 2 } else { 0 });
        }
        return TR;
    }
    if kind == T_CONE {
        let trunk_h = (h * 0.12).max(1.5);
        let n_t = if h > 18.0 { 4 } else { 3 };
        let w_max = h * 0.30;
        let step = (h - trunk_h) / (n_t as f32 * 0.82 + 0.5);
        for k in (0..4).rev() {
            if k >= n_t {
                continue;
            }
            let kf = k as f32;
            let by = bp.1 + trunk_h + kf * step * 0.82;
            let th = step * 1.45;
            let hw = w_max * (1.0 - kf * 0.22) + 0.5;
            let dy = p.1 - by;
            if dy < 0.0 || dy > th {
                continue;
            }
            let w = hw * (1.0 - dy / th);
            let dx = p.0 - bp.0;
            if dx.abs() > w {
                continue;
            }
            let edge = dx.abs() > w - 1.0;
            let fpx = p.0.floor() as i32;
            if dy < 1.0 {
                return p_col(ramp, if (fpx & 1) == 0 { 0 } else { 1 });
            }
            if snow && ((edge && dx < 0.0) || (dy < 2.0 && (fpx & 1) == 1)) {
                return p_col(R_SNOW, if dx < 0.0 { 4 } else { 3 });
            }
            if edge {
                return p_col(ramp, if dx < 0.0 { 1 } else { 0 });
            }
            let mut sh = if dx < -w * 0.15 {
                3
            } else if dx < w * 0.35 {
                2
            } else {
                1
            };
            if pr(sp.0, sp.1, 78) < 0.08 {
                sh = (sh + 1).min(4);
            }
            return p_col(ramp, sh);
        }
        if d.0 >= -1.0 && d.0 < 1.0 && d.1 >= 0.0 && d.1 < trunk_h + 1.0 {
            return p_col(R_WOOD, if d.0 < 0.0 { 1 } else { 0 });
        }
        return TR;
    }
    if kind == T_PALM {
        let lean = (u01(pcg(s.wrapping_add(5).wrapping_add(slot))) - 0.5) * 5.0;
        let top = (bp.0 + lean, bp.1 + h);
        // fronds
        for k in 0..6 {
            let a = k as f32 * 1.047 + ph;
            let dir = (a.cos(), 0.5 * a.sin());
            let len = 5.0 + 1.0 * (a * 3.0).sin();
            let q0 = top;
            let q1 = (top.0 + dir.0 * len * 0.4, top.1 + dir.1 * len * 0.4 + 1.4);
            let q2 = (top.0 + dir.0 * len * 0.75, top.1 + dir.1 * len * 0.75 + 0.6);
            let q3 = (top.0 + dir.0 * len, top.1 + dir.1 * len - 1.4);
            let d1 = seg_d(p, q0, q1);
            let d2 = seg_d(p, q1, q2);
            let d3 = seg_d(p, q2, q3);
            let dd = (d1 - 0.35).min((d2 - 0.15).min(d3));
            if dd < 0.7 {
                let far = (p.0 - top.0).hypot(p.1 - top.1) / len;
                return p_col(
                    ramp,
                    if d1 < d3 && p.1 >= top.1 {
                        3
                    } else if far > 0.75 {
                        1
                    } else {
                        2
                    },
                );
            }
        }
        if (p.0 - top.0).hypot(p.1 - top.1 + 1.0) < 1.3 {
            return p_col(R_WOOD, 0);
        }
        let t = (d.1 / h).clamp(0.0, 1.0);
        let x = bp.0 + lean * t * t;
        if p.0 >= x - 1.0 && p.0 < x + 1.0 && d.1 >= 0.0 && d.1 < h {
            return p_col(
                R_THATCH,
                if (d.1 as i32) % 2 == 0 {
                    1
                } else if p.0 < x {
                    3
                } else {
                    2
                },
            );
        }
        return TR;
    }
    if kind == T_BUSH {
        let r = (h * 0.55).max(2.0);
        let c = (bp.0, bp.1 + r * 0.75);
        let (hit, n) = blob(
            p,
            c,
            r,
            (c.0 - r * 0.6, c.1 - r * 0.2),
            r * 0.7,
            (c.0 + r * 0.6, c.1 - r * 0.25),
            r * 0.65,
            ph,
        );
        if hit {
            let sh = ball_shade(n, sp);
            if (s & 3) == 1 && pr(sp.0, sp.1, 79) < 0.18 && sh >= 2 {
                return p_col(R_FRED, 3);
            }
            if snow && n.1 > 0.1 {
                return p_col(R_SNOW, sh);
            }
            return p_col(ramp, sh);
        }
        return TR;
    }
    if kind == T_CACTUS {
        let dx = p.0 - bp.0;
        // trunk 3px
        if d.1 >= 0.0 && d.1 < h && (-1.5..1.5).contains(&dx) {
            if d.1 > h - 1.0 && dx.abs() > 1.0 {
                return TR;
            }
            return p_col(
                R_PINE,
                if dx < -0.5 {
                    3
                } else if dx < 0.5 {
                    2
                } else {
                    1
                },
            );
        }
        let ay = h * 0.42;
        let ay2 = h * 0.55;
        if d.1 >= ay && d.1 < ay + 2.0 && (-4.5..-1.5).contains(&dx) {
            return p_col(R_PINE, 2);
        }
        if d.1 >= ay && d.1 < ay + h * 0.32 && (-4.5..-2.5).contains(&dx) {
            return p_col(R_PINE, if dx < -3.5 { 3 } else { 2 });
        }
        if d.1 >= ay2 && d.1 < ay2 + 2.0 && (1.5..4.0).contains(&dx) {
            return p_col(R_PINE, 1);
        }
        if d.1 >= ay2 && d.1 < ay2 + h * 0.22 && (2.0..4.0).contains(&dx) {
            return p_col(R_PINE, 1);
        }
        return TR;
    }
    TR
}

// ---------------------------------------------------------------- sprites_nature.glsl

/// Slot positions inside a cell (steps).
#[inline]
fn slot_pos(k: usize) -> (f32, f32) {
    const XS: [i32; 7] = [4, 12, 5, 11, 8, 6, 10];
    const YS: [i32; 7] = [4, 5, 12, 11, 8, 9, 6];
    (XS[k] as f32 * 0.5, YS[k] as f32 * 0.5)
}

/// Draw a grove of 1..=`n_max` trees sorted front-to-back in a cell.
#[allow(clippy::too_many_arguments)]
pub fn draw_trees(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    biome: u8,
    g: f32,
    season: f32,
    n_max: usize,
    sp: (i32, i32),
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let n = 1 + si(s, 210, n_max);
    let start = si(s, 211, 7);
    // collect and draw front-to-back (smaller fs+ft first)
    let mut idx = [0usize; 4];
    let mut key = [0.0f32; 4];
    for k in 0..4 {
        let sl = (start + k * 3) % 7;
        let spos = slot_pos(sl);
        idx[k] = sl;
        key[k] = if k < n { spos.0 + spos.1 } else { 99.0 };
    }
    for a in 0..3 {
        for b in 0..(3 - a) {
            if key[b] > key[b + 1] {
                key.swap(b, b + 1);
                idx.swap(b, b + 1);
            }
        }
    }
    for k in 0..4 {
        if key[k] > 50.0 {
            break;
        }
        let spos = slot_pos(idx[k]);
        let jit = (
            (si(s, 220 + k as u32, 3) as i32 - 1) as f32 * 0.5,
            (si(s, 230 + k as u32, 3) as i32 - 1) as f32 * 0.5,
        );
        let bp_raw = fpt(spos.0 + jit.0, spos.1 + jit.1);
        let bp = (bp_raw.0.floor(), bp_raw.1.floor());
        let slot = idx[k] as u32;
        let kind = tree_kind(s, biome, ctx.g_tree_style, slot);
        let ht = tree_height(kind, s, slot);
        let gg = (g * (1.0 + 0.15 * k as f32) - 0.15 * k as f32).clamp(0.0, 1.2);
        let c = draw_tree(ctx, p, bp, kind, ht, gg, biome, s, slot, season, sp);
        if c >= 0 {
            return c;
        }
    }
    TR
}

// ---------------------------------------------------------------- flowers (sprites in beds)

fn flower_at(q: (i32, i32), o: (f32, f32), species: usize, bloom: f32) -> i32 {
    // small parametric flower: stem height, head shape, colour
    let p = (q.0 as f32 + 0.5 - o.0, q.1 as f32 + 0.5 - o.1);
    const COLS: [usize; 5] = [R_FRED, R_FYEL, R_FVIO, R_FBLU, R_WHITE];
    let c = COLS[species % 5];
    let form = (species / 5) % 3;
    let stem = if form == 2 { 5.0 } else { 3.0 };
    if p.0 >= 0.0 && p.0 < 1.0 && p.1 >= 0.0 && p.1 < stem {
        return p_col(R_LEAF, 1);
    }
    if bloom < 0.5 {
        return TR;
    }
    if form == 0 {
        if p.0 >= 0.0 && p.0 < 1.0 && p.1 >= stem && p.1 < stem + 1.0 {
            return p_col(c, 3);
        }
    } else if form == 1 {
        if (p.0 - 0.5).abs() < 1.6 && p.1 >= stem && p.1 < stem + 1.0 {
            return p_col(c, if (p.0 - 0.5).abs() < 0.6 { 4 } else { 2 });
        }
        if p.0 >= 0.0 && p.0 < 1.0 && p.1 >= stem + 1.0 && p.1 < stem + 2.0 {
            return p_col(c, 3);
        }
    } else {
        // sunflower
        let dist = (p.0 - 0.5).hypot(p.1 - (stem + 1.5));
        if dist < 1.7 {
            return if dist < 0.8 {
                p_col(R_WOOD, 0)
            } else {
                p_col(R_FYEL, 3)
            };
        }
    }
    TR
}

#[allow(clippy::too_many_arguments)]
fn flower_bed(
    q: (i32, i32),
    a: (i32, i32),
    l: i32,
    r: i32,
    s: u32,
    bloom: f32,
    sp: (i32, i32),
    snow: bool,
) -> i32 {
    let qq = (q.0 - a.0, q.1 - a.1);
    // flowers on top of a 2px raised bed (winter: the bed sleeps under snow)
    let species = si(s, 240, 15);
    if !snow {
        for k in 0..6 {
            let fs = 0.8 + (k % 3) as f32 * (l as f32 - 1.6) * 0.5;
            let ft = 0.8 + (k / 3) as f32 * (r as f32 - 1.6);
            let fp = fpt(fs, ft);
            let o = (fp.0, fp.1 + 2.0);
            let c = flower_at(qq, o, species + (k & 1) * 5, bloom);
            if c >= 0 {
                return c;
            }
        }
    }
    let (f, fc) = i_box(qq.0, qq.1, l, r, 2);
    if f == F_TOP {
        return if snow {
            p_col(R_SNOW, 4)
        } else {
            p_col(R_MUD, if pr(sp.0, sp.1, 241) < 0.3 { 1 } else { 2 })
        };
    }
    if f != F_NONE {
        return shade_box(f, fc, l, r, R_STONE);
    }
    TR
}

// ---------------------------------------------------------------- landscape pieces

fn bench(q: (i32, i32), a: (i32, i32)) -> i32 {
    let (f, _fc) = i_box(q.0 - a.0, q.1 - a.1 - 1, 2, 1, 1);
    if f != F_NONE {
        return p_col(R_WOOD, if f == F_TOP { 3 } else { 1 });
    }
    let r = (q.0 - a.0, q.1 - a.1);
    if r.1 == 3 && r.0 >= -4 && r.0 <= -1 {
        return p_col(R_WOOD, 2);
    }
    if r.1 == 0 && (r.0 == -4 || r.0 == 1) {
        return p_col(R_OUT, 1);
    }
    TR
}

fn lamp(ctx: &DrawCtx<'_>, q: (i32, i32), base: (i32, i32), h: i32) -> i32 {
    let r = (q.0 - base.0, q.1 - base.1);
    if r.0 == 0 && r.1 >= 0 && r.1 < h {
        return p_col(R_OUT, if r.1 < 2 { 1 } else { 2 });
    }
    if r.1 == h && (r.0 == 0 || r.0 == -1) {
        return if ctx.night > 0.35 {
            p_col(R_LIGHT, 4)
        } else {
            p_col(R_METAL, 3)
        };
    }
    if r.1 == h + 1 && r.0 == 0 {
        return p_col(R_OUT, 2);
    }
    TR
}

fn fountain(ctx: &DrawCtx<'_>, q: (i32, i32), s: u32) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let c = (0.0f32, 8.0f32);
    let jet_h = 5.0 + 11.0 * ctx.bass;
    // spray droplets
    for k in 0..6 {
        let ph = fract_glsl(ctx.wall * 0.9 + k as f32 / 6.0);
        let ang = k as f32 * 1.05 + (s & 7) as f32;
        let dpos = (
            c.0 + ang.cos() * 6.0 * ph,
            c.1 + jet_h * (1.0 - ph * ph) * 0.9 + 1.0 + ang.sin() * 2.0 * ph,
        );
        if (p.0 - dpos.0).abs() < 0.6 && (p.1 - dpos.1).abs() < 0.6 {
            return p_col(R_ICE, 4);
        }
    }
    if (p.0 - c.0).abs() < 1.0 && p.1 > c.1 && p.1 < c.1 + jet_h {
        return p_col(R_ICE, if p.0 < c.0 { 4 } else { 3 });
    }
    // pedestal
    let (cf, nx, _hy) = i_cyl(p, c, 1.6, 4.0);
    if cf != 0 {
        return p_col(R_STONE, cyl_shade(nx));
    }
    // basin: ring wall 2px high, water inside
    let dc = (p.0 - c.0, p.1 - c.1);
    let rr = (dc.0 / 11.0).hypot(dc.1 / 5.5);
    let rt = (dc.0 / 11.0).hypot((dc.1 - 2.0) / 5.5);
    if rt <= 1.0 && rt > 0.82 {
        return p_col(R_STONE, if dc.1 > 2.0 { 3 } else { 4 });
    }
    if rt <= 0.82 {
        let w = (dc.0.hypot(dc.1 * 2.0) * 1.3 - ctx.wall * 5.0).sin();
        return p_col(
            R_WATER,
            if w > 0.6 {
                4
            } else if w > -0.2 {
                3
            } else {
                2
            },
        );
    }
    if rr <= 1.0 && dc.1 < 2.0 {
        return p_col(R_STONE, 2);
    }
    TR
}

fn statue(q: (i32, i32), s: u32, sp: (i32, i32)) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let a = fpt_i(2.0, 2.0);
    let (f, fc) = i_box(q.0 - a.0, q.1 - a.1, 4, 4, 6);
    if f != F_NONE {
        return shade_box(f, fc, 4, 4, R_STONE);
    }
    let mat = if (s & 1) == 0 { R_COPPER } else { R_MARBLE };
    let fp2 = fpt(2.0, 2.0);
    let b = (a.0 as f32 + fp2.0, a.1 as f32 + fp2.1 + 6.0);
    let d = (p.0 - b.0, p.1 - b.1);
    let form = si(s, 250, 3);
    if form == 0 {
        // figure with raised arm
        if d.0.hypot(d.1 - 10.5) < 1.6 {
            return p_col(mat, if d.0 < 0.0 { 4 } else { 2 });
        }
        if d.1 >= 0.0 && d.1 < 9.0 && d.0.abs() < 1.6 - d.1 * 0.05 {
            return p_col(mat, if d.0 < -0.3 { 3 } else { 1 });
        }
        if d.0 >= 1.0 && d.0 < 2.0 && d.1 >= 7.0 && d.1 < 14.0 {
            return p_col(mat, 2);
        }
        if d.0 >= 1.0 && d.0 < 2.0 && d.1 >= 14.0 && d.1 < 16.0 {
            return p_col(R_GOLD, 4);
        }
    } else if form == 1 {
        // sphere on a needle
        let n = (d.0 / 4.0, (d.1 - 9.0) / 4.0);
        if n.0 * n.0 + n.1 * n.1 < 1.0 {
            return p_col(mat, ball_shade(n, sp));
        }
        if d.0.abs() < 0.6 && d.1 >= 0.0 && d.1 < 6.0 {
            return p_col(mat, 1);
        }
    } else {
        // torus sculpture
        let n = (d.0 / 5.0, (d.1 - 7.0) / 6.0);
        let l = n.0.hypot(n.1);
        if l < 1.0 && l > 0.55 {
            return p_col(
                mat,
                if n.0 < -0.2 {
                    4
                } else if n.0 < 0.3 {
                    3
                } else {
                    1
                },
            );
        }
    }
    TR
}

fn gazebo(q: (i32, i32), s: u32) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let a = fpt_i(1.0, 1.0);
    let rc = shade_roof(
        (q.0 - a.0, q.1 - a.1 - 2),
        6,
        6,
        7,
        6,
        RF_HIP as i32,
        if (s & 1) == 0 { R_ROOFR } else { R_COPPER },
        R_WHITE,
        false,
    );
    if rc >= 0 {
        return rc;
    }
    for k in 0..3 {
        let pk = match k {
            0 => fpt(1.3, 1.3),
            1 => fpt(6.7, 1.3),
            _ => fpt(1.3, 6.7),
        };
        if (p.0 - pk.0).abs() < 0.6 && p.1 > pk.1 + 2.0 && p.1 < pk.1 + 9.0 {
            return p_col(R_WHITE, 3);
        }
    }
    let (f, fc) = i_box(q.0 - a.0, q.1 - a.1, 6, 6, 2);
    if f != F_NONE {
        return shade_box(f, fc, 6, 6, R_WOOD);
    }
    TR
}

/// Draw a park cell (fountain/statue/gazebo plaza centerpiece or flower beds/benches/trees).
#[allow(clippy::too_many_arguments)]
pub fn draw_park(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    variant: u8,
    biome: u8,
    g: f32,
    season: f32,
    sp: (i32, i32),
) -> i32 {
    if g <= 0.03 {
        return TR;
    }
    if variant == 1 {
        let k = si(s, 260, 4);
        if k == 0 || k == 3 {
            return fountain(ctx, q, s);
        }
        if k == 1 {
            return statue(q, s, sp);
        }
        return gazebo(q, s);
    }
    let mode = si(s, 261, 4);
    if mode == 0 {
        let c = flower_bed(q, fpt_i(1.0, 1.0), 6, 2, s, g, sp, biome == B_SNOW);
        if c >= 0 {
            return c;
        }
        let c = draw_trees(ctx, q, s, biome, g, season, 1, sp);
        if c >= 0 {
            return c;
        }
    } else if mode == 1 {
        let c = bench(q, fpt_i(2.0, 1.0));
        if c >= 0 {
            return c;
        }
        let c = lamp(ctx, q, fpt_i(1.0, 5.0), 8);
        if c >= 0 {
            return c;
        }
        let c = draw_trees(ctx, q, s, biome, g, season, 2, sp);
        if c >= 0 {
            return c;
        }
    } else {
        let c = draw_trees(ctx, q, s, biome, g, season, 3, sp);
        if c >= 0 {
            return c;
        }
    }
    TR
}

// ---------------------------------------------------------------- field props

/// Draw agricultural field props (haystacks or round hay bales).
pub fn draw_field(q: (i32, i32), s: u32, _biome: u8, g: f32, sp: (i32, i32)) -> i32 {
    if g <= 0.03 {
        return TR;
    }
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let k = si(s, 270, 4);
    if k == 0 {
        // haystacks
        for i in 0..2 {
            let c = fpt(2.5 + i as f32 * 3.0, 3.0 + i as f32);
            let n = ((p.0 - c.0) / 3.0, (p.1 - c.1 - 1.0) / 3.5);
            if n.1 > -0.3 && n.0 * n.0 + n.1 * n.1 < 1.0 {
                return p_col(R_THATCH, ball_shade(n, sp));
            }
        }
    } else if k == 2 {
        // round hay bales lying in a row
        for i in 0..3 {
            let c = fpt(2.0 + i as f32 * 2.2, 4.5);
            let n = ((p.0 - c.0) / 1.9, (p.1 - c.1 - 1.5) / 1.6);
            if n.0 * n.0 + n.1 * n.1 < 1.0 {
                return p_col(
                    R_THATCH,
                    if n.0 < -0.2 {
                        4
                    } else if n.1 > 0.3 {
                        3
                    } else {
                        2
                    },
                );
            }
        }
    }
    TR
}

// ---------------------------------------------------------------- reeds (water edge)

/// Draw swaying water-edge reeds standing on the sunken stream bank.
pub fn draw_reeds(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    cell: (i32, i32),
    biome: u8,
    g: f32,
    _sp: (i32, i32),
) -> i32 {
    if g <= 0.03 || biome == B_SNOW {
        return TR;
    }
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    for k in 0..2 {
        let st = (
            1.5 + 5.0 * sr(s, 280 + k as u32),
            1.5 + 5.0 * sr(s, 290 + k as u32),
        );
        let wp = (
            cell.0 as f32 + 1.0 - st.0 / 8.0,
            cell.1 as f32 + 1.0 - st.1 / 8.0,
        );
        let sq = ctx.cfg.stream_query(wp.0, wp.1);
        if sq.sd < -0.16 || sq.sd > 0.04 {
            continue;
        }
        let fb = fpt(st.0, st.1);
        let b = (fb.0.floor(), fb.1.floor() - 5.0); // stands on the sunken water
        for i in 0..5 {
            let x = b.0 + i as f32 - 2.0;
            let hgt = 4.0 + ((i * 7 + (s & 7) as i32) % 4) as f32;
            let sway = if (ctx.wall * 2.0 + i as f32).sin() > 0.6 && p.1 > b.1 + hgt - 1.0 {
                1.0
            } else {
                0.0
            };
            if p.0 >= x + sway && p.0 < x + sway + 1.0 && p.1 >= b.1 && p.1 < b.1 + hgt {
                if (i & 1) == 0 && p.1 >= b.1 + hgt - 2.0 {
                    return p_col(R_WOOD, 1);
                }
                return p_col(
                    if biome == B_SAND { R_GRASSDRY } else { R_LEAF },
                    if (i & 1) == 0 { 2 } else { 3 },
                );
            }
        }
    }
    TR
}

// ---------------------------------------------------------------- cemetery plot

/// Draw a cemetery plot: culturally-styled headstones, pillars, crosses, and flowers.
pub fn draw_cemetery(q: (i32, i32), s: u32, biome: u8, style: u8, g: f32, _sp: (i32, i32)) -> i32 {
    if g <= 0.03 {
        return TR;
    }
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let snow = biome == B_SNOW;
    let stone = if (s & 1) != 0 { R_STONE } else { R_MARBLE };
    for row in 0..3 {
        for k in 0..3 {
            let h = pcg(s.wrapping_add(((row * 3 + k) as u32).wrapping_mul(13)));
            if (h & 7) == 0 {
                continue;
            }
            let b = fpt(1.4 + k as f32 * 2.6, 1.6 + row as f32 * 2.4);
            let r = (p.0 - b.0, p.1 - b.1);
            let kind = (h >> 3) % 4;
            if style == ST_TOKYO || style == ST_JPRURAL || style == ST_CHINA {
                // upright stone pillar on a base
                if r.0.abs() < 1.6 && r.1 > 0.0 && r.1 < 1.2 {
                    return p_col(R_STONE, 2);
                }
                if r.0.abs() < 0.9 && r.1 >= 1.2 && r.1 < 5.0 {
                    return p_col(R_STONE, if r.0 < 0.0 { 4 } else { 3 });
                }
                if r.0.abs() < 1.2 && r.1 >= 5.0 && r.1 < 5.8 {
                    return if snow {
                        p_col(R_SNOW, 4)
                    } else {
                        p_col(R_STONE, 4)
                    };
                }
                continue;
            }
            if kind == 0 && (style == ST_EURO || style == ST_MODERN || style == ST_XMAS) {
                // cross
                if r.0.abs() < 0.5 && r.1 > 0.0 && r.1 < 5.0 {
                    return p_col(stone, 4);
                }
                if (r.1 - 3.5).abs() < 0.5 && r.0.abs() < 1.6 {
                    return p_col(stone, 4);
                }
                continue;
            }
            // rounded headstone
            if r.0.abs() < 1.4 && r.1 > 0.0 && r.1 < 2.6 {
                return p_col(stone, if r.0 < 0.0 { 4 } else { 2 });
            }
            if r.0.hypot(r.1 - 2.6) < 1.4 && r.1 >= 2.6 {
                return if snow && r.1 > 3.2 {
                    p_col(R_SNOW, 4)
                } else {
                    p_col(stone, if r.0 < 0.0 { 4 } else { 3 })
                };
            }
            if (h & 0x300) == 0 && (r.0 - 1.5).abs() < 0.6 && r.1 > -0.5 && r.1 < 1.0 {
                // flowers
                return p_col(if (h & 0x400) != 0 { R_FRED } else { R_FYEL }, 3);
            }
        }
    }
    TR
}

// ---------------------------------------------------------------- sports ground

/// Draw a small sports pitch with goal frames at both ends and animated players.
pub fn draw_sports(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    s: u32,
    _biome: u8,
    g: f32,
    _sp: (i32, i32),
) -> i32 {
    if g <= 0.03 {
        return TR;
    }
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    // goals at both ends (frames standing on the pitch)
    for k in 0..2 {
        let fs = if k == 0 { 0.8 } else { 7.2 };
        let a = fpt(fs, 3.0);
        let b = fpt(fs, 5.0);
        if ((p.0 - a.0).abs() < 0.5 || (p.0 - b.0).abs() < 0.5)
            && p.1 > a.1.min(b.1) - 0.5
            && p.1 < a.1.max(b.1) + 4.0
        {
            let yb = if (p.0 - a.0).abs() < 0.5 { a.1 } else { b.1 };
            if p.1 > yb && p.1 < yb + 4.0 {
                return p_col(R_WHITE, 4);
            }
        }
        let u = (p.0 - a.0) / (b.0 - a.0);
        if u > 0.0 && u < 1.0 && (p.1 - (a.1 + u * (b.1 - a.1) + 4.0)).abs() < 0.5 {
            return p_col(R_WHITE, 4);
        }
    }
    // players running about
    for k in 0..3 {
        let h = pcg(s.wrapping_add((k as u32).wrapping_mul(7)));
        let t = ctx.wall * (0.3 + 0.2 * u01(h)) + u01(pcg(h)) * TAU;
        let c = fpt(4.0 + 2.6 * t.sin(), 4.0 + 2.0 * (t * 1.3).cos());
        let rx = (p.0 - c.0).floor() as i32;
        let ry = (p.1 - c.1).floor() as i32;
        if rx == 0 && (0..4).contains(&ry) {
            return if ry == 3 {
                p_col(R_SKIN, 3)
            } else {
                p_col(if (k & 1) == 0 { R_FRED } else { R_FBLU }, 3)
            };
        }
    }
    TR
}

// ---------------------------------------------------------------- playground

/// Draw a playground with animated swings and a slide.
pub fn draw_playground(
    ctx: &DrawCtx<'_>,
    q: (i32, i32),
    _s: u32,
    _biome: u8,
    g: f32,
    _sp: (i32, i32),
) -> i32 {
    if g <= 0.03 {
        return TR;
    }
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    // swing frame
    let s0 = fpt(1.5, 2.0);
    let s1 = fpt(4.5, 2.0);
    for k in 0..2 {
        let a = if k == 0 { s0 } else { s1 };
        if (p.0 - a.0 - (p.1 - a.1) * 0.25).abs() < 0.5 && p.1 > a.1 && p.1 < a.1 + 8.0 {
            return p_col(R_FRED, 3);
        }
        if (p.0 - a.0 + (p.1 - a.1) * 0.25).abs() < 0.5 && p.1 > a.1 && p.1 < a.1 + 8.0 {
            return p_col(R_FRED, 2);
        }
    }
    let u = (p.0 - s0.0) / (s1.0 - s0.0);
    if u > 0.0 && u < 1.0 && (p.1 - (s0.1 + 8.0 + u * (s1.1 - s0.1))).abs() < 0.5 {
        return p_col(R_FRED, 4);
    }
    for k in 0..2 {
        let sw = (ctx.wall * 2.5 + k as f32 * 1.7).sin() * 1.5;
        let t = 0.33 + 0.33 * k as f32;
        let top = (s0.0 + (s1.0 - s0.0) * t, s0.1 + (s1.1 - s0.1) * t + 8.0);
        let seat = (top.0 + sw, top.1 - 5.0);
        if seg_d(p, top, seat) < 0.35 {
            return p_col(R_OUT, 2);
        }
        if (p.1 - seat.1).abs() < 0.5 && (p.0 - seat.0).abs() < 1.0 {
            return p_col(R_FBLU, 3);
        }
    }
    // slide: ladder tower and a sloping chute
    let sl = fpt(5.5, 5.5);
    if (p.0 - sl.0).abs() < 0.5 && p.1 > sl.1 && p.1 < sl.1 + 7.0 {
        return p_col(R_FYEL, 2);
    }
    let ch0 = (sl.0, sl.1 + 7.0);
    let ch1 = fpt(5.5, 2.8);
    if seg_d(p, ch0, ch1) < 0.8 {
        return p_col(R_FYEL, 4);
    }
    TR
}

// ---------------------------------------------------------------- rice paddy

/// Draw a rice paddy with rows of tufts on an isometric lattice in shallow water.
pub fn draw_paddy(q: (i32, i32), _s: u32, _biome: u8, g: f32, _sp: (i32, i32)) -> i32 {
    if g <= 0.03 {
        return TR;
    }
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    // tufts on a lattice along t
    let cell = ((p.0 / 3.0).floor(), ((p.1 + p.0 * 0.5) / 3.0).floor());
    let cx = cell.0 * 3.0 + 1.5;
    let cy = cell.1 * 3.0 + 1.5 - cx * 0.5;
    let (inside, fc) = in_diamond((cx - 0.5) as i32, (cy - 0.5) as i32, 8, 8);
    if inside && fc.0 >= 3 && fc.1 >= 3 && fc.0 <= 28 && fc.1 <= 28 {
        let r = (p.0 - cx, p.1 - cy);
        let hgt = 2.0 + g * 1.0;
        if r.0.abs() < 0.6 && r.1 > 0.0 && r.1 < hgt {
            return p_col(R_LEAF, if r.1 > 1.5 { 4 } else { 3 });
        }
        if r.0.abs() < 1.6 && r.1 > hgt - 1.0 && r.1 < hgt && g > 0.9 {
            return p_col(R_GRASSDRY, 3);
        }
    }
    TR
}
