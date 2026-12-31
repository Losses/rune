//! Shared sprite state and helpers: the per-frame draw context, iso geometry,
//! the plane sprite, and the ground cell lookups.
//!
//! All sprite functions return a raw `i32` palette index (`ramp * 5 + shade`,
//! `0..315`) or `TR = -1` for transparent.

use std::cell::Cell;

use super::palette::*;
use super::schedule::Timeline;
use super::world::*;

pub const TR: i32 = -1;

pub const F_NONE: i32 = 0;
pub const F_LEFT: i32 = 1;
pub const F_RIGHT: i32 = 2;
pub const F_TOP: i32 = 3;

pub const Z_ROAD: i32 = 0;
pub const Z_WALK: i32 = 1;
pub const Z_MEDIAN: i32 = 2;
pub const Z_LOT: i32 = 3;
pub const Z_PARK: i32 = 4;
pub const Z_WATER: i32 = 6;
pub const Z_BANK: i32 = 7;
pub const Z_PLAZA: i32 = 9;
pub const Z_RAIL: i32 = 10;
pub const Z_AIR: i32 = 11;

pub const WD: i32 = 6;
/// Bit flag in `DrawCtx::g_flag` marking ground pixels that animate or have
/// unsettled shadows and must be re-evaluated every frame (never frozen in cache).
pub const FLAG_ANIM_GND: i32 = 8;
/// Bit flag in `DrawCtx::g_flag` marking water pixels whose static fields were
/// captured in `DrawCtx::g_water` so later frames can re-animate them cheaply.
pub const FLAG_WATER_GND: i32 = 16;

/// Static per-pixel water fields captured once so ripples, shore foam, fish,
/// sparkles and lily pads can be re-evaluated every frame without re-running
/// `gsample` / `stream_query` / `natural` / shadow casts. Packed to 24 bytes;
/// the `f32` fields feed `fract` phases and fish geometry, so they must stay
/// exact, while `dn` / `flow_dir` are stored as pre-computed flag bits.
#[derive(Clone, Copy, Default)]
pub struct WaterCacheCell {
    pub along: f32,
    pub across: f32,
    pub w: f32,
    /// `vnoise(w * 3.0, 614) * 0.8`, pre-multiplied to preserve f32 op order.
    pub rip_noise: f32,
    pub k: i32,
    /// Stream family: `-1` (lake / no stream), `0`, or `1`.
    pub fam: i8,
    pub ramp: u8,
    /// Lily pad shade (`2`/`4`), or `0` when this pixel grows no pad.
    pub lily: u8,
    /// bit0 frozen, bit1 shadowed, bit2 ice crack, bit3 snow patch,
    /// bit4 `dn > 0.5`, bit5 `dn > 0.6`, bit6 `dn < 0.07`, bit7 `flow_dir = +1`
    /// (clear = `-1`). The `dn` bits are compared against the exact `f32`
    /// depth at capture time so animation stays bit-identical.
    pub flags_dir: u8,
}

/// A ground pixel that blinks between two colours. The ground cache keeps
/// both colours and asks [`Twinkle::lit`] every frame instead of drawing the
/// pixel again.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Twinkle {
    /// Snow glinting: on the beat where the pixel's hash `h` is low, and now
    /// and then anywhere.
    Snow { h: f32 },
    /// A mud puddle catching the light now and then.
    Puddle,
    /// A runway approach light racing toward the threshold; `phase` is its
    /// place along the row.
    Flasher { phase: f32 },
}

impl Twinkle {
    /// Whether the pixel at world pixel `sp` shows its lit colour this frame.
    pub fn lit(self, ctx: &DrawCtx<'_>, sp: (i32, i32)) -> bool {
        match self {
            Twinkle::Snow { h } => {
                let w2 = (ctx.wall * 2.0) as i32;
                h < 0.006 + 0.004 * ctx.beat || pr(sp.0 + w2, sp.1 + w2, 435) < 0.003
            }
            Twinkle::Puddle => pr(sp.0 + (ctx.wall * 3.0) as i32, sp.1, 438) < 0.02,
            Twinkle::Flasher { phase } => {
                let x = ctx.wall * 1.6 + phase;
                x - x.floor() > 0.82
            }
        }
    }
}

/// The twinkles `ground_color` met while drawing one pixel.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum TwinkleSeen {
    #[default]
    None,
    One(Twinkle),
    /// More than one: the pixel is drawn again every frame.
    Several,
}

/// Shared per-frame uniform & mutable draw state passed to every sprite and
/// ground function.
#[allow(dead_code)]
pub struct DrawCtx<'a> {
    pub cfg: WorldConfig,
    pub layout: &'a LayoutCache,
    pub timeline: &'a Timeline,
    /// Precomputed 256×256 toroidal `impact_t` cache for O(1) per-pixel lookup.
    pub sched_t: &'a [f32],
    pub spec: &'a [f32; 64],
    pub time: f32,
    pub wall: f32,
    pub night: f32,
    pub dusk: f32,
    pub dawn: f32,
    pub beat: f32,
    pub bass: f32,
    pub hat: f32,
    pub shadow: f32,
    pub wind: f32,
    pub g_flag: i32,
    pub g_beam: i32,
    pub g_water: WaterCacheCell,
    /// The twinkles met while drawing the current ground pixel.
    pub g_twinkle: Cell<TwinkleSeen>,
    /// Draw ground twinkles in their other colour (the ground cache's second
    /// look at a blinking pixel).
    pub twinkle_flip: bool,
    pub g_style: u8,
    pub g_tree_style: u8,
}

#[allow(dead_code)]
impl<'a> DrawCtx<'a> {
    #[inline]
    pub fn spec_at(&self, u: f32) -> f32 {
        let i = (u.clamp(0.0, 1.0) * 63.0).round() as usize;
        self.spec[i.min(63)]
    }

    #[inline]
    pub fn cell_info(&self, cx: i32, cz: i32) -> CellData {
        *self.layout.get(cx, cz)
    }

    /// O(1) precomputed impact time for cell `(cx, cz)` from the 256×256 toroidal
    /// schedule table (falls back to `timeline.schedule_cell` if unpopulated).
    #[inline]
    pub fn cell_impact_t(&self, ci: &CellData) -> f32 {
        let tx = fmodi(ci.wx, LayoutCache::SIZE) as usize;
        let tz = fmodi(ci.wz, LayoutCache::SIZE) as usize;
        let t = self.sched_t[tz * LayoutCache::SIZE as usize + tx];
        if t.is_nan() {
            self.timeline.schedule_cell(ci).0
        } else {
            t
        }
    }

    /// Whether the blinking ground pixel `tw` at world pixel `sp` is lit this
    /// frame (the other way round on the ground cache's second look).
    #[inline]
    pub fn twinkle(&self, tw: Twinkle, sp: (i32, i32)) -> bool {
        let seen = match self.g_twinkle.get() {
            TwinkleSeen::None => TwinkleSeen::One(tw),
            TwinkleSeen::One(t) if t == tw => TwinkleSeen::One(tw),
            _ => TwinkleSeen::Several,
        };
        self.g_twinkle.set(seen);
        tw.lit(self, sp) != self.twinkle_flip
    }

    #[inline]
    pub fn win_lit(&self, s: u32, face: i32, id: i32) -> bool {
        if self.night < 0.05 {
            return false;
        }
        let r = u01(pcg(s
            ^ (face
                .wrapping_mul(7919)
                .wrapping_add(id.wrapping_mul(104_729))
                .wrapping_add(31)) as u32));
        let th = 0.62 * smoothstep(0.15, 0.85, self.night);
        r < th
    }
}

#[inline]
pub fn p_col(ramp: usize, shade: i32) -> i32 {
    ramp as i32 * 5 + shade.clamp(0, 4)
}

#[inline]
pub fn shade_of(idx: i32) -> i32 {
    idx - (idx / 5) * 5
}

#[inline]
pub fn darker(idx: i32) -> i32 {
    if shade_of(idx) > 0 { idx - 1 } else { idx }
}

#[inline]
pub fn lighter(idx: i32) -> i32 {
    if shade_of(idx) < 4 { idx + 1 } else { idx }
}

#[inline]
pub fn bayer4(px: i32, py: i32) -> f32 {
    const B: [i32; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
    let x = (px & 3) as usize;
    let y = (py & 3) as usize;
    (B[y * 4 + x] as f32 + 0.5) / 16.0
}

#[inline]
pub fn win_col(s: u32, face: i32, id: i32, sh: i32) -> i32 {
    let r = u01(pcg(s
        ^ (face
            .wrapping_mul(7919)
            .wrapping_add(id.wrapping_mul(104_729))
            .wrapping_add(77)) as u32));
    if r < 0.20 {
        p_col(R_LED, sh)
    } else if r < 0.34 {
        p_col(R_LIGHT, (sh - 1).max(2))
    } else {
        p_col(R_LIGHT, sh)
    }
}

// ---------------------------------------------------------------- iso geometry

#[inline]
pub fn cr2(ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    ax * by - ay * bx
}

#[inline]
pub fn in_tri(p: (f32, f32), a: (f32, f32), b: (f32, f32), c: (f32, f32)) -> bool {
    let e0 = cr2(b.0 - a.0, b.1 - a.1, p.0 - a.0, p.1 - a.1);
    let e1 = cr2(c.0 - b.0, c.1 - b.1, p.0 - b.0, p.1 - b.1);
    let e2 = cr2(a.0 - c.0, a.1 - c.1, p.0 - c.0, p.1 - c.1);
    (e0 >= 0.0 && e1 >= 0.0 && e2 >= 0.0) || (e0 <= 0.0 && e1 <= 0.0 && e2 <= 0.0)
}

#[inline]
pub fn in_quad(p: (f32, f32), a: (f32, f32), b: (f32, f32), c: (f32, f32), d: (f32, f32)) -> bool {
    let e0 = cr2(b.0 - a.0, b.1 - a.1, p.0 - a.0, p.1 - a.1);
    let e1 = cr2(c.0 - b.0, c.1 - b.1, p.0 - b.0, p.1 - b.1);
    let e2 = cr2(d.0 - c.0, d.1 - c.1, p.0 - c.0, p.1 - c.1);
    let e3 = cr2(a.0 - d.0, a.1 - d.1, p.0 - d.0, p.1 - d.1);
    (e0 >= 0.0 && e1 >= 0.0 && e2 >= 0.0 && e3 >= 0.0)
        || (e0 <= 0.0 && e1 <= 0.0 && e2 <= 0.0 && e3 <= 0.0)
}

#[inline]
pub fn in_ell(p: (f32, f32), c: (f32, f32), r: (f32, f32)) -> bool {
    let dx = (p.0 - c.0) / r.0;
    let dy = (p.1 - c.1) / r.1;
    dx * dx + dy * dy <= 1.0
}

#[inline]
pub fn seg_d(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let pax = p.0 - a.0;
    let pay = p.1 - a.1;
    let bax = b.0 - a.0;
    let bay = b.1 - a.1;
    let denom = bax * bax + bay * bay;
    let h = if denom > 0.0 {
        ((pax * bax + pay * bay) / denom).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (pax - bax * h).hypot(pay - bay * h)
}

// ---------------------------------------------------------------- planes

pub fn plane_uv(d: (f32, f32), wd: (f32, f32), len: f32) -> (f32, f32) {
    let a = d.0 / 16.0;
    let b = -d.1 / 8.0;
    let wx = (a + b) * 0.5;
    let wz = (b - a) * 0.5;
    (
        (wx * wd.0 + wz * wd.1) / len,
        (wx * -wd.1 + wz * wd.0) / len,
    )
}

pub fn plane_shape(d: (f32, f32), wd: (f32, f32), len: f32, livery: usize, kind: i32) -> i32 {
    let (u, v) = plane_uv(d, wd, len);
    let av = v.abs();
    if u.abs() > 0.56 || av > 0.52 {
        return TR;
    }
    if kind == 1 {
        if av < 0.055 && u > -0.5 && u < 0.40 {
            return p_col(R_WHITE, if v > 0.0 { 3 } else { 4 });
        }
        if (0.40..0.46).contains(&u) && av < 0.17 {
            return p_col(R_METAL, 2);
        }
        if (0.04..0.19).contains(&u) && av < 0.5 {
            return p_col(livery, if v > 0.0 { 2 } else { 3 });
        }
        if (-0.5..-0.37).contains(&u) && av < 0.19 {
            return p_col(livery, 3);
        }
        return TR;
    }
    let fr = 0.05;
    let taper = if u < -0.28 {
        fr * (1.0 - (-0.28 - u) * 2.0)
    } else {
        fr
    };
    let nose = 0.5 - (av / fr) * (av / fr) * 0.06;
    if av < taper && u > -0.52 && u < nose {
        if u > 0.40 && v < 0.0 {
            return p_col(R_GLASSD, 2);
        }
        if av < fr * 0.35 && u < 0.3 {
            return p_col(livery, 3);
        }
        return p_col(R_WHITE, if v > 0.0 { 3 } else { 4 });
    }
    let le = 0.10 - 0.40 * av;
    let te = -0.12 - 0.20 * av;
    if av < 0.47 && u < le && u > te {
        return p_col(R_METAL, if v > 0.0 { 3 } else { 4 });
    }
    if (av - 0.17).abs() < 0.03 && u >= le && u < le + 0.10 {
        return p_col(R_METAL, 1);
    }
    let tle = -0.37 - 0.45 * av;
    let tte = -0.47 - 0.15 * av;
    if av < 0.18 && u < tle && u > tte {
        return p_col(R_METAL, 3);
    }
    TR
}

pub fn plane_fin(d: (f32, f32), wd: (f32, f32), len: f32, livery: usize, fh: f32) -> i32 {
    let fx = 16.0 * (wd.0 - wd.1) * len;
    let fy = -8.0 * (wd.0 + wd.1) * len;
    let b0 = (fx * -0.30, fy * -0.30);
    let b1 = (fx * -0.50, fy * -0.50);
    let tp = (fx * -0.56, fy * -0.56 + fh);
    if in_tri(d, b0, b1, tp) || seg_d(d, b1, tp) < 0.55 {
        return p_col(livery, if d.1 > fh * 0.55 { 2 } else { 3 });
    }
    TR
}

pub fn plane_full(
    d: (f32, f32),
    wd: (f32, f32),
    len: f32,
    livery: usize,
    kind: i32,
    fh: f32,
) -> i32 {
    if kind == 0 {
        let c = plane_fin(d, wd, len, livery, fh);
        if c >= 0 {
            return c;
        }
    }
    let c = plane_shape(d, wd, len, livery, kind);
    if c >= 0 {
        return c;
    }
    if plane_shape((d.0 + 1.0, d.1), wd, len, livery, kind) >= 0
        || plane_shape((d.0 - 1.0, d.1), wd, len, livery, kind) >= 0
        || plane_shape((d.0, d.1 + 1.0), wd, len, livery, kind) >= 0
        || plane_shape((d.0, d.1 - 1.0), wd, len, livery, kind) >= 0
    {
        return p_col(R_OUT, 1);
    }
    TR
}

// ---------------------------------------------------------------- airship

/// Half the length of the hull of an airship, and half its height.
pub const AIRSHIP: (f32, f32) = (22.0, 7.5);

/// Pixel `d` of an airship that heads for `wd`, round the middle of its hull; without the outline.
pub fn airship_shape(d: (f32, f32), wd: (f32, f32), livery: usize) -> i32 {
    let (half, tall) = AIRSHIP;
    let (fx, fy) = (16.0 * (wd.0 - wd.1), -8.0 * (wd.0 + wd.1));
    let far = fx.hypot(fy).max(1e-3);
    let ahead = (fx / far, fy / far);
    let along = d.0 * ahead.0 + d.1 * ahead.1;
    // Upwards on the screen, whichever way it flies.
    let across = (d.1 * ahead.0 - d.0 * ahead.1) * if ahead.0 < 0.0 { -1.0 } else { 1.0 };
    let u = along / half;
    let fin = (-1.08..-0.62).contains(&u);
    if fin && across.abs() < 1.0 {
        return p_col(livery, 1);
    }
    if u.abs() < 1.0 {
        // Blunt ahead, pointed behind.
        let wide = if u > 0.0 {
            (1.0 - u * u).sqrt()
        } else {
            (1.0 - u * u).powf(0.8)
        };
        let v = across / (tall * wide).max(0.1);
        if v.abs() <= 1.0 {
            let ramp = if (-0.28..0.05).contains(&v) || u > 0.88 {
                livery
            } else {
                R_WHITE
            };
            let light = match v {
                v if v > 0.45 => 4,
                v if v > -0.3 => 3,
                v if v > -0.7 => 2,
                _ => 1,
            };
            return p_col(ramp, light);
        }
    }
    if fin && across.abs() < 8.0 - (u + 0.62).abs() * 4.0 && across.abs() < (-0.55 - u) * 30.0 {
        return p_col(livery, if across > 0.0 { 3 } else { 2 });
    }
    TR
}

/// The cabin under the hull: whether `d` is in it, and in one of its windows.
pub fn airship_cabin(d: (f32, f32)) -> Option<bool> {
    let y = d.1 + AIRSHIP.1 + 2.5;
    ((-5.0..5.0).contains(&d.0) && (-1.5..2.5).contains(&y))
        .then(|| (0.0..1.0).contains(&y) && (d.0 + 5.0) as i32 % 3 != 0)
}

// ---------------------------------------------------------------- shared sprite helpers

#[inline]
pub fn i_box(qx: i32, qy: i32, l: i32, r: i32, h: i32) -> (i32, (i32, i32)) {
    let a = 2 * qy - qx;
    let b = 2 * qy + qx + 1;
    let at = a - 2 * h;
    let bt = b - 2 * h;
    if at >= 0 && at < 4 * l && bt >= 0 && bt < 4 * r {
        return (F_TOP, (at, bt));
    }
    if qx < 0 && qx >= -2 * l && b >= 0 && b < 2 * h {
        return (F_LEFT, (-qx - 1, b >> 1));
    }
    if qx >= 0 && qx < 2 * r && a >= 0 && a < 2 * h {
        return (F_RIGHT, (qx, a >> 1));
    }
    (F_NONE, (0, 0))
}

#[inline]
pub fn in_diamond(qx: i32, qy: i32, l: i32, r: i32) -> (bool, (i32, i32)) {
    let a = 2 * qy - qx;
    let b = 2 * qy + qx + 1;
    (a >= 0 && a < 4 * l && b >= 0 && b < 4 * r, (a, b))
}

#[inline]
pub fn shade_box(face: i32, fc: (i32, i32), l: i32, r: i32, ramp: usize) -> i32 {
    if face == F_TOP {
        if fc.0 >= 4 * l - 2 || fc.1 >= 4 * r - 2 {
            return p_col(ramp, 1);
        }
        if fc.0 < 2 || fc.1 < 2 {
            return p_col(ramp, 4);
        }
        return p_col(ramp, 3);
    }
    if face == F_LEFT {
        if fc.0 == 2 * l - 1 {
            return p_col(ramp, 0);
        }
        if fc.0 == 0 {
            return p_col(ramp, 3);
        }
        return p_col(ramp, if fc.1 == 0 { 1 } else { 2 });
    }
    if face == F_RIGHT {
        if fc.0 == 2 * r - 1 {
            return p_col(ramp, 0);
        }
        return p_col(ramp, if fc.1 == 0 { 0 } else { 1 });
    }
    TR
}

#[inline]
pub fn fpt(fs: f32, ft: f32) -> (f32, f32) {
    (2.0 * (ft - fs), fs + ft)
}

pub fn roof_face(mut p: (f32, f32), mut l: i32, mut r: i32, h_i: i32, rh: i32, rtype: i32) -> i32 {
    let h = h_i as f32;
    if rtype == 1 {
        p.0 = -p.0;
        std::mem::swap(&mut l, &mut r);
    }
    let ft = (0.0, h);
    let lt = {
        let v = fpt(l as f32, 0.0);
        (v.0, v.1 + h)
    };
    let rt = {
        let v = fpt(0.0, r as f32);
        (v.0, v.1 + h)
    };
    let bt = {
        let v = fpt(l as f32, r as f32);
        (v.0, v.1 + h)
    };
    if rtype <= 1 {
        let rg = {
            let v = fpt(0.0, r as f32 * 0.5);
            (v.0, v.1 + h + rh as f32)
        };
        let lg = {
            let v = fpt(l as f32, 0.0);
            (rg.0 + v.0, rg.1 + v.1)
        };
        let mut face = if in_quad(p, ft, lt, lg, rg) {
            1
        } else if in_tri(p, ft, rg, rt) {
            3
        } else if in_quad(p, rg, lg, bt, rt) {
            5
        } else {
            0
        };
        if rtype == 1 {
            if face == 1 {
                face = 2;
            } else if face == 3 {
                face = 4;
            }
        }
        return face;
    }
    let hl = (l.min(r) as f32) * 0.5;
    let p1 = {
        let v = fpt(hl, hl);
        (v.0, v.1 + h + rh as f32)
    };
    let p2 = if l >= r {
        let v = fpt(l as f32 - hl, hl);
        (v.0, v.1 + h + rh as f32)
    } else {
        let v = fpt(hl, r as f32 - hl);
        (v.0, v.1 + h + rh as f32)
    };
    if l >= r {
        if in_quad(p, ft, lt, p2, p1) {
            return 1;
        }
        if in_tri(p, ft, p1, rt) {
            return 2;
        }
        if in_quad(p, rt, p1, p2, bt) || in_tri(p, lt, bt, p2) {
            return 5;
        }
    } else {
        if in_tri(p, ft, lt, p1) {
            return 1;
        }
        if in_quad(p, ft, p1, p2, rt) {
            return 2;
        }
        if in_quad(p, lt, bt, p2, p1) || in_tri(p, rt, p2, bt) {
            return 5;
        }
    }
    0
}

#[allow(clippy::too_many_arguments)]
pub fn shade_roof(
    q: (i32, i32),
    l: i32,
    r: i32,
    h: i32,
    rh: i32,
    rtype: i32,
    roof_ramp: usize,
    wall_ramp: usize,
    snow: bool,
) -> i32 {
    let p = (q.0 as f32 + 0.5, q.1 as f32 + 0.5);
    let f = roof_face(p, l, r, h, rh, rtype);
    if f == 0 {
        return TR;
    }
    let up = roof_face((p.0, p.1 + 1.0), l, r, h, rh, rtype) == 0;
    let lf = roof_face((p.0 - 1.0, p.1), l, r, h, rh, rtype) == 0;
    let rt = roof_face((p.0 + 1.0, p.1), l, r, h, rh, rtype) == 0;
    let dn = roof_face((p.0, p.1 - 1.0), l, r, h, rh, rtype) == 0;
    if f == 3 || f == 4 {
        if up || lf || rt {
            return p_col(roof_ramp, if f == 3 { 1 } else { 2 });
        }
        return p_col(wall_ramp, if f == 3 { 1 } else { 2 });
    }
    let base = if f == 1 {
        3
    } else if f == 2 {
        1
    } else {
        2
    };
    if snow {
        if dn {
            return p_col(R_SNOW, if f == 2 { 1 } else { 2 });
        }
        if up || lf || rt {
            return p_col(R_SNOW, if f == 2 { 2 } else { 3 });
        }
        return p_col(
            R_SNOW,
            if f == 1 {
                4
            } else if f == 2 {
                2
            } else {
                3
            },
        );
    }
    if up {
        return p_col(roof_ramp, if f == 1 { 4 } else { base + 1 });
    }
    if lf || rt {
        return p_col(roof_ramp, 0);
    }
    let tile = (q.1 + if f == 1 { q.0 >> 1 } else { -(q.0 >> 1) }).rem_euclid(3);
    p_col(roof_ramp, base - i32::from(tile == 0))
}

pub fn i_cyl(p: (f32, f32), c: (f32, f32), r: f32, h: f32) -> (i32, f32, f32) {
    let dx = p.0 - c.0;
    let dy = p.1 - c.1;
    let nx = dx / r;
    if dx.abs() >= r {
        return (0, nx, 0.0);
    }
    let e = 0.5 * r * (1.0 - nx * nx).max(0.0).sqrt();
    let dty = (dy - h) / (0.5 * r);
    if nx * nx + dty * dty <= 1.0 {
        return (2, nx, h);
    }
    if dy >= -e && dy < h {
        return (1, nx, dy + e);
    }
    (0, nx, 0.0)
}

#[inline]
pub fn cyl_shade(nx: f32) -> i32 {
    if nx < -0.86 {
        2
    } else if nx < -0.62 {
        3
    } else if nx < -0.40 {
        4
    } else if nx < -0.05 {
        3
    } else if nx < 0.45 {
        2
    } else if nx < 0.82 {
        1
    } else {
        0
    }
}

pub fn i_cone(p: (f32, f32), c: (f32, f32), r: f32, h: f32) -> (bool, f32) {
    let dx = p.0 - c.0;
    let dy = p.1 - c.1;
    if dy > h {
        return (false, 0.0);
    }
    if dy < 0.0 {
        let dex = dx / r;
        let dey = dy / (0.5 * r);
        return (dex * dex + dey * dey <= 1.0, dex);
    }
    let w = r * (1.0 - dy / h);
    let nx = dx / w.max(0.6);
    (dx.abs() <= w, nx)
}

pub fn i_dome(p: (f32, f32), c: (f32, f32), r: f32, hd: f32) -> (bool, (f32, f32)) {
    let dx = p.0 - c.0;
    let dy = p.1 - c.1;
    let n = if dy >= 0.0 {
        (dx / r, dy / hd)
    } else {
        (dx / r, dy / (0.5 * r))
    };
    (n.0 * n.0 + n.1 * n.1 <= 1.0, n)
}

#[inline]
pub fn ball_shade(n: (f32, f32), sp: (i32, i32)) -> i32 {
    let nn = n.0 * n.0 + n.1 * n.1;
    let mut l = n.0 * -0.62 + n.1 * 0.70 + 0.18 * (1.0 - nn);
    l += (bayer4(sp.0, sp.1) - 0.5) * 0.16;
    if l > 0.62 {
        4
    } else if l > 0.22 {
        3
    } else if l > -0.25 {
        2
    } else if l > -0.62 {
        1
    } else {
        0
    }
}

#[inline]
fn lobe_r(dx: f32, dy: f32, r: f32, ph: f32) -> f32 {
    let a = dy.atan2(dx);
    r * (1.0 + 0.10 * (5.0 * a + ph).sin() + 0.05 * (9.0 * a + ph * 1.7).sin())
}

#[allow(clippy::too_many_arguments)]
pub fn blob(
    p: (f32, f32),
    c0: (f32, f32),
    r0: f32,
    c1: (f32, f32),
    r1: f32,
    c2: (f32, f32),
    r2: f32,
    ph: f32,
) -> (bool, (f32, f32)) {
    let d0 = (p.0 - c0.0, p.1 - c0.1);
    let d1 = (p.0 - c1.0, p.1 - c1.1);
    let d2 = (p.0 - c2.0, p.1 - c2.1);
    let k0 = d0.0.hypot(d0.1) / lobe_r(d0.0, d0.1, r0, ph);
    let k1 = if r1 > 0.0 {
        d1.0.hypot(d1.1) / lobe_r(d1.0, d1.1, r1, ph + 2.0)
    } else {
        9.0
    };
    let k2 = if r2 > 0.0 {
        d2.0.hypot(d2.1) / lobe_r(d2.0, d2.1, r2, ph + 4.0)
    } else {
        9.0
    };
    let k = k0.min(k1.min(k2));
    let wsum = r0 + r1.max(0.0) + r2.max(0.0);
    let ccx = (c0.0 * r0
        + if r1 > 0.0 { c1.0 * r1 } else { 0.0 }
        + if r2 > 0.0 { c2.0 * r2 } else { 0.0 })
        / wsum;
    let ccy = (c0.1 * r0
        + if r1 > 0.0 { c1.1 * r1 } else { 0.0 }
        + if r2 > 0.0 { c2.1 * r2 } else { 0.0 })
        / wsum;
    let rr = r0.max(r1.max(r2)) * 1.25;
    let mut n = ((p.0 - ccx) / rr, (p.1 - ccy) / rr);
    let local = if k == k0 {
        (d0.0 / r0, d0.1 / r0)
    } else if k == k1 {
        (d1.0 / r1, d1.1 / r1)
    } else {
        (d2.0 / r2, d2.1 / r2)
    };
    n = (n.0 * 0.5 + local.0 * 0.5, n.1 * 0.5 + local.1 * 0.5);
    (k <= 1.0, n)
}

pub fn smoke(p: (f32, f32), o: (f32, f32), t: f32, s: u32) -> i32 {
    for k in 0..4 {
        let ph = (t * 0.28 + k as f32 * 0.25 + u01(s)).fract();
        let y = ph * 16.0;
        let cx = o.0 + y * 0.35 + (ph * 6.0 + k as f32).sin() * 0.8;
        let cy = o.1 + y;
        let r = 0.9 + ph * 1.6;
        if (p.0 - cx).hypot(p.1 - cy) < r {
            if ph > 0.75 && bayer4((p.0 * 7.0) as i32, (p.1 * 7.0) as i32) < (ph - 0.75) * 4.0 {
                continue;
            }
            return p_col(R_WHITE, if p.1 - cy > r * 0.2 { 4 } else { 2 });
        }
    }
    TR
}

pub fn eave_flicks_l(p: (f32, f32), l: i32, r: i32, h: i32) -> i32 {
    let lt = {
        let v = fpt(l as f32, 0.0);
        (v.0, v.1 + h as f32)
    };
    let rt = {
        let v = fpt(0.0, r as f32);
        (v.0, v.1 + h as f32)
    };
    let d1 = (p.0 - lt.0, p.1 - lt.1);
    let d2 = (p.0 - rt.0, p.1 - rt.1);
    if d1.0 < -0.5 && d1.0 > -2.6 && d1.1 > -0.5 && d1.1 < 1.5 + (-d1.0 - 0.5) * 0.6 {
        return p_col(R_TILEJ, 2);
    }
    if d2.0 > 0.5 && d2.0 < 2.6 && d2.1 > -0.5 && d2.1 < 1.5 + (d2.0 - 0.5) * 0.6 {
        return p_col(R_TILEJ, 1);
    }
    TR
}

// ---------------------------------------------------------------- ground lookups

#[derive(Clone, Copy, Debug)]
pub struct Nat {
    pub ramp: usize,
    pub snow: f32,
    pub sand: f32,
}

pub fn natural(ctx: &DrawCtx<'_>, wx: f32, wz: f32, sp: (i32, i32)) -> Nat {
    let cl = ctx.cfg.climate(wx, wz);
    let bw = WorldConfig::biome_w(cl);
    let j = (vnoise(wx * 1.6, wz * 1.6, 411, ctx.cfg.seed) - 0.5) * 0.55
        + (vnoise(wx * 4.7, wz * 4.7, 412, ctx.cfg.seed) - 0.5) * 0.25;
    let b = (bayer4(sp.0, sp.1) - 0.5) * 0.10;
    let ramp = if bw[0] + j + b > 0.5 {
        R_SNOW
    } else if bw[1] + j + b > 0.5 {
        R_SAND
    } else if bw[2] + j + b > 0.5 {
        R_MUD
    } else if cl[2] + j * 0.5 < 0.36 {
        R_GRASSDRY
    } else {
        R_GRASS
    };
    Nat {
        ramp,
        snow: bw[0] + j,
        sand: bw[1] + j,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Gs {
    pub cell: (i32, i32),
    pub f: (f32, f32),
    pub w: (f32, f32),
    pub ci: CellData,
    pub level: i32,
    pub zone: i32,
    pub cr: f32,
    pub al: f32,
}

pub fn gsample(ctx: &DrawCtx<'_>, sx: i32, sy: i32) -> Gs {
    let k = sx - 2 * sy;
    let m = -sx - 2 * sy;
    let i = fdiv(k - 1, 32);
    let j = fdiv(m - 2, 32);
    let fx = ((k - 32 * i) as f32 - 0.5) / 32.0;
    let fy = ((m - 32 * j) as f32 - 1.5) / 32.0;
    let wx = i as f32 + fx;
    let wz = j as f32 + fy;
    let ci = ctx.cell_info(i, j);
    let mut level = 0;
    let mut zone;
    let mut cr = 0.0;
    let mut al = 0.0;

    if ci.kind == K_ROAD {
        zone = Z_ROAD;
        let dir = ci.road_dir;
        let sw = 0.1875;
        let mut walk = false;
        let mut median = false;
        if dir == 1 || dir == 2 {
            let c = if dir == 1 { fy } else { fx };
            cr = c;
            al = if dir == 1 { wx } else { wz };
            if ci.avenue {
                let inner0 = ci.variant == 0;
                if inner0 {
                    median = c > 1.0 - 0.125;
                    walk = c < sw;
                } else {
                    median = c < 0.125;
                    walk = c > 1.0 - sw;
                }
            } else {
                walk = c < sw || c > 1.0 - sw;
            }
        } else if dir == 3 {
            let a = ci.arms;
            let xp = (a & 1) != 0;
            let xm = (a & 2) != 0;
            let zp = (a & 4) != 0;
            let zm = (a & 8) != 0;
            let ex = fx > 1.0 - sw;
            let bx = fx < sw;
            let ez = fy > 1.0 - sw;
            let bz = fy < sw;
            if !ci.avenue {
                walk = (ex && ez)
                    || (ex && bz)
                    || (bx && ez)
                    || (bx && bz)
                    || (ex && !xp)
                    || (bx && !xm)
                    || (ez && !zp)
                    || (bz && !zm);
            }
            cr = fy;
            al = wx;
        }
        if median {
            level = 1;
            zone = Z_MEDIAN;
        } else if ci.sidewalk && walk {
            level = 1;
            zone = Z_WALK;
        }
    } else if ci.kind == K_AIR {
        zone = Z_AIR;
        let rx = ci.road_dir == 1;
        al = if rx { wx } else { wz };
        cr = if rx { fy } else { fx };
    } else if ci.kind == K_RAIL {
        zone = Z_RAIL;
        level = -1;
        let dir = ci.road_dir;
        cr = if dir == 1 { fy } else { fx };
        al = if dir == 1 { wx } else { wz };
    } else if ci.kind == K_WATER {
        let sq = ctx.cfg.stream_query(wx, wz);
        let ld = if (ci.extra & 2) != 0 {
            ctx.cfg.lake_sd_raw(wx, wz)
        } else {
            1e9
        };
        if sq.sd < 0.0 || ld < 0.0 {
            level = -1;
            zone = Z_WATER;
            cr = sq.across;
            al = sq.along;
        } else {
            zone = Z_BANK;
        }
    } else {
        zone = if ci.kind == K_PARK {
            Z_PARK
        } else if ci.kind == K_PLAZA {
            Z_PLAZA
        } else {
            Z_LOT
        };
        if ci.urbanity > 0.52 {
            level = 1;
        }
    }

    Gs {
        cell: (i, j),
        f: (fx, fy),
        w: (wx, wz),
        ci,
        level,
        zone,
        cr,
        al,
    }
}
