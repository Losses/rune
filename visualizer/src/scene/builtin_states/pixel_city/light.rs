//! Night light: lamp pools on the ground (with the shop-front strips), the
//! soft halo round every lamp head, and the short halo round every lit pixel.
//!
//! Each lamp and each lit pixel writes into the pixels it reaches, under the
//! conditions the receiving pixel sets (its cell, its depth, the object it
//! shows). Everything is anchored to world pixels, so a camera step moves the
//! light with the city and never changes it.

use super::composite::{SceneBuffers, emissive_ramp, lamp_colour, lamp_of, park_lamp_of};
use super::sprites_core::{DrawCtx, bayer4};
use super::world::*;

/// Strongest lamp pool reaching one pixel: its strength and its colour.
#[derive(Clone, Copy, Debug, Default)]
pub struct PoolLight {
    pub best: f32,
    pub rgb: [f32; 3],
}

impl PoolLight {
    /// The pool level (`0..=2`) at world pixel `sp`.
    #[inline]
    pub fn level(&self, sp: (i32, i32)) -> i32 {
        if self.best > 0.58 {
            2
        } else if self.best > 0.24
            || (self.best > 0.04 && bayer4(sp.0, sp.1) < (self.best - 0.04) / 0.20)
        {
            1
        } else {
            0
        }
    }
}

/// The world cell coordinates of world pixel `(sx, sy)`.
#[inline]
fn world_of(sx: i32, sy: i32) -> (f32, f32) {
    let k = sx - 2 * sy;
    let m = -sx - 2 * sy;
    ((k as f32 - 0.5) / 32.0, (m as f32 - 1.5) / 32.0)
}

/// Cells whose lamps can reach the art viewport, padded by `pad` cells.
fn view_cells(cam: (i32, i32), w: usize, h: usize, lift: i32, pad: i32) -> (i32, i32, i32, i32) {
    let wi = w as i32;
    let hi = h as i32;
    let mut min_i = i32::MAX;
    let mut max_i = i32::MIN;
    let mut min_j = i32::MAX;
    let mut max_j = i32::MIN;
    for (sx, sy) in [
        (cam.0, cam.1),
        (cam.0 + wi, cam.1),
        (cam.0, cam.1 + hi),
        (cam.0 + wi, cam.1 + hi),
    ] {
        let sy = sy - lift;
        let i = fdiv(sx - 2 * sy - 1, 32);
        let j = fdiv(-sx - 2 * sy - 2, 32);
        min_i = min_i.min(i);
        max_i = max_i.max(i);
        min_j = min_j.min(j);
        max_j = max_j.max(j);
    }
    (min_i - pad, max_i + pad, min_j - pad, max_j + pad)
}

/// Clip a world-pixel box to the viewport; returns art-pixel bounds.
#[inline]
fn clip_box(
    x0: f32,
    x1: f32,
    y0: f32,
    y1: f32,
    cam: (i32, i32),
    w: usize,
    h: usize,
) -> Option<(i32, i32, i32, i32)> {
    let px0 = (x0.floor() as i32 - cam.0).max(0);
    let px1 = (x1.ceil() as i32 - cam.0).min(w as i32 - 1);
    let py0 = (y0.floor() as i32 - cam.1).max(0);
    let py1 = (y1.ceil() as i32 - cam.1).min(h as i32 - 1);
    (px0 <= px1 && py0 <= py1).then_some((px0, px1, py0, py1))
}

/// Raise `pool` wherever a round lamp pool at `lp` (radius `radius` cells) is
/// stronger than what is there.
#[allow(clippy::too_many_arguments)]
fn stamp_round_pool(
    lp: (f32, f32),
    radius: f32,
    rgb: [f32; 3],
    cam: (i32, i32),
    w: usize,
    h: usize,
    pool: &mut [PoolLight],
) {
    let cx = 16.0 * (lp.0 - lp.1);
    let cy = -8.0 * (lp.0 + lp.1);
    let rx = 16.0 * radius * 1.45;
    let ry = 8.0 * radius * 1.45;
    let Some((px0, px1, py0, py1)) = clip_box(cx - rx, cx + rx, cy - ry, cy + ry, cam, w, h) else {
        return;
    };
    for py in py0..=py1 {
        let sy = py + cam.1;
        let row = py as usize * w;
        for px in px0..=px1 {
            let wp = world_of(px + cam.0, sy);
            let d = (wp.0 - lp.0, wp.1 - lp.1);
            let intensity = 1.0 - (d.0 * d.0 + d.1 * d.1).sqrt() / radius;
            let slot = &mut pool[row + px as usize];
            if intensity > slot.best {
                *slot = PoolLight {
                    best: intensity,
                    rgb,
                };
            }
        }
    }
}

/// Light thrown across the pavement by an open shop in lot `c` onto the cell
/// in front of its `+z` (`n == 0`) or `+x` (`n == 1`) side.
#[allow(clippy::too_many_arguments)]
fn stamp_shop_front(
    c: (i32, i32),
    n: i32,
    rgb: [f32; 3],
    cam: (i32, i32),
    w: usize,
    h: usize,
    pool: &mut [PoolLight],
) {
    let c0 = if n == 0 { (c.0, c.1 + 1) } else { (c.0 + 1, c.1) };
    // The cell's pixels: K in [32 i + 1, 32 i + 32], M in [32 j + 2, 32 j + 33].
    let (k0, k1) = (32 * c0.0 + 1, 32 * c0.0 + 32);
    let (m0, m1) = (32 * c0.1 + 2, 32 * c0.1 + 33);
    let x0 = (k0 - m1) as f32 / 2.0;
    let x1 = (k1 - m0) as f32 / 2.0;
    let y0 = -(k1 + m1) as f32 / 4.0;
    let y1 = -(k0 + m0) as f32 / 4.0;
    let Some((px0, px1, py0, py1)) = clip_box(x0, x1, y0, y1, cam, w, h) else {
        return;
    };
    for py in py0..=py1 {
        let sy = py + cam.1;
        let row = py as usize * w;
        for px in px0..=px1 {
            let wp = world_of(px + cam.0, sy);
            if wp.0.floor() as i32 != c0.0 || wp.1.floor() as i32 != c0.1 {
                continue;
            }
            let (d, a) = if n == 0 {
                (wp.1 - c0.1 as f32, wp.0 - wp.0.floor())
            } else {
                (wp.0 - c0.0 as f32, wp.1 - wp.1.floor())
            };
            let intensity = (1.0 - d / 0.5) * if !(0.14..=0.86).contains(&a) { 0.35 } else { 0.9 };
            let slot = &mut pool[row + px as usize];
            if intensity > slot.best {
                *slot = PoolLight {
                    best: intensity,
                    rgb,
                };
            }
        }
    }
}

/// The open shop of commercial lot `c`, if any: the colour its windows throw.
fn shop_light(ctx: &DrawCtx<'_>, c: (i32, i32)) -> Option<[f32; 3]> {
    let ci = ctx.cell_info(c.0, c.1);
    if ci.kind != K_LOT || ci.cat != CAT_BUILD {
        return None;
    }
    if ci.zone != ZN_COM && ci.zone != ZN_CBD {
        return None;
    }
    if ctx.cell_impact_t(&ci) > ctx.time {
        return None;
    }
    let h = hsh2(c.0, c.1, 1411, ctx.cfg.seed);
    if (h & 3) == 0 {
        return None; // a closed shop
    }
    Some(if ci.style == ST_CYBER {
        if (h & 4) != 0 {
            [0.35, 0.95, 1.0]
        } else {
            [1.0, 0.40, 0.78]
        }
    } else if ci.style == ST_TOKYO && (h & 4) != 0 {
        [0.80, 0.95, 1.0]
    } else {
        [1.0, 0.76, 0.46]
    })
}

/// The lamp pool of every pixel of the viewport: street lamps, park lanterns and
/// shop fronts. Pixels no light reaches keep `best == 0`.
pub fn build_lamp_pools(
    ctx: &DrawCtx<'_>,
    cam: (i32, i32),
    w: usize,
    h: usize,
    pool: &mut [PoolLight],
) {
    pool.fill(PoolLight::default());
    let (i0, i1, j0, j1) = view_cells(cam, w, h, 0, 2);
    for j in j0..=j1 {
        for i in i0..=i1 {
            let ci = ctx.cell_info(i, j);
            if ci.kind == K_ROAD && ci.sidewalk {
                let dir = ci.road_dir;
                if (dir != 1 && dir != 2) || ctx.cell_impact_t(&ci) > ctx.time {
                    continue;
                }
                let along = if dir == 1 { i } else { j };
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
                    (i as f32 + 1.0 - 4.0 / 8.0, j as f32 + 1.0 - ft / 8.0)
                } else {
                    (i as f32 + 1.0 - ft / 8.0, j as f32 + 1.0 - 4.0 / 8.0)
                };
                let rgb = lamp_colour(ci.style, hsh2(i, j, 1401, ctx.cfg.seed));
                stamp_round_pool(lp, 0.72, rgb, cam, w, h, pool);
            } else if let Some((plp, _, prgb)) = park_lamp_of(ctx, (i, j)) {
                stamp_round_pool(plp, 0.6, prgb, cam, w, h, pool);
            } else if let Some(rgb) = shop_light(ctx, (i, j)) {
                stamp_shop_front((i, j), 0, rgb, cam, w, h, pool);
                stamp_shop_front((i, j), 1, rgb, cam, w, h, pool);
            }
        }
    }
}

/// The diagonal (`i + j + 1`) of the front-most cell, scanning front to back
/// along the column of world pixel `(sx, sy)`, that belongs to the sprite
/// anchored at `anchor`. Lamps behind that diagonal are hidden by the sprite.
pub fn obj_diag(ctx: &DrawCtx<'_>, sx: i32, sy: i32, anchor: (i32, i32)) -> f32 {
    const NF: i32 = 42;
    const NB: i32 = 2;
    let i0 = fdiv(sx - 2 * sy - 1, 32);
    let j0 = fdiv(-sx - 2 * sy - 2, 32);
    let right_half = sx >= 16 * (i0 - j0);
    // Cells of a sprite never lie in front of its anchor, so the scan can
    // start at the anchor's diagonal.
    let top = (anchor.0 + anchor.1 - i0 - j0).min(NF);
    for k in (-NB..=top).rev() {
        let c = if (k & 1) == 0 {
            let hh = k / 2;
            (i0 + hh, j0 + hh)
        } else {
            let hh = (k - 1) / 2;
            if right_half {
                (i0 + 1 + hh, j0 + hh)
            } else {
                (i0 + hh, j0 + 1 + hh)
            }
        };
        let ci = ctx.cell_info(c.0, c.1);
        if ci.arch != A_NONE
            && (c.0 + ci.anchor_off.0 as i32, c.1 + ci.anchor_off.1 as i32) == anchor
        {
            return (c.0 + c.1 + 1) as f32;
        }
    }
    (anchor.0 + anchor.1 + 1) as f32
}

/// The lamp-head halo of every pixel of the viewport, accumulated into `acc`.
///
/// A pixel takes the halo of the lamps in the 3×3 cells around the cell
/// `fdiv(K - 1, 32), fdiv(M - 2, 32)` of the point 11 px below it, within
/// `r² <= 400`, unless the object it shows stands in front of the lamp.
pub fn build_lamp_halos(
    ctx: &DrawCtx<'_>,
    bufs: &SceneBuffers<'_>,
    cam: (i32, i32),
    acc: &mut [[f32; 3]],
) {
    let (w, h) = (bufs.w, bufs.h);
    acc.fill([0.0; 3]);
    let (i0, i1, j0, j1) = view_cells(cam, w, h, 11, 1);
    for j in j0..=j1 {
        for i in i0..=i1 {
            for kind in 0..2 {
                let lamp = if kind == 0 {
                    lamp_of(ctx, (i, j))
                } else {
                    park_lamp_of(ctx, (i, j))
                };
                let Some((lp, hd, lc)) = lamp else {
                    continue;
                };
                let hs = (16.0 * (lp.0 - lp.1) + hd.0, -8.0 * (lp.0 + lp.1) + hd.1);
                let Some((px0, px1, py0, py1)) =
                    clip_box(hs.0 - 20.0, hs.0 + 20.0, hs.1 - 18.2, hs.1 + 18.2, cam, w, h)
                else {
                    continue;
                };
                let lamp_diag = lp.0 + lp.1 + 0.6;
                for py in py0..=py1 {
                    let sy = py + cam.1;
                    let dy = (sy as f32 + 0.5 - hs.1) * 1.1;
                    let row = py as usize * w;
                    // The pixel's 3x3 cell neighbourhood (from the point 11 px below it).
                    let gy = sy - 11;
                    for px in px0..=px1 {
                        let sx = px + cam.0;
                        let dx = sx as f32 + 0.5 - hs.0;
                        let r2 = dx * dx + dy * dy;
                        if r2 > 400.0 {
                            continue;
                        }
                        let ci0 = fdiv(sx - 2 * gy - 1, 32);
                        let cj0 = fdiv(-sx - 2 * gy - 2, 32);
                        if (i - ci0).abs() > 1 || (j - cj0).abs() > 1 {
                            continue;
                        }
                        let idx = row + px as usize;
                        if bufs.depth[idx] > 1 {
                            let an = bufs.anchor[idx];
                            if obj_diag(ctx, sx, sy, (an[0], an[1])) > lamp_diag {
                                continue; // something standing in front hides it
                            }
                        }
                        let g = 0.55 * (-r2 / 7.0).exp()
                            + 0.30 * (-r2 / 45.0).exp()
                            + 0.16 * (-r2 / 170.0).exp();
                        let a = &mut acc[idx];
                        a[0] += lc[0] * g;
                        a[1] += lc[1] * g;
                        a[2] += lc[2] * g;
                    }
                }
            }
        }
    }
}

/// The 12 neighbours a lit pixel's short halo reaches.
const HALO_TAPS: [(i32, i32); 12] = [
    (1, 0),
    (-1, 0),
    (0, 1),
    (0, -1),
    (1, 1),
    (-1, 1),
    (1, -1),
    (-1, -1),
    (2, 0),
    (-2, 0),
    (0, 2),
    (0, -2),
];

/// What a lit scene pixel throws into its neighbours' short halo: its ramp's
/// shade-3 colour times `0.045 + 0.035 * shade`, or nothing.
#[inline]
fn halo_source(col: i32, palette: &[[f32; 3]]) -> Option<[f32; 3]> {
    if col < 0 {
        return None;
    }
    let ramp = (col / 5) as usize;
    let sh = col - ramp as i32 * 5;
    if !emissive_ramp(ramp) || sh < 2 {
        return None;
    }
    let base = palette[ramp * 5 + 3];
    let k = 0.045 + 0.035 * sh as f32;
    Some([base[0] * k, base[1] * k, base[2] * k])
}

/// The short halo of every pixel, read from the scene buffer's colours (before
/// the composite changes them), clamped to `0.32` per channel.
pub fn build_light_halos(bufs: &SceneBuffers<'_>, palette: &[[f32; 3]], acc: &mut [[f32; 3]]) {
    let (w, h) = (bufs.w, bufs.h);
    acc.fill([0.0; 3]);
    if w < 5 || h < 5 {
        gather_light_halos(bufs, palette, acc, |_, _| true);
        return;
    }
    let falloff = HALO_TAPS.map(|(ox, oy)| (-((ox * ox + oy * oy) as f32) / 1.5).exp());
    // Interior targets (every tap in range): each lit pixel adds into the
    // pixels that read it.
    for sy in 0..h {
        for sx in 0..w {
            let Some(src) = halo_source(bufs.col[sy * w + sx], palette) else {
                continue;
            };
            for (&(ox, oy), &f) in HALO_TAPS.iter().zip(falloff.iter()) {
                let tx = sx as i32 - ox;
                let ty = sy as i32 - oy;
                if tx < 2 || ty < 2 || tx >= w as i32 - 2 || ty >= h as i32 - 2 {
                    continue;
                }
                let a = &mut acc[ty as usize * w + tx as usize];
                a[0] += src[0] * f;
                a[1] += src[1] * f;
                a[2] += src[2] * f;
            }
        }
    }
    // Border targets read clamped neighbours.
    gather_light_halos(bufs, palette, acc, |x, y| {
        x < 2 || y < 2 || x >= w - 2 || y >= h - 2
    });
    for a in acc.iter_mut() {
        *a = a.map(|c| c.min(0.32));
    }
}

/// The short halo of the targets `pick` selects, gathered from clamped neighbours.
fn gather_light_halos(
    bufs: &SceneBuffers<'_>,
    palette: &[[f32; 3]],
    acc: &mut [[f32; 3]],
    pick: impl Fn(usize, usize) -> bool,
) {
    let (w, h) = (bufs.w, bufs.h);
    for ty in 0..h {
        for tx in 0..w {
            if !pick(tx, ty) {
                continue;
            }
            let mut sum = [0.0f32; 3];
            for &(ox, oy) in &HALO_TAPS {
                let qx = (tx as i32 + ox).clamp(0, w as i32 - 1) as usize;
                let qy = (ty as i32 + oy).clamp(0, h as i32 - 1) as usize;
                if let Some(src) = halo_source(bufs.col[qy * w + qx], palette) {
                    let f = (-((ox * ox + oy * oy) as f32) / 1.5).exp();
                    sum[0] += src[0] * f;
                    sum[1] += src[1] * f;
                    sum[2] += src[2] * f;
                }
            }
            acc[ty * w + tx] = sum.map(|c| c.min(0.32));
        }
    }
}
