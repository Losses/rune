//! Multi-threaded software 3D rasterizer for Endless Subway with Sutherland-Hodgman
//! near-plane clipping, Visibility-Buffer zero-overdraw opaque shading, Early-Z
//! alpha-cutout pass, half-res visibility-masked mirror floor reflections,
//! parallel analytical water surface, point-sprite particles, and HDR post.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use fearless_simd::{Level, Simd, dispatch, prelude::*};

use crate::scene::rv::CpuSurface;

use super::atlas::Atlas;
use super::covers::CoverBank;
use super::math::{
    M4, MIRROR_Y, ParticlePacked, PropInstance, SLOT_V, Vertex, look, mat, mul, mul_vec4, persp,
};
use super::post::{PostBuffers, PostParams};
use super::shade::{
    FragIn, LightCache, LightGrid, SceneCtx, is_atlas_plant_discarded, is_cutout_discarded, mix3,
    norm3, shade_particle, shade_scene, shade_sky_row, shade_span_simd, shade_water,
    void_cutout_keep_mask_simd, water_height_and_normal,
};
use super::world::World;

const QUAD_FUV: [[f32; 2]; 6] = [
    [0.0, 1.0],
    [1.0, 1.0],
    [1.0, 0.0],
    [0.0, 1.0],
    [1.0, 0.0],
    [0.0, 0.0],
];

/// Per-frame rendering parameters passed from the Endless Subway state controller.
#[derive(Clone, Debug)]
pub struct FrameParams {
    pub eye: [f32; 3],
    pub target: [f32; 3],
    pub time: f32,
    pub wtime: f32,
    pub quality: u8,
    pub sign: f32,
    pub emer: f32,
    pub poster_glow: f32,
    pub flash: f32,
    pub fog: [f32; 3],
    #[allow(dead_code)]
    pub fog_density: f32,
    pub hue: [f32; 3],
    pub sky: bool,
    pub bloom_levels: u8,
    pub water: [f32; 4],
    pub bore: f32,
    pub under: f32,
    pub rain: [f32; 2],
    pub water_grid: usize,
    #[allow(dead_code)]
    pub threads: usize,
}

// -----------------------------------------------------------------------------
//  Resident thread pool (zero per-frame allocations)
// -----------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct RawTask {
    run: fn(*const (), usize, usize),
    ctx: *const (),
}

unsafe impl Send for RawTask {}
unsafe impl Sync for RawTask {}

struct BandCtx<'a, F> {
    f: &'a F,
}

fn run_band<F: Fn(usize)>(ctx: *const (), k: usize, _tid: usize) {
    unsafe {
        let b = &*(ctx as *const BandCtx<'_, F>);
        (b.f)(k);
    }
}

fn run_band_tid<F: Fn(usize, usize)>(ctx: *const (), k: usize, tid: usize) {
    unsafe {
        let b = &*(ctx as *const BandCtx<'_, F>);
        (b.f)(k, tid);
    }
}

#[derive(Default)]
struct PoolInner {
    epoch: u64,
    task: Option<RawTask>,
    count: usize,
    shutdown: bool,
}

struct PoolShared {
    inner: Mutex<PoolInner>,
    next: AtomicUsize,
    remaining_threads: AtomicUsize,
    ready: Condvar,
    done: Condvar,
}

pub(crate) struct ThreadPool {
    shared: Arc<PoolShared>,
    workers: Vec<JoinHandle<()>>,
}

impl ThreadPool {
    pub(crate) fn new(threads: usize) -> Self {
        let shared = Arc::new(PoolShared {
            inner: Mutex::new(PoolInner::default()),
            next: AtomicUsize::new(0),
            remaining_threads: AtomicUsize::new(0),
            ready: Condvar::new(),
            done: Condvar::new(),
        });
        let mut workers = Vec::new();
        for tid in 1..threads.max(1) {
            let s = Arc::clone(&shared);
            let h = std::thread::Builder::new()
                .name("endless-subway".into())
                .stack_size(4 * 1024 * 1024)
                .spawn(move || worker_loop(&s, tid))
                .expect("spawn endless-subway worker");
            workers.push(h);
        }
        Self { shared, workers }
    }

    #[inline]
    pub(crate) fn threads(&self) -> usize {
        self.workers.len() + 1
    }

    pub(crate) fn par_for<F: Fn(usize) + Sync>(&self, count: usize, f: F) {
        if self.workers.is_empty() || count <= 1 {
            for k in 0..count {
                f(k);
            }
            return;
        }
        let ctx = BandCtx { f: &f };
        let task = RawTask {
            run: run_band::<F>,
            ctx: &ctx as *const BandCtx<'_, F> as *const (),
        };
        self.dispatch(count, task);
    }

    pub(crate) fn par_for_tid<F: Fn(usize, usize) + Sync>(&self, count: usize, f: F) {
        if self.workers.is_empty() || count <= 1 {
            for k in 0..count {
                f(k, 0);
            }
            return;
        }
        let ctx = BandCtx { f: &f };
        let task = RawTask {
            run: run_band_tid::<F>,
            ctx: &ctx as *const BandCtx<'_, F> as *const (),
        };
        self.dispatch(count, task);
    }

    fn dispatch(&self, count: usize, task: RawTask) {
        let total_threads = self.workers.len() + 1;
        {
            let mut inner = self.shared.inner.lock().unwrap();
            self.shared.next.store(0, Ordering::Relaxed);
            self.shared
                .remaining_threads
                .store(total_threads, Ordering::Release);
            inner.epoch = inner.epoch.wrapping_add(1);
            inner.task = Some(task);
            inner.count = count;
            self.shared.ready.notify_all();
        }
        // Main thread (tid = 0) participates in lock-free atomic work stealing
        loop {
            let k = self.shared.next.fetch_add(1, Ordering::Relaxed);
            if k >= count {
                break;
            }
            (task.run)(task.ctx, k, 0);
        }
        if self.shared.remaining_threads.fetch_sub(1, Ordering::AcqRel) != 1 {
            let mut inner = self.shared.inner.lock().unwrap();
            while self.shared.remaining_threads.load(Ordering::Acquire) != 0 {
                inner = self.shared.done.wait(inner).unwrap();
            }
            inner.task = None;
        } else {
            let mut inner = self.shared.inner.lock().unwrap();
            inner.task = None;
        }
    }
}

fn worker_loop(shared: &PoolShared, tid: usize) {
    let mut seen = 0u64;
    loop {
        let (task, count) = {
            let mut inner = shared.inner.lock().unwrap();
            loop {
                if inner.shutdown {
                    return;
                }
                if inner.epoch != seen {
                    break;
                }
                inner = shared.ready.wait(inner).unwrap();
            }
            seen = inner.epoch;
            let Some(task) = inner.task else {
                continue;
            };
            (task, inner.count)
        };
        loop {
            let k = shared.next.fetch_add(1, Ordering::Relaxed);
            if k >= count {
                break;
            }
            (task.run)(task.ctx, k, tid);
        }
        if shared.remaining_threads.fetch_sub(1, Ordering::AcqRel) == 1 {
            let _guard = shared.inner.lock().unwrap();
            shared.done.notify_all();
        }
    }
}

impl Drop for ThreadPool {
    fn drop(&mut self) {
        {
            let mut inner = self.shared.inner.lock().unwrap();
            inner.shutdown = true;
            self.shared.ready.notify_all();
        }
        for h in self.workers.drain(..) {
            let _ = h.join();
        }
    }
}

// -----------------------------------------------------------------------------
//  Clip-space & screen-space triangle types
// -----------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct ClipVert {
    clip: [f32; 4],
    pos: [f32; 3],
    nrm: [f32; 3],
    nrm_w: f32,
    uv: [f32; 2],
    fuv: [f32; 2],
}

#[derive(Clone, Copy)]
struct ScreenVert {
    sx: f32,
    sy: f32,
    ndc_z: f32,
    inv_w: f32,
    pos_w: [f32; 3],
    nrm_w3: [f32; 3],
    skin_w: f32,
    uv_w: [f32; 2],
    fuv_w: [f32; 2],
}

#[derive(Clone, Copy)]
struct ScreenTri {
    v: [ScreenVert; 3],
    mat: [u8; 4],
    min_x: i32,
    max_x: i32,
    min_y: i32,
    max_y: i32,
    inv_area: f32,
    is_void: bool,
    is_cutout: bool,
    is_flat_nrm: bool,
    flat_nrm: [f32; 3],
    flat_skin_id: i8,
    flat_skin_mix: f32,
}

#[derive(Clone, Copy)]
struct WaterVert {
    clip: [f32; 4],
    pos: [f32; 3],
    front: f32,
}

#[derive(Clone, Copy)]
struct WaterScreenTri {
    sx: [f32; 3],
    sy: [f32; 3],
    nz: [f32; 3],
    inv_w: [f32; 3],
    pos: [[f32; 3]; 3],
    face_nrm: [f32; 3],
    front: [f32; 3],
    min_x: i32,
    max_x: i32,
    min_y: i32,
    max_y: i32,
    inv_area: f32,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default)]
pub struct RenderTimings {
    pub draw_list_ms: f64,
    pub mirror_ms: f64,
    pub main_build_bin_ms: f64,
    pub main_vis_ms: f64,
    pub main_shade_ms: f64,
    pub main_cut_ms: f64,
    pub sky_ms: f64,
    pub water_part_ms: f64,
    pub post_ms: f64,
}

/// Reusable multi-threaded CPU rasterizer for Endless Subway.
pub struct Rasterizer {
    width: usize,
    height: usize,
    mirror_w: usize,
    mirror_h: usize,
    color: Vec<[f32; 3]>,
    depth: Vec<f32>,
    vis_tri: Vec<u32>,
    mirror_color: Vec<[f32; 3]>,
    mirror_depth: Vec<f32>,
    mirror_vis_tri: Vec<u32>,
    mirror_mask: Vec<u8>,
    mirror_mask_tmp: Vec<u8>,
    screen_tris: Vec<ScreenTri>,
    mirror_tris: Vec<ScreenTri>,
    opaque_bins: Vec<Vec<usize>>,
    cutout_bins: Vec<Vec<usize>>,
    m_opaque_bins: Vec<Vec<usize>>,
    m_cutout_bins: Vec<Vec<usize>>,
    water_grid_buf: Vec<WaterVert>,
    water_tris: Vec<WaterScreenTri>,
    water_bins: Vec<Vec<usize>>,
    light_grid: LightGrid,
    light_caches: Vec<LightCache>,
    pool: ThreadPool,
    post: PostBuffers,
    #[cfg(test)]
    pub last_timings: RenderTimings,
}

impl Rasterizer {
    pub fn new(width: usize, height: usize, threads: usize) -> Self {
        let t = threads.clamp(1, 8);
        let n = width * height;
        let mw = (width / 2).max(1);
        let mh = (height / 2).max(1);
        let mn = mw * mh;
        Self {
            width,
            height,
            mirror_w: mw,
            mirror_h: mh,
            color: vec![[0.0; 3]; n],
            depth: vec![1.0; n],
            vis_tri: vec![u32::MAX; n],
            mirror_color: vec![[0.0; 3]; mn],
            mirror_depth: vec![1.0; mn],
            mirror_vis_tri: vec![u32::MAX; mn],
            mirror_mask: vec![0u8; mn],
            mirror_mask_tmp: vec![0u8; mn],
            screen_tris: Vec::with_capacity(8192),
            mirror_tris: Vec::with_capacity(4096),
            opaque_bins: (0..t).map(|_| Vec::with_capacity(2048)).collect(),
            cutout_bins: (0..t).map(|_| Vec::with_capacity(512)).collect(),
            m_opaque_bins: (0..t).map(|_| Vec::with_capacity(1024)).collect(),
            m_cutout_bins: (0..t).map(|_| Vec::with_capacity(256)).collect(),
            water_grid_buf: Vec::new(),
            water_tris: Vec::with_capacity(4096),
            water_bins: (0..t).map(|_| Vec::with_capacity(1024)).collect(),
            light_grid: LightGrid::new(),
            light_caches: (0..t).map(|_| LightCache::new()).collect(),
            pool: ThreadPool::new(t),
            post: PostBuffers::new(width, height),
            #[cfg(test)]
            last_timings: RenderTimings::default(),
        }
    }

    pub fn resize(&mut self, width: usize, height: usize) {
        if self.width == width && self.height == height {
            return;
        }
        self.width = width;
        self.height = height;
        self.mirror_w = (width / 2).max(1);
        self.mirror_h = (height / 2).max(1);
        let n = width * height;
        let mn = self.mirror_w * self.mirror_h;
        self.color.resize(n, [0.0; 3]);
        self.depth.resize(n, 1.0);
        self.vis_tri.resize(n, u32::MAX);
        self.mirror_color.resize(mn, [0.0; 3]);
        self.mirror_depth.resize(mn, 1.0);
        self.mirror_vis_tri.resize(mn, u32::MAX);
        self.mirror_mask.resize(mn, 0);
        self.mirror_mask_tmp.resize(mn, 0);
        self.post.resize(width, height);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        world: &World,
        atlas: &Atlas,
        covers: &CoverBank,
        dyn_lights: &[[f32; 4]],
        poster_slots: &[[f32; 4]; 64],
        props: &[PropInstance],
        particles: &[ParticlePacked],
        params: &FrameParams,
    ) -> CpuSurface {
        let w = self.width;
        let h = self.height;
        let mw = self.mirror_w;
        let mh = self.mirror_h;
        let inv_w = 1.0 / w.max(1) as f32;
        let inv_h = 1.0 / h.max(1) as f32;
        let asp = w as f32 / h.max(1) as f32;
        let fovy = if asp >= 1.0 {
            62.0_f32.to_radians()
        } else {
            (2.0 * (31.0_f32.to_radians().tan() / asp.max(0.45) * 0.8).atan()).min(1.75)
        };
        let tan_half_y = (fovy * 0.5).tan();
        let proj = persp(fovy, asp, 0.1, 80.0);
        let view = look(params.eye, params.target, [0.0, 1.0, 0.0]);
        let vp = mul(proj, view);

        // Camera basis for draw_list culling and sky ray reconstruction
        let fwd = norm3([
            params.target[0] - params.eye[0],
            params.target[1] - params.eye[1],
            params.target[2] - params.eye[2],
        ]);
        let right = norm3([
            fwd[1] * 0.0 - fwd[2] * 1.0,
            0.0,
            fwd[0] * 1.0 - fwd[1] * 0.0,
        ]);
        let cam_up = norm3([
            right[1] * fwd[2] - right[2] * fwd[1],
            right[2] * fwd[0] - right[0] * fwd[2],
            right[0] * fwd[1] - right[1] * fwd[0],
        ]);

        // Precompute LightGrid once per frame (< 0.02 ms)
        #[cfg(test)]
        let t_dl = std::time::Instant::now();
        self.light_grid
            .build(world, dyn_lights, params.emer, params.time);
        let draw_list = world.draw_list(params.eye, fwd);
        #[cfg(test)]
        {
            self.last_timings.draw_list_ms = t_dl.elapsed().as_secs_f64() * 1000.0;
        }
        let do_mirror = params.quality >= 1 && params.under < 0.5 && params.water[3] <= 0.0;

        // 1. Build & bin main scene triangles, then run Pass A (Opaque VisBuf) + Pass C (Deferred Cutout VisBuf)
        let bands = self.pool.threads().max(1);
        #[cfg(test)]
        let t_mb = std::time::Instant::now();
        build_screen_tris(
            world,
            &draw_list,
            props,
            vp,
            w as f32,
            h as f32,
            false,
            None,
            &mut self.screen_tris,
        );
        bin_tris(
            &self.screen_tris,
            0,
            h,
            bands,
            &mut self.opaque_bins,
            &mut self.cutout_bins,
        );
        #[cfg(test)]
        {
            self.last_timings.main_build_bin_ms = t_mb.elapsed().as_secs_f64() * 1000.0;
        }

        #[cfg(test)]
        let t_mr_vis = std::time::Instant::now();
        raster_vis_parallel(
            &self.pool,
            &self.screen_tris,
            &self.opaque_bins,
            None,
            w,
            0,
            h,
            &mut self.depth,
            &mut self.vis_tri,
        );
        #[cfg(test)]
        let vis_ms = t_mr_vis.elapsed().as_secs_f64() * 1000.0;

        #[cfg(test)]
        let t_mr_cut = std::time::Instant::now();
        let cut_ctx = SceneCtx {
            light_grid: &self.light_grid,
            atlas,
            covers,
            poster_slots,
            mirror_buf: None,
            mirror_w: mw,
            mirror_h: mh,
            inv_w,
            inv_h,
            eye: params.eye,
            time: params.time,
            wtime: params.wtime,
            sign: params.sign,
            emer: params.emer,
            poster_glow: params.poster_glow,
            flash: params.flash,
            fog: params.fog,
            hue: params.hue,
            water: params.water,
            bore: params.bore,
            rain: params.rain,
            mirror_pass: false,
            refl_on: false,
        };
        raster_cutout_vis_parallel(
            &self.pool,
            &self.screen_tris,
            &self.cutout_bins,
            None,
            &cut_ctx,
            w,
            0,
            h,
            &mut self.depth,
            &mut self.vis_tri,
        );
        #[cfg(test)]
        let cut_ms = t_mr_cut.elapsed().as_secs_f64() * 1000.0;

        // 2. Optional half-res mirror floor reflection pass (tightly masked to primary floor pixels!)
        #[cfg(test)]
        let t_mir = std::time::Instant::now();
        let mut has_mirror = false;
        if do_mirror {
            self.mirror_mask.fill(0);
            let mut raw_y_min = mh;
            let mut raw_y_max = 0usize;
            for y in 0..h {
                let row = y * w;
                let my_c = (y / 2).min(mh - 1);
                let mrow = my_c * mw;
                let mut row_hit = false;
                for x in 0..w {
                    let tid = self.vis_tri[row + x];
                    if tid == u32::MAX {
                        continue;
                    }
                    let tri = &self.screen_tris[tid as usize];
                    let m = tri.mat[0];
                    // Full Void wireframe (`void_surface`) returns early and never samples `mirror_buf`.
                    let is_full_void = tri.flat_skin_id == 4 && tri.flat_skin_mix * 1.08 >= 1.0;
                    if !is_full_void && (m == mat::FLOOR || m == mat::TACT) {
                        let mx_c = (x / 2).min(mw - 1);
                        self.mirror_mask[mrow + mx_c] = 1;
                        row_hit = true;
                    }
                }
                if row_hit {
                    if my_c < raw_y_min {
                        raw_y_min = my_c;
                    }
                    if my_c > raw_y_max {
                        raw_y_max = my_c;
                    }
                }
            }

            if raw_y_min <= raw_y_max {
                has_mirror = true;
                let my_min = raw_y_min.saturating_sub(2);
                let my_max = (raw_y_max + 2).min(mh - 1);
                let my_end = my_max + 1;

                // Separable +/-2 half-res dilation (+/-4 full-res pixels for 0.008 reflection jitter)
                self.mirror_mask_tmp[my_min * mw..my_end * mw].fill(0);
                for my in raw_y_min..=raw_y_max {
                    let srow = &self.mirror_mask[my * mw..my * mw + mw];
                    let drow = &mut self.mirror_mask_tmp[my * mw..my * mw + mw];
                    for (mx, &m) in srow.iter().enumerate() {
                        if m != 0 {
                            let x0 = mx.saturating_sub(2);
                            let x1 = (mx + 2).min(mw - 1);
                            drow[x0..=x1].fill(1);
                        }
                    }
                }
                self.mirror_mask[my_min * mw..my_end * mw].fill(0);
                for my in raw_y_min..=raw_y_max {
                    let src_off = my * mw;
                    let y0 = my.saturating_sub(2);
                    let y1 = (my + 2).min(mh - 1);
                    for dy in y0..=y1 {
                        let dst_off = dy * mw;
                        for mx in 0..mw {
                            self.mirror_mask[dst_off + mx] |= self.mirror_mask_tmp[src_off + mx];
                        }
                    }
                }

                self.mirror_color[my_min * mw..my_end * mw].fill(params.fog);
                let vp_m = mul(vp, MIRROR_Y);
                build_screen_tris(
                    world,
                    &draw_list,
                    props,
                    vp_m,
                    mw as f32,
                    mh as f32,
                    true,
                    Some((my_min as i32, my_max as i32)),
                    &mut self.mirror_tris,
                );
                bin_tris(
                    &self.mirror_tris,
                    my_min,
                    my_end,
                    bands,
                    &mut self.m_opaque_bins,
                    &mut self.m_cutout_bins,
                );
                raster_vis_parallel(
                    &self.pool,
                    &self.mirror_tris,
                    &self.m_opaque_bins,
                    Some(&self.mirror_mask),
                    mw,
                    my_min,
                    my_end,
                    &mut self.mirror_depth,
                    &mut self.mirror_vis_tri,
                );
                let m_ctx = SceneCtx {
                    light_grid: &self.light_grid,
                    atlas,
                    covers,
                    poster_slots,
                    mirror_buf: None,
                    mirror_w: mw,
                    mirror_h: mh,
                    inv_w: 1.0 / mw.max(1) as f32,
                    inv_h: 1.0 / mh.max(1) as f32,
                    eye: params.eye,
                    time: params.time,
                    wtime: params.wtime,
                    sign: params.sign,
                    emer: params.emer,
                    poster_glow: params.poster_glow,
                    flash: params.flash,
                    fog: params.fog,
                    hue: params.hue,
                    water: params.water,
                    bore: params.bore,
                    rain: params.rain,
                    mirror_pass: true,
                    refl_on: false,
                };
                raster_cutout_vis_parallel(
                    &self.pool,
                    &self.mirror_tris,
                    &self.m_cutout_bins,
                    Some(&self.mirror_mask),
                    &m_ctx,
                    mw,
                    my_min,
                    my_end,
                    &mut self.mirror_depth,
                    &mut self.mirror_vis_tri,
                );
                for c in &mut self.light_caches {
                    c.next_gen();
                }
                shade_vis_parallel(
                    &self.pool,
                    &self.mirror_tris,
                    &self.mirror_vis_tri,
                    Some(&self.mirror_mask),
                    &m_ctx,
                    mw,
                    my_min,
                    my_end,
                    &mut self.mirror_color,
                    &mut self.light_caches,
                );
            }
        }
        #[cfg(test)]
        {
            self.last_timings.mirror_ms = t_mir.elapsed().as_secs_f64() * 1000.0;
        }

        // 3. Main Pass B: single-shade EVERY visible pixel (opaque + cutout) ONCE
        #[cfg(test)]
        let t_mr_shade = std::time::Instant::now();
        let mirror_ref = if has_mirror {
            Some(self.mirror_color.as_slice())
        } else {
            None
        };
        let ctx = SceneCtx {
            light_grid: &self.light_grid,
            atlas,
            covers,
            poster_slots,
            mirror_buf: mirror_ref,
            mirror_w: mw,
            mirror_h: mh,
            inv_w,
            inv_h,
            eye: params.eye,
            time: params.time,
            wtime: params.wtime,
            sign: params.sign,
            emer: params.emer,
            poster_glow: params.poster_glow,
            flash: params.flash,
            fog: params.fog,
            hue: params.hue,
            water: params.water,
            bore: params.bore,
            rain: params.rain,
            mirror_pass: false,
            refl_on: has_mirror,
        };

        for c in &mut self.light_caches {
            c.next_gen();
        }
        shade_vis_parallel(
            &self.pool,
            &self.screen_tris,
            &self.vis_tri,
            None,
            &ctx,
            w,
            0,
            h,
            &mut self.color,
            &mut self.light_caches,
        );
        #[cfg(test)]
        {
            self.last_timings.main_vis_ms = vis_ms;
            self.last_timings.main_shade_ms = t_mr_shade.elapsed().as_secs_f64() * 1000.0;
            self.last_timings.main_cut_ms = cut_ms;
        }

        // 4. SIMD sky fill on empty visibility-buffer pixels (`vis_tri == u32::MAX`)
        #[cfg(test)]
        let t_sky = std::time::Instant::now();
        if params.sky {
            let chunks = if self.pool.threads() > 1 {
                (h / 8).clamp(self.pool.threads(), 36)
            } else {
                1
            };
            let rows_per_chunk = h.div_ceil(chunks).max(1);
            let col_ptr = self.color.as_mut_ptr() as usize;
            let vis_ptr = self.vis_tri.as_ptr() as usize;
            let tan_x = tan_half_y * asp;
            let time = params.time;
            let hue = params.hue;

            let level = Level::new();
            self.pool.par_for(chunks, |b| {
                let y0 = b * rows_per_chunk;
                let y1 = (y0 + rows_per_chunk).min(h);
                if y0 >= y1 {
                    return;
                }
                let col_slice =
                    unsafe { std::slice::from_raw_parts_mut(col_ptr as *mut [f32; 3], w * h) };
                let vis_slice = unsafe { std::slice::from_raw_parts(vis_ptr as *const u32, w * h) };
                dispatch!(level, simd => {
                    for y in y0..y1 {
                        let ny = ((y as f32 + 0.5) * inv_h * 2.0 - 1.0) * tan_half_y;
                        let base_rd = [
                            fwd[0] + cam_up[0] * ny,
                            fwd[1] + cam_up[1] * ny,
                            fwd[2] + cam_up[2] * ny,
                        ];
                        let row = y * w;
                        shade_sky_row(
                            simd,
                            base_rd,
                            right,
                            inv_w,
                            tan_x,
                            time,
                            hue,
                            &vis_slice[row..row + w],
                            &mut col_slice[row..row + w],
                        );
                    }
                });
            });
        }
        #[cfg(test)]
        {
            self.last_timings.sky_ms = t_sky.elapsed().as_secs_f64() * 1000.0;
        }

        // 5. Water surface pass & 6. Point-sprite particle pass
        #[cfg(test)]
        let t_wp = std::time::Instant::now();
        if params.water[3] > 0.0 || !particles.is_empty() {
            let pass_ctx = SceneCtx {
                light_grid: &self.light_grid,
                atlas,
                covers,
                poster_slots,
                mirror_buf: None,
                mirror_w: mw,
                mirror_h: mh,
                inv_w,
                inv_h,
                eye: params.eye,
                time: params.time,
                wtime: params.wtime,
                sign: params.sign,
                emer: params.emer,
                poster_glow: params.poster_glow,
                flash: params.flash,
                fog: params.fog,
                hue: params.hue,
                water: params.water,
                bore: params.bore,
                rain: params.rain,
                mirror_pass: false,
                refl_on: false,
            };
            if params.water[3] > 0.0 {
                render_water(
                    &pass_ctx,
                    vp,
                    params,
                    w,
                    h,
                    &self.pool,
                    &mut self.water_grid_buf,
                    &mut self.water_tris,
                    &mut self.water_bins,
                    &mut self.color,
                    &self.depth,
                );
            }
            if !particles.is_empty() {
                let px_scale = h as f32 / (2.0 * tan_half_y);
                render_particles(
                    &pass_ctx,
                    vp,
                    particles,
                    px_scale,
                    w,
                    h,
                    &mut self.color,
                    &self.depth,
                );
            }
        }
        #[cfg(test)]
        {
            self.last_timings.water_part_ms = t_wp.elapsed().as_secs_f64() * 1000.0;
        }

        // 7. Parallel HDR Bloom + tonemap + LUT gamma + Bayer dither + vignette -> CpuSurface
        #[cfg(test)]
        let t_post = std::time::Instant::now();
        let surf = self.post.apply(
            &self.pool,
            &self.color,
            w,
            h,
            PostParams {
                bloom_levels: params.bloom_levels,
                flash: params.flash,
                under: params.under,
                time: params.wtime,
            },
        );
        #[cfg(test)]
        {
            self.last_timings.post_ms = t_post.elapsed().as_secs_f64() * 1000.0;
        }
        surf
    }
}

#[allow(clippy::too_many_arguments)]
fn render_water(
    ctx: &SceneCtx,
    vp: M4,
    params: &FrameParams,
    w: usize,
    h: usize,
    pool: &ThreadPool,
    water_grid_buf: &mut Vec<WaterVert>,
    water_tris: &mut Vec<WaterScreenTri>,
    water_bins: &mut Vec<Vec<usize>>,
    color: &mut [[f32; 3]],
    depth: &[f32],
) {
    let g = params.water_grid.max(2);
    let step = 0.5 * (96.0 / (g - 1) as f32);
    let ox = (params.eye[0] / step).floor() * step - 24.0;
    let oz = (params.eye[2] / step).floor() * step - 24.0;

    water_grid_buf.clear();
    water_grid_buf.reserve(g * g);
    for iz in 0..g {
        let z = oz + iz as f32 * step;
        for ix in 0..g {
            let x = ox + ix as f32 * step;
            let (y, _nrm, front) =
                water_height_and_normal(x, z, params.wtime, params.water, params.bore);
            let pos = [x, y, z];
            let clip = mul_vec4(vp, [x, y, z, 1.0]);
            water_grid_buf.push(WaterVert { clip, pos, front });
        }
    }

    let wf = w as f32;
    let hf = h as f32;

    water_tris.clear();
    for iz in 0..(g - 1) {
        let row0 = iz * g;
        let row1 = row0 + g;
        for ix in 0..(g - 1) {
            let v00 = water_grid_buf[row0 + ix];
            let v10 = water_grid_buf[row0 + ix + 1];
            let v01 = water_grid_buf[row1 + ix];
            let v11 = water_grid_buf[row1 + ix + 1];
            if v00.front <= 0.0 && v10.front <= 0.0 && v01.front <= 0.0 && v11.front <= 0.0 {
                continue;
            }
            emit_water_tri([v00, v10, v11], w, h, wf, hf, water_tris);
            emit_water_tri([v00, v11, v01], w, h, wf, hf, water_tris);
        }
    }

    if water_tris.is_empty() {
        return;
    }

    let bands = pool.threads().max(1);
    if water_bins.len() < bands {
        water_bins.resize_with(bands, Vec::new);
    }
    for bin in &mut water_bins[..bands] {
        bin.clear();
    }
    let rows_per_band = h.div_ceil(bands).max(1) as i32;
    for (idx, tri) in water_tris.iter().enumerate() {
        let b0 = (tri.min_y / rows_per_band).clamp(0, bands as i32 - 1) as usize;
        let b1 = (tri.max_y / rows_per_band).clamp(0, bands as i32 - 1) as usize;
        for bin in &mut water_bins[b0..=b1] {
            bin.push(idx);
        }
    }

    let rows_per_band_u = h.div_ceil(bands).max(1);
    let col_ptr = color.as_mut_ptr() as usize;
    let dep_slice = depth;
    let wtris = water_tris.as_slice();
    let wbins = water_bins.as_slice();

    let level = Level::new();
    pool.par_for(bands, |b| {
        let y0 = b * rows_per_band_u;
        let y1 = (y0 + rows_per_band_u).min(h);
        if y0 >= y1 {
            return;
        }
        let col_slice = unsafe { std::slice::from_raw_parts_mut(col_ptr as *mut [f32; 3], w * h) };
        let y0_i = y0 as i32;
        let y1_i = y1 as i32 - 1;

        dispatch!(level, _simd => {
        for &tidx in &wbins[b] {
            let tri = &wtris[tidx];
            let r_y0 = tri.min_y.max(y0_i);
            let r_y1 = tri.max_y.min(y1_i);
            if r_y0 > r_y1 {
                continue;
            }
            let sx = tri.sx;
            let sy = tri.sy;
            let a01 = sy[0] - sy[1];
            let b01 = sx[1] - sx[0];
            let a12 = sy[1] - sy[2];
            let b12 = sx[2] - sx[1];
            let a20 = sy[2] - sy[0];
            let b20 = sx[0] - sx[2];

            let px0 = tri.min_x as f32 + 0.5;
            let py0 = r_y0 as f32 + 0.5;
            let mut w0_row = (sx[2] - sx[1]) * (py0 - sy[1]) - (sy[2] - sy[1]) * (px0 - sx[1]);
            let mut w1_row = (sx[0] - sx[2]) * (py0 - sy[2]) - (sy[0] - sy[2]) * (px0 - sx[2]);
            let mut w2_row = (sx[1] - sx[0]) * (py0 - sy[0]) - (sy[1] - sy[0]) * (px0 - sx[0]);

            let inv_area = tri.inv_area;
            let dz_dx = (a12 * tri.nz[0] + a20 * tri.nz[1] + a01 * tri.nz[2]) * inv_area;
            let dz_dy = (b12 * tri.nz[0] + b20 * tri.nz[1] + b01 * tri.nz[2]) * inv_area;
            let mut z_row =
                (w0_row * tri.nz[0] + w1_row * tri.nz[1] + w2_row * tri.nz[2]) * inv_area;

            for py in r_y0..=r_y1 {
                let mut e0 = w0_row;
                let mut e1 = w1_row;
                let mut e2 = w2_row;
                let mut z = z_row;
                let row_off = py as usize * w;

                for px in tri.min_x..=tri.max_x {
                    let idx = row_off + px as usize;
                    if e0 >= 0.0 && e1 >= 0.0 && e2 >= 0.0 && z < dep_slice[idx] && z >= -1.0 {
                        let b0 = e0 * inv_area;
                        let b1 = e1 * inv_area;
                        let b2 = e2 * inv_area;
                        let iw0 = b0 * tri.inv_w[0];
                        let iw1 = b1 * tri.inv_w[1];
                        let iw2 = b2 * tri.inv_w[2];
                        let pw = (iw0 + iw1 + iw2).recip();
                        let v_front =
                            (tri.front[0] * iw0 + tri.front[1] * iw1 + tri.front[2] * iw2) * pw;
                        if v_front > 0.0 {
                            let pos = [
                                (tri.pos[0][0] * iw0 + tri.pos[1][0] * iw1 + tri.pos[2][0] * iw2)
                                    * pw,
                                (tri.pos[0][1] * iw0 + tri.pos[1][1] * iw1 + tri.pos[2][1] * iw2)
                                    * pw,
                                (tri.pos[0][2] * iw0 + tri.pos[1][2] * iw1 + tri.pos[2][2] * iw2)
                                    * pw,
                            ];
                            if let Some(rgba) =
                                shade_water(ctx, px, py, pos, tri.face_nrm, v_front)
                            {
                                col_slice[idx] =
                                    mix3(col_slice[idx], [rgba[0], rgba[1], rgba[2]], rgba[3]);
                            }
                        }
                    }
                    e0 += a12;
                    e1 += a20;
                    e2 += a01;
                    z += dz_dx;
                }

                w0_row += b12;
                w1_row += b20;
                w2_row += b01;
                z_row += dz_dy;
            }
        }
        });
    });
}

#[allow(clippy::too_many_arguments)]
fn render_particles(
    ctx: &SceneCtx,
    vp: M4,
    particles: &[ParticlePacked],
    px_scale: f32,
    width: usize,
    height: usize,
    color: &mut [[f32; 3]],
    depth: &[f32],
) {
    let w = width as i32;
    let h = height as i32;
    let wf = width as f32;
    let hf = height as f32;

    let level = Level::new();
    dispatch!(level, _simd => {
    for pt in particles {
        let pos = [pt.pos_size[0], pt.pos_size[1], pt.pos_size[2]];
        let size = pt.pos_size[3];
        if size <= 0.0 {
            continue;
        }
        let clip = mul_vec4(vp, [pos[0], pos[1], pos[2], 1.0]);
        if clip[3] < 0.1 {
            continue;
        }
        let inv_w = clip[3].recip();
        let ndc_x = clip[0] * inv_w;
        let ndc_y = clip[1] * inv_w;
        let ndc_z = clip[2] * inv_w;
        if !(-1.05..=1.05).contains(&ndc_x)
            || !(-1.05..=1.05).contains(&ndc_y)
            || !(-1.0..=1.0).contains(&ndc_z)
        {
            continue;
        }
        let cx = (ndc_x * 0.5 + 0.5) * wf;
        let cy = (ndc_y * 0.5 + 0.5) * hf;
        let pt_size = (size * px_scale * inv_w).clamp(1.0, 24.0);
        let half = pt_size * 0.5;
        let x0 = ((cx - half).floor() as i32).max(0);
        let x1 = ((cx + half).ceil() as i32).min(w - 1);
        let y0 = ((cy - half).floor() as i32).max(0);
        let y1 = ((cy + half).ceil() as i32).min(h - 1);
        if x0 > x1 || y0 > y1 {
            continue;
        }

        let base_col = [pt.col_kind[0], pt.col_kind[1], pt.col_kind[2]];
        let kind = pt.col_kind[3].round() as i32;
        let inv_half = half.max(0.5).recip();

        for py in y0..=y1 {
            let qy = ((py as f32 + 0.5) - cy) * inv_half;
            let row = py as usize * width;
            for px in x0..=x1 {
                let idx = row + px as usize;
                if ndc_z >= depth[idx] {
                    continue;
                }
                let qx = ((px as f32 + 0.5) - cx) * inv_half;
                if let Some(rgba) = shade_particle(ctx, px, py, pos, base_col, kind, qx, qy) {
                    color[idx] = mix3(color[idx], [rgba[0], rgba[1], rgba[2]], rgba[3]);
                }
            }
        }
    }
    });
}

#[allow(clippy::too_many_arguments)]
fn build_screen_tris(
    world: &World,
    draw_list: &[(f32, usize, usize)],
    props: &[PropInstance],
    vp: M4,
    wf: f32,
    hf: f32,
    mirror_pass: bool,
    y_band: Option<(i32, i32)>,
    out: &mut Vec<ScreenTri>,
) {
    out.clear();

    // World slot geometry (already in world space)
    for &(_, slot, count) in draw_list {
        let base = slot * SLOT_V;
        let end = (base + count).min(world.verts.len());
        let slice = &world.verts[base..end];
        let tris = slice.len() / 3;
        for t in 0..tris {
            let i0 = t * 3;
            let v0 = slice[i0];
            let v1 = slice[i0 + 1];
            let v2 = slice[i0 + 2];
            if mirror_pass {
                let y_cut = if v0.mat[0] == mat::FLOOR || v0.mat[0] == mat::TACT {
                    0.05
                } else {
                    -0.02
                };
                if v0.pos[1] < y_cut && v1.pos[1] < y_cut && v2.pos[1] < y_cut {
                    continue;
                }
            }
            let cv = [
                make_clip_vert_world(&v0, QUAD_FUV[i0 % 6], vp),
                make_clip_vert_world(&v1, QUAD_FUV[(i0 + 1) % 6], vp),
                make_clip_vert_world(&v2, QUAD_FUV[(i0 + 2) % 6], vp),
            ];
            emit_clipped_tri(&cv, v0.mat, wf, hf, mirror_pass, y_band, out);
        }
    }

    // Dynamic prop instances
    for prop in props {
        let Some(&(start, count)) = world.prop_meshes.get(prop.prop_type) else {
            continue;
        };
        let end = (start + count).min(world.prop_verts.len());
        let slice = &world.prop_verts[start..end];
        let mvp = mul(vp, prop.model);
        let tris = slice.len() / 3;
        for t in 0..tris {
            let i0 = t * 3;
            let v0 = slice[i0];
            let v1 = slice[i0 + 1];
            let v2 = slice[i0 + 2];
            let cv = [
                make_clip_vert_prop(&v0, QUAD_FUV[i0 % 6], prop.model, mvp),
                make_clip_vert_prop(&v1, QUAD_FUV[(i0 + 1) % 6], prop.model, mvp),
                make_clip_vert_prop(&v2, QUAD_FUV[(i0 + 2) % 6], prop.model, mvp),
            ];
            emit_clipped_tri(&cv, v0.mat, wf, hf, mirror_pass, y_band, out);
        }
    }
}

fn bin_tris(
    tris: &[ScreenTri],
    y_start: usize,
    y_end: usize,
    bands: usize,
    opaque_bins: &mut Vec<Vec<usize>>,
    cutout_bins: &mut Vec<Vec<usize>>,
) {
    if opaque_bins.len() < bands {
        opaque_bins.resize_with(bands, Vec::new);
    }
    if cutout_bins.len() < bands {
        cutout_bins.resize_with(bands, Vec::new);
    }
    for bin in &mut opaque_bins[..bands] {
        bin.clear();
    }
    for bin in &mut cutout_bins[..bands] {
        bin.clear();
    }
    let span_h = y_end.saturating_sub(y_start).max(1);
    let rows_per_band = span_h.div_ceil(bands).max(1) as i32;
    let y_start_i = y_start as i32;
    let y_end_m1 = (y_end as i32) - 1;
    let max_b = bands as i32 - 1;
    for (idx, tri) in tris.iter().enumerate() {
        if tri.max_y < y_start_i || tri.min_y > y_end_m1 {
            continue;
        }
        let b0 = ((tri.min_y - y_start_i) / rows_per_band).clamp(0, max_b) as usize;
        let b1 = ((tri.max_y - y_start_i) / rows_per_band).clamp(0, max_b) as usize;
        if tri.is_cutout {
            for bin in &mut cutout_bins[b0..=b1] {
                bin.push(idx);
            }
        } else {
            for bin in &mut opaque_bins[b0..=b1] {
                bin.push(idx);
            }
        }
    }
    // Sort cutout bins front-to-back when populated (e.g. Void skin) so near wireframe/cutout
    // triangles populate the depth buffer first and early-Z rejects occluded far fragments.
    for bin in &mut cutout_bins[..bands] {
        if bin.len() > 8 {
            bin.sort_unstable_by(|&a, &b| {
                let za = tris[a].v[0]
                    .ndc_z
                    .min(tris[a].v[1].ndc_z)
                    .min(tris[a].v[2].ndc_z);
                let zb = tris[b].v[0]
                    .ndc_z
                    .min(tris[b].v[1].ndc_z)
                    .min(tris[b].v[2].ndc_z);
                za.total_cmp(&zb)
            });
        }
    }
}

#[inline(always)]
fn make_clip_vert_world(v: &Vertex, fuv: [f32; 2], vp: M4) -> ClipVert {
    const INV127: f32 = 1.0 / 127.0;
    let clip = mul_vec4(vp, [v.pos[0], v.pos[1], v.pos[2], 1.0]);
    ClipVert {
        clip,
        pos: v.pos,
        nrm: [
            v.nrm[0] as f32 * INV127,
            v.nrm[1] as f32 * INV127,
            v.nrm[2] as f32 * INV127,
        ],
        nrm_w: (v.nrm[3] as f32 * INV127).max(0.0),
        uv: v.uv,
        fuv,
    }
}

#[inline(always)]
fn make_clip_vert_prop(v: &Vertex, fuv: [f32; 2], model: M4, mvp: M4) -> ClipVert {
    const INV127: f32 = 1.0 / 127.0;
    let wp = mul_vec4(model, [v.pos[0], v.pos[1], v.pos[2], 1.0]);
    let nx = v.nrm[0] as f32 * INV127;
    let ny = v.nrm[1] as f32 * INV127;
    let nz = v.nrm[2] as f32 * INV127;
    let wn = norm3([
        model[0] * nx + model[4] * ny + model[8] * nz,
        model[1] * nx + model[5] * ny + model[9] * nz,
        model[2] * nx + model[6] * ny + model[10] * nz,
    ]);
    let clip = mul_vec4(mvp, [v.pos[0], v.pos[1], v.pos[2], 1.0]);
    ClipVert {
        clip,
        pos: [wp[0], wp[1], wp[2]],
        nrm: wn,
        nrm_w: (v.nrm[3] as f32 * INV127).max(0.0),
        uv: v.uv,
        fuv,
    }
}

#[inline]
fn lerp_clip_vert(a: &ClipVert, b: &ClipVert, t: f32) -> ClipVert {
    let l = |x: f32, y: f32| x + (y - x) * t;
    ClipVert {
        clip: [
            l(a.clip[0], b.clip[0]),
            l(a.clip[1], b.clip[1]),
            l(a.clip[2], b.clip[2]),
            l(a.clip[3], b.clip[3]),
        ],
        pos: [
            l(a.pos[0], b.pos[0]),
            l(a.pos[1], b.pos[1]),
            l(a.pos[2], b.pos[2]),
        ],
        nrm: [
            l(a.nrm[0], b.nrm[0]),
            l(a.nrm[1], b.nrm[1]),
            l(a.nrm[2], b.nrm[2]),
        ],
        nrm_w: l(a.nrm_w, b.nrm_w),
        uv: [l(a.uv[0], b.uv[0]), l(a.uv[1], b.uv[1])],
        fuv: [l(a.fuv[0], b.fuv[0]), l(a.fuv[1], b.fuv[1])],
    }
}

/// Clip a polygon against a single linear half-space `eval(v) >= 0.0`.
fn clip_poly_plane<F: Fn(&ClipVert) -> f32>(
    inp: &[ClipVert],
    out: &mut [ClipVert; 8],
    eval: F,
) -> usize {
    let n = inp.len();
    if n < 3 {
        return 0;
    }
    let mut cnt = 0usize;
    let mut prev = inp[n - 1];
    let mut prev_d = eval(&prev);
    for &cur in inp {
        let cur_d = eval(&cur);
        let prev_in = prev_d >= 0.0;
        let cur_in = cur_d >= 0.0;
        if prev_in != cur_in {
            let t = prev_d / (prev_d - cur_d);
            if cnt < 8 {
                out[cnt] = lerp_clip_vert(&prev, &cur, t);
                cnt += 1;
            }
        }
        if cur_in && cnt < 8 {
            out[cnt] = cur;
            cnt += 1;
        }
        prev = cur;
        prev_d = cur_d;
    }
    cnt
}

fn emit_clipped_tri(
    tri: &[ClipVert; 3],
    mat_id: [u8; 4],
    wf: f32,
    hf: f32,
    mirror_pass: bool,
    y_band: Option<(i32, i32)>,
    out: &mut Vec<ScreenTri>,
) {
    // Verbatim `scene_fs` `#ifdef MIRROR` clip plane discards:
    //   if ((m == 2u || m == 3u) && vPos.y < 0.05) discard;
    //   if (vPos.y < -0.02) discard;
    let mut poly_m = [tri[0]; 8];
    let (src_slice, needs_mirror_clip) = if mirror_pass {
        let y_cut = if mat_id[0] == mat::FLOOR || mat_id[0] == mat::TACT {
            0.05_f32
        } else {
            -0.02_f32
        };
        if tri[0].pos[1] < y_cut && tri[1].pos[1] < y_cut && tri[2].pos[1] < y_cut {
            return;
        }
        if tri[0].pos[1] < y_cut || tri[1].pos[1] < y_cut || tri[2].pos[1] < y_cut {
            let nm = clip_poly_plane(tri, &mut poly_m, |v| v.pos[1] - y_cut);
            if nm < 3 {
                return;
            }
            (&poly_m[..nm], true)
        } else {
            (&tri[..], false)
        }
    } else {
        (&tri[..], false)
    };

    // Fast trivial-reject against near plane and frustum sides
    if !needs_mirror_clip {
        let w0 = tri[0].clip[3];
        let w1 = tri[1].clip[3];
        let w2 = tri[2].clip[3];
        if (w0 < 0.1 && w1 < 0.1 && w2 < 0.1)
            || (tri[0].clip[2] + w0 < 0.0 && tri[1].clip[2] + w1 < 0.0 && tri[2].clip[2] + w2 < 0.0)
            || (tri[0].clip[0] < -w0 && tri[1].clip[0] < -w1 && tri[2].clip[0] < -w2)
            || (tri[0].clip[0] > w0 && tri[1].clip[0] > w1 && tri[2].clip[0] > w2)
            || (tri[0].clip[1] < -w0 && tri[1].clip[1] < -w1 && tri[2].clip[1] < -w2)
            || (tri[0].clip[1] > w0 && tri[1].clip[1] > w1 && tri[2].clip[1] > w2)
        {
            return;
        }
    }

    let needs_clip = src_slice
        .iter()
        .any(|v| v.clip[3] < 0.1 || v.clip[2] + v.clip[3] < 0.0);

    let mut poly_a = [tri[0]; 8];
    let mut poly_b = [tri[0]; 8];
    let count = if !needs_clip {
        let n = src_slice.len();
        poly_b[..n].copy_from_slice(src_slice);
        n
    } else {
        let n1 = clip_poly_plane(src_slice, &mut poly_a, |v| v.clip[3] - 0.1);
        if n1 < 3 {
            return;
        }
        clip_poly_plane(&poly_a[..n1], &mut poly_b, |v| v.clip[2] + v.clip[3])
    };
    if count < 3 {
        return;
    }

    // Match `subway-loop-v12.html`: `gl.enable(gl.CULL_FACE); gl.cullFace(gl.BACK);`
    // `mat::ATLAS` is strictly back-face culled; `mat::PLANT` flips shading normal if backfacing.
    let double_sided = mat_id[0] == mat::PLANT;
    let wi = wf as i32;
    let hi = hf as i32;

    for i in 1..(count - 1) {
        let c0 = poly_b[0];
        let (c1, c2) = if mirror_pass {
            (poly_b[i + 1], poly_b[i])
        } else {
            (poly_b[i], poly_b[i + 1])
        };

        let s0 = to_screen_vert(&c0, wf, hf);
        let s1 = to_screen_vert(&c1, wf, hf);
        let s2 = to_screen_vert(&c2, wf, hf);

        let mut area = (s1.sx - s0.sx) * (s2.sy - s0.sy) - (s2.sx - s0.sx) * (s1.sy - s0.sy);
        let (mut v0, mut v1, mut v2, backfacing) = if area < 0.0 {
            if !double_sided {
                continue;
            }
            area = -area;
            (s0, s2, s1, true)
        } else if area < 1e-4 {
            continue;
        } else {
            (s0, s1, s2, false)
        };

        if backfacing {
            for v in [&mut v0, &mut v1, &mut v2] {
                v.nrm_w3 = [-v.nrm_w3[0], -v.nrm_w3[1], -v.nrm_w3[2]];
            }
        }

        let min_x = (v0.sx.min(v1.sx).min(v2.sx).floor() as i32).max(0);
        let max_x = (v0.sx.max(v1.sx).max(v2.sx).ceil() as i32).min(wi - 1);
        let min_y = (v0.sy.min(v1.sy).min(v2.sy).floor() as i32).max(0);
        let max_y = (v0.sy.max(v1.sy).max(v2.sy).ceil() as i32).min(hi - 1);
        if min_x > max_x || min_y > max_y {
            continue;
        }
        if let Some((by0, by1)) = y_band
            && (max_y < by0 || min_y > by1)
        {
            continue;
        }

        // Check if any vertex carries void skin (`id == 4 && amt > 0.01`)
        let is_void = [c0.nrm_w, c1.nrm_w, c2.nrm_w].iter().any(|&nw| {
            let sw = (nw * 127.0 + 0.5).floor();
            (sw / 18.0).floor() as i32 == 4 && (sw % 18.0) > 0.0
        });
        // PLANT, ATLAS, and ALL Void-skin surfaces (walls, floors, ceilings, props, posters)
        // can discard fragments and must route to Cutout Pass C so the starfield shows through.
        let is_cutout = mat_id[0] == mat::PLANT || mat_id[0] == mat::ATLAS || is_void;

        // Precompute flat normal & flat skin when constant across the triangle (99% of geometry)
        let is_flat_nrm = (c0.nrm[0] - c1.nrm[0]).abs() < 1e-4
            && (c0.nrm[1] - c1.nrm[1]).abs() < 1e-4
            && (c0.nrm[2] - c1.nrm[2]).abs() < 1e-4
            && (c0.nrm[0] - c2.nrm[0]).abs() < 1e-4
            && (c0.nrm[1] - c2.nrm[1]).abs() < 1e-4
            && (c0.nrm[2] - c2.nrm[2]).abs() < 1e-4;
        let flat_nrm = if is_flat_nrm {
            let n = norm3(c0.nrm);
            if backfacing { [-n[0], -n[1], -n[2]] } else { n }
        } else {
            [0.0, 1.0, 0.0]
        };
        let (flat_skin_id, flat_skin_mix) =
            if (c0.nrm_w - c1.nrm_w).abs() < 1e-4 && (c0.nrm_w - c2.nrm_w).abs() < 1e-4 {
                let sw = (c0.nrm_w.clamp(0.0, 1.0) * 127.0 + 0.5).floor();
                ((sw / 18.0).floor() as i8, (sw % 18.0) / 17.0)
            } else {
                (-1, 0.0)
            };

        out.push(ScreenTri {
            v: [v0, v1, v2],
            mat: mat_id,
            min_x,
            max_x,
            min_y,
            max_y,
            inv_area: area.recip(),
            is_void,
            is_cutout,
            is_flat_nrm,
            flat_nrm,
            flat_skin_id,
            flat_skin_mix,
        });
    }
}

#[inline(always)]
fn to_screen_vert(c: &ClipVert, wf: f32, hf: f32) -> ScreenVert {
    let inv_w = c.clip[3].recip();
    ScreenVert {
        sx: (c.clip[0] * inv_w * 0.5 + 0.5) * wf,
        sy: (c.clip[1] * inv_w * 0.5 + 0.5) * hf,
        ndc_z: c.clip[2] * inv_w,
        inv_w,
        pos_w: [c.pos[0] * inv_w, c.pos[1] * inv_w, c.pos[2] * inv_w],
        nrm_w3: [c.nrm[0] * inv_w, c.nrm[1] * inv_w, c.nrm[2] * inv_w],
        skin_w: c.nrm_w * inv_w,
        uv_w: [c.uv[0] * inv_w, c.uv[1] * inv_w],
        fuv_w: [c.fuv[0] * inv_w, c.fuv[1] * inv_w],
    }
}

/// Pass A: Ultra-fast depth + visibility-buffer rasterization for all opaque triangles.
/// Zero shading, zero perspective division, incremental `z` stepping, optional mask & y-band.
#[allow(clippy::too_many_arguments)]
fn raster_vis_parallel(
    pool: &ThreadPool,
    tris: &[ScreenTri],
    bins: &[Vec<usize>],
    mask: Option<&[u8]>,
    w: usize,
    y_start: usize,
    y_end: usize,
    depth: &mut [f32],
    vis_tri: &mut [u32],
) {
    let span_h = y_end.saturating_sub(y_start);
    if span_h == 0 {
        return;
    }
    let bands = pool.threads().max(1);
    let rows_per_band = span_h.div_ceil(bands).max(1);
    let dep_ptr = depth.as_mut_ptr() as usize;
    let vis_ptr = vis_tri.as_mut_ptr() as usize;
    let total_len = depth.len();

    pool.par_for(bands, |b| {
        let level = Level::new();
        dispatch!(level, _simd => {
        let y0 = y_start + b * rows_per_band;
        let y1 = (y0 + rows_per_band).min(y_end);
        if y0 >= y1 {
            return;
        }
        let dep_slice = unsafe { std::slice::from_raw_parts_mut(dep_ptr as *mut f32, total_len) };
        let vis_slice = unsafe { std::slice::from_raw_parts_mut(vis_ptr as *mut u32, total_len) };

        // Parallel band-local clear (keeps depth & vis_tri warm in L2 cache)
        dep_slice[y0 * w..y1 * w].fill(1.0);
        vis_slice[y0 * w..y1 * w].fill(u32::MAX);

        let y0_i = y0 as i32;
        let y1_i = (y1 as i32) - 1;

        for &tri_idx in &bins[b] {
            let tri = &tris[tri_idx];
            let r_y0 = tri.min_y.max(y0_i);
            let r_y1 = tri.max_y.min(y1_i);
            if r_y0 > r_y1 {
                continue;
            }
            let v0 = &tri.v[0];
            let v1 = &tri.v[1];
            let v2 = &tri.v[2];

            let a01 = v0.sy - v1.sy;
            let b01 = v1.sx - v0.sx;
            let a12 = v1.sy - v2.sy;
            let b12 = v2.sx - v1.sx;
            let a20 = v2.sy - v0.sy;
            let b20 = v0.sx - v2.sx;

            let px0 = tri.min_x as f32 + 0.5;
            let py0 = r_y0 as f32 + 0.5;
            let mut w0_row = b12 * (py0 - v1.sy) + a12 * (px0 - v1.sx);
            let mut w1_row = b20 * (py0 - v2.sy) + a20 * (px0 - v2.sx);
            let mut w2_row = b01 * (py0 - v0.sy) + a01 * (px0 - v0.sx);

            let inv_area = tri.inv_area;
            let dz_dx = (a12 * v0.ndc_z + a20 * v1.ndc_z + a01 * v2.ndc_z) * inv_area;
            let dz_dy = (b12 * v0.ndc_z + b20 * v1.ndc_z + b01 * v2.ndc_z) * inv_area;
            let mut z_row = (w0_row * v0.ndc_z + w1_row * v1.ndc_z + w2_row * v2.ndc_z) * inv_area;

            let tid = tri_idx as u32;
            let x_start = tri.min_x as usize;
            let x_count = (tri.max_x - tri.min_x + 1) as usize;

            if let Some(m) = mask {
                for py in r_y0..=r_y1 {
                    let mut e0 = w0_row;
                    let mut e1 = w1_row;
                    let mut e2 = w2_row;
                    let mut z = z_row;
                    let row_off = py as usize * w + x_start;
                    let mut inside = false;

                    for dx in 0..x_count {
                        if e0 >= 0.0 && e1 >= 0.0 && e2 >= 0.0 {
                            inside = true;
                            let idx = row_off + dx;
                            if m[idx] != 0 && z < dep_slice[idx] && z >= -1.0 {
                                dep_slice[idx] = z;
                                vis_slice[idx] = tid;
                            }
                        } else if inside {
                            break;
                        }
                        e0 += a12;
                        e1 += a20;
                        e2 += a01;
                        z += dz_dx;
                    }

                    w0_row += b12;
                    w1_row += b20;
                    w2_row += b01;
                    z_row += dz_dy;
                }
            } else {
                for py in r_y0..=r_y1 {
                    let mut e0 = w0_row;
                    let mut e1 = w1_row;
                    let mut e2 = w2_row;
                    let mut z = z_row;
                    let row_off = py as usize * w + x_start;
                    let mut inside = false;

                    for dx in 0..x_count {
                        if e0 >= 0.0 && e1 >= 0.0 && e2 >= 0.0 {
                            inside = true;
                            let idx = row_off + dx;
                            if z < dep_slice[idx] && z >= -1.0 {
                                dep_slice[idx] = z;
                                vis_slice[idx] = tid;
                            }
                        } else if inside {
                            break;
                        }
                        e0 += a12;
                        e1 += a20;
                        e2 += a01;
                        z += dz_dx;
                    }

                    w0_row += b12;
                    w1_row += b20;
                    w2_row += b01;
                    z_row += dz_dy;
                }
            }
        }
        });
    });
}

/// Build `FragIn` from barycentric coordinates `(b0, b1, b2)` on `tri`.
#[inline(always)]
fn build_frag(tri: &ScreenTri, px: i32, py: i32, b0: f32, b1: f32, b2: f32) -> FragIn {
    let v0 = &tri.v[0];
    let v1 = &tri.v[1];
    let v2 = &tri.v[2];
    let inv_w = b0 * v0.inv_w + b1 * v1.inv_w + b2 * v2.inv_w;
    let pw = inv_w.recip();

    let pos = [
        (b0 * v0.pos_w[0] + b1 * v1.pos_w[0] + b2 * v2.pos_w[0]) * pw,
        (b0 * v0.pos_w[1] + b1 * v1.pos_w[1] + b2 * v2.pos_w[1]) * pw,
        (b0 * v0.pos_w[2] + b1 * v1.pos_w[2] + b2 * v2.pos_w[2]) * pw,
    ];
    let nrm = if tri.is_flat_nrm {
        tri.flat_nrm
    } else {
        [
            (b0 * v0.nrm_w3[0] + b1 * v1.nrm_w3[0] + b2 * v2.nrm_w3[0]) * pw,
            (b0 * v0.nrm_w3[1] + b1 * v1.nrm_w3[1] + b2 * v2.nrm_w3[1]) * pw,
            (b0 * v0.nrm_w3[2] + b1 * v1.nrm_w3[2] + b2 * v2.nrm_w3[2]) * pw,
        ]
    };
    let nrm_w = if tri.flat_skin_id >= 0 {
        0.0
    } else {
        (b0 * v0.skin_w + b1 * v1.skin_w + b2 * v2.skin_w) * pw
    };
    let uv = [
        (b0 * v0.uv_w[0] + b1 * v1.uv_w[0] + b2 * v2.uv_w[0]) * pw,
        (b0 * v0.uv_w[1] + b1 * v1.uv_w[1] + b2 * v2.uv_w[1]) * pw,
    ];
    let fuv = if tri.is_void {
        [
            (b0 * v0.fuv_w[0] + b1 * v1.fuv_w[0] + b2 * v2.fuv_w[0]) * pw,
            (b0 * v0.fuv_w[1] + b1 * v1.fuv_w[1] + b2 * v2.fuv_w[1]) * pw,
        ]
    } else {
        [0.0; 2]
    };

    let (dfu_dx, dfu_dy) = if tri.is_void {
        let inv_area = tri.inv_area;
        let dw0_dx = (v1.sy - v2.sy) * inv_area;
        let dw1_dx = (v2.sy - v0.sy) * inv_area;
        let dw2_dx = (v0.sy - v1.sy) * inv_area;
        let dw0_dy = (v2.sx - v1.sx) * inv_area;
        let dw1_dy = (v0.sx - v2.sx) * inv_area;
        let dw2_dy = (v1.sx - v0.sx) * inv_area;

        let bx0 = b0 + dw0_dx;
        let bx1 = b1 + dw1_dx;
        let bx2 = b2 + dw2_dx;
        let pwx = (bx0 * v0.inv_w + bx1 * v1.inv_w + bx2 * v2.inv_w).recip();
        let fuvx = [
            (bx0 * v0.fuv_w[0] + bx1 * v1.fuv_w[0] + bx2 * v2.fuv_w[0]) * pwx,
            (bx0 * v0.fuv_w[1] + bx1 * v1.fuv_w[1] + bx2 * v2.fuv_w[1]) * pwx,
        ];

        let by0 = b0 + dw0_dy;
        let by1 = b1 + dw1_dy;
        let by2 = b2 + dw2_dy;
        let pwy = (by0 * v0.inv_w + by1 * v1.inv_w + by2 * v2.inv_w).recip();
        let fuvy = [
            (by0 * v0.fuv_w[0] + by1 * v1.fuv_w[0] + by2 * v2.fuv_w[0]) * pwy,
            (by0 * v0.fuv_w[1] + by1 * v1.fuv_w[1] + by2 * v2.fuv_w[1]) * pwy,
        ];
        (
            [fuvx[0] - fuv[0], fuvx[1] - fuv[1]],
            [fuvy[0] - fuv[0], fuvy[1] - fuv[1]],
        )
    } else {
        ([0.0; 2], [0.0; 2])
    };

    FragIn {
        sx: px,
        sy: py,
        pos,
        nrm,
        nrm_unit: tri.is_flat_nrm,
        nrm_w,
        flat_skin_id: tri.flat_skin_id,
        flat_skin_mix: tri.flat_skin_mix,
        uv,
        fuv,
        mat: tri.mat,
        duv_dx: [0.0; 2],
        duv_dy: [0.0; 2],
        dfu_dx,
        dfu_dy,
    }
}

/// Prefer 8-wide AVX2 over 16-wide AVX-512 for scanline span shading and Void cutout:
/// 8-wide matches native 256-bit execution width on Zen 4/Raptor Lake, halves register
/// pressure in complex procedural shaders, and increases contiguous triangle span hit rate.
#[inline]
fn optimal_span_level() -> Level {
    let level = Level::new();
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if matches!(level, Level::Avx512(_)) {
        // SAFETY: `Level::Avx512` detection already verified x86-64-v4, which is a strict
        // superset of x86-64-v3 (`Avx2`: avx2, fma, bmi1, bmi2, f16c, lzcnt, movbe, popcnt).
        return Level::Avx2(unsafe { fearless_simd::Avx2::assume_supported() });
    }
    level
}

/// Pass B: Shade strictly visible pixels (opaque + cutout) from the Visibility Buffer (1.00x shading,
/// zero overdraw, incremental scanline attribute stepping, and per-thread L1 LightCache).
#[allow(clippy::too_many_arguments)]
fn shade_vis_parallel(
    pool: &ThreadPool,
    tris: &[ScreenTri],
    vis_tri: &[u32],
    mask: Option<&[u8]>,
    ctx: &SceneCtx,
    w: usize,
    y_start: usize,
    y_end: usize,
    color: &mut [[f32; 3]],
    light_caches: &mut [LightCache],
) {
    let span_h = y_end.saturating_sub(y_start);
    if span_h == 0 {
        return;
    }
    let chunks = if pool.threads() > 1 {
        (span_h / 8).clamp(pool.threads(), 36)
    } else {
        1
    };
    let rows_per_chunk = span_h.div_ceil(chunks).max(1);
    let col_ptr = color.as_mut_ptr() as usize;
    let total_len = color.len();
    let cache_ptr = light_caches.as_mut_ptr() as usize;
    let cache_len = light_caches.len();

    let level = optimal_span_level();
    pool.par_for_tid(chunks, |b, thread_id| {
        let y0 = y_start + b * rows_per_chunk;
        let y1 = (y0 + rows_per_chunk).min(y_end);
        if y0 >= y1 {
            return;
        }
        let col_slice =
            unsafe { std::slice::from_raw_parts_mut(col_ptr as *mut [f32; 3], total_len) };
        let light_cache =
            unsafe { &mut *(cache_ptr as *mut LightCache).add(thread_id % cache_len) };

        dispatch!(level, simd => {
            shade_vis_band(
                simd,
                tris,
                vis_tri,
                mask,
                ctx,
                w,
                y0,
                y1,
                col_slice,
                light_cache,
            );
        });
    });
}

#[allow(clippy::too_many_arguments)]
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
fn shade_vis_band<S: Simd>(
    simd: S,
    tris: &[ScreenTri],
    vis_tri: &[u32],
    mask: Option<&[u8]>,
    ctx: &SceneCtx,
    w: usize,
    y0: usize,
    y1: usize,
    col_slice: &mut [[f32; 3]],
    light_cache: &mut LightCache,
) {
    let lanes = S::f32s::LEN;
    // Traverse in 64-pixel-wide 2D tiles to preserve row-to-row LightCache L1 locality
    // while minimizing SIMD span splits at tile boundaries.
    const TILE_W: usize = 64;
    let mut tx = 0usize;
    while tx < w {
        let x1 = (tx + TILE_W).min(w);
        for y in y0..y1 {
            let fy = y as f32 + 0.5;
            let py = y as i32;
            let row = y * w;
            let mut prev_tid = u32::MAX;
            let mut fast_step = false;
            let mut b0 = 0.0_f32;
            let mut b1 = 0.0_f32;
            let mut db0_dx = 0.0_f32;
            let mut db1_dx = 0.0_f32;
            let mut inv_w = 0.0_f32;
            let mut d_inv_w = 0.0_f32;
            let mut pos_w = [0.0_f32; 3];
            let mut d_pos_w = [0.0_f32; 3];
            let mut uv_w = [0.0_f32; 2];
            let mut d_uv_w = [0.0_f32; 2];

            let mut x = tx;
            while x < x1 {
                let idx = row + x;
                if let Some(m) = mask
                    && m[idx] == 0
                {
                    prev_tid = u32::MAX;
                    x += 1;
                    continue;
                }
                let tid = vis_tri[idx];
                if tid == u32::MAX {
                    col_slice[idx] = ctx.fog;
                    prev_tid = u32::MAX;
                    x += 1;
                    continue;
                }
                let tri = &tris[tid as usize];

                // Step or initialize per-triangle scanline attributes to pixel `x`
                let frag_ready_fast;
                if tid == prev_tid {
                    if fast_step {
                        inv_w += d_inv_w;
                        pos_w[0] += d_pos_w[0];
                        pos_w[1] += d_pos_w[1];
                        pos_w[2] += d_pos_w[2];
                        uv_w[0] += d_uv_w[0];
                        uv_w[1] += d_uv_w[1];
                        frag_ready_fast = true;
                    } else {
                        b0 += db0_dx;
                        b1 += db1_dx;
                        frag_ready_fast = false;
                    }
                } else {
                    prev_tid = tid;
                    let v0 = &tri.v[0];
                    let v1 = &tri.v[1];
                    let v2 = &tri.v[2];
                    let fx = x as f32 + 0.5;
                    let inv_area = tri.inv_area;
                    db0_dx = (v1.sy - v2.sy) * inv_area;
                    db1_dx = (v2.sy - v0.sy) * inv_area;
                    b0 = ((v2.sx - v1.sx) * (fy - v1.sy) + (v1.sy - v2.sy) * (fx - v1.sx))
                        * inv_area;
                    b1 = ((v0.sx - v2.sx) * (fy - v2.sy) + (v2.sy - v0.sy) * (fx - v2.sx))
                        * inv_area;
                    let b2 = 1.0 - b0 - b1;
                    fast_step = tri.is_flat_nrm && tri.flat_skin_id >= 0 && !tri.is_void;
                    if fast_step {
                        let db2_dx = -db0_dx - db1_dx;
                        inv_w = b0 * v0.inv_w + b1 * v1.inv_w + b2 * v2.inv_w;
                        d_inv_w = db0_dx * v0.inv_w + db1_dx * v1.inv_w + db2_dx * v2.inv_w;
                        pos_w = [
                            b0 * v0.pos_w[0] + b1 * v1.pos_w[0] + b2 * v2.pos_w[0],
                            b0 * v0.pos_w[1] + b1 * v1.pos_w[1] + b2 * v2.pos_w[1],
                            b0 * v0.pos_w[2] + b1 * v1.pos_w[2] + b2 * v2.pos_w[2],
                        ];
                        d_pos_w = [
                            db0_dx * v0.pos_w[0] + db1_dx * v1.pos_w[0] + db2_dx * v2.pos_w[0],
                            db0_dx * v0.pos_w[1] + db1_dx * v1.pos_w[1] + db2_dx * v2.pos_w[1],
                            db0_dx * v0.pos_w[2] + db1_dx * v1.pos_w[2] + db2_dx * v2.pos_w[2],
                        ];
                        uv_w = [
                            b0 * v0.uv_w[0] + b1 * v1.uv_w[0] + b2 * v2.uv_w[0],
                            b0 * v0.uv_w[1] + b1 * v1.uv_w[1] + b2 * v2.uv_w[1],
                        ];
                        d_uv_w = [
                            db0_dx * v0.uv_w[0] + db1_dx * v1.uv_w[0] + db2_dx * v2.uv_w[0],
                            db0_dx * v0.uv_w[1] + db1_dx * v1.uv_w[1] + db2_dx * v2.uv_w[1],
                        ];
                        frag_ready_fast = true;
                    } else {
                        frag_ready_fast = false;
                    }
                }

                // SIMD span fast path: contiguous `lanes` pixels on the same flat procedural triangle
                if frag_ready_fast
                    && lanes >= 4
                    && x + lanes <= x1
                    && matches!(
                        tri.mat[0],
                        mat::WALL | mat::FLOOR | mat::TACT | mat::CEIL | mat::METAL | mat::BALLAST
                    )
                    && vis_tri[idx + 1..idx + lanes].iter().all(|&t| t == tid)
                    && mask.is_none_or(|m| m[idx + 1..idx + lanes].iter().all(|&v| v != 0))
                    && shade_span_simd(
                        simd,
                        ctx,
                        x as i32,
                        py,
                        inv_w,
                        d_inv_w,
                        pos_w,
                        d_pos_w,
                        tri.flat_nrm,
                        tri.mat,
                        tri.flat_skin_id as i32,
                        tri.flat_skin_mix,
                        &mut col_slice[idx..idx + lanes],
                    )
                {
                    let step_n = (lanes - 1) as f32;
                    inv_w += d_inv_w * step_n;
                    pos_w[0] += d_pos_w[0] * step_n;
                    pos_w[1] += d_pos_w[1] * step_n;
                    pos_w[2] += d_pos_w[2] * step_n;
                    uv_w[0] += d_uv_w[0] * step_n;
                    uv_w[1] += d_uv_w[1] * step_n;
                    x += lanes;
                    continue;
                }

                let frag = if frag_ready_fast {
                    let pw = inv_w.recip();
                    FragIn {
                        sx: x as i32,
                        sy: py,
                        pos: [pos_w[0] * pw, pos_w[1] * pw, pos_w[2] * pw],
                        nrm: tri.flat_nrm,
                        nrm_unit: true,
                        nrm_w: 0.0,
                        flat_skin_id: tri.flat_skin_id,
                        flat_skin_mix: tri.flat_skin_mix,
                        uv: [uv_w[0] * pw, uv_w[1] * pw],
                        fuv: [0.0; 2],
                        mat: tri.mat,
                        duv_dx: [0.0; 2],
                        duv_dy: [0.0; 2],
                        dfu_dx: [0.0; 2],
                        dfu_dy: [0.0; 2],
                    }
                } else {
                    build_frag(tri, x as i32, py, b0, b1, 1.0 - b0 - b1)
                };
                if let Some(col) = shade_scene(ctx, &frag, Some(light_cache)) {
                    col_slice[idx] = col;
                } else {
                    col_slice[idx] = ctx.fog;
                }
                x += 1;
            }
        }
        tx = x1;
    }
}

/// Pass C (Deferred Cutout VisBuf): Rasterize alpha-cutout triangles (`PLANT`, `ATLAS`, Void)
/// into the Visibility Buffer using ONLY the fast discard predicate (zero lighting/material shading!).
#[allow(clippy::too_many_arguments)]
fn raster_cutout_vis_parallel(
    pool: &ThreadPool,
    tris: &[ScreenTri],
    bins: &[Vec<usize>],
    mask: Option<&[u8]>,
    ctx: &SceneCtx,
    w: usize,
    y_start: usize,
    y_end: usize,
    depth: &mut [f32],
    vis_tri: &mut [u32],
) {
    let span_h = y_end.saturating_sub(y_start);
    if span_h == 0 {
        return;
    }
    let bands = pool.threads().max(1);
    if bins[..bands].iter().all(|bin| bin.is_empty()) {
        return;
    }
    let rows_per_band = span_h.div_ceil(bands).max(1);
    let dep_ptr = depth.as_mut_ptr() as usize;
    let vis_ptr = vis_tri.as_mut_ptr() as usize;
    let total_len = depth.len();

    let level = optimal_span_level();
    pool.par_for(bands, |b| {
        if bins[b].is_empty() {
            return;
        }
        let y0 = y_start + b * rows_per_band;
        let y1 = (y0 + rows_per_band).min(y_end);
        if y0 >= y1 {
            return;
        }
        let dep_slice = unsafe { std::slice::from_raw_parts_mut(dep_ptr as *mut f32, total_len) };
        let vis_slice = unsafe { std::slice::from_raw_parts_mut(vis_ptr as *mut u32, total_len) };

        let y0_i = y0 as i32;
        let y1_i = (y1 as i32) - 1;

        dispatch!(level, simd => {
            raster_cutout_band(
                simd,
                tris,
                &bins[b],
                mask,
                ctx,
                w,
                y0_i,
                y1_i,
                dep_slice,
                vis_slice,
            );
        });
    });
}

#[allow(clippy::too_many_arguments)]
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
fn raster_cutout_band<S: Simd>(
    simd: S,
    tris: &[ScreenTri],
    bin: &[usize],
    mask: Option<&[u8]>,
    ctx: &SceneCtx,
    w: usize,
    y0_i: i32,
    y1_i: i32,
    dep_slice: &mut [f32],
    vis_slice: &mut [u32],
) {
    let lanes = S::f32s::LEN;
    let mut lane_arr = [0.0f32; 16];
    for (i, slot) in lane_arr.iter_mut().take(lanes).enumerate() {
        *slot = i as f32;
    }
    let lane_off = S::f32s::from_slice(simd, &lane_arr[..lanes]);
    let v = |c: f32| S::f32s::splat(simd, c);

    for &tri_idx in bin {
        let tri = &tris[tri_idx];
        let r_y0 = tri.min_y.max(y0_i);
        let r_y1 = tri.max_y.min(y1_i);
        if r_y0 > r_y1 {
            continue;
        }
        let v0 = &tri.v[0];
        let v1 = &tri.v[1];
        let v2 = &tri.v[2];

        let a01 = v0.sy - v1.sy;
        let b01 = v1.sx - v0.sx;
        let a12 = v1.sy - v2.sy;
        let b12 = v2.sx - v1.sx;
        let a20 = v2.sy - v0.sy;
        let b20 = v0.sx - v2.sx;

        let px0 = tri.min_x as f32 + 0.5;
        let py0 = r_y0 as f32 + 0.5;
        let mut w0_row = b12 * (py0 - v1.sy) + a12 * (px0 - v1.sx);
        let mut w1_row = b20 * (py0 - v2.sy) + a20 * (px0 - v2.sx);
        let mut w2_row = b01 * (py0 - v0.sy) + a01 * (px0 - v0.sx);

        let inv_area = tri.inv_area;
        let dz_dx = (a12 * v0.ndc_z + a20 * v1.ndc_z + a01 * v2.ndc_z) * inv_area;
        let dz_dy = (b12 * v0.ndc_z + b20 * v1.ndc_z + b01 * v2.ndc_z) * inv_area;
        let mut z_row = (w0_row * v0.ndc_z + w1_row * v1.ndc_z + w2_row * v2.ndc_z) * inv_area;
        let tid = tri_idx as u32;

        if !tri.is_void {
            // Fast path for non-Void ATLAS / PLANT: only perspective-interpolate UV + atlas alpha!
            let m = tri.mat[0];
            let flat_skin = tri.flat_skin_id >= 0;
            let flat_id = tri.flat_skin_id as i32;
            let flat_mix = tri.flat_skin_mix;

            for py in r_y0..=r_y1 {
                let mut e0 = w0_row;
                let mut e1 = w1_row;
                let mut e2 = w2_row;
                let mut z = z_row;
                let row_off = py as usize * w;
                let mut inside = false;

                for px in tri.min_x..=tri.max_x {
                    if e0 >= 0.0 && e1 >= 0.0 && e2 >= 0.0 {
                        inside = true;
                        let idx = row_off + px as usize;
                        if z < dep_slice[idx] && z >= -1.0 && mask.is_none_or(|mk| mk[idx] != 0) {
                            let b0 = e0 * inv_area;
                            let b1 = e1 * inv_area;
                            let b2 = e2 * inv_area;
                            let pw = (b0 * v0.inv_w + b1 * v1.inv_w + b2 * v2.inv_w).recip();
                            let uv = [
                                (b0 * v0.uv_w[0] + b1 * v1.uv_w[0] + b2 * v2.uv_w[0]) * pw,
                                (b0 * v0.uv_w[1] + b1 * v1.uv_w[1] + b2 * v2.uv_w[1]) * pw,
                            ];
                            let (sid, smix) = if flat_skin {
                                (flat_id, flat_mix)
                            } else {
                                let nw = (b0 * v0.skin_w + b1 * v1.skin_w + b2 * v2.skin_w) * pw;
                                let sw = (nw.clamp(0.0, 1.0) * 127.0 + 0.5).floor();
                                ((sw / 18.0).floor() as i32, (sw % 18.0) / 17.0)
                            };
                            if !is_atlas_plant_discarded(ctx, m, uv, sid, smix) {
                                dep_slice[idx] = z;
                                vis_slice[idx] = tid;
                            }
                        }
                    } else if inside {
                        break;
                    }
                    e0 += a12;
                    e1 += a20;
                    e2 += a01;
                    z += dz_dx;
                }

                w0_row += b12;
                w1_row += b20;
                w2_row += b01;
                z_row += dz_dy;
            }
        } else if lanes >= 4
            && tri.is_flat_nrm
            && tri.flat_skin_id == 4
            && tri.flat_skin_mix * 1.08 >= 1.0
            && !matches!(tri.mat[0], mat::ATLAS | mat::PLANT | mat::POSTER)
        {
            // SIMD Void-skin cutout fast path: Early-Z first, then N-wide void_cutout_keep_mask_simd
            let dw0_dx = a12 * inv_area;
            let dw1_dx = a20 * inv_area;
            let dw2_dx = a01 * inv_area;
            let dw0_dy = b12 * inv_area;
            let dw1_dy = b20 * inv_area;
            let dw2_dy = b01 * inv_area;

            let d_inv_w_dx = dw0_dx * v0.inv_w + dw1_dx * v1.inv_w + dw2_dx * v2.inv_w;
            let d_inv_w_dy = dw0_dy * v0.inv_w + dw1_dy * v1.inv_w + dw2_dy * v2.inv_w;
            let d_pos_w_dx = [
                dw0_dx * v0.pos_w[0] + dw1_dx * v1.pos_w[0] + dw2_dx * v2.pos_w[0],
                dw0_dx * v0.pos_w[1] + dw1_dx * v1.pos_w[1] + dw2_dx * v2.pos_w[1],
                dw0_dx * v0.pos_w[2] + dw1_dx * v1.pos_w[2] + dw2_dx * v2.pos_w[2],
            ];
            let d_fuv_w_dx = [
                dw0_dx * v0.fuv_w[0] + dw1_dx * v1.fuv_w[0] + dw2_dx * v2.fuv_w[0],
                dw0_dx * v0.fuv_w[1] + dw1_dx * v1.fuv_w[1] + dw2_dx * v2.fuv_w[1],
            ];
            let d_fuv_w_dy = [
                dw0_dy * v0.fuv_w[0] + dw1_dy * v1.fuv_w[0] + dw2_dy * v2.fuv_w[0],
                dw0_dy * v0.fuv_w[1] + dw1_dy * v1.fuv_w[1] + dw2_dy * v2.fuv_w[1],
            ];

            let lanes_i = lanes as i32;
            let step_n = lanes as f32;
            let step_m1 = (lanes - 1) as f32;

            for py in r_y0..=r_y1 {
                let mut e0 = w0_row;
                let mut e1 = w1_row;
                let mut e2 = w2_row;
                let mut z = z_row;
                let row_off = py as usize * w;
                let mut inside = false;
                let mut px = tri.min_x;

                while px <= tri.max_x {
                    if e0 >= 0.0 && e1 >= 0.0 && e2 >= 0.0 {
                        inside = true;
                        // Check if full SIMD chunk of `lanes` pixels lies inside the triangle
                        if px + lanes_i - 1 <= tri.max_x
                            && e0 + a12 * step_m1 >= 0.0
                            && e1 + a20 * step_m1 >= 0.0
                            && e2 + a01 * step_m1 >= 0.0
                        {
                            let idx = row_off + px as usize;
                            let z_vec = v(z) + lane_off * v(dz_dx);
                            let dep_vec = S::f32s::from_slice(simd, &dep_slice[idx..idx + lanes]);
                            let z_pass = z_vec.simd_lt(dep_vec) & z_vec.simd_ge(v(-1.0));
                            let mut z_bits = z_pass.to_bitmask();
                            if let Some(mk) = mask
                                && z_bits != 0
                            {
                                let mut m_bits = 0u64;
                                let mut tmp = z_bits;
                                while tmp != 0 {
                                    let k = tmp.trailing_zeros() as usize;
                                    tmp &= tmp - 1;
                                    if mk[idx + k] != 0 {
                                        m_bits |= 1u64 << k;
                                    }
                                }
                                z_bits = m_bits;
                            }

                            if z_bits != 0 {
                                let b0 = e0 * inv_area;
                                let b1 = e1 * inv_area;
                                let b2 = e2 * inv_area;
                                let inv_w0 = b0 * v0.inv_w + b1 * v1.inv_w + b2 * v2.inv_w;
                                let pos_w0 = [
                                    b0 * v0.pos_w[0] + b1 * v1.pos_w[0] + b2 * v2.pos_w[0],
                                    b0 * v0.pos_w[1] + b1 * v1.pos_w[1] + b2 * v2.pos_w[1],
                                    b0 * v0.pos_w[2] + b1 * v1.pos_w[2] + b2 * v2.pos_w[2],
                                ];
                                let fuv_w0 = [
                                    b0 * v0.fuv_w[0] + b1 * v1.fuv_w[0] + b2 * v2.fuv_w[0],
                                    b0 * v0.fuv_w[1] + b1 * v1.fuv_w[1] + b2 * v2.fuv_w[1],
                                ];
                                let inv_w_v = v(inv_w0) + lane_off * v(d_inv_w_dx);
                                let pos_w_v = [
                                    v(pos_w0[0]) + lane_off * v(d_pos_w_dx[0]),
                                    v(pos_w0[1]) + lane_off * v(d_pos_w_dx[1]),
                                    v(pos_w0[2]) + lane_off * v(d_pos_w_dx[2]),
                                ];
                                let fuv_w_v = [
                                    v(fuv_w0[0]) + lane_off * v(d_fuv_w_dx[0]),
                                    v(fuv_w0[1]) + lane_off * v(d_fuv_w_dx[1]),
                                ];
                                let keep = void_cutout_keep_mask_simd(
                                    simd,
                                    ctx,
                                    tri.mat[0],
                                    tri.flat_nrm,
                                    inv_w_v,
                                    d_inv_w_dx,
                                    d_inv_w_dy,
                                    pos_w_v,
                                    fuv_w_v,
                                    d_fuv_w_dx,
                                    d_fuv_w_dy,
                                );
                                let mut commit_bits = z_bits & keep.to_bitmask();
                                while commit_bits != 0 {
                                    let k = commit_bits.trailing_zeros() as usize;
                                    commit_bits &= commit_bits - 1;
                                    dep_slice[idx + k] = z + k as f32 * dz_dx;
                                    vis_slice[idx + k] = tid;
                                }
                            }

                            e0 += a12 * step_n;
                            e1 += a20 * step_n;
                            e2 += a01 * step_n;
                            z += dz_dx * step_n;
                            px += lanes_i;
                            continue;
                        }

                        // Scalar tail pixel inside Void triangle
                        let idx = row_off + px as usize;
                        if z < dep_slice[idx] && z >= -1.0 && mask.is_none_or(|mk| mk[idx] != 0) {
                            let b0 = e0 * inv_area;
                            let b1 = e1 * inv_area;
                            let b2 = e2 * inv_area;
                            let frag = build_frag(tri, px, py, b0, b1, b2);
                            if !is_cutout_discarded(ctx, &frag, true) {
                                dep_slice[idx] = z;
                                vis_slice[idx] = tid;
                            }
                        }
                    } else if inside {
                        break;
                    }
                    e0 += a12;
                    e1 += a20;
                    e2 += a01;
                    z += dz_dx;
                    px += 1;
                }

                w0_row += b12;
                w1_row += b20;
                w2_row += b01;
                z_row += dz_dy;
            }
        } else {
            // General Void-skin cutout triangle (non-flat, partial mix, or ATLAS/PLANT/POSTER)
            for py in r_y0..=r_y1 {
                let mut e0 = w0_row;
                let mut e1 = w1_row;
                let mut e2 = w2_row;
                let mut z = z_row;
                let row_off = py as usize * w;
                let mut inside = false;

                for px in tri.min_x..=tri.max_x {
                    if e0 >= 0.0 && e1 >= 0.0 && e2 >= 0.0 {
                        inside = true;
                        let idx = row_off + px as usize;
                        if z < dep_slice[idx] && z >= -1.0 && mask.is_none_or(|mk| mk[idx] != 0) {
                            let b0 = e0 * inv_area;
                            let b1 = e1 * inv_area;
                            let b2 = e2 * inv_area;
                            let frag = build_frag(tri, px, py, b0, b1, b2);
                            if !is_cutout_discarded(ctx, &frag, true) {
                                dep_slice[idx] = z;
                                vis_slice[idx] = tid;
                            }
                        }
                    } else if inside {
                        break;
                    }
                    e0 += a12;
                    e1 += a20;
                    e2 += a01;
                    z += dz_dx;
                }

                w0_row += b12;
                w1_row += b20;
                w2_row += b01;
                z_row += dz_dy;
            }
        }
    }
}

#[inline]
fn lerp_water_vert(a: &WaterVert, b: &WaterVert, t: f32) -> WaterVert {
    let l = |x: f32, y: f32| x + (y - x) * t;
    WaterVert {
        clip: [
            l(a.clip[0], b.clip[0]),
            l(a.clip[1], b.clip[1]),
            l(a.clip[2], b.clip[2]),
            l(a.clip[3], b.clip[3]),
        ],
        pos: [
            l(a.pos[0], b.pos[0]),
            l(a.pos[1], b.pos[1]),
            l(a.pos[2], b.pos[2]),
        ],
        front: l(a.front, b.front),
    }
}

/// Flat geometric face normal for a water triangle, matching
/// `normalize(cross(dFdx(vPos), dFdy(vPos)))` with `ny >= 0.0`.
#[inline]
pub(crate) fn water_face_normal(p0: [f32; 3], p1: [f32; 3], p2: [f32; 3]) -> [f32; 3] {
    let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
    let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
    let c = [
        e1[1] * e2[2] - e1[2] * e2[1],
        e1[2] * e2[0] - e1[0] * e2[2],
        e1[0] * e2[1] - e1[1] * e2[0],
    ];
    let len2 = c[0] * c[0] + c[1] * c[1] + c[2] * c[2];
    if len2 <= 1e-12 {
        return [0.0, 1.0, 0.0];
    }
    let inv = len2.sqrt().recip();
    let mut n = [c[0] * inv, c[1] * inv, c[2] * inv];
    if n[1] < 0.0 {
        n = [-n[0], -n[1], -n[2]];
    }
    n
}

fn clip_water_plane<F: Fn(&WaterVert) -> f32>(
    inp: &[WaterVert],
    out: &mut [WaterVert; 8],
    eval: F,
) -> usize {
    let n = inp.len();
    if n < 3 {
        return 0;
    }
    let mut cnt = 0usize;
    let mut prev = inp[n - 1];
    let mut prev_d = eval(&prev);
    for &cur in inp {
        let cur_d = eval(&cur);
        let prev_in = prev_d >= 0.0;
        let cur_in = cur_d >= 0.0;
        if prev_in != cur_in {
            let t = prev_d / (prev_d - cur_d);
            if cnt < 8 {
                out[cnt] = lerp_water_vert(&prev, &cur, t);
                cnt += 1;
            }
        }
        if cur_in && cnt < 8 {
            out[cnt] = cur;
            cnt += 1;
        }
        prev = cur;
        prev_d = cur_d;
    }
    cnt
}

fn emit_water_tri(
    tri: [WaterVert; 3],
    w: usize,
    h: usize,
    wf: f32,
    hf: f32,
    out: &mut Vec<WaterScreenTri>,
) {
    if tri[0].front <= 0.0 && tri[1].front <= 0.0 && tri[2].front <= 0.0 {
        return;
    }
    let face_nrm = water_face_normal(tri[0].pos, tri[1].pos, tri[2].pos);
    let w0 = tri[0].clip[3];
    let w1 = tri[1].clip[3];
    let w2 = tri[2].clip[3];
    if (w0 < 0.1 && w1 < 0.1 && w2 < 0.1)
        || (tri[0].clip[2] + w0 < 0.0 && tri[1].clip[2] + w1 < 0.0 && tri[2].clip[2] + w2 < 0.0)
    {
        return;
    }
    let needs_clip = w0 < 0.1
        || w1 < 0.1
        || w2 < 0.1
        || tri[0].clip[2] + w0 < 0.0
        || tri[1].clip[2] + w1 < 0.0
        || tri[2].clip[2] + w2 < 0.0;
    let mut poly_a = [tri[0]; 8];
    let mut poly_b = [tri[0]; 8];
    let count = if !needs_clip {
        poly_b[0] = tri[0];
        poly_b[1] = tri[1];
        poly_b[2] = tri[2];
        3
    } else {
        let n1 = clip_water_plane(&tri, &mut poly_a, |v| v.clip[3] - 0.1);
        if n1 < 3 {
            return;
        }
        clip_water_plane(&poly_a[..n1], &mut poly_b, |v| v.clip[2] + v.clip[3])
    };
    if count < 3 {
        return;
    }

    let wi = w as i32;
    let hi = h as i32;

    for i in 1..(count - 1) {
        let mut vs = [poly_b[0], poly_b[i], poly_b[i + 1]];
        let inv_w0 = vs[0].clip[3].recip();
        let inv_w1 = vs[1].clip[3].recip();
        let inv_w2 = vs[2].clip[3].recip();
        let sx0 = (vs[0].clip[0] * inv_w0 * 0.5 + 0.5) * wf;
        let sx1 = (vs[1].clip[0] * inv_w1 * 0.5 + 0.5) * wf;
        let sx2 = (vs[2].clip[0] * inv_w2 * 0.5 + 0.5) * wf;
        let sy0 = (vs[0].clip[1] * inv_w0 * 0.5 + 0.5) * hf;
        let sy1 = (vs[1].clip[1] * inv_w1 * 0.5 + 0.5) * hf;
        let sy2 = (vs[2].clip[1] * inv_w2 * 0.5 + 0.5) * hf;

        let mut area = (sx1 - sx0) * (sy2 - sy0) - (sx2 - sx0) * (sy1 - sy0);
        if area.abs() < 1e-4 {
            continue;
        }
        let (sx, sy, nz, inv_w) = if area < 0.0 {
            area = -area;
            vs.swap(1, 2);
            (
                [sx0, sx2, sx1],
                [sy0, sy2, sy1],
                [
                    vs[0].clip[2] * inv_w0,
                    vs[1].clip[2] * inv_w2,
                    vs[2].clip[2] * inv_w1,
                ],
                [inv_w0, inv_w2, inv_w1],
            )
        } else {
            (
                [sx0, sx1, sx2],
                [sy0, sy1, sy2],
                [
                    vs[0].clip[2] * inv_w0,
                    vs[1].clip[2] * inv_w1,
                    vs[2].clip[2] * inv_w2,
                ],
                [inv_w0, inv_w1, inv_w2],
            )
        };

        let min_x = (sx[0].min(sx[1]).min(sx[2]).floor() as i32).max(0);
        let max_x = (sx[0].max(sx[1]).max(sx[2]).ceil() as i32).min(wi - 1);
        let min_y = (sy[0].min(sy[1]).min(sy[2]).floor() as i32).max(0);
        let max_y = (sy[0].max(sy[1]).max(sy[2]).ceil() as i32).min(hi - 1);
        if min_x > max_x || min_y > max_y {
            continue;
        }

        out.push(WaterScreenTri {
            sx,
            sy,
            nz,
            inv_w,
            pos: [vs[0].pos, vs[1].pos, vs[2].pos],
            face_nrm,
            front: [vs[0].front, vs[1].front, vs[2].front],
            min_x,
            max_x,
            min_y,
            max_y,
            inv_area: area.recip(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn water_uses_flat_geometric_face_normal() {
        let p0 = [0.0, 0.0, 0.0];
        let p1 = [2.0, 0.5, 0.0];
        let p2 = [0.0, 1.0, 2.0];
        let n_ccw = water_face_normal(p0, p1, p2);
        let n_cw = water_face_normal(p0, p2, p1);
        assert!(n_ccw[1] >= 0.0);
        for c in 0..3 {
            assert!(
                (n_ccw[c] - n_cw[c]).abs() < 1e-6,
                "water face normal must orient upward regardless of winding"
            );
        }
        // Expected normal for z-slope 0.5, x-slope 0.25 -> normalize([-0.25, 1.0, -0.5])
        let len = (0.25f32 * 0.25 + 1.0 + 0.5 * 0.5).sqrt();
        let expected = [-0.25 / len, 1.0 / len, -0.5 / len];
        for c in 0..3 {
            assert!((n_ccw[c] - expected[c]).abs() < 1e-5);
        }

        // Verify emit_water_tri stores the flat geometric face normal and signed front values.
        let tri = [
            WaterVert {
                clip: [-0.5, -0.5, 0.5, 2.0],
                pos: p0,
                front: 2.0,
            },
            WaterVert {
                clip: [0.5, -0.5, 0.5, 2.0],
                pos: p1,
                front: 0.5,
            },
            WaterVert {
                clip: [0.0, 0.5, 0.5, 2.0],
                pos: p2,
                front: -1.5,
            },
        ];
        let mut out = Vec::new();
        emit_water_tri(tri, 160, 90, 160.0, 90.0, &mut out);
        assert_eq!(out.len(), 1);
        for (actual, exp) in out[0].face_nrm.iter().zip(expected.iter()) {
            assert!((actual - exp).abs() < 1e-5);
        }
        assert!(
            out[0].front.iter().any(|&f| f < 0.0) && out[0].front.iter().any(|&f| f > 0.0),
            "straddling boundary triangle must retain signed front values"
        );
    }
}
