//! The isometric terrain layer and the bridge type and seed helpers it shares
//! with the road sprites.
//!
//! Renders the isometric terrain layer under every sprite: natural biomes,
//! cast shadows, streams/lakes with fish & ice, bridges, railway cuttings,
//! roads, sidewalks/medians, lots/plazas/parks/fields, and airfields.

use super::palette::*;
use super::sprites_core::*;
use super::world::*;

pub const BR_STONE: i32 = 0;
pub const BR_WOOD: i32 = 1;
pub const BR_STEEL: i32 = 2;
pub const BR_CONC: i32 = 3;
pub const BR_COVERED: i32 = 4;
pub const BR_MOON: i32 = 5;

#[inline]
fn fract(x: f32) -> f32 {
    x - x.floor()
}

pub fn bridge_type(ctx: &DrawCtx<'_>, cell: (i32, i32), dir: i32, biome: u8, u: f32) -> i32 {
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
    let r = u01(hsh2(line_idx, k, 4242, ctx.cfg.seed));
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

pub fn bridge_seed(ctx: &DrawCtx<'_>, cell: (i32, i32), dir: i32) -> u32 {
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
    hsh2(line_idx, k, 4343, ctx.cfg.seed)
}

fn flower_pix(ctx: &DrawCtx<'_>, w: (f32, f32), sp: (i32, i32), bloom: f32, dens: f32) -> i32 {
    let pch = vnoise(w.0 * 2.2, w.1 * 2.2, 421, ctx.cfg.seed);
    if pch < 0.66 - dens {
        return TR;
    }
    let pc = ((w.0 * 2.2).floor() as i32, (w.1 * 2.2).floor() as i32);
    const COLS: [usize; 6] = [R_FRED, R_FYEL, R_FVIO, R_FBLU, R_WHITE, R_BLOSSOM];
    let c = COLS[(hsh2(pc.0, pc.1, 422, ctx.cfg.seed) % 6) as usize];
    let h = pr(sp.0, sp.1, 423);
    if h < 0.10 && pr(sp.0, sp.1, 424) < bloom {
        return p_col(c, if h < 0.03 { 4 } else { 3 });
    }
    TR
}

fn nat_tex(ctx: &DrawCtx<'_>, n: Nat, w: (f32, f32), sp: (i32, i32), bloom: f32) -> i32 {
    let r = n.ramp;
    let h = pr(sp.0, sp.1, 431);
    let big = vnoise(w.0 * 0.9, w.1 * 0.9, 432, ctx.cfg.seed) + (bayer4(sp.0, sp.1) - 0.5) * 0.12;
    if r == R_GRASS || r == R_GRASSDRY {
        let mut sh = if big > 0.62 { 3 } else { 2 };
        let t = (sp.0 >> 2, sp.1 >> 2);
        let lp = (sp.0 & 3, sp.1 & 3);
        if r01(t.0, t.1, 433, ctx.cfg.seed) < 0.20
            && ((lp.0 == 1 && lp.1 == 1) || (lp.0 == 3 && lp.1 == 1) || (lp.0 == 2 && lp.1 == 0))
        {
            sh -= 1;
        }
        if h < 0.035 {
            sh += 1;
        }
        let f = flower_pix(ctx, w, sp, bloom, if r == R_GRASS { 0.0 } else { -0.1 });
        if f >= 0 {
            return f;
        }
        // stem under a flower
        if r == R_GRASS
            && flower_pix(
                ctx,
                (w.0 + 1.0 / 16.0, w.1 + 1.0 / 16.0),
                (sp.0, sp.1 + 1),
                bloom,
                0.0,
            ) >= 0
        {
            return p_col(r, 1);
        }
        return p_col(r, sh);
    }
    if r == R_SNOW {
        let drift = vnoise(
            w.0 * 2.4 + w.1 * 0.7,
            w.1 * 2.4 - w.0 * 0.7,
            434,
            ctx.cfg.seed,
        );
        let mut sh = if drift < 0.27 { 2 } else { 3 };
        if ctx.twinkle(Twinkle::Snow { h }, sp) {
            sh = 4;
        }
        return p_col(r, sh);
    }
    if r == R_SAND {
        let rr = (w.0 + w.1 * 0.55) * 6.0 + vnoise(w.0 * 0.7, w.1 * 0.7, 436, ctx.cfg.seed) * 3.0;
        let fr = fract(rr);
        let mut sh = 3;
        if fr < 0.12 {
            sh = 2;
        } else if fr < 0.2 {
            sh = 4;
        }
        if h < 0.03 {
            sh = 2;
        }
        return p_col(r, sh);
    }
    // mud with puddles
    let pud = vnoise(w.0 * 1.25, w.1 * 1.25, 437, ctx.cfg.seed);
    if pud > 0.72 {
        let pud_up = vnoise(
            (w.0 - 1.0 / 16.0) * 1.25,
            (w.1 - 1.0 / 16.0) * 1.25,
            437,
            ctx.cfg.seed,
        );
        if pud_up <= 0.72 {
            return p_col(R_MUD, 1);
        }
        let sh = if ctx.twinkle(Twinkle::Puddle, sp) {
            4
        } else if vnoise(w.0 * 6.0, w.1 * 6.0, 439, ctx.cfg.seed) > 0.6 {
            2
        } else {
            1
        };
        return p_col(R_WATER, sh);
    }
    let mut sh = if big > 0.6 { 3 } else { 2 };
    if h < 0.06 {
        sh = 1;
    } else if h > 0.97 {
        sh = 4;
    }
    p_col(r, sh)
}

// ------------------------------------------------------------- shadows
// light from the left: shadows run horizontally to the right on screen
fn cast_shadow(ctx: &mut DrawCtx<'_>, sx_in: i32, sy: i32) -> (f32, f32) {
    let mut soft = 0.0;
    let mut last = (-99999, -99999);
    for n in 1..15 {
        let sx = sx_in - n * 8;
        let k = sx - 2 * sy;
        let m = -sx - 2 * sy;
        let c = (fdiv(k - 1, 32), fdiv(m - 2, 32));
        let ci = ctx.cell_info(c.0, c.1);
        let arch = ci.arch;
        if matches!(
            arch,
            A_NONE
                | A_ROAD
                | A_REEDS
                | A_FIELD
                | A_PADDY
                | A_SPORTS
                | A_CEMETERY
                | A_RAIL
                | A_WATER
                | A_AIRSTRIP
        ) {
            continue;
        }
        let aoff = (ci.anchor_off.0 as i32, ci.anchor_off.1 as i32);
        let an = (c.0 + aoff.0, c.1 + aoff.1);
        if an == last {
            continue;
        }
        last = an;
        let sh_h = ci.sh_h as i32;
        if sh_h <= 0 {
            continue;
        }
        let t = ctx.cell_impact_t(&ci);
        let age = ctx.time - t;
        let mut vis = 1.0;
        let fall = if arch == A_WONDER { 0.75 } else { 0.42 };
        if age < -fall {
            continue;
        }
        if age < 0.08 {
            // Caster is actively falling or just landed; refresh ground shadow smoothly.
            ctx.g_flag |= FLAG_ANIM_GND;
        }
        if age < 0.0 {
            vis = 1.0 + age / fall;
        }
        let fp = (ci.fp.0 as i32, ci.fp.1 as i32);
        let ins = ci.ins as i32;
        let l = 8 * fp.0 - 2 * ins;
        let r = 8 * fp.1 - 2 * ins;
        let fx = 16 * (an.0 - an.1);
        let fy = -8 * (an.0 + an.1 + 2) + 2 * ins;
        let u = (sx_in - fx) as f32;
        let v = (sy - fy) as f32;
        let ar = 2.0 * v - u + 0.5;
        let br = 2.0 * v + u + 1.5;
        let s = sh_h as f32 * ctx.shadow * vis;
        let lo = 0.0_f32.max((-ar).max(br - 4.0 * r as f32));
        let hi = s.min((4.0 * l as f32 - ar).min(br));
        if lo < hi {
            if vis < 1.0 {
                soft = vis;
                return (
                    if bayer4(sx_in, sy) < vis * 0.8 {
                        1.0
                    } else {
                        0.0
                    },
                    soft,
                );
            }
            return (1.0, soft);
        }
    }
    (0.0, soft)
}

// ------------------------------------------------------------- water
/// Per-lane fish constants that depend only on the stream `(k, fam)` and the
/// world seed, hoisted out of [`fish_at`] so cached water re-animation skips
/// their hashes. Every field reproduces the exact f32 operation order of the
/// inline form.
#[derive(Clone, Copy, Default)]
pub struct FishLane {
    /// `(0.25 + 0.3 * u01(lh)) * ±1`.
    pub spd: f32,
    /// `1.8 + 1.6 * u01(pcg(lh))`.
    pub spacing: f32,
    /// `(lane - 1) * 0.30`, scaled by the per-pixel stream width.
    pub off_mul: f32,
    /// The pixel-independent half of `hsh2(slot, k*3+lane, 602+fam, seed)`.
    pub fh_base: u32,
}

/// The three fish lanes of stream `(k, fam)`.
pub fn fish_lanes(ctx: &DrawCtx<'_>, k: i32, fam: i32) -> [FishLane; 3] {
    std::array::from_fn(|lane| {
        let kl = k * 3 + lane as i32;
        let lh = hsh2(kl, fam, 601, ctx.cfg.seed);
        FishLane {
            spd: (0.25 + 0.3 * u01(lh)) * if (lh & 1) == 0 { 1.0 } else { -1.0 },
            spacing: 1.8 + 1.6 * u01(pcg(lh)),
            off_mul: (lane as f32 - 1.0) * 0.30,
            fh_base: pcg((kl as u32) ^ pcg(602u32.wrapping_add(fam as u32) ^ ctx.cfg.seed)),
        }
    })
}

fn fish_at(sq: StreamQuery, t: f32, lanes: &[FishLane; 3]) -> i32 {
    if sq.fam < 0 || sq.w < 0.15 {
        return 0;
    }
    for &ln in lanes.iter() {
        let off = ln.off_mul * sq.w;
        let s_a = sq.along - ln.spd * t;
        let slot = (s_a / ln.spacing).floor();
        let fh = pcg((slot as i32 as u32).wrapping_mul(0x9E37_79B1) ^ ln.fh_base);
        if u01(fh) > 0.62 {
            continue;
        }
        let fc = (slot + 0.5 + (u01(pcg(fh)) - 0.5) * 0.5) * ln.spacing;
        let da = (s_a - fc) * ln.spd.signum();
        let wig = (t * 3.0 + slot * 1.7).sin() * 0.05;
        let dc = sq.across - off - wig;
        let lh_f = 0.14;
        let wh_f = 0.048;
        let e = (da / lh_f) * (da / lh_f) + (dc / wh_f) * (dc / wh_f);
        if e < 1.0 {
            return if da > lh_f * 0.15 && da < lh_f * 0.55 && dc.abs() < wh_f * 0.35 {
                3
            } else {
                1
            };
        }
        let tu = -da - lh_f;
        let wag = (t * 12.0 + slot).sin() * 0.012;
        if tu > -0.01 && tu < 0.065 && (dc - wag).abs() < (tu + 0.012) * 0.75 {
            return 1;
        }
        // soft shadow on the bed, offset down-right
        let sox = da + 0.03;
        let soy = dc + 0.035;
        if (sox / lh_f) * (sox / lh_f) + (soy / wh_f) * (soy / wh_f) < 1.0 {
            return 2;
        }
    }
    0
}

fn water_color(ctx: &mut DrawCtx<'_>, g: Gs, sx: i32, sy: i32, sp: (i32, i32)) -> i32 {
    let mut sq = ctx.cfg.stream_query(g.w.0, g.w.1);
    let nat = natural(ctx, g.w.0, g.w.1, sp);
    let mut dn = (-sq.sd / sq.w.max(0.2)).clamp(0.0, 1.0);
    if (g.ci.extra & 2) != 0 {
        // lake: deeper toward the middle, gentle wind ripples
        let ld = ctx.cfg.lake_sd_raw(g.w.0, g.w.1);
        dn = dn.max((-ld / 1.5).clamp(0.0, 1.0));
        if ld < 0.0 {
            sq.sd = sq.sd.min(ld);
        }
    }
    let frozen = if (g.ci.extra & 2) != 0 {
        // Decide frozen state once per lake from smooth macro climate at the lake center
        // so adjacent tiles of one lake never freeze and thaw independently.
        let sb = WorldConfig::super_of(g.cell.0, g.cell.1);
        let lx = sb.0 as f32 * 16.0 + 9.0 + (r01(sb.0, sb.1, 2802, ctx.cfg.seed) - 0.5) * 2.0;
        let ly = sb.1 as f32 * 16.0 + 9.0 + (r01(sb.0, sb.1, 2803, ctx.cfg.seed) - 0.5) * 2.0;
        WorldConfig::biome_w(ctx.cfg.climate(lx, ly))[0] > 0.62
    } else {
        WorldConfig::biome_w(ctx.cfg.climate(g.w.0, g.w.1))[0] > 0.62
    };
    let ramp = if nat.ramp == R_MUD && g.ci.urbanity < 0.5 && (g.ci.extra & 2) == 0 {
        R_MUDW
    } else {
        R_WATER
    };
    let mut flags_dir = 0u8;
    if dn > 0.5 {
        flags_dir |= 1 << 4;
    }
    if dn > 0.6 {
        flags_dir |= 1 << 5;
    }
    if dn < 0.07 {
        flags_dir |= 1 << 6;
    }
    let mut cell = WaterCacheCell {
        along: sq.along,
        across: sq.across,
        w: sq.w,
        k: sq.k,
        fam: sq.fam as i8,
        ramp: ramp as u8,
        flags_dir,
        ..Default::default()
    };
    if frozen {
        cell.flags_dir |= 1;
        if (vnoise(g.w.0 * 5.0, g.w.1 * 5.0, 611, ctx.cfg.seed) - 0.5).abs() < 0.025 {
            cell.flags_dir |= 4;
        }
        if vnoise(g.w.0 * 1.7, g.w.1 * 1.7, 612, ctx.cfg.seed) > 0.66 {
            cell.flags_dir |= 8;
        }
    } else {
        let (sha, _sh0) = cast_shadow(ctx, sx, sy + WD);
        if sha > 0.5 {
            cell.flags_dir |= 2;
        }
        if (hsh(sq.k, 613u32.wrapping_add(sq.fam as u32), ctx.cfg.seed) & 1) == 0 {
            cell.flags_dir |= 1 << 7;
        }
        cell.rip_noise = vnoise(g.w.0 * 3.0, g.w.1 * 3.0, 614, ctx.cfg.seed) * 0.8;
        // lily pads in calm rural water
        if g.ci.urbanity < 0.5
            && dn < 0.5
            && vnoise(g.w.0 * 3.3, g.w.1 * 3.3, 616, ctx.cfg.seed) > 0.78
        {
            cell.lily = if pr(sp.0, sp.1, 617) < 0.2 { 4 } else { 2 };
        }
    }
    ctx.g_water = cell;
    water_animate(ctx, &cell, sp)
}

/// Re-evaluate only the time-dependent water animation (ripples, shore foam,
/// fish, hi-hat sparkles) from cached static fields. Bit-identical to the
/// animated portion of `water_color` at full frame rate.
pub fn water_animate(ctx: &DrawCtx<'_>, c: &WaterCacheCell, sp: (i32, i32)) -> i32 {
    if c.fam >= 0 && c.w >= 0.15 {
        let lanes = fish_lanes(ctx, c.k, c.fam as i32);
        water_animate_lanes(ctx, c, sp, &lanes)
    } else {
        water_animate_lanes(ctx, c, sp, &[FishLane::default(); 3])
    }
}

/// [`water_animate`] with the stream's fish lanes already hoisted (the
/// scrolling ground cache reuses one set per `(k, fam)` for the whole frame).
pub fn water_animate_lanes(
    ctx: &DrawCtx<'_>,
    c: &WaterCacheCell,
    sp: (i32, i32),
    lanes: &[FishLane; 3],
) -> i32 {
    let t = ctx.wall;
    let frozen = (c.flags_dir & 1) != 0;
    let sq = StreamQuery {
        sd: 0.0,
        along: c.along,
        across: c.across,
        w: c.w,
        tang_x: 0.0,
        tang_y: 0.0,
        fam: c.fam as i32,
        k: c.k,
    };
    let fish = fish_at(sq, t * if frozen { 0.25 } else { 1.0 }, lanes);
    if frozen {
        if fish == 1 {
            return p_col(R_ICE, 1);
        }
        if (c.flags_dir & 4) != 0 {
            return p_col(R_WHITE, 4);
        }
        if (c.flags_dir & 8) != 0 {
            return p_col(R_SNOW, 3);
        }
        return p_col(R_ICE, if c.flags_dir & (1 << 4) != 0 { 2 } else { 3 });
    }
    let flow_dir = if c.flags_dir & (1 << 7) != 0 {
        1.0
    } else {
        -1.0
    };
    let flow = c.along * 2.6 - t * 0.9 * flow_dir;
    let rip = fract(flow + c.across * 3.1 + c.rip_noise);
    let mut sh = if c.flags_dir & (1 << 5) != 0 { 2 } else { 3 };
    if c.flags_dir & (1 << 6) != 0 {
        sh = if fract(t * 0.7 + c.along * 1.3) < 0.5 {
            4
        } else {
            3
        }; // shore foam
    } else if rip < 0.05 {
        sh = 4;
    }
    if fish == 1 {
        sh = 0;
    } else if fish == 3 {
        sh = 1;
    } else if fish == 2 {
        sh = 1.max(sh - 1);
    }
    // sparkles that answer the hi-hats
    if fish == 0 && pr(sp.0 + (t * 7.0) as i32, sp.1, 615) < 0.003 + 0.02 * ctx.hat {
        return p_col(R_WHITE, 4);
    }
    if fish == 0 && c.lily != 0 {
        return p_col(R_LEAF, c.lily as i32);
    }
    if (c.flags_dir & 2) != 0 {
        sh = 0.max(sh - 1);
    }
    p_col(c.ramp as usize, sh)
}

fn bridge_face(ctx: &DrawCtx<'_>, gk: Gs, k: i32, _sp: (i32, i32)) -> i32 {
    let dir = if gk.ci.road_dir == 2 { 2 } else { 1 };
    let btype = bridge_type(ctx, gk.cell, dir, gk.ci.biome, gk.ci.urbanity);
    let along = if dir == 1 { gk.w.0 } else { gk.w.1 };
    let sq = ctx.cfg.stream_query(gk.w.0, gk.w.1);
    let xr = sq.across / sq.w.max(0.3);
    let ix = (along * 16.0).floor() as i32;
    if btype == BR_STONE || btype == BR_MOON {
        let ramp = if btype == BR_STONE { R_STONE } else { R_MARBLE };
        // one big arch for moon bridges, 2-3 arches with piers for stone bridges
        let na = if btype == BR_MOON {
            1
        } else {
            2 + (bridge_seed(ctx, gk.cell, dir) % 2) as i32
        };
        let span = if btype == BR_MOON { 1.05 } else { 0.95 };
        if xr.abs() < span {
            let xa = (xr / span * 0.5 + 0.5) * na as f32;
            let lx = fract(xa) * 2.0 - 1.0; // -1..1 inside one arch
            let pier = 0.18;
            let ax = (lx / (1.0 - pier)).clamp(-1.0, 1.0);
            let arch_top = 2.0 + (WD - 2) as f32 * (1.0 - (1.0 - ax * ax).max(0.0).sqrt());
            if lx.abs() < 1.0 - pier {
                if k as f32 >= arch_top {
                    return p_col(R_OUT, if k >= WD - 1 { 1 } else { 0 });
                }
                if k as f32 >= arch_top - 1.0 {
                    return p_col(ramp, 4); // voussoir ring
                }
            }
        }
        let row = (k - 1) / 2;
        let joint = ((k - 1) % 2) == 1 || ((ix + row * 2) % 4) == 0;
        return p_col(
            ramp,
            if k == 1 {
                3
            } else if joint {
                1
            } else {
                2
            },
        );
    }
    if btype == BR_WOOD || btype == BR_COVERED {
        let ramp = if btype == BR_WOOD { R_WOOD } else { R_ROOFR };
        if k == 1 {
            return p_col(R_WOOD, 0);
        }
        if (xr.abs() - 0.5).abs() < 0.08 || xr.abs() > 1.0 {
            return p_col(R_WOOD, 0); // pilings
        }
        if k >= 4 {
            return TR; // open under the deck
        }
        return p_col(ramp, if (ix & 1) == 0 { 2 } else { 1 });
    }
    if btype == BR_STEEL {
        let bs = bridge_seed(ctx, gk.cell, dir) % 3;
        let paint = if bs == 0 {
            R_ROOFR
        } else if bs == 1 {
            R_COPPER
        } else {
            R_METAL
        };
        if k == 1 {
            return p_col(paint, 3);
        }
        if k == 2 {
            return if ix % 3 == 0 {
                p_col(paint, 3)
            } else {
                p_col(paint, 1)
            };
        }
        if k == 3 {
            return p_col(paint, 0);
        }
        return if xr.abs() > 0.95 {
            p_col(R_CONC, 1)
        } else {
            TR
        };
    }
    // concrete
    if k <= 2 {
        return p_col(R_CONC, if k == 1 { 3 } else { 2 });
    }
    if k == 3 {
        return p_col(R_OUT, 1);
    }
    if xr.abs() > 0.95 || xr.abs() < 0.06 {
        p_col(R_CONC, 1)
    } else {
        TR
    }
}

// ------------------------------------------------------------- railway cutting
// retaining wall of the cutting: concrete in town, dressed stone outside
fn rail_wall(ctx: &DrawCtx<'_>, gk: Gs, k: i32, sp: (i32, i32)) -> i32 {
    if gk.ci.kind == K_ROAD && gk.ci.bridge {
        let c = bridge_face(ctx, gk, k, sp);
        if c != TR {
            return c;
        }
        return -2;
    }
    let town = gk.ci.urbanity > 0.5;
    if k == 1 {
        return p_col(if town { R_CONC } else { R_STONE }, 4);
    }
    let ix = ((gk.w.0 - gk.w.1) * 16.0).floor() as i32;
    if town {
        return p_col(R_CONC, if (ix & 7) == 0 || k >= WD - 1 { 1 } else { 2 });
    }
    let row = (k - 1) / 2;
    let joint = ((k - 1) % 2) == 1 || ((ix + row * 2) % 4) == 0;
    p_col(R_STONE, if joint { 1 } else { 2 })
}

// floor of the cutting: ballast, sleepers, two tracks; side platforms at stations;
// over a stream the tracks cross on a steel girder deck
fn rail_floor(ctx: &mut DrawCtx<'_>, g: Gs, sx: i32, sy: i32, sp: (i32, i32)) -> i32 {
    let dir = g.ci.road_dir;
    let c = g.cr;
    let a = g.al;
    if dir == 3 {
        // diamond crossing of two lines
        let cx = g.f.0;
        let cz = g.f.1;
        let r1 = ((cx - 0.5).abs() - 0.2).abs() < 0.13 && (fract(cx * 8.0) - 0.5).abs() > 0.38;
        let r2 = ((cz - 0.5).abs() - 0.2).abs() < 0.13 && (fract(cz * 8.0) - 0.5).abs() > 0.38;
        let rail_a = (((cx - 0.5).abs() - 0.2).abs() - 0.07).abs() < 0.025;
        let rail_b = (((cz - 0.5).abs() - 0.2).abs() - 0.07).abs() < 0.025;
        if rail_a || rail_b {
            return p_col(R_METAL, 4);
        }
        if r1 || r2 {
            return p_col(R_WOOD, 1);
        }
        return p_col(R_STONE, if pr(sp.0, sp.1, 1801) < 0.3 { 1 } else { 2 });
    }
    if g.ci.bridge {
        // girder deck over the water
        let dk = (c - 0.5).abs();
        if dk > 0.36 {
            let gw = g;
            ctx.g_flag |= FLAG_WATER_GND;
            let wc = water_color(ctx, gw, sx, sy, sp);
            if wc / 5 == R_WATER as i32 {
                ctx.g_flag |= 1;
            }
            return wc;
        }
        if dk > 0.32 {
            return p_col(R_ROOFR, 2);
        }
    }
    let plat = g.ci.variant > 0;
    if plat && !(0.13..=0.87).contains(&c) {
        let edge = if c < 0.13 { c > 0.10 } else { c < 0.90 };
        if edge {
            return p_col(R_FYEL, 3); // tactile edge line
        }
        return p_col(R_CONC, if fract(a * 4.0) < 0.06 { 2 } else { 4 });
    }
    if plat && !(0.16..=0.84).contains(&c) {
        return p_col(R_OUT, 1); // platform face shadow
    }
    for t in 0..2 {
        let tc = if t == 0 { 0.31 } else { 0.69 };
        let dc = (c - tc).abs();
        if (dc - 0.085).abs() < 0.024 {
            return p_col(R_METAL, 4); // rails
        }
        if dc < 0.13 && (fract(a * 4.0) - 0.5).abs() > 0.34 {
            return p_col(R_WOOD, 1); // sleepers
        }
    }
    p_col(
        R_STONE,
        if pr(sp.0, sp.1, 1802) < 0.25 {
            1
        } else if pr(sp.0, sp.1, 1803) < 0.1 {
            3
        } else {
            2
        },
    )
}

fn bank_face(ctx: &DrawCtx<'_>, gk: Gs, k: i32, sp: (i32, i32)) -> i32 {
    if gk.ci.kind == K_ROAD && gk.ci.bridge {
        let c = bridge_face(ctx, gk, k, sp);
        if c != TR {
            return c;
        }
        return -2; // see through: under the deck
    }
    let n = natural(ctx, gk.w.0, gk.w.1, sp);
    let canal = gk.ci.urbanity > 0.56;
    if canal {
        if k == 1 {
            return p_col(R_STONE, 4);
        }
        let row = (k - 1) / 2;
        let ix = ((gk.w.0 - gk.w.1) * 16.0).floor() as i32;
        let joint = ((k - 1) % 2) == 1 || ((ix + row * 2) % 4) == 0;
        return p_col(R_STONE, if joint { 1 } else { 2 });
    }
    if k == 1 {
        return p_col(n.ramp, if n.ramp == R_SNOW { 2 } else { 1 });
    }
    let h = pr(sp.0, sp.1, 621);
    if h < 0.12 {
        return p_col(R_STONE, 2);
    }
    p_col(
        if n.ramp == R_SAND { R_SANDST } else { R_BANK },
        if k >= WD - 1 {
            0
        } else if h > 0.8 {
            2
        } else {
            1
        },
    )
}

// ------------------------------------------------------------- surfaces
#[allow(dead_code)]
pub fn snow_cover(ctx: &DrawCtx<'_>, wx: f32, wz: f32) -> f32 {
    let bw = WorldConfig::biome_w(ctx.cfg.climate(wx, wz));
    bw[0] + (vnoise(wx * 1.6, wz * 1.6, 411, ctx.cfg.seed) - 0.5) * 0.55
}

fn road_surface(ctx: &DrawCtx<'_>, g: Gs, sp: (i32, i32), nat: Nat) -> i32 {
    let rural = g.ci.rural;
    let c = g.cr;
    let a = g.al;
    let h = pr(sp.0, sp.1, 631);
    let dir = g.ci.road_dir;
    let snowy = nat.snow > 0.5;
    let sandy = nat.sand > 0.5;
    if rural {
        // dirt track on grass, grey gravel where the ground itself is mud
        let ramp = if snowy {
            R_SNOW
        } else if sandy {
            R_SAND
        } else if nat.ramp == R_MUD {
            R_STONE
        } else {
            R_MUD
        };
        if dir != 3 {
            if (c - 0.5).abs() < 0.04 && !snowy {
                return p_col(R_GRASS, 2);
            }
            if ((c - 0.5).abs() - 0.2).abs() < 0.05 {
                return p_col(ramp, 1);
            }
            if (c - 0.5).abs() > 0.42 {
                return nat_tex(ctx, nat, g.w, sp, 1.0);
            }
        }
        return p_col(
            ramp,
            if h < 0.08 {
                1
            } else if h > 0.95 {
                3
            } else {
                2
            },
        );
    }
    let base = R_ASPH;
    if snowy {
        if dir != 3 && ((c - 0.5).abs() - 0.22).abs() < 0.05 {
            return p_col(R_SNOW, 1);
        }
        return p_col(R_SNOW, if h < 0.05 { 2 } else { 3 });
    }
    let mut sh = 2;
    if h < 0.05 {
        sh = 1;
    } else if h > 0.97 {
        sh = 3;
    }
    if sandy && vnoise(g.w.0 * 3.0, g.w.1 * 3.0, 632, ctx.cfg.seed) > 0.62 {
        return p_col(R_SAND, 2);
    }
    if dir == 1 || dir == 2 {
        const W16: f32 = 0.0625;
        // dashed centre line (not on avenues: they get a solid line on the median side)
        if !g.ci.avenue && c > 0.5 - W16 * 0.5 && c <= 0.5 + W16 * 0.5 && fract(a * 2.0) < 0.55 {
            return p_col(R_WHITE, 3);
        }
        if g.ci.avenue && (c - 0.5).abs() < W16 * 0.5 && fract(a * 2.0) < 0.5 {
            return p_col(R_WHITE, 3);
        }
        if g.ci.bridge && fract(a * 2.0 + 0.25) < 0.04 {
            return p_col(R_OUT, 1); // deck joints
        }
        // stop lines before controlled junctions, across the approaching lanes only
        {
            let mut s = if c > 0.5 { 1 } else { -1 };
            if dir == 2 {
                s = -s;
            }
            if g.ci.avenue {
                s = (if g.ci.variant == 1 { 1 } else { -1 }) * (if dir == 2 { -1 } else { 1 });
            }
            let m_i = (g.ci.seg & 255) as i32;
            let p_i = ((g.ci.seg >> 8) & 255) as i32;
            let info = if s > 0 { p_i } else { m_i };
            let tt = (info >> 6) & 3;
            let fa = fract(a);
            if (info & 31) == 1
                && (tt == 1 || tt == 2)
                && c > 0.19
                && c < 0.81
                && (g.ci.avenue || (((s > 0) == (c > 0.5)) != (dir == 2)))
            {
                let in_line = if s > 0 {
                    fa > 0.86 && fa < 0.93
                } else {
                    fa > 0.07 && fa < 0.14
                };
                if in_line {
                    return p_col(R_WHITE, 3);
                }
            }
        }
        // manholes
        let mh = (fract(a * 0.5 + 0.13), c);
        if (mh.0 - 0.5).abs() < 0.05
            && (mh.1 - 0.3).abs() < 0.06
            && (hsh2(g.cell.0, g.cell.1, 633, ctx.cfg.seed) & 3) == 0
        {
            return p_col(R_OUT, 2);
        }
    } else if dir == 3 {
        // zebra crossings on every arm
        let arms = g.ci.arms;
        let fx = g.f.0;
        let fz = g.f.1;
        // zebra only where the arm leads out of the junction (not between cells of a 2x2 avenue junction)
        let mut ax = false;
        let mut bx = false;
        let mut az = false;
        let mut bz = false;
        if fx > 0.80 && (arms & 1) != 0 {
            ax = ctx.cell_info(g.cell.0 + 1, g.cell.1).road_dir != 3;
        }
        if fx < 0.20 && (arms & 2) != 0 {
            bx = ctx.cell_info(g.cell.0 - 1, g.cell.1).road_dir != 3;
        }
        if fz > 0.80 && (arms & 4) != 0 {
            az = ctx.cell_info(g.cell.0, g.cell.1 + 1).road_dir != 3;
        }
        if fz < 0.20 && (arms & 8) != 0 {
            bz = ctx.cell_info(g.cell.0, g.cell.1 - 1).road_dir != 3;
        }
        let cx = (fx > 0.80 && fx < 0.96 && ax) || (fx > 0.04 && fx < 0.20 && bx);
        let cz = (fz > 0.80 && fz < 0.96 && az) || (fz > 0.04 && fz < 0.20 && bz);
        if cx && fz > 0.2 && fz < 0.8 && fract(fz * 9.0) < 0.5 {
            return p_col(R_WHITE, 3);
        }
        if cz && fx > 0.2 && fx < 0.8 && fract(fx * 9.0) < 0.5 {
            return p_col(R_WHITE, 3);
        }
    }
    p_col(base, sh)
}

fn walk_surface(g: Gs, sp: (i32, i32), nat: Nat, edge: bool) -> i32 {
    if nat.snow > 0.5 {
        return p_col(R_SNOW, if edge { 4 } else { 3 });
    }
    let ramp = if nat.sand > 0.5 { R_SANDST } else { R_WALK };
    if g.zone == Z_MEDIAN {
        if g.ci.bridge {
            return p_col(R_CONC, if edge { 4 } else { 3 });
        }
        if edge {
            return p_col(R_STONE, 4);
        }
        // soil pit around each boulevard tree, grass between
        let tp = (fract(g.al) - 0.5).abs();
        if g.ci.sidewalk && tp < 0.075 && ((g.al.floor() as i32) & 1) == 0 {
            return p_col(R_MUD, if tp < 0.04 { 1 } else { 2 });
        }
        if nat.snow > 0.5 {
            return p_col(R_SNOW, 3);
        }
        return p_col(
            if nat.sand > 0.5 { R_GRASSDRY } else { R_GRASS },
            if pr(sp.0, sp.1, 641) < 0.12 { 3 } else { 2 },
        );
    }
    if edge {
        return p_col(ramp, 4);
    }
    let a = g.al;
    if fract(a * 4.0) < 0.07 {
        return p_col(ramp, 2);
    }
    p_col(ramp, 3)
}

/// Seconds a lot takes to bloom after it is built.
const BLOOM_S: f32 = 0.6;

/// Seconds before and after its impact between which a lot's ground changes:
/// the shadow of what falls onto it, the dust and the ring round what landed,
/// and its flowers opening.
pub fn lot_window(ci: &CellData) -> (f32, f32) {
    let stands = ci.arch != A_NONE && ci.arch != A_FIELD && ci.kind != K_ROAD;
    let from = if stands && (ci.cat == CAT_BUILD || ci.cat == CAT_WONDER) {
        if ci.arch == A_WONDER { -0.75 } else { -0.42 }
    } else {
        0.0
    };
    let until = if stands && ci.cat == CAT_WONDER {
        0.9
    } else if stands && ci.cat != CAT_NONE {
        0.75
    } else {
        BLOOM_S
    };
    (from, until)
}

/// What a lot's ground shows at a given time.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LotPhase {
    /// Nothing falls on it yet.
    Bare,
    /// Changing every frame (see [`lot_window`]).
    Building,
    /// Built and in full bloom.
    Settled,
    /// Never drawn.
    Unknown,
}

/// The phase of a lot built at `impact_t` with change window `window`, at
/// song time `now`. The ground of a lot only changes while it is
/// [`LotPhase::Building`] and between phases.
pub fn lot_phase(impact_t: f32, now: f32, window: (f32, f32)) -> LotPhase {
    let age = now - impact_t;
    if age.is_nan() {
        LotPhase::Unknown
    } else if age < window.0 {
        LotPhase::Bare
    } else if age < window.1 {
        LotPhase::Building
    } else {
        LotPhase::Settled
    }
}

fn lot_surface(ctx: &DrawCtx<'_>, g: Gs, sp: (i32, i32), nat: Nat, edge: bool) -> i32 {
    let ci = g.ci;
    let urban = ci.urbanity > 0.52;
    let age = ctx.time - ctx.cell_impact_t(&ci);
    let bloom = (age / BLOOM_S).clamp(0.0, 1.0);
    // footprint in plan for plot markers / shadows of falling objects
    let an = (
        g.cell.0 + ci.anchor_off.0 as i32,
        g.cell.1 + ci.anchor_off.1 as i32,
    );
    let lo = (
        (an.0 - ci.fp.0 as i32 + 1) as f32,
        (an.1 - ci.fp.1 as i32 + 1) as f32,
    );
    let hi = ((an.0 + 1) as f32, (an.1 + 1) as f32);
    let db = (g.w.0 - lo.0)
        .min(hi.0 - g.w.0)
        .min((g.w.1 - lo.1).min(hi.1 - g.w.1));
    let mut col;
    if g.zone == Z_PLAZA {
        let cen = ((lo.0 + hi.0) * 0.5, (lo.1 + hi.1) * 0.5);
        let d = ((g.w.0 - cen.0).abs(), (g.w.1 - cen.1).abs());
        let dd = d.0.max(d.1);
        let ring = (dd * 5.0).floor() as i32;
        if nat.snow > 0.5 {
            col = p_col(R_SNOW, if (ring & 1) == 0 { 3 } else { 2 });
        } else if db < 0.09 {
            col = p_col(R_STONE, 2);
        } else {
            col = if ring % 3 == 0 {
                p_col(R_SANDST, 3)
            } else if ring % 3 == 1 {
                p_col(R_PLAZA, 3)
            } else {
                p_col(R_PLAZA, 2)
            };
        }
        if fract(g.w.0 * 4.0) < 0.06 || fract(g.w.1 * 4.0) < 0.06 {
            col = darker(col);
        }
    } else if g.zone == Z_PARK {
        let path = (vnoise(g.w.0 * 0.8, g.w.1 * 0.8, 651, ctx.cfg.seed) - 0.5).abs();
        if path < 0.035 && nat.snow < 0.5 {
            col = p_col(R_SAND, if pr(sp.0, sp.1, 652) < 0.15 { 2 } else { 3 });
        } else {
            let mut n2 = nat;
            if n2.ramp == R_MUD || n2.ramp == R_SAND {
                n2.ramp = R_GRASS;
            }
            col = nat_tex(ctx, n2, g.w, sp, bloom * 1.4);
        }
    } else if ci.arch == A_FIELD && age >= 0.0 {
        let k = (hsh2(an.0, an.1, 653, ctx.cfg.seed) % 6) as usize;
        let along_x = (hsh2(an.0, an.1, 654, ctx.cfg.seed) & 1) == 0;
        let rc = (if along_x { g.w.1 } else { g.w.0 }) * (16.0 / 3.0);
        let row = fract(rc) < 0.66;
        if db < 0.07 {
            col = p_col(R_GRASS, 1);
        } else if nat.snow > 0.5 {
            col = if row {
                p_col(R_SNOW, 3)
            } else {
                p_col(R_SNOW, 2)
            };
        } else if bloom < 0.5 {
            col = p_col(R_MUD, if row { 1 } else { 2 });
        } else if !row {
            col = p_col(R_MUD, 2);
        } else {
            const CROPS: [usize; 6] = [R_GRASSDRY, R_LEAF, R_FRED, R_FVIO, R_FYEL, R_THATCH];
            let mut cr = CROPS[k];
            if k == 2 {
                let rci = rc.floor() as i32;
                cr = if rci % 3 == 0 {
                    R_FRED
                } else if rci % 3 == 1 {
                    R_FYEL
                } else {
                    R_FVIO
                };
            }
            let hh = pr(sp.0, sp.1, 655);
            col = p_col(
                cr,
                if hh < 0.3 {
                    2
                } else if hh > 0.85 {
                    4
                } else {
                    3
                },
            );
        }
    } else if urban && (ci.arch == A_TREES || ci.arch == A_PARK) && age >= 0.0 {
        // pocket park: lawn inside a stone kerb, so city trees never stand on paving
        if db < 0.07 {
            col = p_col(R_STONE, if edge { 4 } else { 3 });
        } else if nat.snow > 0.5 {
            col = p_col(R_SNOW, 3);
        } else {
            let mut n2 = nat;
            n2.ramp = if nat.sand > 0.5 { R_GRASSDRY } else { R_GRASS };
            col = nat_tex(ctx, n2, g.w, sp, bloom);
        }
    } else if ci.variant == 2 && ci.arch == A_NONE && ci.kind == K_LOT {
        // industrial yard / parking lot
        let lp = (fract(g.w.0), fract(g.w.1));
        let along_x = (hsh2(an.0, an.1, 682, ctx.cfg.seed) & 1) == 0;
        let u = if along_x { lp.0 } else { lp.1 };
        let v = if along_x { lp.1 } else { lp.0 };
        let stall_row = (v > 0.10 && v < 0.36) || (v > 0.64 && v < 0.90);
        let line = stall_row && fract(u * 4.0) < 0.25 && u > 0.1 && u < 0.95;
        let kerb = (v - 0.5).abs() < 0.04
            && u > 0.12
            && u < 0.88
            && (hsh2(an.0, an.1, 683, ctx.cfg.seed) & 3) == 0;
        if db < 0.06 {
            col = p_col(R_CONC, 3);
        } else if nat.snow > 0.5 && db < 0.12 {
            col = p_col(R_SNOW, 3); // plowed: snow banked along the edge
        } else if kerb {
            col = if nat.snow > 0.5 {
                p_col(R_SNOW, 3)
            } else {
                p_col(R_GRASS, 2)
            };
        } else {
            col = if line {
                p_col(R_WHITE, 3)
            } else {
                p_col(R_ASPH, if pr(sp.0, sp.1, 681) < 0.06 { 1 } else { 2 })
            };
        }
    } else if urban {
        if nat.snow > 0.5 {
            col = p_col(R_SNOW, if edge { 4 } else { 3 });
        } else {
            let ramp = if nat.sand > 0.5 { R_SANDST } else { R_PLAZA };
            if edge {
                col = p_col(ramp, 4);
            } else if fract(g.w.0 * 4.0) < 0.07 || fract(g.w.1 * 4.0) < 0.07 {
                col = p_col(ramp, 2);
            } else {
                col = p_col(ramp, 3);
            }
            // little planters near houses / shops
            if ci.arch == A_HOUSE || ci.arch == A_TOWNHOUSE {
                let mut n2 = nat;
                n2.ramp = R_GRASS;
                if db > 0.12 {
                    col = nat_tex(ctx, n2, g.w, sp, bloom);
                }
            }
        }
    } else {
        col = nat_tex(ctx, nat, g.w, sp, bloom);
        if (ci.arch == A_HOUSE || ci.arch == A_FARM || ci.arch == A_CABIN)
            && db < 0.09
            && db > 0.03
            && nat.ramp != R_SNOW
            && ((((g.w.0 + g.w.1) * 16.0).floor() as i32) & 1) == 0
        {
            col = p_col(R_WOOD, 1); // fence line
        }
    }
    // shadow while falling, dust after impact (no plot markers ahead of the front)
    if ci.arch != A_NONE && ci.arch != A_FIELD && ci.kind != K_ROAD {
        let fall = if ci.arch == A_WONDER { 0.75 } else { 0.42 };
        if (ci.cat == CAT_BUILD || ci.cat == CAT_WONDER) && age < 0.0 && age >= -fall {
            let tau = 1.0 + age / fall;
            if db > 0.06 && bayer4(sp.0, sp.1) < tau * 0.9 {
                col = darker(darker(col));
            }
        }
        if ci.cat == CAT_WONDER && (0.0..0.9).contains(&age) {
            let rr = age * 2.6;
            if db < -rr + 0.07 && db > -rr - 0.07 && bayer4(sp.0, sp.1) < 1.0 - age / 0.9 {
                return p_col(R_WHITE, 4);
            }
        }
        if (0.0..0.75).contains(&age) && ci.cat != CAT_NONE {
            let spread = 0.04 + age * if ci.cat == CAT_WONDER { 0.9 } else { 0.5 };
            if db > -spread && db < 0.05 {
                let d = (age * 20.0) as i32;
                let h = pr(sp.0 + d, sp.1 + d, 661);
                if h < (1.0 - age / 0.75) * 0.55 {
                    return p_col(
                        if nat.ramp == R_SNOW { R_WHITE } else { R_SAND },
                        if h < 0.15 { 4 } else { 3 },
                    );
                }
            }
        }
    }
    col
}

// ------------------------------------------------------------- airfield
fn air_surface(ctx: &DrawCtx<'_>, g: Gs, sp: (i32, i32), nat: Nat) -> i32 {
    let part = g.ci.variant;
    let (lx, lz) = ctx.cfg.air_local(g.cell.0, g.cell.1);
    let r1 = g.ci.road_dir == 2;
    let fa = if r1 { g.f.1 } else { g.f.0 }; // along the runway axis
    let fc = if r1 { g.f.0 } else { g.f.1 }; // across, 1 = toward the front (runway side)
    let al = lx as f32 + fa; // local along coordinate
    let lit = ctx.night > 0.3;
    if part == 1 {
        // runway: edge lights, threshold (green) and end (red) bars, piano keys, aiming
        // points, touchdown bars, a dashed centre line and rubber at the touchdown zones
        let edge_l = !(0.07..=0.93).contains(&fc) && (fract(al * 2.0) - 0.5).abs() < 0.09;
        if edge_l {
            return if lit {
                p_col(R_LED, 4)
            } else {
                p_col(R_WHITE, 3)
            };
        }
        if (lx == 1 && fa < 0.07) || (lx == 12 && fa > 0.93) {
            return if lit {
                p_col(R_NEONG, 4)
            } else {
                p_col(R_METAL, 3)
            };
        }
        if (lx == 1 && (0.07..0.12).contains(&fa)) || (lx == 12 && fa > 0.88 && fa <= 0.93) {
            return if lit {
                p_col(R_SIGR, 3)
            } else {
                p_col(R_METAL, 2)
            };
        }
        if !(0.11..=0.89).contains(&fc) {
            return p_col(R_WHITE, 3);
        }
        let outer = if lx == 1 {
            fa
        } else if lx == 12 {
            1.0 - fa
        } else {
            9.0
        };
        if outer > 0.18
            && outer < 0.62
            && (fract(fc * 7.0) - 0.5).abs() < 0.27
            && fc > 0.2
            && fc < 0.8
        {
            return p_col(R_WHITE, 4);
        }
        if (lx == 3 || lx == 10) && ((fc - 0.5).abs() - 0.2).abs() < 0.07 && (fa - 0.5).abs() < 0.38
        {
            return p_col(R_WHITE, 4);
        }
        if (lx == 2 || lx == 11)
            && ((fc - 0.5).abs() - 0.22).abs() < 0.05
            && (fract(fa * 2.0) - 0.5).abs() < 0.22
        {
            return p_col(R_WHITE, 3);
        }
        if (fc - 0.5).abs() < 0.03 && fract(al * 1.5) < 0.5 {
            return p_col(R_WHITE, 4);
        }
        if (lx == 2 || lx == 3 || lx == 10 || lx == 11)
            && (fc - 0.5).abs() < 0.16
            && vnoise(al * 6.0, fc * 40.0, 1953, ctx.cfg.seed) > 0.68
        {
            return p_col(R_ASPH, 0);
        }
        return p_col(R_ASPH, if pr(sp.0, sp.1, 1951) < 0.07 { 1 } else { 2 });
    }
    if part == 2 {
        let conn = lz == 8; // connector between taxiway and runway (runs across)
        let cl = if conn { fa } else { fc };
        let ca = if conn { fc } else { fa };
        if (cl - 0.5).abs() < 0.035 {
            return p_col(R_FYEL, 3);
        }
        if conn && fc > 0.72 && fc < 0.86 && (fc < 0.76 || fc > 0.82 || fract(fa * 6.0) < 0.5) {
            return p_col(R_FYEL, 3); // hold-short bars
        }
        if !(0.06..=0.94).contains(&cl) && (fract(ca * 2.0) - 0.5).abs() < 0.1 {
            return if lit {
                p_col(R_NEONC, 3)
            } else {
                p_col(R_METAL, 3)
            };
        }
        return p_col(R_ASPH, 3);
    }
    if part == 3 || part == 5 || part == 6 || part == 7 {
        // apron concrete in slabs; stand lead-in lines and stop bars, a service road by the terminal
        if fract(g.w.0 * 2.0) < 0.035 || fract(g.w.1 * 2.0) < 0.035 {
            return p_col(R_CONC, 2);
        }
        if part == 3 {
            let lead = ((lx == 3 || lx == 5 || lx == 7) && fa > 0.965)
                || ((lx == 4 || lx == 6 || lx == 8) && fa < 0.035);
            if lead && lz >= 4 {
                return p_col(R_FYEL, 3);
            }
            if lz == 4 && fc > 0.22 && fc < 0.26 && (3..=8).contains(&lx) {
                return p_col(R_FYEL, 3);
            }
            if lz == 4 && fc < 0.16 && (fract(al * 2.0) - 0.25).abs() < 0.2 && fc > 0.10 {
                return p_col(R_WHITE, 3);
            }
            if lz == 6 && fc > 0.95 {
                return p_col(R_FYEL, 2);
            }
            if lx <= 2 && (fa - 0.5).abs() < 0.035 && lx == 1 {
                return p_col(R_FYEL, 3);
            }
        }
        return p_col(R_CONC, 3);
    }
    if part == 8 {
        // car park: bays across the rows, an aisle at the back
        if fc > 0.86 {
            return p_col(R_ASPH, 3);
        }
        if fract(fa * 2.0) < 0.07 && fc > 0.08 {
            return p_col(R_WHITE, 3);
        }
        return p_col(R_ASPH, 2);
    }
    // grass, mown in stripes; approach lights off the runway ends; a perimeter fence
    let fence = (lz == 13 && fc > 0.93)
        || (lx == 0 && fa < 0.07)
        || (lx == 13 && fa > 0.93)
        || (lz == 0 && fc < 0.07);
    if fence {
        let fp = if lz == 13 || lz == 0 {
            al
        } else {
            lz as f32 + fc
        };
        if (fract(fp * 4.0) - 0.5).abs() < 0.12 {
            return p_col(R_METAL, 4);
        }
        return p_col(R_METAL, 2);
    }
    if lz == 9
        && (lx == 0 || lx == 13)
        && (fc - 0.5).abs() < 0.05
        && (fract(fa * 3.0) - 0.5).abs() < 0.2
    {
        // sequenced flashers race toward the threshold at night
        let phase = (if lx == 0 { fa } else { 1.0 - fa }) * 0.33;
        return if lit {
            if ctx.twinkle(Twinkle::Flasher { phase }, sp) {
                p_col(R_LED, 4)
            } else {
                p_col(R_LED, 2)
            }
        } else {
            p_col(R_METAL, 3)
        };
    }
    let mut n2 = nat;
    if n2.ramp == R_MUD || n2.ramp == R_SAND {
        n2.ramp = R_GRASSDRY;
    }
    let mut c = nat_tex(ctx, n2, g.w, sp, 0.2);
    if n2.ramp != R_SNOW && fract(al * 0.5) < 0.5 {
        c = lighter(c);
    }
    c
}

fn curb_color(_g: Gs, nat: Nat) -> i32 {
    if nat.snow > 0.5 {
        return p_col(R_ICE, 2);
    }
    p_col(if nat.sand > 0.5 { R_SANDST } else { R_STONE }, 1)
}

pub fn ground_color(ctx: &mut DrawCtx<'_>, sx: i32, sy: i32, sp: (i32, i32)) -> i32 {
    let g0 = gsample(ctx, sx, sy);
    let g1 = gsample(ctx, sx, sy - 1);
    let mut g = g0;
    let mut curb = false;
    let mut edge = false;
    if g1.level == 1 {
        g = g1;
        let g2 = gsample(ctx, sx, sy - 2);
        edge = g2.level < 1;
    } else if g0.level == 1 {
        curb = true;
    }
    let nat = natural(ctx, g.w.0, g.w.1, sp);
    if curb {
        return curb_color(g0, nat);
    }
    if g.level == -1 {
        let mut gk = g;
        let rail_t = g.ci.kind == K_RAIL;
        for k in 1..=WD {
            gk = gsample(ctx, sx, sy + k);
            if gk.level >= 0 {
                let fc = if rail_t {
                    rail_wall(ctx, gk, k, sp)
                } else {
                    bank_face(ctx, gk, k, sp)
                };
                if fc != -2 {
                    return fc;
                }
                // under a deck: dark water
                gk = gsample(ctx, sx, sy + WD);
                return p_col(
                    if gk.level == -1 {
                        if gk.ci.kind == K_RAIL { R_OUT } else { R_WATER }
                    } else {
                        R_OUT
                    },
                    0,
                );
            }
        }
        if gk.ci.kind == K_RAIL {
            return rail_floor(ctx, gk, sx, sy, sp);
        }
        ctx.g_flag |= FLAG_WATER_GND;
        let wc = water_color(ctx, gk, sx, sy, sp);
        // open water (not ice) mirrors the far bank in the composite pass
        if wc / 5 == R_WATER as i32 {
            ctx.g_flag |= 1;
        }
        return wc;
    }
    let mut col = if g.zone == Z_ROAD {
        road_surface(ctx, g, sp, nat)
    } else if g.zone == Z_WALK || g.zone == Z_MEDIAN {
        walk_surface(g, sp, nat, edge)
    } else if g.zone == Z_BANK {
        let lk = if (g.ci.extra & 2) != 0 {
            ctx.cfg.lake_sd_raw(g.w.0, g.w.1)
        } else {
            1e9
        };
        if g.ci.urbanity > 0.56 && lk > 1e8 {
            // paved quay with a stone kerb along the water
            let sq = ctx.cfg.stream_query(g.w.0, g.w.1);
            if nat.snow > 0.5 {
                p_col(R_SNOW, 3)
            } else if sq.sd < 0.07 {
                p_col(R_STONE, 4)
            } else if fract(g.w.0 * 4.0) < 0.07 || fract(g.w.1 * 4.0) < 0.07 {
                p_col(R_WALK, 2)
            } else {
                p_col(R_WALK, 3)
            }
        } else {
            let n2 = nat;
            let mut c = nat_tex(ctx, n2, g.w, sp, 1.0);
            let sq = ctx.cfg.stream_query(g.w.0, g.w.1);
            if sq.sd.min(lk) < 0.12 && n2.ramp != R_SNOW {
                c = p_col(R_SAND, if pr(sp.0, sp.1, 671) < 0.3 { 2 } else { 3 }); // little beach
            }
            c
        }
    } else if g.zone == Z_AIR {
        air_surface(ctx, g, sp, nat)
    } else {
        // The ground of a lot being built is drawn again every frame.
        let window = lot_window(&g.ci);
        if lot_phase(ctx.cell_impact_t(&g.ci), ctx.time, window) == LotPhase::Building {
            ctx.g_flag |= FLAG_ANIM_GND;
        }
        lot_surface(ctx, g, sp, nat, edge)
    };
    // cast shadows
    let (sh, _soft) = cast_shadow(ctx, sx, sy - if g.level == 1 { 1 } else { 0 });
    if sh > 0.5 {
        col = darker(col);
    }
    // street lamp pools at night
    if ctx.night > 0.3 && sh < 0.5 {
        for k in 0..3 {
            let off = match k {
                0 => (0, 0),
                1 => (0, 1),
                _ => (1, 0),
            };
            let c = (g.cell.0 + off.0, g.cell.1 + off.1);
            let ci = ctx.cell_info(c.0, c.1);
            if ci.kind != K_ROAD || !ci.sidewalk || ci.road_dir == 3 || ci.bridge {
                continue;
            }
            let mir = ci.road_dir == 2;
            let along_cell = if mir { c.1 } else { c.0 };
            let mut ft = if (along_cell & 1) == 0 { 0.9 } else { 7.1 };
            if ci.avenue {
                ft = if ci.variant == 1 { 0.9 } else { 7.1 };
            }
            let lp = if mir {
                (c.0 as f32 + 1.0 - ft / 8.0, c.1 as f32 + 0.5)
            } else {
                (c.0 as f32 + 0.5, c.1 as f32 + 1.0 - ft / 8.0)
            };
            let dx = g.w.0 - lp.0;
            let dy = g.w.1 - lp.1;
            let r = dx.hypot(dy);
            if r < 0.42 {
                let b = bayer4(sp.0, sp.1);
                if r < 0.2 || b > (r - 0.2) / 0.22 {
                    col = lighter(lighter(col));
                    break;
                }
            }
        }
    }
    col
}
