//! CPU isometric pixel-art renderer wiring `ground`, `sprites_nature`,
//! `sprites_road`, `sprites_bld`, `sprites_land`, `composite` and `picture`
//! using tight forward bounding-box evaluation.

use std::collections::HashMap;
use std::f32::consts::TAU;

use fearless_simd::Level;

use crate::scene::rv::{CpuSurface, DeviceTier};

use super::composite::{CompositeParams, CompositeScratch, Planes, SceneBuffers, composite_frame};
use super::glow::Glow;
use super::ground::{
    FishLane, fish_lanes, ground_color, lot_phase, lot_window, water_animate_lanes,
};
use super::lyrics::CityLyrics;
use super::palette::*;
use super::parallel::{ThreadPool, thread_count};
use super::picture::{Finish, Picture, Placement};
use super::schedule::{SkyObj, Timeline, eval_anim};
use super::sprites_bld::draw_p1;
use super::sprites_core::{
    DrawCtx, FLAG_ANIM_GND, FLAG_WATER_GND, TR, Twinkle, TwinkleSeen, WaterCacheCell, bayer4,
};
use super::sprites_land::draw_p2;
use super::sprites_nature::{
    draw_cemetery, draw_field, draw_paddy, draw_park, draw_playground, draw_reeds, draw_sports,
    draw_trees,
};
use super::sprites_road::{
    air_cell_has_content, build_road_plan, build_water_plan, draw_road, draw_road_static_back,
    draw_road_static_front, eval_water_dynamic, rail_cell_has_content, stamp_road_dynamic,
};
use super::world::*;

/// Quality / detail flags derived from the active visualizer tier (`T0..T3`).
#[derive(Clone, Copy, Debug)]
pub struct DetailBudget {
    pub reflections: bool,
    /// Tilt-shift depth of field, contrast and vignette.
    pub tilt_shift: bool,
    pub cloud_shadows: bool,
    pub wind: f32,
    pub max_sky_objs: usize,
    /// Worker threads of the frame pipeline's resident pool.
    pub threads: usize,
}

impl DetailBudget {
    pub fn for_tier(tier: DeviceTier) -> Self {
        let threads = thread_count(tier);
        match tier {
            // T0: embedded / Radxa ZERO 3W
            DeviceTier::T0 => Self {
                reflections: false,
                tilt_shift: false,
                cloud_shadows: false,
                wind: 0.0,
                max_sky_objs: 4,
                threads,
            },
            // T1: low-end mobile / integrated
            DeviceTier::T1 => Self {
                reflections: false,
                tilt_shift: false,
                cloud_shadows: true,
                wind: 0.0,
                max_sky_objs: 8,
                threads,
            },
            // T2 & T3: full detail
            DeviceTier::T2 | DeviceTier::T3 => Self {
                reflections: true,
                tilt_shift: true,
                cloud_shadows: true,
                wind: 1.0,
                max_sky_objs: 12,
                threads,
            },
        }
    }
}

/// Compact cached non-transparent pixels `(qx, qy, raw_col)` for a settled,
/// non-animated sprite so it is evaluated only once per night bucket.
struct CachedSprite {
    pixels: Vec<(i16, i16, i16)>,
    last_used: u32,
}

/// Cached static road furniture split into back (behind cars) and front (over cars) layers.
struct CachedRoadSprite {
    back: Vec<(i16, i16, i16)>,
    front: Vec<(i16, i16, i16)>,
    last_used: u32,
}

/// What one visible cell contributes to Pass 2, collected in painter order.
#[derive(Clone, Copy)]
enum JobKind {
    /// Settled static sprite already in `sprite_cache`: stamp only.
    StaticHit { key: (i32, i32, u8), sway_sw: f32 },
    /// Settled static sprite: evaluate its full bbox once, stamp and cache it.
    StaticMiss { key: (i32, i32, u8), sway_sw: f32 },
    /// Dynamic road traffic; the static furniture comes from `road_cache`.
    Road { built: bool },
    /// Per-pixel dynamic sprite (or water craft) over a clipped screen bbox.
    Sprite {
        water: bool,
        sx0: i32,
        sx1: i32,
        sy0: i32,
        sy1: i32,
        grow: f32,
        squash: i32,
        y_off: i32,
        dither_appear: bool,
        appear_frac: f32,
    },
}

/// One visible cell of Pass 2. Sprite evaluation never reads the frame
/// buffers, so every job is evaluated independently on the worker pool into
/// its own reusable scratch; the results are then stamped into the canvas
/// serially in exact back-to-front painter order.
struct CellJob {
    i: i32,
    j: i32,
    fx: i32,
    fy: i32,
    depth_val: u16,
    multi: bool,
    prog: u8,
    ci: CellData,
    kind: JobKind,
    /// Evaluated dynamic pixels `(px, py, col, beam)` in screen space;
    /// `col = -1` marks a beam-only hit carrying `beam` (2 or 4).
    pixels: Vec<(i16, i16, i16, u8)>,
    /// Evaluated static-miss pixels `(qx, qy, col)` in cell-local space,
    /// moved into `sprite_cache` after stamping.
    static_pixels: Vec<(i16, i16, i16)>,
    /// Dense road traffic tile over `(gx0..gx0+gw, gy0..gy0+gh)` in cell-local
    /// space (`gw = 0` when the cell has no traffic on screen).
    road_col: Vec<i32>,
    road_beam: Vec<u8>,
    gx0: i32,
    gy0: i32,
    gw: i32,
    gh: i32,
}

impl CellJob {
    #[allow(clippy::too_many_arguments)]
    fn new(
        i: i32,
        j: i32,
        fx: i32,
        fy: i32,
        depth_val: u16,
        multi: bool,
        prog: u8,
        ci: CellData,
        kind: JobKind,
    ) -> Self {
        Self {
            i,
            j,
            fx,
            fy,
            depth_val,
            multi,
            prog,
            ci,
            kind,
            pixels: Vec::new(),
            static_pixels: Vec::new(),
            road_col: Vec::new(),
            road_beam: Vec::new(),
            gx0: 0,
            gy0: 0,
            gw: 0,
            gh: 0,
        }
    }
}

/// Append a job, reusing the scratch buffers of the slot it overwrites so a
/// steady camera never reallocates them.
fn push_job(jobs: &mut Vec<CellJob>, nj: &mut usize, mut job: CellJob) {
    if *nj < jobs.len() {
        let slot = &mut jobs[*nj];
        job.pixels = std::mem::take(&mut slot.pixels);
        job.static_pixels = std::mem::take(&mut slot.static_pixels);
        job.road_col = std::mem::take(&mut slot.road_col);
        job.road_beam = std::mem::take(&mut slot.road_beam);
        job.pixels.clear();
        job.static_pixels.clear();
        *slot = job;
    } else {
        jobs.push(job);
    }
    *nj += 1;
}

/// Evaluate one Pass 2 job into its own scratch buffers. Runs on any worker:
/// it reads only the shared frame uniforms and writes only the job's buffers.
fn eval_job(ctx: &mut DrawCtx<'_>, job: &mut CellJob, rp: &RenderParams<'_>, w: usize, h: usize) {
    let ci = job.ci;
    let (i, j) = (job.i, job.j);
    let (fx, fy) = (job.fx, job.fy);
    let (wi, hi) = (w as i32, h as i32);
    let qx_min = -16 * ci.fp.0 as i32;
    let qx_max = 16 * ci.fp.1 as i32 - 1;
    match job.kind {
        JobKind::StaticHit { .. } => {}
        JobKind::StaticMiss { .. } => {
            // Evaluate the full sprite bbox once, at rest (wind = 0).
            ctx.wind = 0.0;
            let full_qy_max = ci.top as i32 + 4;
            for qy in -8..=full_qy_max {
                let sy = fy + qy;
                for qx in qx_min..=qx_max {
                    let sp = (fx + qx, sy);
                    let col = match job.prog {
                        0 => draw_p0(ctx, &ci, (i, j), (qx, qy), 1.0, sp),
                        1 => draw_p1(ctx, &ci, (i, j), (qx, qy), 0, sp),
                        _ => draw_p2(ctx, &ci, (i, j), (qx, qy), 0, sp),
                    };
                    if col >= 0 {
                        job.static_pixels.push((qx as i16, qy as i16, col as i16));
                    }
                }
            }
        }
        JobKind::Road { .. } => {
            let plan = build_road_plan(ctx, &ci, (i, j));
            if plan.qx0 > plan.qx1 {
                return;
            }
            let qy_cap = if ci.bridge {
                48
            } else if ci.avenue {
                36
            } else {
                30
            };
            let gx0 = plan.qx0.max(qx_min).max(rp.cam_x - fx);
            let gx1 = plan.qx1.min(qx_max).min(rp.cam_x + wi - 1 - fx);
            let gy0 = plan.qy0.max(-8).max(rp.cam_y - fy);
            let gy1 = plan.qy1.min(qy_cap).min(rp.cam_y + hi - 1 - fy);
            if gx0 > gx1 || gy0 > gy1 {
                return;
            }
            let gw = gx1 - gx0 + 1;
            let gh = gy1 - gy0 + 1;
            let len = (gw * gh) as usize;
            job.road_col.resize(len, 0);
            job.road_beam.resize(len, 0);
            stamp_road_dynamic(
                ctx,
                &plan,
                &mut job.road_col,
                &mut job.road_beam,
                gx0,
                gy0,
                gw,
                gh,
                fx,
                fy,
            );
            job.gx0 = gx0;
            job.gy0 = gy0;
            job.gw = gw;
            job.gh = gh;
        }
        JobKind::Sprite {
            water,
            sx0,
            sx1,
            sy0,
            sy1,
            grow,
            squash,
            y_off,
            dither_appear,
            appear_frac,
        } => {
            if water {
                let wplan = build_water_plan(ctx, &ci, (i, j));
                if wplan.qx0 > wplan.qx1 {
                    return;
                }
                let wx0 = (fx + wplan.qx0.max(qx_min) - rp.cam_x).max(0);
                let wx1 = (fx + wplan.qx1.min(qx_max) - rp.cam_x).min(wi - 1);
                let wy0 = (fy + wplan.qy0.max(-8) - rp.cam_y).max(0);
                let wy1 = (fy + wplan.qy1.min(22) - rp.cam_y).min(hi - 1);
                for py in wy0..=wy1 {
                    let sy = rp.cam_y + py;
                    let qy = sy - fy;
                    for px in wx0..=wx1 {
                        let sx = rp.cam_x + px;
                        let qx = sx - fx;
                        let col = eval_water_dynamic(ctx, &wplan, (qx, qy), (sx, sy));
                        if col >= 0 {
                            job.pixels.push((px as i16, py as i16, col as i16, 0));
                        }
                    }
                }
                return;
            }
            let prog = job.prog;
            for py in sy0..=sy1 {
                let sy = rp.cam_y + py;
                let qy_raw = sy - fy;
                let qy = if prog == 0 { qy_raw } else { qy_raw - y_off };
                for px in sx0..=sx1 {
                    let sx = rp.cam_x + px;
                    let qx = sx - fx;
                    let sp = (sx, sy);
                    if dither_appear && bayer4(sx, sy) > appear_frac {
                        continue;
                    }
                    ctx.g_beam = 0;
                    let col = match prog {
                        0 => draw_p0(ctx, &ci, (i, j), (qx, qy), grow, sp),
                        1 => draw_p1(ctx, &ci, (i, j), (qx, qy), squash, sp),
                        _ => draw_p2(ctx, &ci, (i, j), (qx, qy), squash, sp),
                    };
                    if col >= 0 {
                        job.pixels.push((px as i16, py as i16, col as i16, 0));
                    } else if ctx.g_beam > 0 {
                        // Headlight beams brighten the ground even when no car pixel hit.
                        let bf = if ctx.g_beam >= 2 { 4 } else { 2 };
                        job.pixels.push((px as i16, py as i16, -1, bf));
                    }
                }
            }
        }
    }
}

/// Per-pixel painter depth of a multi-cell sprite. The front-to-back scan
/// attributes each screen column to the front-most footprint cell on it: at
/// `qx = sx - fx` that cell lies `offset` diagonals behind the anchor, so the
/// pixel takes the anchor depth minus `offset` (never below 2, the first
/// object depth). A tree drawn earlier in front of a wonder therefore keeps
/// its pixels instead of being painted over by the wonder's anchor depth.
#[inline]
fn px_depth(anchor_depth: u16, qx: i32) -> u16 {
    let offset = if qx >= 0 { qx / 16 } else { (-1 - qx) / 16 };
    (anchor_depth as i32 - offset).max(2) as u16
}

/// World-anchored toroidal cache slot for static water fields. Tagged by the
/// exact world pixel (packed `i16` pair) + generation so camera pans never
/// shift or copy it, and stale slots (revisited world pixels after a
/// palette/shadow change) miss. 32 bytes total.
#[derive(Clone, Copy, Default)]
struct WaterEntry {
    tag: u32,
    generation: u32,
    cell: WaterCacheCell,
}

const _: () = assert!(std::mem::size_of::<WaterEntry>() == 32);

/// Pack world coordinates into an `i16` pair tag; `None` when out of range
/// (such pixels are simply never cached, so correctness is unaffected).
#[inline]
fn water_tag(sx: i32, sy: i32) -> Option<u32> {
    let x = i16::try_from(sx).ok()?;
    let y = i16::try_from(sy).ok()?;
    Some(((x as u16 as u32) << 16) | y as u16 as u32)
}

#[inline]
fn water_store(
    cache: &mut [WaterEntry],
    slot: usize,
    sx: i32,
    sy: i32,
    generation: u32,
    cell: WaterCacheCell,
) {
    if let Some(tag) = water_tag(sx, sy) {
        cache[slot] = WaterEntry {
            tag,
            generation,
            cell,
        };
    }
}

/// Cached ground flags kept from `ground_color`: reflective water, drawn
/// again every frame, re-animated water.
const GND_MASK: u8 = (1 | FLAG_ANIM_GND | FLAG_WATER_GND) as u8;
/// Cached ground flag: the pixel blinks between the two colours kept for it
/// in `gnd_twinkle`.
const GND_TWINKLE: u8 = 32;

/// Both colours of a blinking ground pixel.
#[derive(Clone, Copy)]
struct CachedTwinkle {
    twinkle: Twinkle,
    off: i32,
    on: i32,
}

impl Default for CachedTwinkle {
    fn default() -> Self {
        Self {
            twinkle: Twinkle::Puddle,
            off: 0,
            on: 0,
        }
    }
}

/// Draw one ground pixel from scratch: its colour, its cache flags and, if it
/// blinks, both of its colours.
fn draw_ground(ctx: &mut DrawCtx<'_>, sx: i32, sy: i32) -> (i32, u8, Option<CachedTwinkle>) {
    ctx.g_flag = 0;
    ctx.g_beam = 0;
    ctx.g_twinkle.set(TwinkleSeen::None);
    let col = ground_color(ctx, sx, sy, (sx, sy));
    let mut fl = (ctx.g_flag as u8) & GND_MASK;
    let mut twinkle = None;
    match ctx.g_twinkle.get() {
        TwinkleSeen::None => {}
        TwinkleSeen::One(tw) => {
            let kept = (ctx.g_flag, ctx.g_beam, ctx.g_water);
            ctx.twinkle_flip = true;
            let other = ground_color(ctx, sx, sy, (sx, sy));
            ctx.twinkle_flip = false;
            (ctx.g_flag, ctx.g_beam, ctx.g_water) = kept;
            let (on, off) = if tw.lit(ctx, (sx, sy)) {
                (col, other)
            } else {
                (other, col)
            };
            if on != off {
                fl |= GND_TWINKLE;
                twinkle = Some(CachedTwinkle {
                    twinkle: tw,
                    off,
                    on,
                });
            }
        }
        TwinkleSeen::Several => fl |= FLAG_ANIM_GND as u8,
    }
    (col, fl, twinkle)
}

/// Draw one ground pixel from scratch into the frame buffers, refreshing its
/// blinking-colour entry and its static water-cache slot.
fn draw_ground_into(
    out: &mut GroundOut<'_>,
    ctx: &mut DrawCtx<'_>,
    di: usize,
    sx: i32,
    sy: i32,
    wslot: usize,
    water_gen: u32,
) {
    let (col, fl, twinkle) = draw_ground(ctx, sx, sy);
    out.raw_col[di] = col;
    out.flags[di] = fl;
    if let Some(t) = twinkle {
        out.twinkle_next[di] = t;
    }
    if fl & FLAG_WATER_GND as u8 != 0 {
        water_store(out.water_cache, wslot, sx, sy, water_gen, ctx.g_water);
    }
}

/// The disjoint mutable frame buffers a from-scratch ground pixel writes into
/// (`ctx` keeps borrowing `IsoCanvas::sched_t`, so they cannot be reached
/// through a whole-canvas borrow). `water_cache` is a single ring row.
struct GroundOut<'a> {
    raw_col: &'a mut [i32],
    flags: &'a mut [u8],
    twinkle_next: &'a mut [CachedTwinkle],
    water_cache: &'a mut [WaterEntry],
}

/// Per-band hoisted fish lanes of the scrolling ground pass: `(k, fam)` key
/// plus the three lanes, a tiny linear cache over the handful of streams the
/// viewport spans. Each band owns one so workers never share mutable state.
type LaneCache = [((i32, i32), [FishLane; 3]); 8];

/// A frame plane handed to row-band workers as a raw pointer. Each band
/// reconstructs only its own disjoint rows, and the owner does not touch the
/// plane until the synchronous barrier returns, so no two workers alias.
struct PlanePtr<T>(*mut T);
impl<T> Clone for PlanePtr<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for PlanePtr<T> {}
// SAFETY: workers only ever materialize disjoint row bands of the plane.
unsafe impl<T> Sync for PlanePtr<T> {}

impl<T> PlanePtr<T> {
    /// The band's own `y0..y1` rows of a plane with `stride` entries per row.
    fn band<'a>(self, stride: usize, y0: usize, y1: usize) -> &'a mut [T] {
        // SAFETY: `y0..y1` is this band's exclusive row range; the caller's
        // barrier keeps the plane alive and untouched for the whole call.
        unsafe { std::slice::from_raw_parts_mut(self.0.add(y0 * stride), (y1 - y0) * stride) }
    }
}

/// The band's water-ring rows, split at the wrap point. `wh >= h`, so screen
/// row `y` maps to the unique ring row `(cam_y + y) % wh` and bands never
/// alias: the part up to the ring end (`wa`) and the wrapped part (`wb`).
fn water_band<'a>(
    ptr: PlanePtr<WaterEntry>,
    ww: usize,
    wh: usize,
    cam_y: i32,
    y0: usize,
    y1: usize,
) -> (&'a mut [WaterEntry], &'a mut [WaterEntry]) {
    let r0 = (cam_y + y0 as i32).rem_euclid(wh as i32) as usize;
    let len = y1 - y0;
    let a_rows = (wh - r0).min(len);
    let b_rows = len - a_rows;
    // SAFETY: `r0..r0 + a_rows` and `0..b_rows` are this band's exclusive ring
    // rows; no other band reaches them this frame.
    unsafe {
        (
            std::slice::from_raw_parts_mut(ptr.0.add(r0 * ww), a_rows * ww),
            std::slice::from_raw_parts_mut(ptr.0, b_rows * ww),
        )
    }
}

/// Ring row `ry` (relative to the band start) of a split water band.
fn water_row<'a>(
    wa: &'a mut [WaterEntry],
    wb: &'a mut [WaterEntry],
    a_rows: usize,
    ry: usize,
    ww: usize,
) -> &'a mut [WaterEntry] {
    if ry < a_rows {
        &mut wa[ry * ww..(ry + 1) * ww]
    } else {
        let r = ry - a_rows;
        &mut wb[r * ww..(r + 1) * ww]
    }
}

/// A fresh per-band draw context: the shared frame uniforms plus the borrowed
/// schedule table, with every mutable scratch field zeroed exactly as the
/// single-threaded pass initializes them.
fn ground_ctx<'a>(rp: &RenderParams<'a>, sched_t: &'a [f32]) -> DrawCtx<'a> {
    DrawCtx {
        cfg: rp.cfg,
        layout: rp.layout,
        timeline: rp.timeline,
        sched_t,
        spec: rp.spec,
        time: rp.time,
        wall: rp.wall,
        night: rp.night,
        dusk: rp.dusk.max(rp.dawn),
        dawn: rp.dawn,
        beat: rp.beat,
        bass: rp.bass,
        hat: rp.hat,
        shadow: rp.shadow,
        wind: rp.budget.wind,
        g_flag: 0,
        g_beam: 0,
        g_water: WaterCacheCell::default(),
        g_twinkle: Default::default(),
        twinkle_flip: false,
        g_style: 0,
        g_tree_style: 0,
    }
}

/// Reusable scratch buffers of the pixel-art renderer and its finishing stage.
pub struct IsoCanvas {
    pub w: usize,
    pub h: usize,
    /// Raw palette indices (`0..315`, or `-1`) before composite.
    raw_col: Vec<i32>,
    /// Depth order per pixel (`1` = ground, `2..` = sprite painter depth).
    pub(super) depth: Vec<u16>,
    /// Per-pixel flags (`bit0` = reflective water, `bit1..2` = headlight beam).
    flags: Vec<u8>,
    /// Cached static ground pixels (`w * h`) shifted incrementally as camera pans.
    gnd_col: Vec<i32>,
    gnd_flags: Vec<u8>,
    /// Both colours of each blinking cached ground pixel (`GND_TWINKLE`).
    gnd_twinkle: Vec<CachedTwinkle>,
    /// `gnd_twinkle` of the frame being drawn.
    twinkle_next: Vec<CachedTwinkle>,
    gnd_valid: bool,
    gnd_cam: (i32, i32),
    gnd_key: (u32, i32, u8, bool),
    /// Song time the cached ground was drawn at.
    gnd_time: f32,
    /// Static water fields cached by world pixel (never shifted on camera pan).
    /// Ring sized lazily in `resize()`: power-of-two width, height rounded up
    /// to a multiple of 32, so T0 allocates ~1.5 MiB instead of a fixed 11.5 MiB.
    water_cache: Vec<WaterEntry>,
    water_w: usize,
    water_h: usize,
    water_gen: u32,
    water_shadow_q: u16,
    /// World-pixel boxes of cached ground that may have changed since the last
    /// frame: the sweep of actively falling shadow casters, and lots that are
    /// being built or blooming.
    refresh_boxes: Vec<(i32, i32, i32, i32)>,
    /// Bounded cache of settled static sprites keyed by `(anchor_x, anchor_y, night_bucket)`.
    sprite_cache: HashMap<(i32, i32, u8), CachedSprite>,
    /// Bounded cache of static road furniture (back & front of traffic).
    road_cache: HashMap<(i32, i32, u8), CachedRoadSprite>,
    /// Pass 2 cell jobs of the current frame in painter order, with their
    /// scratch buffers reused across frames.
    jobs: Vec<CellJob>,
    sprite_cache_key: (u32, i32),
    /// Precomputed 256×256 toroidal `impact_t` table populated once per frame for visible cells.
    sched_t: Vec<f32>,
    frame_tick: u32,
    /// Anchor cell `(i, j)` of the sprite each `depth > 1` pixel shows.
    pub(super) anchor: Vec<[i32; 2]>,
    composite: CompositeScratch,
    /// Composited colour and light map of the current frame.
    rgb: Planes,
    light: Planes,
    glow: Glow,
    picture: Picture,
    /// Resident worker pool of the frame pipeline, sized by the tier's budget.
    pool: ThreadPool,
    /// Reusable per-band fish-lane caches of the scrolling ground pass.
    gnd_lanes: Vec<LaneCache>,
    /// SIMD level every kernel of the frame dispatches at.
    level: Level,
}

impl IsoCanvas {
    pub fn new() -> Self {
        Self {
            w: 0,
            h: 0,
            raw_col: Vec::new(),
            depth: Vec::new(),
            flags: Vec::new(),
            gnd_col: Vec::new(),
            gnd_flags: Vec::new(),
            gnd_twinkle: Vec::new(),
            twinkle_next: Vec::new(),
            gnd_valid: false,
            gnd_cam: (0, 0),
            gnd_key: (0, -1, 255, false),
            gnd_time: f32::NAN,
            water_cache: Vec::new(),
            water_w: 0,
            water_h: 0,
            water_gen: 1,
            water_shadow_q: u16::MAX,
            refresh_boxes: Vec::new(),
            sprite_cache: HashMap::with_capacity(512),
            road_cache: HashMap::with_capacity(512),
            jobs: Vec::new(),
            sprite_cache_key: (0, -1),
            sched_t: vec![f32::NAN; (LayoutCache::SIZE * LayoutCache::SIZE) as usize],
            frame_tick: 0,
            anchor: Vec::new(),
            composite: CompositeScratch::default(),
            rgb: Planes::default(),
            light: Planes::default(),
            glow: Glow::default(),
            picture: Picture::default(),
            pool: ThreadPool::new(1),
            gnd_lanes: Vec::new(),
            level: Level::new(),
        }
    }

    /// Resize the resident pool to `threads` workers, keeping it when the
    /// count already matches so a steady tier never respawns threads.
    fn ensure_pool(&mut self, threads: usize) {
        if self.pool.threads() != threads {
            self.pool = ThreadPool::new(threads);
        }
        self.gnd_lanes.resize_with(threads, LaneCache::default);
    }

    /// Dispatch every kernel at `level` (tests compare SIMD levels).
    #[cfg(test)]
    pub fn set_level(&mut self, level: Level) {
        self.level = level;
        self.glow = Glow::with_level(level);
        self.picture = Picture::with_level(level);
    }

    pub fn resize(&mut self, w: usize, h: usize) {
        if self.w != w || self.h != h {
            self.gnd_valid = false;
        }
        self.w = w;
        self.h = h;
        let len = w * h;
        self.raw_col.resize(len, 0);
        self.depth.resize(len, 0);
        self.flags.resize(len, 0);
        self.gnd_col.resize(len, 0);
        self.gnd_flags.resize(len, 0);
        self.gnd_twinkle.resize(len, CachedTwinkle::default());
        self.twinkle_next.resize(len, CachedTwinkle::default());
        self.anchor.resize(len, [0, 0]);
        // Toroidal water ring: power-of-two width for masked indexing, height
        // rounded to 32 rows. Both >= the viewport so visible water pixels
        // never alias each other within a frame.
        let ww = w.next_power_of_two().max(1);
        let wh = h.next_multiple_of(32).max(32);
        if self.water_w != ww || self.water_h != wh {
            self.water_w = ww;
            self.water_h = wh;
            self.water_cache.resize(ww * wh, WaterEntry::default());
        }
    }

    /// Drop the scrolling ground cache (e.g. after a timeline re-anchor) so the
    /// next frame recomputes every ground pixel and its cast shadows from scratch.
    pub fn invalidate_ground(&mut self) {
        self.gnd_valid = false;
    }

    /// The cached ground layer of the last frame (palette indices).
    #[cfg(test)]
    pub fn ground(&self) -> &[i32] {
        &self.gnd_col
    }

    /// The painter's per-pixel depth, palette colour and winning anchor.
    #[cfg(test)]
    pub fn layers(&self) -> (&[u16], &[i32], &[[i32; 2]]) {
        (&self.depth, &self.raw_col, &self.anchor)
    }

    /// How strongly nearby lights light each surface of the last frame.
    #[cfg(test)]
    pub fn glow_lit(&self) -> &[f32] {
        &self.glow.lit
    }

    /// Whether the last frame built the glow (night only).
    #[cfg(test)]
    pub fn glow_on(&self) -> bool {
        self.glow.on
    }

    /// Blinking pixels in the cached ground: snow, puddles, runway flashers.
    #[cfg(test)]
    pub fn twinkle_counts(&self) -> [usize; 3] {
        let mut n = [0; 3];
        for (fl, t) in self.gnd_flags.iter().zip(&self.gnd_twinkle) {
            if fl & GND_TWINKLE != 0 {
                n[match t.twinkle {
                    Twinkle::Snow { .. } => 0,
                    Twinkle::Puddle => 1,
                    Twinkle::Flasher { .. } => 2,
                }] += 1;
            }
        }
        n
    }

    /// Finish the frame rendered by [`render_city`] and pack it as one RGBA8
    /// texel per art pixel (`A = 255`).
    pub fn finish(&mut self, place: &Placement, fin: &Finish) -> CpuSurface {
        self.picture
            .finish(&self.rgb, &self.glow, place, fin, &self.pool)
    }
}

/// Parameters for one rendered frame of City Craft.
pub struct RenderParams<'a> {
    pub cam_x: i32,
    pub cam_y: i32,
    pub time: f32,
    pub wall: f32,
    pub night: f32,
    pub dusk: f32,
    pub dawn: f32,
    pub beat: f32,
    pub bass: f32,
    pub hat: f32,
    pub shadow: f32,
    pub cloud: f32,
    pub budget: DetailBudget,
    pub cfg: WorldConfig,
    pub layout: &'a LayoutCache,
    pub timeline: &'a Timeline,
    pub spec: &'a [f32; 64],
    pub sky: &'a [SkyObj],
    pub lyrics: Option<&'a CityLyrics>,
    /// Graded colour of every palette index.
    pub palette: &'a [[f32; 3]; PALETTE_LEN],
    /// Height on screen of each art row's centre (`0` = bottom edge, `1` = top edge).
    pub row_up: &'a [f32],
}

#[inline]
fn prog_of(a: u8) -> u8 {
    if matches!(
        a,
        A_ROAD
            | A_RAIL
            | A_AIRSTRIP
            | A_WATER
            | A_TREES
            | A_PARK
            | A_FIELD
            | A_REEDS
            | A_CEMETERY
            | A_PLAYGROUND
            | A_PADDY
            | A_POOL
            | A_SPORTS
    ) {
        return 0;
    }
    if matches!(
        a,
        A_CHURCH
            | A_WONDER
            | A_TOWNHALL
            | A_CHAPEL
            | A_STADIUM
            | A_WIND
            | A_SHRINE
            | A_TEMPLE
            | A_MOSQUE
            | A_XTREE
            | A_HOLO
            | A_TERMINAL
            | A_CTOWER
    ) {
        return 2;
    }
    1
}

/// Program 0 dispatcher matching `scene_p0`'s `drawMine`.
fn draw_p0(
    ctx: &mut DrawCtx<'_>,
    ci: &CellData,
    an: (i32, i32),
    q: (i32, i32),
    grow: f32,
    sp: (i32, i32),
) -> i32 {
    if ci.cat == CAT_NONE {
        return draw_road(ctx, q, ci, an, sp);
    }
    let season = vnoise(an.0 as f32 * 0.045, an.1 as f32 * 0.045, 707, ctx.cfg.seed);
    ctx.g_tree_style = ci.style;
    match ci.arch {
        A_TREES => draw_trees(
            ctx,
            q,
            ci.seed,
            ci.biome,
            grow,
            season,
            if ci.urbanity > 0.6 { 2 } else { 4 },
            sp,
        ),
        A_PARK => draw_park(ctx, q, ci.seed, ci.variant, ci.biome, grow, season, sp),
        A_FIELD => draw_field(q, ci.seed, ci.biome, grow, sp),
        A_REEDS => draw_reeds(ctx, q, ci.seed, an, ci.biome, grow, sp),
        A_CEMETERY => draw_cemetery(q, ci.seed, ci.biome, ci.style, grow, sp),
        A_SPORTS => draw_sports(ctx, q, ci.seed, ci.biome, grow, sp),
        A_PLAYGROUND => draw_playground(ctx, q, ci.seed, ci.biome, grow, sp),
        A_PADDY => draw_paddy(q, ci.seed, ci.biome, grow, sp),
        _ => TR,
    }
}

/// Render one full frame of City Craft at art resolution.
pub fn render_city(canvas: &mut IsoCanvas, rp: &RenderParams<'_>) {
    let w = canvas.w;
    let h = canvas.h;
    canvas.resize(w, h);
    canvas.ensure_pool(rp.budget.threads);

    // Determine visible cell bounds from the 4 corners of the art viewport first,
    // and populate the toroidal `sched_t` table once per visible cell for O(1) lookup.
    let wi = w as i32;
    let hi = h as i32;
    let corners = [
        (rp.cam_x, rp.cam_y),
        (rp.cam_x + wi, rp.cam_y),
        (rp.cam_x, rp.cam_y + hi),
        (rp.cam_x + wi, rp.cam_y + hi),
    ];
    let mut min_i = i32::MAX;
    let mut max_i = i32::MIN;
    let mut min_j = i32::MAX;
    let mut max_j = i32::MIN;
    for (sx, sy) in corners {
        let i = fdiv(sx - 2 * sy, 32);
        let j = fdiv(-sx - 2 * sy, 32);
        min_i = min_i.min(i);
        max_i = max_i.max(i);
        min_j = min_j.min(j);
        max_j = max_j.max(j);
    }
    min_i -= 4;
    min_j -= 4;
    max_i += 16;
    max_j += 16;

    // Narrow the isometric diamond bounds in (s = i + j, d = i - j) so we only
    // schedule cells that can actually overlap the rotated art viewport.
    // `d_lo` gets 8 extra cells of left margin so shadow casters up to 112 px
    // (plus multi-cell anchor offset) left of the viewport are still scheduled.
    let s_lo = fdiv(-2 * (rp.cam_y + hi), 16) - 6;
    let s_hi = fdiv(-2 * rp.cam_y, 16) + 34;
    let d_lo = fdiv(rp.cam_x, 16) - 6;
    let d_hi = fdiv(rp.cam_x + wi, 16) + 6;
    canvas.refresh_boxes.clear();
    for j in (min_j - 2)..=(max_j + 2) {
        let tz = fmodi(j, LayoutCache::SIZE) as usize;
        let row = tz * LayoutCache::SIZE as usize;
        for i in (min_i - 2)..=(max_i + 2) {
            let s = i + j;
            let d = i - j;
            if s < s_lo || s > s_hi || d < d_lo - 8 || d > d_hi {
                continue;
            }
            let tx = fmodi(i, LayoutCache::SIZE) as usize;
            let ci = rp.layout.get(i, j);
            let impact_t = rp.timeline.schedule_cell(ci).0;
            let impact_t = rp.lyrics.map_or(impact_t, |l| l.held(ci, impact_t));
            let drawn_t = canvas.sched_t[row + tx];
            canvas.sched_t[row + tx] = impact_t;
            // While a lot is being built, the ground pass marks its pixels to
            // be drawn again every frame. Redraw a lot's cached pixels when its
            // phase moved since they were drawn (its build has just started).
            let window = lot_window(ci);
            if lot_phase(drawn_t, canvas.gnd_time, window) != lot_phase(impact_t, rp.time, window) {
                let (x, y) = (16 * (i - j), -8 * (i + j));
                // The cell's diamond spans x in [x - 16, x + 15] and y in
                // [y - 16, y - 1]; ground pixels sample up to 2 px around it.
                canvas.refresh_boxes.push((x - 18, y - 18, x + 17, y + 1));
            }
            // Collect actively falling (or just-landed) shadow casters so Pass 1
            // can invalidate cached ground their sweeping shadow is hitting.
            if ci.is_anchor()
                && ci.sh_h > 0
                && !matches!(
                    ci.arch,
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
                )
            {
                let fall = if ci.arch == A_WONDER { 0.75 } else { 0.42 };
                let age = rp.time - impact_t;
                if age >= -fall && age < 0.08 {
                    let fp = (ci.fp.0 as i32, ci.fp.1 as i32);
                    let ins = ci.ins as i32;
                    let fx = 16 * (i - j);
                    let fy = -8 * (i + j + 2) + 2 * ins;
                    let l = 8 * fp.0 - 2 * ins;
                    let r = 8 * fp.1 - 2 * ins;
                    let vis = if age < 0.0 { 1.0 + age / fall } else { 1.0 };
                    let s = ci.sh_h as f32 * rp.shadow * vis;
                    // Per-row spans of the exact `cast_shadow` footprint
                    // (`lo < hi` at u = sx - fx, v = sy - fy), dilated by 1 px
                    // so f32 rounding in the rearranged bounds can never drop
                    // a changed pixel. `ground_color` casts from `sy` or
                    // `sy - 1`, so each screen row unions v and v - 1. The
                    // 112 px sampling reach still caps the right edge.
                    if s > 0.0 {
                        let (lf, rf) = (l as f32, r as f32);
                        for vr in 0..=(l + r) {
                            let (mut lo, mut hi) = (f32::MAX, f32::MIN);
                            for v in [vr, vr - 1] {
                                if v < 0 || v >= l + r {
                                    continue;
                                }
                                let vf = v as f32;
                                lo = lo.min((2.0 * vf + 0.5 - 4.0 * lf).max(-2.0 * vf - 1.5));
                                hi =
                                    hi.max((2.0 * vf + 0.5 + s).min(s + 4.0 * rf - 2.0 * vf - 1.5));
                            }
                            if lo < hi {
                                canvas.refresh_boxes.push((
                                    fx + lo.floor() as i32 - 1,
                                    fy + vr,
                                    (fx + hi.ceil() as i32 + 1).min(fx + 16 * fp.1 + 120),
                                    fy + vr,
                                ));
                            }
                        }
                    }
                }
            }
        }
    }

    let mut ctx = ground_ctx(rp, &canvas.sched_t);

    canvas.frame_tick = canvas.frame_tick.wrapping_add(1);
    let night_bucket = (rp.night * 8.0).round() as u8;
    // The ground lights its runways and lamps from `night > 0.3` on.
    let gnd_key = (
        rp.cfg.seed,
        rp.cfg.forced_style,
        night_bucket,
        rp.night > 0.3,
    );
    if canvas.sprite_cache_key != (rp.cfg.seed, rp.cfg.forced_style) {
        canvas.sprite_cache.clear();
        canvas.road_cache.clear();
        canvas.sprite_cache_key = (rp.cfg.seed, rp.cfg.forced_style);
    }

    // Pass 1: `ground_color` with lossless scrolling cache.
    // Static ground pixels are reused as the camera pans; water pixels re-run
    // their full animation every frame from the screen-space water cache, and
    // only newly exposed strips + unsettled-shadow pixels recompute fully.
    let dx = rp.cam_x - canvas.gnd_cam.0;
    let dy = rp.cam_y - canvas.gnd_cam.1;
    let full_gnd = !canvas.gnd_valid
        || canvas.gnd_key != gnd_key
        || dx.abs() >= w as i32
        || dy.abs() >= h as i32;
    // Water statics also depend on the continuous shadow strength (dusk/dawn),
    // so bump the water generation whenever it moves, not just per night bucket.
    let shadow_q = (rp.shadow * 256.0).round() as u16;
    if canvas.gnd_key != gnd_key || canvas.water_shadow_q != shadow_q {
        canvas.water_gen = canvas.water_gen.wrapping_add(1);
        canvas.water_shadow_q = shadow_q;
    }
    let water_gen = canvas.water_gen;
    let (ww, wh) = (canvas.water_w, canvas.water_h);
    let wmask = ww - 1;
    let anim_bit = FLAG_ANIM_GND as u8;
    let water_bit = FLAG_WATER_GND as u8;
    let bands = canvas.pool.row_bands(h).0;
    let mut lanes = std::mem::take(&mut canvas.gnd_lanes);
    lanes.resize_with(bands, LaneCache::default);
    let sched_t = &canvas.sched_t;
    if full_gnd {
        // Each band draws its own rows from scratch into disjoint cache slices
        // and its own water-ring rows (`wh >= h` keeps them alias-free).
        let col_p = PlanePtr(canvas.gnd_col.as_mut_ptr());
        let fl_p = PlanePtr(canvas.gnd_flags.as_mut_ptr());
        let tw_p = PlanePtr(canvas.gnd_twinkle.as_mut_ptr());
        let wa_p = PlanePtr(canvas.water_cache.as_mut_ptr());
        canvas.pool.par_rows(&mut lanes, h, |_, _, y0, y1| {
            let mut ctx = ground_ctx(rp, sched_t);
            let col = col_p.band(w, y0, y1);
            let fl = fl_p.band(w, y0, y1);
            let tw = tw_p.band(w, y0, y1);
            let (wa, wb) = water_band(wa_p, ww, wh, rp.cam_y, y0, y1);
            let a_rows = wa.len() / ww;
            for y in y0..y1 {
                let sy = rp.cam_y + y as i32;
                let ry = y - y0;
                let row = ry * w;
                let wrow = water_row(wa, wb, a_rows, ry, ww);
                for x in 0..w {
                    let sx = rp.cam_x + x as i32;
                    let (c, f, t) = draw_ground(&mut ctx, sx, sy);
                    col[row + x] = c;
                    fl[row + x] = f;
                    if let Some(t) = t {
                        tw[row + x] = t;
                    }
                    if f & water_bit != 0 {
                        water_store(wrow, sx as usize & wmask, sx, sy, water_gen, ctx.g_water);
                    }
                }
            }
        });
    } else {
        // Invalidate cached ground that may have changed: under actively
        // falling casters (their sweeping shadows) and on lots being built.
        let (ox, oy) = canvas.gnd_cam;
        for &(x0, y0, x1, y1) in &canvas.refresh_boxes {
            let px0 = (x0 - ox).max(0);
            let px1 = (x1 - ox).min(w as i32 - 1);
            let py0 = (y0 - oy).max(0);
            let py1 = (y1 - oy).min(h as i32 - 1);
            for py in py0..=py1 {
                let row = py as usize * w;
                for px in px0..=px1 {
                    canvas.gnd_flags[row + px as usize] |= anim_bit;
                }
            }
        }
        // Shift cached ground into raw_col/flags with bulk row copies, draw
        // only the newly exposed strips from scratch, then fix up just the
        // dynamic pixels (unsettled / water / twinkle) found by a chunked scan
        // of the copied flags, and copy the result back into the cache. Each
        // band owns disjoint destination rows and water-ring rows; the cached
        // source planes are read-only until the copy-back after the barrier.
        let wi = w as i32;
        let hi = h as i32;
        // Destination x span whose source pixel lies inside the old viewport.
        let x_lo = (-dx).max(0) as usize;
        let x_hi = ((wi - dx).min(wi)).max(0) as usize;
        let dyn_mask = anim_bit | water_bit | GND_TWINKLE;
        let dyn8 = u64::from_ne_bytes([dyn_mask; 8]);
        let src_col = &canvas.gnd_col;
        let src_flags = &canvas.gnd_flags;
        let src_twinkle = &canvas.gnd_twinkle;
        let col_p = PlanePtr(canvas.raw_col.as_mut_ptr());
        let fl_p = PlanePtr(canvas.flags.as_mut_ptr());
        let tw_p = PlanePtr(canvas.twinkle_next.as_mut_ptr());
        let wa_p = PlanePtr(canvas.water_cache.as_mut_ptr());
        canvas
            .pool
            .par_rows(&mut lanes, h, |_, lane_cache, y0, y1| {
                let mut ctx = ground_ctx(rp, sched_t);
                let col = col_p.band(w, y0, y1);
                let fl = fl_p.band(w, y0, y1);
                let tw = tw_p.band(w, y0, y1);
                let (wa, wb) = water_band(wa_p, ww, wh, rp.cam_y, y0, y1);
                let a_rows = wa.len() / ww;
                let mut lane_n = 0usize;
                for y in y0..y1 {
                    let src_y = y as i32 + dy;
                    let sy = rp.cam_y + y as i32;
                    let ry = y - y0;
                    let dst_row = ry * w;
                    let wrow = water_row(wa, wb, a_rows, ry, ww);
                    if src_y < 0 || src_y >= hi {
                        for x in 0..w {
                            let sx = rp.cam_x + x as i32;
                            draw_ground_into(
                                &mut GroundOut {
                                    raw_col: &mut *col,
                                    flags: &mut *fl,
                                    twinkle_next: &mut *tw,
                                    water_cache: &mut *wrow,
                                },
                                &mut ctx,
                                dst_row + x,
                                sx,
                                sy,
                                sx as usize & wmask,
                                water_gen,
                            );
                        }
                    } else {
                        let src_row = src_y as usize * w;
                        if x_lo < x_hi {
                            let n = x_hi - x_lo;
                            let dst = dst_row + x_lo;
                            let src = src_row + (x_lo as i32 + dx) as usize;
                            col[dst..dst + n].copy_from_slice(&src_col[src..src + n]);
                            fl[dst..dst + n].copy_from_slice(&src_flags[src..src + n]);
                        }
                        for x in (0..x_lo).chain(x_hi..w) {
                            let sx = rp.cam_x + x as i32;
                            draw_ground_into(
                                &mut GroundOut {
                                    raw_col: &mut *col,
                                    flags: &mut *fl,
                                    twinkle_next: &mut *tw,
                                    water_cache: &mut *wrow,
                                },
                                &mut ctx,
                                dst_row + x,
                                sx,
                                sy,
                                sx as usize & wmask,
                                water_gen,
                            );
                        }
                        let mut x = x_lo;
                        while x < x_hi {
                            let end = (x + 8).min(x_hi);
                            let mut chunk = [0u8; 8];
                            if end - x == 8 {
                                chunk.copy_from_slice(&fl[dst_row + x..dst_row + end]);
                            } else {
                                chunk[..end - x].copy_from_slice(&fl[dst_row + x..dst_row + end]);
                            }
                            if u64::from_ne_bytes(chunk) & dyn8 != 0 {
                                for (lane, &f) in chunk.iter().enumerate().take(end - x) {
                                    if f & dyn_mask == 0 {
                                        continue;
                                    }
                                    let px = x + lane;
                                    let sx = rp.cam_x + px as i32;
                                    let di = dst_row + px;
                                    let wslot = sx as usize & wmask;
                                    if f & anim_bit != 0 {
                                        draw_ground_into(
                                            &mut GroundOut {
                                                raw_col: &mut *col,
                                                flags: &mut *fl,
                                                twinkle_next: &mut *tw,
                                                water_cache: &mut *wrow,
                                            },
                                            &mut ctx,
                                            di,
                                            sx,
                                            sy,
                                            wslot,
                                            water_gen,
                                        );
                                    } else if f & water_bit != 0 {
                                        let e = wrow[wslot];
                                        if water_tag(sx, sy) == Some(e.tag)
                                            && e.generation == water_gen
                                        {
                                            let key = (e.cell.k, e.cell.fam as i32);
                                            let fish = match lane_cache[..lane_n]
                                                .iter()
                                                .position(|&(k, _)| k == key)
                                            {
                                                Some(j) => &lane_cache[j].1,
                                                None => {
                                                    let j = lane_n.min(lane_cache.len() - 1);
                                                    lane_cache[j] =
                                                        (key, fish_lanes(&ctx, key.0, key.1));
                                                    lane_n = (lane_n + 1).min(lane_cache.len());
                                                    &lane_cache[j].1
                                                }
                                            };
                                            let c =
                                                water_animate_lanes(&ctx, &e.cell, (sx, sy), fish);
                                            col[di] = c;
                                            fl[di] = (f & !1) | u8::from(c / 5 == R_WATER as i32);
                                        } else {
                                            draw_ground_into(
                                                &mut GroundOut {
                                                    raw_col: &mut *col,
                                                    flags: &mut *fl,
                                                    twinkle_next: &mut *tw,
                                                    water_cache: &mut *wrow,
                                                },
                                                &mut ctx,
                                                di,
                                                sx,
                                                sy,
                                                wslot,
                                                water_gen,
                                            );
                                        }
                                    } else {
                                        let si = src_row + (px as i32 + dx) as usize;
                                        let t = src_twinkle[si];
                                        col[di] = if t.twinkle.lit(&ctx, (sx, sy)) {
                                            t.on
                                        } else {
                                            t.off
                                        };
                                        tw[di] = t;
                                    }
                                }
                            }
                            x = end;
                        }
                    }
                }
            });
        canvas.gnd_col.copy_from_slice(&canvas.raw_col);
        canvas.gnd_flags.copy_from_slice(&canvas.flags);
        std::mem::swap(&mut canvas.gnd_twinkle, &mut canvas.twinkle_next);
    }
    canvas.gnd_lanes = lanes;
    if full_gnd {
        canvas.raw_col.copy_from_slice(&canvas.gnd_col);
        canvas.flags.copy_from_slice(&canvas.gnd_flags);
    }
    for f in &mut canvas.flags {
        *f &= 1;
    }
    canvas.depth.fill(1);
    canvas.gnd_valid = true;
    canvas.gnd_cam = (rp.cam_x, rp.cam_y);
    canvas.gnd_key = gnd_key;
    canvas.gnd_time = rp.time;

    // Pass 2: Forward painter's algorithm (back-to-front by `s = i + j`).
    // Visible cells are collected in painter order as independent jobs, the
    // expensive sprite/traffic evaluation runs on the worker pool, and the
    // results are stamped into the frame buffers serially in exact painter
    // order (with the `px_depth` multi-cell depth guard). Cells outside the
    // viewport diamond in (s, d) space are skipped; the upper `s` bound stays
    // at the rectangle max so tall falling buildings keep their exact coverage.
    let s_min = min_i + min_j;
    let s_max = max_i + max_j;
    let s_hi2 = s_hi.max(s_max);
    let mut jobs = std::mem::take(&mut canvas.jobs);
    let mut nj = 0usize;
    for s in s_min..=s_max {
        if s < s_lo || s > s_hi2 {
            continue;
        }
        let depth_val = (2 + (s - s_min)).clamp(2, u16::MAX as i32) as u16;
        let i_lo = min_i.max(s - max_j);
        let i_hi = max_i.min(s - min_j);
        for i in i_lo..=i_hi {
            let j = s - i;
            let d = i - j;
            if d < d_lo || d > d_hi {
                continue;
            }
            let ci = *rp.layout.get(i, j);
            if !ci.is_anchor() || ci.arch == A_NONE {
                continue;
            }
            // Multi-cell sprites need a per-pixel depth (see `px_depth`); a
            // single cell keeps the anchor depth on every pixel, and painter
            // order guarantees those writes always win, so they skip the test.
            let multi = ci.fp.0 > 1 || ci.fp.1 > 1;
            let impact_t = ctx.cell_impact_t(&ci);
            let anim = eval_anim(ci.cat, ci.top, impact_t, rp.time);
            if !anim.visible {
                continue;
            }

            let fx = 16 * (i - j);
            let fy = -8 * (i + j + 2);
            let prog = prog_of(ci.arch);
            let qx_min = -16 * ci.fp.0 as i32;
            let qx_max = 16 * ci.fp.1 as i32 - 1;
            let qy_min = -8;
            let qy_cap = match ci.arch {
                A_WATER => 22,
                A_RAIL | A_AIRSTRIP => 28,
                A_ROAD => {
                    if ci.bridge {
                        48
                    } else if ci.avenue {
                        36
                    } else {
                        30
                    }
                }
                _ => ci.top as i32,
            };
            let qy_max = qy_cap + anim.y_off + 8;

            let sx0 = (fx + qx_min - rp.cam_x).max(0);
            let sx1 = (fx + qx_max - rp.cam_x).min(wi - 1);
            // Falling/bouncing sprites are drawn `y_off` px higher: their content
            // starts at `qy_min + y_off`, so the rows below it are empty.
            let qy_lo = qy_min + if prog != 0 { anim.y_off } else { 0 };
            let sy0 = (fy + qy_lo - rp.cam_y).max(0);
            let sy1 = (fy + qy_max - rp.cam_y).min(hi - 1);
            if sx0 > sx1 || sy0 > sy1 {
                continue;
            }

            // `A_WATER` (boats/skaters): boat positions are computed once per
            // cell and only their tight bboxes are stamped.
            if ci.arch == A_WATER {
                push_job(
                    &mut jobs,
                    &mut nj,
                    CellJob::new(
                        i,
                        j,
                        fx,
                        fy,
                        depth_val,
                        multi,
                        prog,
                        ci,
                        JobKind::Sprite {
                            water: true,
                            sx0,
                            sx1,
                            sy0,
                            sy1,
                            grow: anim.grow,
                            squash: anim.squash,
                            y_off: anim.y_off,
                            dither_appear: false,
                            appear_frac: 1.0,
                        },
                    ),
                );
                continue;
            }
            if ci.arch == A_RAIL && !rail_cell_has_content(&ctx, &ci, (i, j)) {
                continue;
            }
            if ci.arch == A_AIRSTRIP && !air_cell_has_content(&ci) {
                continue;
            }

            // Fast lossless split for `A_ROAD`: cache static furniture (back & front of traffic)
            // once per `(i, j, night_bucket)`; the dynamic traffic is evaluated as a job.
            if ci.arch == A_ROAD {
                let built = impact_t < rp.time;
                if built {
                    let key = (i, j, night_bucket);
                    let e = canvas.road_cache.entry(key).or_insert_with(|| {
                        let mut back = Vec::new();
                        let mut front = Vec::new();
                        let has_any_static = ci.bridge
                            || ci.sidewalk
                            || (ci.road_dir == 3 && ((ci.seg >> 16) & 3) != 2 && ci.urbanity > 0.3);
                        if has_any_static {
                            let saved_wind = ctx.wind;
                            ctx.wind = 0.0;
                            for qy in qy_min..=qy_cap {
                                let sy = fy + qy;
                                for qx in qx_min..=qx_max {
                                    let sx = fx + qx;
                                    let sp = (sx, sy);
                                    let bc =
                                        draw_road_static_back(&mut ctx, (qx, qy), &ci, (i, j), sp);
                                    if bc >= 0 {
                                        back.push((qx as i16, qy as i16, bc as i16));
                                    }
                                    let fc =
                                        draw_road_static_front(&mut ctx, (qx, qy), &ci, (i, j), sp);
                                    if fc >= 0 {
                                        front.push((qx as i16, qy as i16, fc as i16));
                                    }
                                }
                            }
                            ctx.wind = saved_wind;
                        }
                        CachedRoadSprite {
                            back,
                            front,
                            last_used: canvas.frame_tick,
                        }
                    });
                    e.last_used = canvas.frame_tick;
                }
                push_job(
                    &mut jobs,
                    &mut nj,
                    CellJob::new(
                        i,
                        j,
                        fx,
                        fy,
                        depth_val,
                        multi,
                        prog,
                        ci,
                        JobKind::Road { built },
                    ),
                );
                continue;
            }

            let is_cacheable_static = anim.settled
                && !matches!(
                    ci.arch,
                    A_ROAD | A_RAIL | A_AIRSTRIP | A_WATER | A_FACTORY | A_WIND | A_HOLO | A_XTREE
                )
                && !(matches!(ci.arch, A_SHOP | A_MIDRISE)
                    && decode_bld(ci.arch, ci.seed, ci.urbanity, ci.biome).crown == C_BILL)
                && !(ci.arch == A_WONDER
                    && matches!(wonder_body(ci.seed, ci.biome), WB_WHEEL | WB_LIGHTHOUSE));

            if is_cacheable_static {
                let key = (i, j, night_bucket);
                let sway_sw =
                    if rp.budget.wind > 0.0 && matches!(ci.arch, A_TREES | A_PARK | A_REEDS) {
                        let ph = u01(pcg(ci.seed)) * TAU;
                        (rp.wall * 1.7 + ph).sin() * 0.65 + (rp.wall * 4.1 + ph * 2.0).sin() * 0.25
                    } else {
                        0.0
                    };
                let kind = if let Some(entry) = canvas.sprite_cache.get_mut(&key) {
                    entry.last_used = canvas.frame_tick;
                    JobKind::StaticHit { key, sway_sw }
                } else {
                    JobKind::StaticMiss { key, sway_sw }
                };
                push_job(
                    &mut jobs,
                    &mut nj,
                    CellJob::new(i, j, fx, fy, depth_val, multi, prog, ci, kind),
                );
                continue;
            }

            let fd = if ci.cat == CAT_WONDER { 0.75 } else { 0.42 };
            let dither_appear = prog != 0 && anim.age < -fd + 0.05;
            let appear_frac = if dither_appear {
                (anim.age + fd) / 0.05
            } else {
                1.0
            };
            push_job(
                &mut jobs,
                &mut nj,
                CellJob::new(
                    i,
                    j,
                    fx,
                    fy,
                    depth_val,
                    multi,
                    prog,
                    ci,
                    JobKind::Sprite {
                        water: false,
                        sx0,
                        sx1,
                        sy0,
                        sy1,
                        grow: anim.grow,
                        squash: anim.squash,
                        y_off: anim.y_off,
                        dither_appear,
                        appear_frac,
                    },
                ),
            );
        }
    }

    // Evaluate the jobs on the pool in contiguous painter-order bands (a
    // handful of barrier claims, like the ground pass, rather than one per
    // cell). Each job reads only the shared frame uniforms and writes only its
    // own scratch buffers, so the results are independent of evaluation order.
    let jobs_p = PlanePtr(jobs.as_mut_ptr());
    let mut band_scratch = vec![0u8; canvas.pool.row_bands(nj).0];
    canvas.pool.par_rows(&mut band_scratch, nj, |_, _, y0, y1| {
        let band = jobs_p.band(1, y0, y1);
        for job in band {
            let mut ctx = ground_ctx(rp, sched_t);
            eval_job(&mut ctx, job, rp, w, h);
        }
    });

    // Stamp the evaluated jobs into the frame buffers serially in exact
    // back-to-front painter order.
    for job in &mut jobs[..nj] {
        let (i, j) = (job.i, job.j);
        let (fx, fy) = (job.fx, job.fy);
        let depth_val = job.depth_val;
        let multi = job.multi;
        let prog = job.prog;
        match job.kind {
            JobKind::StaticHit { key, sway_sw } => {
                let entry = &canvas.sprite_cache[&key];
                if sway_sw != 0.0 {
                    for &(qx, qy, col) in &entry.pixels {
                        let shift = if qy > 5 {
                            let hf = ((qy - 5) as f32 / 14.0).clamp(0.0, 1.0);
                            (sway_sw * hf * 1.6 + 0.5).floor() as i32
                        } else {
                            0
                        };
                        let px = fx + qx as i32 + shift - rp.cam_x;
                        let py = fy + qy as i32 - rp.cam_y;
                        if px >= 0 && px < wi && py >= 0 && py < hi {
                            let idx = py as usize * w + px as usize;
                            let pd = if multi {
                                px_depth(depth_val, qx as i32 + shift)
                            } else {
                                depth_val
                            };
                            if !multi || pd >= canvas.depth[idx] {
                                canvas.raw_col[idx] = col as i32;
                                canvas.depth[idx] = pd;
                                canvas.anchor[idx] = [i, j];
                            }
                        }
                    }
                } else {
                    for &(qx, qy, col) in &entry.pixels {
                        let px = fx + qx as i32 - rp.cam_x;
                        let py = fy + qy as i32 - rp.cam_y;
                        if px >= 0 && px < wi && py >= 0 && py < hi {
                            let idx = py as usize * w + px as usize;
                            let pd = if multi {
                                px_depth(depth_val, qx as i32)
                            } else {
                                depth_val
                            };
                            if !multi || pd >= canvas.depth[idx] {
                                canvas.raw_col[idx] = col as i32;
                                canvas.depth[idx] = pd;
                                canvas.anchor[idx] = [i, j];
                                if prog != 0 {
                                    canvas.flags[idx] &= !1;
                                }
                            }
                        }
                    }
                }
            }
            JobKind::StaticMiss { key, sway_sw } => {
                for &(qx, qy, col) in &job.static_pixels {
                    let shift = if sway_sw != 0.0 && qy > 5 {
                        let hf = ((qy - 5) as f32 / 14.0).clamp(0.0, 1.0);
                        (sway_sw * hf * 1.6 + 0.5).floor() as i32
                    } else {
                        0
                    };
                    let px = fx + qx as i32 + shift - rp.cam_x;
                    let py = fy + qy as i32 - rp.cam_y;
                    if px >= 0 && px < wi && py >= 0 && py < hi {
                        let idx = py as usize * w + px as usize;
                        let pd = if multi {
                            px_depth(depth_val, qx as i32 + shift)
                        } else {
                            depth_val
                        };
                        if !multi || pd >= canvas.depth[idx] {
                            canvas.raw_col[idx] = col as i32;
                            canvas.depth[idx] = pd;
                            canvas.anchor[idx] = [i, j];
                            if prog != 0 {
                                canvas.flags[idx] &= !1;
                            }
                        }
                    }
                }
                canvas.sprite_cache.insert(
                    key,
                    CachedSprite {
                        pixels: std::mem::take(&mut job.static_pixels),
                        last_used: canvas.frame_tick,
                    },
                );
            }
            JobKind::Road { built } => {
                // 1. Static furniture behind traffic (back sidewalk / back bridge railing)
                if built {
                    let e = &canvas.road_cache[&(i, j, night_bucket)];
                    for &(qx, qy, col) in &e.back {
                        let px = fx + qx as i32 - rp.cam_x;
                        let py = fy + qy as i32 - rp.cam_y;
                        if px >= 0 && px < wi && py >= 0 && py < hi {
                            let idx = py as usize * w + px as usize;
                            let pd = if multi {
                                px_depth(depth_val, qx as i32)
                            } else {
                                depth_val
                            };
                            if !multi || pd >= canvas.depth[idx] {
                                canvas.raw_col[idx] = col as i32;
                                canvas.depth[idx] = pd;
                                canvas.anchor[idx] = [i, j];
                            }
                        }
                    }
                }
                // 2. Dynamic traffic, pedestrians, and traffic signals.
                if job.gw > 0 {
                    let (gx0, gy0, gw, gh) = (job.gx0, job.gy0, job.gw, job.gh);
                    for ly in 0..gh {
                        let py = fy + gy0 + ly - rp.cam_y;
                        let row = py as usize * w;
                        for lx in 0..gw {
                            let si = (ly * gw + lx) as usize;
                            let col = job.road_col[si];
                            let px = fx + gx0 + lx - rp.cam_x;
                            let idx = row + px as usize;
                            let pd = if multi {
                                px_depth(depth_val, gx0 + lx)
                            } else {
                                depth_val
                            };
                            if col >= 0 {
                                if !multi || pd >= canvas.depth[idx] {
                                    canvas.raw_col[idx] = col;
                                    canvas.depth[idx] = pd;
                                    canvas.anchor[idx] = [i, j];
                                }
                            } else {
                                let b = job.road_beam[si];
                                if b > 0 && (!multi || pd >= canvas.depth[idx]) {
                                    canvas.flags[idx] |= if b >= 2 { 4 } else { 2 };
                                }
                            }
                        }
                    }
                }
                // 3. Static furniture in front of traffic (front sidewalk / median / front railing / stop signs)
                if built {
                    let e = &canvas.road_cache[&(i, j, night_bucket)];
                    for &(qx, qy, col) in &e.front {
                        let px = fx + qx as i32 - rp.cam_x;
                        let py = fy + qy as i32 - rp.cam_y;
                        if px >= 0 && px < wi && py >= 0 && py < hi {
                            let idx = py as usize * w + px as usize;
                            let pd = if multi {
                                px_depth(depth_val, qx as i32)
                            } else {
                                depth_val
                            };
                            if !multi || pd >= canvas.depth[idx] {
                                canvas.raw_col[idx] = col as i32;
                                canvas.depth[idx] = pd;
                                canvas.anchor[idx] = [i, j];
                            }
                        }
                    }
                }
            }
            JobKind::Sprite { .. } => {
                for &(px, py, col, beam) in &job.pixels {
                    let idx = py as usize * w + px as usize;
                    let qx = rp.cam_x + px as i32 - fx;
                    let pd = if multi {
                        px_depth(depth_val, qx)
                    } else {
                        depth_val
                    };
                    if col >= 0 {
                        if !multi || pd >= canvas.depth[idx] {
                            canvas.raw_col[idx] = col as i32;
                            canvas.depth[idx] = pd;
                            canvas.anchor[idx] = [i, j];
                            if prog != 0 {
                                // Opaque sprite covers water surface flag.
                                canvas.flags[idx] &= !1;
                            }
                        }
                    } else if beam > 0 && (!multi || pd >= canvas.depth[idx]) {
                        canvas.flags[idx] |= beam;
                    }
                }
            }
        }
    }
    canvas.jobs = jobs;
    if let Some(lyrics) = rp.lyrics {
        let at = |x: i32, y: i32| {
            let (px, py) = (x - rp.cam_x, y - rp.cam_y);
            (px >= 0 && px < wi && py >= 0 && py < hi).then(|| py as usize * w + px as usize)
        };
        for idx in lyrics.shadow.iter().filter_map(|&(x, y)| at(x, y)) {
            if canvas.depth[idx] == 1 && canvas.raw_col[idx] >= 0 && canvas.raw_col[idx] % 5 > 0 {
                canvas.raw_col[idx] -= 1;
            }
        }
        for p in &lyrics.stamps {
            if let Some(idx) = at(p.x, p.y) {
                canvas.raw_col[idx] = p.col;
                canvas.depth[idx] = u16::MAX;
                canvas.anchor[idx] = [0, 0];
                canvas.flags[idx] = 0;
            }
        }
    }

    // Evict stale cached sprites to bound memory (< 2048 entries).
    if canvas.sprite_cache.len() > 2048 {
        let cutoff = canvas.frame_tick.saturating_sub(120);
        canvas.sprite_cache.retain(|_, v| v.last_used >= cutoff);
    }
    if canvas.road_cache.len() > 2048 {
        let cutoff = canvas.frame_tick.saturating_sub(120);
        canvas.road_cache.retain(|_, v| v.last_used >= cutoff);
    }

    // Pass 3: composite (cloud and sky shadows, lamp pools, reflections, haze,
    // halos, ghosts, things in the air) into colour + light map.
    ctx.dusk = rp.dusk;
    let bufs = SceneBuffers {
        w,
        h,
        col: &canvas.raw_col,
        depth: &canvas.depth,
        flags: &canvas.flags,
        anchor: &canvas.anchor,
    };
    composite_frame(
        &ctx,
        &bufs,
        &CompositeParams {
            cam: (rp.cam_x, rp.cam_y),
            sky: rp.sky,
            cloud: if rp.budget.cloud_shadows {
                rp.cloud
            } else {
                0.0
            },
            reflections: rp.budget.reflections,
            glow: ((rp.night - 0.25) / 0.5).clamp(0.0, 1.0),
            palette: rp.palette,
            row_up: rp.row_up,
        },
        &mut canvas.composite,
        &mut canvas.glow,
        &mut canvas.rgb,
        &mut canvas.light,
        canvas.level,
        &canvas.pool,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `px_depth` subtracts the diagonal distance of the front-most footprint
    /// cell on the pixel's screen column, exactly as the front-to-back scan
    /// attributes it. Brute-force the footprint for every column of several
    /// multi-cell shapes (and the single-cell fast path).
    #[test]
    fn px_depth_matches_the_frontmost_footprint_cell() {
        for fp in [(1u8, 1u8), (2, 2), (3, 3), (3, 5), (5, 3), (4, 2)] {
            let anchor_depth = 100u16;
            for qx in -16 * fp.0 as i32..16 * fp.1 as i32 {
                // The scan covers screen columns `d_anchor + q` and `+ q + 1`,
                // `q = floor(qx / 16)`. A footprint cell `(a, b)` (`a` toward
                // `-i`, `b` toward `-j`) sits on column `d_anchor - a + b`, its
                // diagonal `a + b` behind the anchor; the front-most cell on
                // either covered column wins.
                let q = qx.div_euclid(16);
                let mut best: Option<i32> = None;
                for a in 0..fp.0 as i32 {
                    for b in 0..fp.1 as i32 {
                        let d = b - a;
                        if d == q || d == q + 1 {
                            best = Some(best.map_or(a + b, |o: i32| o.min(a + b)));
                        }
                    }
                }
                let off = best.expect("every footprint column is covered");
                let want = (anchor_depth as i32 - off).max(2) as u16;
                assert_eq!(px_depth(anchor_depth, qx), want, "fp {fp:?} qx {qx}");
            }
        }
    }
}
