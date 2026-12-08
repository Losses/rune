//! Night light: lamp pools on the ground (with the shop-front strips) and the
//! soft halo round every lamp head.
//!
//! Each lamp writes into the pixels it reaches, under the
//! conditions the receiving pixel sets (its cell, its depth, the object it
//! shows). Everything is anchored to world pixels, so a camera step moves the
//! light with the city and never changes it.

use std::sync::OnceLock;

use super::composite::{Planes, SceneBuffers, lamp_colour, lamp_of, park_lamp_of};
use super::parallel::ThreadPool;
use super::sprites_core::{DrawCtx, bayer4};
use super::world::*;

/// A `&DrawCtx` shared across the lamp row bands.
///
/// SAFETY: the lamp passes only read `ctx`'s immutable fields (the layout,
/// timeline, schedule table and config); they never touch `g_twinkle` or any
/// other interior-mutable state, so concurrent reads are race-free.
struct SharedCtx<'a>(&'a DrawCtx<'a>);
unsafe impl Sync for SharedCtx<'_> {}

impl<'a> SharedCtx<'a> {
    /// Borrow the context. A method (not a field read) so a closure captures
    /// the whole `Sync` wrapper rather than the `!Sync` `&DrawCtx` field.
    #[inline]
    fn get(&self) -> &'a DrawCtx<'a> {
        self.0
    }
}

/// Samples of the lamp-head falloff over `r²` in `0..=400`. Linear
/// interpolation between them stays within `1.4e-5` of the three-Gaussian
/// sum, far below the `1/255` a finished pixel can show.
const HALO_STEPS: usize = 4096;
static HALO_FALLOFF: OnceLock<[f32; HALO_STEPS + 1]> = OnceLock::new();

fn halo_falloff() -> &'static [f32; HALO_STEPS + 1] {
    HALO_FALLOFF.get_or_init(|| {
        std::array::from_fn(|i| {
            let r2 = i as f32 * (400.0 / HALO_STEPS as f32);
            0.55 * (-r2 / 7.0).exp() + 0.30 * (-r2 / 45.0).exp() + 0.16 * (-r2 / 170.0).exp()
        })
    })
}

/// The lamp pool map of a frame: the strongest pool reaching each pixel and
/// its colour, planar so the composite reads contiguous SIMD loads. A pixel
/// no light reaches keeps `best == 0`; its colour is then never read.
pub struct PoolMap<'a> {
    pub best: &'a mut [f32],
    pub rgb: &'a mut Planes,
}

/// One row band of the pool map: band-local slices whose first row is art row
/// `y0`, so each band writes disjoint pixels while iterating every lamp.
struct BandPool<'a> {
    best: &'a mut [f32],
    rgb: [&'a mut [f32]; 3],
    y0: usize,
    w: usize,
}

impl BandPool<'_> {
    #[inline]
    fn idx(&self, px: i32, py: i32) -> usize {
        (py as usize - self.y0) * self.w + px as usize
    }

    #[inline]
    fn set(&mut self, idx: usize, rgb: [f32; 3]) {
        self.rgb[0][idx] = rgb[0];
        self.rgb[1][idx] = rgb[1];
        self.rgb[2][idx] = rgb[2];
    }
}

/// The pool level (`0..=2`) of pool strength `best` at world pixel `sp`.
#[inline]
pub fn pool_level(best: f32, sp: (i32, i32)) -> i32 {
    if best > 0.58 {
        2
    } else if best > 0.24 || (best > 0.04 && bayer4(sp.0, sp.1) < (best - 0.04) / 0.20) {
        1
    } else {
        0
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

/// Clip a world-pixel box to the viewport and to the inclusive art-row band
/// `band`; returns art-pixel bounds.
#[inline]
fn clip_box(
    x0: f32,
    x1: f32,
    y0: f32,
    y1: f32,
    cam: (i32, i32),
    w: usize,
    band: (i32, i32),
) -> Option<(i32, i32, i32, i32)> {
    let px0 = (x0.floor() as i32 - cam.0).max(0);
    let px1 = (x1.ceil() as i32 - cam.0).min(w as i32 - 1);
    let py0 = (y0.floor() as i32 - cam.1).max(band.0);
    let py1 = (y1.ceil() as i32 - cam.1).min(band.1);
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
    band: (i32, i32),
    pool: &mut BandPool<'_>,
) {
    let cx = 16.0 * (lp.0 - lp.1);
    let cy = -8.0 * (lp.0 + lp.1);
    let rx = 16.0 * radius * 1.45;
    let ry = 8.0 * radius * 1.45;
    let Some((px0, px1, py0, py1)) = clip_box(cx - rx, cx + rx, cy - ry, cy + ry, cam, w, band)
    else {
        return;
    };
    let r2 = radius * radius;
    for py in py0..=py1 {
        let sy = py + cam.1;
        for px in px0..=px1 {
            let wp = world_of(px + cam.0, sy);
            let d = (wp.0 - lp.0, wp.1 - lp.1);
            let d2 = d.0 * d.0 + d.1 * d.1;
            if d2 >= r2 {
                continue;
            }
            let idx = pool.idx(px, py);
            // only a pool reaching past the one already there can win, so
            // the square root is taken only where the comparison can flip
            let reach = (1.0 - pool.best[idx]) * radius;
            if d2 >= reach * reach {
                continue;
            }
            let intensity = 1.0 - d2.sqrt() / radius;
            if intensity > pool.best[idx] {
                pool.best[idx] = intensity;
                pool.set(idx, rgb);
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
    band: (i32, i32),
    pool: &mut BandPool<'_>,
) {
    let c0 = if n == 0 {
        (c.0, c.1 + 1)
    } else {
        (c.0 + 1, c.1)
    };
    // The cell's pixels: K in [32 i + 1, 32 i + 32], M in [32 j + 2, 32 j + 33].
    let (k0, k1) = (32 * c0.0 + 1, 32 * c0.0 + 32);
    let (m0, m1) = (32 * c0.1 + 2, 32 * c0.1 + 33);
    let x0 = (k0 - m1) as f32 / 2.0;
    let x1 = (k1 - m0) as f32 / 2.0;
    let y0 = -(k1 + m1) as f32 / 4.0;
    let y1 = -(k0 + m0) as f32 / 4.0;
    let Some((px0, px1, py0, py1)) = clip_box(x0, x1, y0, y1, cam, w, band) else {
        return;
    };
    for py in py0..=py1 {
        let sy = py + cam.1;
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
            let intensity = (1.0 - d / 0.5)
                * if !(0.14..=0.86).contains(&a) {
                    0.35
                } else {
                    0.9
                };
            let idx = pool.idx(px, py);
            if intensity > pool.best[idx] {
                pool.best[idx] = intensity;
                pool.set(idx, rgb);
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
/// shop fronts. Pixels no light reaches keep `best == 0`. Each row band iterates
/// every lamp but stamps only its own rows, so a pixel sees the lamps in the
/// same order as a single-threaded pass and the strongest-read ties are exact.
pub fn build_lamp_pools(
    ctx: &DrawCtx<'_>,
    cam: (i32, i32),
    w: usize,
    h: usize,
    pool: &mut PoolMap<'_>,
    threads: &ThreadPool,
) {
    pool.best.fill(0.0);
    let (i0, i1, j0, j1) = view_cells(cam, w, h, 0, 2);
    let ctx = SharedCtx(ctx);
    let (_, chunk) = threads.row_bands(h);
    let mut work: Vec<BandPool> = pool
        .best
        .chunks_mut(chunk * w)
        .zip(pool.rgb.bands_mut(chunk))
        .enumerate()
        .map(|(k, (best, rgb))| BandPool {
            best,
            rgb,
            y0: k * chunk,
            w,
        })
        .collect();
    threads.par_rows(&mut work, h, |_, band, y0, y1| {
        let ctx = ctx.get();
        let rows = (y0 as i32, y1 as i32 - 1);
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
                    stamp_round_pool(lp, 0.72, rgb, cam, w, rows, band);
                } else if let Some((plp, _, prgb)) = park_lamp_of(ctx, (i, j)) {
                    stamp_round_pool(plp, 0.6, prgb, cam, w, rows, band);
                } else if let Some(rgb) = shop_light(ctx, (i, j)) {
                    stamp_shop_front((i, j), 0, rgb, cam, w, rows, band);
                    stamp_shop_front((i, j), 1, rgb, cam, w, rows, band);
                }
            }
        }
    });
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
/// Each row band accumulates only its own rows, visiting the lamps in the same
/// order as a single-threaded pass so the per-pixel sums are bit-identical.
pub fn build_lamp_halos(
    ctx: &DrawCtx<'_>,
    bufs: &SceneBuffers<'_>,
    cam: (i32, i32),
    acc: &mut Planes,
    threads: &ThreadPool,
) {
    let (w, h) = (bufs.w, bufs.h);
    for ch in &mut acc.c {
        ch.fill(0.0);
    }
    let falloff = halo_falloff();
    let (i0, i1, j0, j1) = view_cells(cam, w, h, 11, 1);
    let ctx = SharedCtx(ctx);
    let (_, chunk) = threads.row_bands(h);
    let mut work = acc.bands_mut(chunk);
    threads.par_rows(&mut work, h, |_, rgb, y0, y1| {
        let ctx = ctx.get();
        let rows = (y0 as i32, y1 as i32 - 1);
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
                    let Some((px0, px1, py0, py1)) = clip_box(
                        hs.0 - 20.0,
                        hs.0 + 20.0,
                        hs.1 - 18.2,
                        hs.1 + 18.2,
                        cam,
                        w,
                        rows,
                    ) else {
                        continue;
                    };
                    let lamp_diag = lp.0 + lp.1 + 0.6;
                    for py in py0..=py1 {
                        let sy = py + cam.1;
                        let dy = (sy as f32 + 0.5 - hs.1) * 1.1;
                        let row = (py as usize - y0) * w;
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
                            let bidx = py as usize * w + px as usize;
                            if bufs.depth[bidx] > 1 {
                                let an = bufs.anchor[bidx];
                                if obj_diag(ctx, sx, sy, (an[0], an[1])) > lamp_diag {
                                    continue; // something standing in front hides it
                                }
                            }
                            let t = r2 * (HALO_STEPS as f32 / 400.0);
                            let k = (t as usize).min(HALO_STEPS - 1);
                            let f = t - k as f32;
                            let g = falloff[k] + (falloff[k + 1] - falloff[k]) * f;
                            let idx = row + px as usize;
                            rgb[0][idx] += lc[0] * g;
                            rgb[1][idx] += lc[1] * g;
                            rgb[2][idx] += lc[2] * g;
                        }
                    }
                }
            }
        }
    });
}

/// Mark every pixel of a street or park lamp head (`|dx| <= 2.5`,
/// `|dy| <= 2.0` from the head centre) with `1` in `mask`.
///
/// Each visible lamp stamps its ~5×5 head box once, checking the same 3×3
/// cell neighbourhood (from the point 11 px below the pixel) that a per-pixel
/// `lampHeadAt` query would, so the mask matches that query pixel for pixel
/// at a fraction of the cost.
pub fn build_lamp_head_mask(
    ctx: &DrawCtx<'_>,
    cam: (i32, i32),
    w: usize,
    h: usize,
    mask: &mut [u8],
) {
    mask.fill(0);
    let (i0, i1, j0, j1) = view_cells(cam, w, h, 11, 1);
    for j in j0..=j1 {
        for i in i0..=i1 {
            for kind in 0..2 {
                let lamp = if kind == 0 {
                    lamp_of(ctx, (i, j))
                } else {
                    park_lamp_of(ctx, (i, j))
                };
                let Some((lp, hd, _)) = lamp else {
                    continue;
                };
                let hs = (16.0 * (lp.0 - lp.1) + hd.0, -8.0 * (lp.0 + lp.1) + hd.1);
                // a conservative box around the exact head bounds, so the
                // f32 comparisons below decide every edge pixel
                let Some((px0, px1, py0, py1)) = clip_box(
                    hs.0 - 3.5,
                    hs.0 + 2.5,
                    hs.1 - 3.0,
                    hs.1 + 2.0,
                    cam,
                    w,
                    (0, h as i32 - 1),
                ) else {
                    continue;
                };
                for py in py0..=py1 {
                    let sy = py + cam.1;
                    let dy = sy as f32 + 0.5 - hs.1;
                    if dy.abs() > 2.0 {
                        continue;
                    }
                    let gy = sy - 11;
                    let row = py as usize * w;
                    for px in px0..=px1 {
                        let sx = px + cam.0;
                        let dx = sx as f32 + 0.5 - hs.0;
                        if dx.abs() > 2.5 {
                            continue;
                        }
                        let ci0 = fdiv(sx - 2 * gy - 1, 32);
                        let cj0 = fdiv(-sx - 2 * gy - 2, 32);
                        if (i - ci0).abs() > 1 || (j - cj0).abs() > 1 {
                            continue;
                        }
                        mask[row + px as usize] = 1;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::schedule::Timeline;
    use super::super::sprites_core::WaterCacheCell;
    use super::*;

    /// `lampHeadAt(P)` evaluated per pixel: the lamps of the 3×3 cells around
    /// the cell of the point 11 px below `P`, head box `|dx| <= 2.5`,
    /// `|dy| <= 2.0`.
    fn lamp_head_at(ctx: &DrawCtx<'_>, sx: i32, sy: i32) -> bool {
        let p = (sx as f32 + 0.5, sy as f32 + 0.5);
        let gy = sy - 11;
        let ci = fdiv(sx - 2 * gy - 1, 32);
        let cj = fdiv(-sx - 2 * gy - 2, 32);
        for dz in -1..=1 {
            for dx in -1..=1 {
                for kind in 0..2 {
                    let c = (ci + dx, cj + dz);
                    let lamp = if kind == 0 {
                        lamp_of(ctx, c)
                    } else {
                        park_lamp_of(ctx, c)
                    };
                    let Some((lp, hd, _)) = lamp else {
                        continue;
                    };
                    let hs = (16.0 * (lp.0 - lp.1) + hd.0, -8.0 * (lp.0 + lp.1) + hd.1);
                    if (p.0 - hs.0).abs() <= 2.5 && (p.1 - hs.1).abs() <= 2.0 {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// The stamped mask matches the per-pixel 3×3 query on every pixel, over
    /// several cameras and parities, with lamps actually present.
    #[test]
    fn lamp_head_mask_matches_per_pixel_queries() {
        let (w, h) = (215usize, 161usize);
        let mut layout = LayoutCache::new();
        let cfg = WorldConfig {
            seed: 1337,
            forced_style: -1,
        };
        let timeline = Timeline::new();
        let sched_t = vec![0.0f32; (LayoutCache::SIZE * LayoutCache::SIZE) as usize];
        let spec = [0.3f32; 64];
        let mut mask = vec![0u8; w * h];
        let (mut heads, mut checked) = (0usize, 0usize);
        for cam in [(0, 0), (1, 0), (0, 1), (-317, 941), (2048, -2049), (5, 5)] {
            let mid = (cam.0 as f32 + w as f32 / 2.0, cam.1 as f32 + h as f32 / 2.0);
            layout.update(
                ((mid.0 - 2.0 * mid.1) / 32.0).floor() as i32 - 128,
                ((-mid.0 - 2.0 * mid.1) / 32.0).floor() as i32 - 128,
                cfg,
            );
            let ctx = DrawCtx {
                cfg,
                layout: &layout,
                timeline: &timeline,
                sched_t: &sched_t,
                spec: &spec,
                time: 1e6,
                wall: 3.0,
                night: 1.0,
                dusk: 0.0,
                dawn: 0.0,
                beat: 0.0,
                bass: 0.5,
                hat: 0.2,
                shadow: 0.3,
                wind: 0.0,
                g_flag: 0,
                g_beam: 0,
                g_water: WaterCacheCell::default(),
                g_twinkle: Default::default(),
                twinkle_flip: false,
                g_style: 0,
                g_tree_style: 0,
            };
            build_lamp_head_mask(&ctx, cam, w, h, &mut mask);
            for py in 0..h {
                for px in 0..w {
                    let want = lamp_head_at(&ctx, px as i32 + cam.0, py as i32 + cam.1);
                    let got = mask[py * w + px] != 0;
                    assert_eq!(got, want, "cam {cam:?} pixel ({px}, {py})");
                    heads += usize::from(want);
                    checked += 1;
                }
            }
        }
        assert!(
            heads > 100,
            "only {heads} head pixels over {checked} checked"
        );
    }
}
