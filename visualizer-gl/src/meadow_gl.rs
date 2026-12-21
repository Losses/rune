//! Low-level OpenGL / OpenGL ES 3.0 resource and draw helpers for Meadow.

use std::f32::consts::TAU;

use anyhow::{Context, Result, bail};
use glow::{
    Buffer, Framebuffer, HasContext, PixelUnpackData, Program, Renderbuffer, Texture,
    UniformLocation, VertexArray,
};

use crate::cache::{ProgramBinaryState, ProgramCache};
use crate::fbo::{DepthSceneTarget, RenderTarget, TextureFormat, TextureSampling};
use crate::glsl::{GlslDialect, meadow_shader_sources, preprocess_raw_glsl_es300};

pub(crate) mod tu {
    pub const NOISE: u32 = 0;
    pub const HM: u32 = 1;
    pub const SHADOW: u32 = 2;
    pub const SCENE: u32 = 3;
    pub const BLOOM: u32 = 4;
    pub const WATER: u32 = 5;
    pub const RAYS: u32 = 6;
    pub const DEPTH: u32 = 7;
    pub const FLOWER_LUT: u32 = 8;
}

pub(crate) const UBO_BINDING_THEMES: u32 = 0;
pub(crate) const UBO_BINDING_COMMON: u32 = 1;
pub(crate) const COMMON_UBO_FLOATS: usize = 96;

const NUM_PROGRAMS: usize = 27;
pub(crate) const PROG_HM: usize = 0;
pub(crate) const PROG_GROUND: usize = 1;
pub(crate) const PROG_GRASS_NEAR_BAKE: usize = 2;
pub(crate) const PROG_TREE: usize = 3;
pub(crate) const PROG_FLOWER_BAKE: usize = 4;
pub(crate) const PROG_BLOB_NEAR: usize = 5;
pub(crate) const PROG_SHADOW: usize = 6;
pub(crate) const PROG_PART: usize = 7;
pub(crate) const PROG_SKY: usize = 8;
pub(crate) const PROG_BRIGHT: usize = 9;
pub(crate) const PROG_BLUR: usize = 10;
pub(crate) const PROG_RAYS: usize = 11;
pub(crate) const PROG_POST: usize = 12;
pub(crate) const PROG_GRASS_CARD_BAKE: usize = 13;
pub(crate) const PROG_BLOB_FAR: usize = 14;
pub(crate) const PROG_FLOWER_FAR_DRAW: usize = 15;
pub(crate) const PROG_GROUND_T0: usize = 16;
pub(crate) const PROG_TREE_T0: usize = 17;
pub(crate) const PROG_GRASS_CARD_T0: usize = 18;
pub(crate) const PROG_BLOB_FAR_T0: usize = 19;
pub(crate) const PROG_FLOWER_FAR_T0: usize = 20;
pub(crate) const PROG_SKY_T0: usize = 21;
pub(crate) const PROG_TREE_FADE: usize = 22;
pub(crate) const PROG_GRASS_NEAR_DRAW: usize = 23;
pub(crate) const PROG_GRASS_CARD_DRAW: usize = 24;
pub(crate) const PROG_FLOWER_NEAR_DRAW: usize = 25;
pub(crate) const PROG_TREE_PROP: usize = 26;

pub(crate) const MESH_STRIDE: usize = 15;
pub(crate) const BLOB_STRIDE: usize = 17;

pub(crate) struct StaticMesh {
    pub vao: VertexArray,
    pub vbo: Buffer,
    pub ibo: Buffer,
    pub index_count: i32,
    pub index_type: u32,
}

impl StaticMesh {
    unsafe fn destroy(&self, gl: &glow::Context) {
        unsafe {
            gl.delete_vertex_array(self.vao);
            gl.delete_buffer(self.vbo);
            gl.delete_buffer(self.ibo);
        }
    }
}

pub(crate) struct DynamicChunkBatch {
    vao: VertexArray,
    vbo: Buffer,
    ibo: Buffer,
    index_count: i32,
    index_type: u32,
}

impl DynamicChunkBatch {
    unsafe fn create(gl: &glow::Context, attribs: &[(u32, i32, i32, i32)]) -> Result<Self> {
        let vao = unsafe { gl.create_vertex_array() }
            .map_err(|e| anyhow::anyhow!("glCreateVertexArray (batch) failed: {e}"))?;
        let vbo = unsafe { gl.create_buffer() }
            .map_err(|e| anyhow::anyhow!("glCreateBuffer (batch VBO) failed: {e}"))?;
        let ibo = unsafe { gl.create_buffer() }
            .map_err(|e| anyhow::anyhow!("glCreateBuffer (batch IBO) failed: {e}"))?;
        unsafe {
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            for &(loc, size, stride_bytes, offset_bytes) in attribs {
                gl.enable_vertex_attrib_array(loc);
                gl.vertex_attrib_pointer_f32(
                    loc,
                    size,
                    glow::FLOAT,
                    false,
                    stride_bytes,
                    offset_bytes,
                );
            }
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ibo));
            gl.bind_vertex_array(None);
        }
        Ok(Self {
            vao,
            vbo,
            ibo,
            index_count: 0,
            index_type: glow::UNSIGNED_SHORT,
        })
    }

    unsafe fn upload(
        &mut self,
        gl: &glow::Context,
        verts: &[f32],
        indices: &[u32],
        stride_floats: usize,
    ) {
        if indices.is_empty() || verts.is_empty() {
            self.index_count = 0;
            return;
        }
        let vert_count = verts.len() / stride_floats;
        unsafe {
            gl.bind_vertex_array(Some(self.vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, f32_as_bytes(verts), glow::DYNAMIC_DRAW);
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(self.ibo));
            if vert_count <= u16::MAX as usize + 1 {
                let idx16: Vec<u16> = indices.iter().map(|&i| i as u16).collect();
                gl.buffer_data_u8_slice(
                    glow::ELEMENT_ARRAY_BUFFER,
                    u16_as_bytes(&idx16),
                    glow::DYNAMIC_DRAW,
                );
                self.index_type = glow::UNSIGNED_SHORT;
            } else {
                gl.buffer_data_u8_slice(
                    glow::ELEMENT_ARRAY_BUFFER,
                    u32_as_bytes(indices),
                    glow::DYNAMIC_DRAW,
                );
                self.index_type = glow::UNSIGNED_INT;
            }
            gl.bind_vertex_array(None);
        }
        self.index_count = indices.len() as i32;
    }

    unsafe fn destroy(&self, gl: &glow::Context) {
        unsafe {
            gl.delete_vertex_array(self.vao);
            gl.delete_buffer(self.vbo);
            gl.delete_buffer(self.ibo);
        }
    }
}

pub(crate) struct ChunkGpuBuffers {
    pub mesh_vao: Option<VertexArray>,
    pub mesh_vbo: Option<Buffer>,
    pub mesh_ibo: Option<Buffer>,
    pub mesh_count: i32,
    pub mesh_index_type: u32,
    pub blob_vao: Option<VertexArray>,
    pub blob_vbo: Option<Buffer>,
    pub blob_ibo: Option<Buffer>,
    pub blob_count: i32,
    pub blob_index_type: u32,
    pub far_vao: Option<VertexArray>,
    pub far_vbo: Option<Buffer>,
    pub far_ibo: Option<Buffer>,
    pub far_count: i32,
    pub far_index_type: u32,
}

impl ChunkGpuBuffers {
    pub(crate) unsafe fn destroy(&self, gl: &glow::Context) {
        unsafe {
            if let Some(v) = self.mesh_vao {
                gl.delete_vertex_array(v);
            }
            if let Some(b) = self.mesh_vbo {
                gl.delete_buffer(b);
            }
            if let Some(b) = self.mesh_ibo {
                gl.delete_buffer(b);
            }
            if let Some(v) = self.blob_vao {
                gl.delete_vertex_array(v);
            }
            if let Some(b) = self.blob_vbo {
                gl.delete_buffer(b);
            }
            if let Some(b) = self.blob_ibo {
                gl.delete_buffer(b);
            }
            if let Some(v) = self.far_vao {
                gl.delete_vertex_array(v);
            }
            if let Some(b) = self.far_vbo {
                gl.delete_buffer(b);
            }
            if let Some(b) = self.far_ibo {
                gl.delete_buffer(b);
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum UniformSlot {
    Orig,
    Lake,
    LakeLv,
    Strm,
    GridOff,
    GridMod,
    Off,
    Hide,
    Lod,
    GR,
    GMask,
    GCell,
    GRing,
    GDen,
    GId,
    GPer,
    PCam,
    PK,
    PK2,
    PV,
    POff,
    PC0,
    PC1,
    PI,
    Z,
    Zen,
    Hor,
    TanFov,
    SunPos,
    MoonPos,
    Sky2,
    Realm,
    Met,
    MetS,
    MetE,
    Bolt,
    CloudCol,
    Bow,
    SkyWx,
    SkyWx2,
    Texel,
    Dir,
    Ray,
    RayCol,
    Asp,
    RaySteps,
    RayK,
    Art,
    Screen,
    Scale,
    Flash,
    Bloom,
    FlashCol,
}

#[derive(Default)]
pub(crate) struct ProgramLocs {
    orig: Option<UniformLocation>,
    lake: Option<UniformLocation>,
    lake_lv: Option<UniformLocation>,
    strm: Option<UniformLocation>,
    grid_off: Option<UniformLocation>,
    grid_mod: Option<UniformLocation>,
    off: Option<UniformLocation>,
    hide: Option<UniformLocation>,
    lod: Option<UniformLocation>,
    g_r: Option<UniformLocation>,
    g_mask: Option<UniformLocation>,
    g_cell: Option<UniformLocation>,
    g_ring: Option<UniformLocation>,
    g_den: Option<UniformLocation>,
    g_id: Option<UniformLocation>,
    g_per: Option<UniformLocation>,
    p_cam: Option<UniformLocation>,
    p_k: Option<UniformLocation>,
    p_k2: Option<UniformLocation>,
    p_v: Option<UniformLocation>,
    p_off: Option<UniformLocation>,
    p_c0: Option<UniformLocation>,
    p_c1: Option<UniformLocation>,
    p_i: Option<UniformLocation>,
    z: Option<UniformLocation>,
    zen: Option<UniformLocation>,
    hor: Option<UniformLocation>,
    tan_fov: Option<UniformLocation>,
    sun_pos: Option<UniformLocation>,
    moon_pos: Option<UniformLocation>,
    sky2: Option<UniformLocation>,
    realm: Option<UniformLocation>,
    met: Option<UniformLocation>,
    met_s: Option<UniformLocation>,
    met_e: Option<UniformLocation>,
    bolt: Option<UniformLocation>,
    cloud_col: Option<UniformLocation>,
    bow: Option<UniformLocation>,
    sky_wx: Option<UniformLocation>,
    sky_wx2: Option<UniformLocation>,
    texel: Option<UniformLocation>,
    dir: Option<UniformLocation>,
    ray: Option<UniformLocation>,
    ray_col: Option<UniformLocation>,
    asp: Option<UniformLocation>,
    ray_steps: Option<UniformLocation>,
    ray_k: Option<UniformLocation>,
    art: Option<UniformLocation>,
    screen: Option<UniformLocation>,
    scale: Option<UniformLocation>,
    flash: Option<UniformLocation>,
    bloom: Option<UniformLocation>,
    flash_col: Option<UniformLocation>,
}

impl ProgramLocs {
    unsafe fn query_for_program(gl: &glow::Context, prog: Program, idx: usize) -> Self {
        let mut l = Self::default();
        let q = |name: &str| unsafe { gl.get_uniform_location(prog, name) };
        match idx {
            PROG_HM => {
                l.orig = q("uOrig");
                l.lake = q("uLake");
                l.lake_lv = q("uLakeLv");
                l.strm = q("uStrm");
            }
            PROG_GROUND | PROG_GROUND_T0 => {
                l.grid_off = q("uGridOff");
                l.grid_mod = q("uGridMod");
            }
            PROG_TREE | PROG_TREE_PROP | PROG_TREE_T0 | PROG_TREE_FADE | PROG_SHADOW => {
                l.off = q("uOff");
                l.hide = q("uHide");
            }
            PROG_GRASS_NEAR_BAKE | PROG_GRASS_CARD_BAKE | PROG_GRASS_CARD_T0 => {
                l.g_r = q("uGR");
                l.g_mask = q("uGMask");
                l.g_cell = q("uGCell");
                l.g_ring = q("uGRing");
                l.g_den = q("uGDen");
                l.g_id = q("uGId");
                l.g_per = q("uGPer");
            }
            PROG_GRASS_CARD_DRAW => {
                l.g_per = q("uGPer");
            }
            PROG_FLOWER_BAKE => {
                l.g_r = q("uGR");
                l.g_mask = q("uGMask");
                l.g_cell = q("uGCell");
                l.g_per = q("uGPer");
                l.g_id = q("uGId");
            }
            PROG_FLOWER_FAR_T0 => {
                l.g_r = q("uGR");
                l.g_mask = q("uGMask");
                l.g_cell = q("uGCell");
                l.g_per = q("uGPer");
            }
            PROG_BLOB_NEAR | PROG_BLOB_FAR | PROG_BLOB_FAR_T0 => {
                l.lod = q("uLod");
                l.off = q("uOff");
                l.hide = q("uHide");
            }
            PROG_PART => {
                l.p_cam = q("uPCam");
                l.p_k = q("uPK");
                l.p_k2 = q("uPK2");
                l.p_v = q("uPV");
                l.p_off = q("uPOff");
                l.p_c0 = q("uPC0");
                l.p_c1 = q("uPC1");
                l.p_i = q("uPI");
            }
            PROG_SKY | PROG_SKY_T0 => {
                l.z = q("uZ");
                l.zen = q("uZen");
                l.hor = q("uHor");
                l.tan_fov = q("uTanFov");
                l.sun_pos = q("uSunPos");
                l.moon_pos = q("uMoonPos");
                l.sky2 = q("uSky2");
                l.realm = q("uRealm");
                l.met = q("uMet");
                l.met_s = q("uMetS");
                l.met_e = q("uMetE");
                l.bolt = q("uBolt");
                l.cloud_col = q("uCloudCol");
                l.bow = q("uBow");
                l.sky_wx = q("uSkyWx");
                l.sky_wx2 = q("uSkyWx2");
            }
            PROG_BRIGHT => {
                l.z = q("uZ");
                l.texel = q("uTexel");
            }
            PROG_BLUR => {
                l.z = q("uZ");
                l.dir = q("uDir");
            }
            PROG_RAYS => {
                l.z = q("uZ");
                l.ray = q("uRay");
                l.ray_col = q("uRayCol");
                l.asp = q("uAsp");
                l.ray_steps = q("uRaySteps");
            }
            PROG_POST => {
                l.z = q("uZ");
                l.ray_k = q("uRayK");
                l.art = q("uArt");
                l.screen = q("uScreen");
                l.scale = q("uScale");
                l.off = q("uOff");
                l.flash = q("uFlash");
                l.bloom = q("uBloom");
                l.flash_col = q("uFlashCol");
            }
            _ => {}
        }
        l
    }

    #[inline]
    fn get(&self, slot: UniformSlot) -> Option<&UniformLocation> {
        match slot {
            UniformSlot::Orig => self.orig.as_ref(),
            UniformSlot::Lake => self.lake.as_ref(),
            UniformSlot::LakeLv => self.lake_lv.as_ref(),
            UniformSlot::Strm => self.strm.as_ref(),
            UniformSlot::GridOff => self.grid_off.as_ref(),
            UniformSlot::GridMod => self.grid_mod.as_ref(),
            UniformSlot::Off => self.off.as_ref(),
            UniformSlot::Hide => self.hide.as_ref(),
            UniformSlot::Lod => self.lod.as_ref(),
            UniformSlot::GR => self.g_r.as_ref(),
            UniformSlot::GMask => self.g_mask.as_ref(),
            UniformSlot::GCell => self.g_cell.as_ref(),
            UniformSlot::GRing => self.g_ring.as_ref(),
            UniformSlot::GDen => self.g_den.as_ref(),
            UniformSlot::GId => self.g_id.as_ref(),
            UniformSlot::GPer => self.g_per.as_ref(),
            UniformSlot::PCam => self.p_cam.as_ref(),
            UniformSlot::PK => self.p_k.as_ref(),
            UniformSlot::PK2 => self.p_k2.as_ref(),
            UniformSlot::PV => self.p_v.as_ref(),
            UniformSlot::POff => self.p_off.as_ref(),
            UniformSlot::PC0 => self.p_c0.as_ref(),
            UniformSlot::PC1 => self.p_c1.as_ref(),
            UniformSlot::PI => self.p_i.as_ref(),
            UniformSlot::Z => self.z.as_ref(),
            UniformSlot::Zen => self.zen.as_ref(),
            UniformSlot::Hor => self.hor.as_ref(),
            UniformSlot::TanFov => self.tan_fov.as_ref(),
            UniformSlot::SunPos => self.sun_pos.as_ref(),
            UniformSlot::MoonPos => self.moon_pos.as_ref(),
            UniformSlot::Sky2 => self.sky2.as_ref(),
            UniformSlot::Realm => self.realm.as_ref(),
            UniformSlot::Met => self.met.as_ref(),
            UniformSlot::MetS => self.met_s.as_ref(),
            UniformSlot::MetE => self.met_e.as_ref(),
            UniformSlot::Bolt => self.bolt.as_ref(),
            UniformSlot::CloudCol => self.cloud_col.as_ref(),
            UniformSlot::Bow => self.bow.as_ref(),
            UniformSlot::SkyWx => self.sky_wx.as_ref(),
            UniformSlot::SkyWx2 => self.sky_wx2.as_ref(),
            UniformSlot::Texel => self.texel.as_ref(),
            UniformSlot::Dir => self.dir.as_ref(),
            UniformSlot::Ray => self.ray.as_ref(),
            UniformSlot::RayCol => self.ray_col.as_ref(),
            UniformSlot::Asp => self.asp.as_ref(),
            UniformSlot::RaySteps => self.ray_steps.as_ref(),
            UniformSlot::RayK => self.ray_k.as_ref(),
            UniformSlot::Art => self.art.as_ref(),
            UniformSlot::Screen => self.screen.as_ref(),
            UniformSlot::Scale => self.scale.as_ref(),
            UniformSlot::Flash => self.flash.as_ref(),
            UniformSlot::Bloom => self.bloom.as_ref(),
            UniformSlot::FlashCol => self.flash_col.as_ref(),
        }
    }
}

pub(crate) struct ProgramEntry {
    pub program: Program,
    pub locs: ProgramLocs,
    pub binary_state: ProgramBinaryState,
}

pub(crate) struct MeadowGl {
    dialect: GlslDialect,
    cache: ProgramCache,
    pub programs: [Option<ProgramEntry>; NUM_PROGRAMS],
    pub th_ubos: [Buffer; 3],
    pub th_ubo_idx: usize,
    pub common_ubos: [Buffer; 3],
    pub common_ubo_idx: usize,
    pub tri_vao: VertexArray,
    pub tri_vbo: Buffer,
    pub ground_mesh: StaticMesh,
    pub ground_lite_mesh: StaticMesh,
    pub blade_near: StaticMesh,
    pub grass_card: StaticMesh,
    pub grass_card_lite: StaticMesh,
    pub flower_mesh: StaticMesh,
    pub flower_lite_mesh: StaticMesh,
    pub flower_near_mesh: StaticMesh,
    pub part_mesh: StaticMesh,
    pub cell_vbos: [Buffer; 3],
    pub cell_vbo_caps: [usize; 3],
    pub cell_vbo_idx: usize,
    pub noise_tex: Texture,
    pub flower_lut_tex: Texture,
    pub hm_fbo: Framebuffer,
    pub hm_tex: Texture,
    pub water_tex: Texture,
    pub sh_fbo: Framebuffer,
    pub sh_tex: Texture,
    pub sh_depth_rbo: Renderbuffer,
    pub sh_size: u32,
    blade_single: StaticMesh,
    card_single: [StaticMesh; 2],
    flower_single: StaticMesh,
    flower_near_single: StaticMesh,
    grass_bake_vao: VertexArray,
    grass_bake_bl_vbo: Buffer,
    tf_vbos: [Buffer; 5],
    tf_caps: [usize; 5],
    tree_batch: DynamicChunkBatch,
    blob_far_batch: DynamicChunkBatch,
    pub scene_target: Option<DepthSceneTarget>,
    pub bloom_targets: [Option<RenderTarget>; 2],
    pub rays_target: Option<RenderTarget>,
    pub post_target: Option<RenderTarget>,
    active_program: Option<usize>,
    active_vao: Option<VertexArray>,
    depth_state: Option<(bool, u32, bool)>,
    cull_face: Option<bool>,
    blend_dither: Option<(bool, bool)>,
}

fn f32_as_bytes(data: &[f32]) -> &[u8] {
    let ptr = data.as_ptr() as *const u8;
    let len = std::mem::size_of_val(data);
    unsafe { std::slice::from_raw_parts(ptr, len) }
}

fn u32_as_bytes(data: &[u32]) -> &[u8] {
    let ptr = data.as_ptr() as *const u8;
    let len = std::mem::size_of_val(data);
    unsafe { std::slice::from_raw_parts(ptr, len) }
}

fn u16_as_bytes(data: &[u16]) -> &[u8] {
    let ptr = data.as_ptr() as *const u8;
    let len = std::mem::size_of_val(data);
    unsafe { std::slice::from_raw_parts(ptr, len) }
}

unsafe fn bind_sampler_once(gl: &glow::Context, prog: Program, name: &str, unit: i32) {
    if let Some(loc) = unsafe { gl.get_uniform_location(prog, name) } {
        unsafe { gl.uniform_1_i32(Some(&loc), unit) };
    }
}

unsafe fn create_indexed_mesh_f32(
    gl: &glow::Context,
    verts: &[f32],
    indices_u32: Option<&[u32]>,
    indices_u16: Option<&[u16]>,
    attribs: &[(u32, i32, i32, i32)],
) -> Result<StaticMesh> {
    let vao = unsafe { gl.create_vertex_array() }
        .map_err(|e| anyhow::anyhow!("glCreateVertexArray failed: {e}"))?;
    let vbo = unsafe { gl.create_buffer() }
        .map_err(|e| anyhow::anyhow!("glCreateBuffer (VBO) failed: {e}"))?;
    let ibo = unsafe { gl.create_buffer() }
        .map_err(|e| anyhow::anyhow!("glCreateBuffer (IBO) failed: {e}"))?;

    unsafe {
        gl.bind_vertex_array(Some(vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, f32_as_bytes(verts), glow::STATIC_DRAW);

        for &(loc, size, stride_bytes, offset_bytes) in attribs {
            gl.enable_vertex_attrib_array(loc);
            gl.vertex_attrib_pointer_f32(loc, size, glow::FLOAT, false, stride_bytes, offset_bytes);
        }

        gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ibo));
        let (index_count, index_type) = if let Some(idx32) = indices_u32 {
            gl.buffer_data_u8_slice(
                glow::ELEMENT_ARRAY_BUFFER,
                u32_as_bytes(idx32),
                glow::STATIC_DRAW,
            );
            (idx32.len() as i32, glow::UNSIGNED_INT)
        } else if let Some(idx16) = indices_u16 {
            gl.buffer_data_u8_slice(
                glow::ELEMENT_ARRAY_BUFFER,
                u16_as_bytes(idx16),
                glow::STATIC_DRAW,
            );
            (idx16.len() as i32, glow::UNSIGNED_SHORT)
        } else {
            (0, glow::UNSIGNED_SHORT)
        };
        gl.bind_vertex_array(None);

        Ok(StaticMesh {
            vao,
            vbo,
            ibo,
            index_count,
            index_type,
        })
    }
}

fn build_ground_geometry(n: i32, ground_r: f32) -> (Vec<f32>, Vec<u32>) {
    let mut coords = Vec::with_capacity((n * 2 + 1) as usize);
    for i in -n..=n {
        let t = i as f32 / n as f32;
        let raw = t.signum() * t * t * ground_r;
        let a = raw.abs();
        let q = if a <= 16.0 {
            0.5
        } else if a <= 48.0 {
            2.0
        } else if a <= 112.0 {
            4.0
        } else {
            8.0
        };
        let snapped = (raw / q).round() * q;
        coords.push(snapped);
    }
    coords.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    coords.dedup_by(|a, b| (*a - *b).abs() < 1e-4);

    let w = coords.len();
    let mut verts = Vec::with_capacity(w * w * 2);
    for &z in &coords {
        for &x in &coords {
            verts.push(x);
            verts.push(z);
        }
    }

    let mut indices = Vec::with_capacity((w - 1) * (w - 1) * 6);
    for iz in 0..(w - 1) {
        for ix in 0..(w - 1) {
            let a = (iz * w + ix) as u32;
            let b = a + 1;
            let c = ((iz + 1) * w + ix) as u32;
            let d = c + 1;
            indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    (verts, indices)
}

fn build_blade_near_geometry() -> (Vec<f32>, Vec<u16>) {
    const BLADES: usize = 16;
    let mut verts = Vec::with_capacity(BLADES * 7 * 3);
    let mut indices = Vec::with_capacity(BLADES * 15);
    for b in 0..BLADES {
        let bf = b as f32;
        let base = (b * 7) as u16;
        for &(x, y) in &[
            (-1.0, 0.0),
            (1.0, 0.0),
            (-1.0, 1.0 / 3.0),
            (1.0, 1.0 / 3.0),
            (-1.0, 2.0 / 3.0),
            (1.0, 2.0 / 3.0),
            (0.0, 1.0),
        ] {
            verts.extend_from_slice(&[x, y, bf]);
        }
        indices.extend_from_slice(&[
            base,
            base + 1,
            base + 2,
            base + 1,
            base + 3,
            base + 2,
            base + 2,
            base + 3,
            base + 4,
            base + 3,
            base + 5,
            base + 4,
            base + 4,
            base + 5,
            base + 6,
        ]);
    }
    (verts, indices)
}

fn build_grass_card_geometry() -> (Vec<f32>, Vec<u16>) {
    const CARDS: usize = 10;
    let mut verts = Vec::with_capacity(CARDS * 6 * 3);
    let mut indices = Vec::with_capacity(CARDS * 12);
    for c in 0..CARDS {
        let cf = c as f32;
        let base = (c * 6) as u16;
        for &(x, y) in &[
            (-1.0, 0.0),
            (1.0, 0.0),
            (-1.0, 0.5),
            (1.0, 0.5),
            (-1.0, 1.0),
            (1.0, 1.0),
        ] {
            verts.extend_from_slice(&[x, y, cf]);
        }
        indices.extend_from_slice(&[
            base,
            base + 1,
            base + 2,
            base + 1,
            base + 3,
            base + 2,
            base + 2,
            base + 3,
            base + 4,
            base + 3,
            base + 5,
            base + 4,
        ]);
    }
    (verts, indices)
}

fn build_grass_card_lite_geometry() -> (Vec<f32>, Vec<u16>) {
    const CARDS: usize = 10;
    let mut verts = Vec::with_capacity(CARDS * 4 * 3);
    let mut indices = Vec::with_capacity(CARDS * 6);
    for c in 0..CARDS {
        let cf = c as f32;
        let base = (c * 4) as u16;
        for &(x, y) in &[(-1.0, 0.0), (1.0, 0.0), (-1.0, 1.0), (1.0, 1.0)] {
            verts.extend_from_slice(&[x, y, cf]);
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base + 1, base + 3, base + 2]);
    }
    (verts, indices)
}

fn push_quad_3d(
    verts: &mut Vec<f32>,
    indices: &mut Vec<u16>,
    z_tag: f32,
    bl: f32,
    y0: f32,
    y1: f32,
) {
    let base = (verts.len() / 4) as u16;
    for &(x, y) in &[(-1.0, y0), (1.0, y0), (-1.0, y1), (1.0, y1)] {
        verts.extend_from_slice(&[x, y, z_tag, bl]);
    }
    indices.extend_from_slice(&[base, base + 1, base + 2, base + 1, base + 3, base + 2]);
}

fn build_flower_geometry(include_petals: bool) -> (Vec<f32>, Vec<u16>) {
    const FLOWERS: usize = 8;
    let mut verts = Vec::new();
    let mut indices = Vec::new();
    for f in 0..FLOWERS {
        let bl = f as f32;
        // Stem (2-segment strip, z = 0.0)
        let stem_base = (verts.len() / 4) as u16;
        for &(x, y) in &[
            (-1.0, 0.0),
            (1.0, 0.0),
            (-1.0, 0.5),
            (1.0, 0.5),
            (-1.0, 1.0),
            (1.0, 1.0),
        ] {
            verts.extend_from_slice(&[x, y, 0.0, bl]);
        }
        indices.extend_from_slice(&[
            stem_base,
            stem_base + 1,
            stem_base + 2,
            stem_base + 1,
            stem_base + 3,
            stem_base + 2,
            stem_base + 2,
            stem_base + 3,
            stem_base + 4,
            stem_base + 3,
            stem_base + 5,
            stem_base + 4,
        ]);
        // 2 head cards (z = 1.0, z = 1.2)
        push_quad_3d(&mut verts, &mut indices, 1.0, bl, -1.0, 1.0);
        push_quad_3d(&mut verts, &mut indices, 1.2, bl, -1.0, 1.0);
        // 4 leaves (z = 2.0, 2.1, 2.2, 2.3)
        for li in 0..4 {
            push_quad_3d(
                &mut verts,
                &mut indices,
                2.0 + li as f32 * 0.1,
                bl,
                0.0,
                1.0,
            );
        }
        // 8 petal strips (z = 3.0..10.0) for near pass
        if include_petals {
            for pi in 0..8 {
                push_quad_3d(&mut verts, &mut indices, 3.0 + pi as f32, bl, 0.0, 1.0);
            }
        }
    }
    (verts, indices)
}

fn build_blade_single_geometry() -> (Vec<f32>, Vec<u16>) {
    let mut verts = Vec::with_capacity(7 * 2);
    for &(x, y) in &[
        (-1.0f32, 0.0f32),
        (1.0, 0.0),
        (-1.0, 1.0 / 3.0),
        (1.0, 1.0 / 3.0),
        (-1.0, 2.0 / 3.0),
        (1.0, 2.0 / 3.0),
        (0.0, 1.0),
    ] {
        verts.extend_from_slice(&[x, y]);
    }
    let indices: Vec<u16> = vec![0, 1, 2, 1, 3, 2, 2, 3, 4, 3, 5, 4, 4, 5, 6];
    (verts, indices)
}

fn build_card_single_geometry() -> (Vec<f32>, Vec<u16>) {
    let verts: Vec<f32> = vec![
        -1.0, 0.0, 1.0, 0.0, -1.0, 0.5, 1.0, 0.5, -1.0, 1.0, 1.0, 1.0,
    ];
    let indices: Vec<u16> = vec![0, 1, 2, 1, 3, 2, 2, 3, 4, 3, 5, 4];
    (verts, indices)
}

fn push_quad_3d_single(verts: &mut Vec<f32>, indices: &mut Vec<u16>, z_tag: f32, y0: f32, y1: f32) {
    let base = (verts.len() / 3) as u16;
    for &(x, y) in &[(-1.0, y0), (1.0, y0), (-1.0, y1), (1.0, y1)] {
        verts.extend_from_slice(&[x, y, z_tag]);
    }
    indices.extend_from_slice(&[base, base + 1, base + 2, base + 1, base + 3, base + 2]);
}

fn build_flower_single_geometry(include_petals: bool) -> (Vec<f32>, Vec<u16>) {
    let mut verts = Vec::new();
    let mut indices = Vec::new();
    // Stem (2-segment strip, z = 0.0)
    for &(x, y) in &[
        (-1.0f32, 0.0f32),
        (1.0, 0.0),
        (-1.0, 0.5),
        (1.0, 0.5),
        (-1.0, 1.0),
        (1.0, 1.0),
    ] {
        verts.extend_from_slice(&[x, y, 0.0]);
    }
    indices.extend_from_slice(&[0, 1, 2, 1, 3, 2, 2, 3, 4, 3, 5, 4]);
    // 2 head cards (z = 1.0, z = 1.2)
    push_quad_3d_single(&mut verts, &mut indices, 1.0, -1.0, 1.0);
    push_quad_3d_single(&mut verts, &mut indices, 1.2, -1.0, 1.0);
    // 4 leaves (z = 2.0, 2.1, 2.2, 2.3)
    for li in 0..4 {
        push_quad_3d_single(&mut verts, &mut indices, 2.0 + li as f32 * 0.1, 0.0, 1.0);
    }
    // 8 petal strips (z = 3.0..10.0) for near pass
    if include_petals {
        for pi in 0..8 {
            push_quad_3d_single(&mut verts, &mut indices, 3.0 + pi as f32, 0.0, 1.0);
        }
    }
    (verts, indices)
}

fn build_flower_lite_geometry() -> (Vec<f32>, Vec<u16>) {
    const FLOWERS: usize = 8;
    const SEGS: usize = 12;
    let r = 0.85_f32.sqrt();
    let mut verts = Vec::with_capacity(FLOWERS * (4 + SEGS) * 4);
    let mut indices = Vec::with_capacity(FLOWERS * (6 + (SEGS - 2) * 3));
    for f in 0..FLOWERS {
        let bl = f as f32;
        push_quad_3d(&mut verts, &mut indices, 0.0, bl, 0.0, 1.0);
        let first = (verts.len() / 4) as u16;
        for s in 0..SEGS {
            let ang = (s as f32) * TAU / (SEGS as f32);
            verts.extend_from_slice(&[r * ang.cos(), r * ang.sin(), 1.0, bl]);
        }
        for s in 1..(SEGS - 1) {
            indices.extend_from_slice(&[first, first + s as u16, first + s as u16 + 1]);
        }
    }
    (verts, indices)
}

fn inject_define(source: &str, define_line: &str) -> String {
    if let Some(pos) = source.find('\n') {
        let line_end = if pos > 0 && source.as_bytes()[pos - 1] == b'\r' {
            pos - 1
        } else {
            pos
        };
        let mut out = String::with_capacity(source.len() + define_line.len() + 2);
        out.push_str(&source[..line_end]);
        out.push('\n');
        out.push_str(define_line);
        out.push('\n');
        out.push_str(&source[pos + 1..]);
        out
    } else {
        format!("{define_line}\n{source}")
    }
}

/// Static 70x3 RGBA32F flower species lookup table (row 0 = FLA, row 1 = FLB, row 2 = FLC).
const FLOWER_LUT_DATA: [f32; 70 * 3 * 4] = [
    // FLA
    0.847, 0.149, 0.110, 0.0, 0.965, 0.824, 0.118, 6.0, 0.227, 0.361, 0.941, 1.0, 0.973, 0.973,
    0.949, 1.0, 0.706, 0.353, 0.910, 2.0, 0.878, 0.157, 0.118, 3.0, 0.957, 0.471, 0.118, 3.0,
    0.957, 0.604, 0.784, 3.0, 0.957, 0.957, 0.933, 3.0, 0.910, 0.933, 0.988, 0.0, 0.988, 0.988,
    0.957, 4.0, 0.227, 0.706, 0.941, 7.0, 0.973, 0.784, 0.094, 1.0, 0.165, 0.133, 0.157, 0.0,
    1.000, 0.353, 0.063, 7.0, 0.690, 0.478, 0.878, 2.0, 0.353, 1.000, 0.878, 0.0, 0.604, 0.416,
    0.847, 1.0, 0.910, 0.722, 0.094, 5.0, 1.000, 0.353, 0.604, 0.0, 0.973, 0.988, 1.000, 4.0,
    0.753, 0.078, 0.110, 2.0, 0.941, 0.478, 0.659, 0.0, 0.604, 0.478, 0.910, 5.0, 0.957, 0.957,
    0.937, 8.0, 0.420, 0.639, 0.973, 0.0, 0.988, 0.851, 0.094, 0.0, 0.871, 0.420, 0.596, 2.0,
    0.957, 0.533, 0.741, 0.0, 0.471, 0.416, 0.902, 5.0, 0.851, 0.451, 0.753, 5.0, 0.420, 0.443,
    0.910, 4.0, 0.863, 0.443, 0.690, 1.0, 0.980, 0.722, 0.078, 1.0, 0.988, 0.561, 0.055, 2.0,
    0.976, 0.976, 0.957, 1.0, 0.624, 0.388, 0.910, 3.0, 0.988, 0.925, 0.490, 7.0, 0.902, 0.906,
    0.871, 7.0, 0.475, 0.231, 0.722, 0.0, 0.988, 0.980, 0.957, 7.0, 0.973, 0.973, 0.984, 6.0,
    1.000, 0.910, 0.620, 1.0, 0.075, 0.050, 0.075, 0.0, 0.360, 0.160, 0.560, 4.0, 0.925, 0.945,
    1.000, 7.0, 0.760, 0.710, 0.960, 2.0, 0.906, 0.325, 0.553, 0.0, 0.980, 0.550, 0.080, 0.0,
    0.970, 0.970, 0.960, 0.0, 0.550, 0.320, 0.800, 0.0, 0.990, 0.930, 0.550, 0.0, 0.880, 0.180,
    0.450, 1.0, 0.480, 0.620, 0.950, 1.0, 0.550, 0.550, 0.950, 4.0, 0.800, 0.450, 0.750, 5.0,
    0.850, 0.120, 0.120, 5.0, 0.700, 0.350, 0.800, 2.0, 0.960, 0.950, 0.920, 2.0, 0.970, 0.980,
    0.960, 7.0, 1.000, 0.300, 0.080, 7.0, 0.450, 0.950, 0.850, 4.0, 0.990, 0.850, 0.150, 1.0,
    0.900, 0.450, 0.700, 2.0, 0.850, 0.830, 0.950, 7.0, 0.950, 0.880, 0.900, 0.0, 0.980, 0.850,
    0.150, 0.0, 0.800, 0.550, 0.880, 3.0, 0.850, 0.450, 0.150, 2.0, 0.950, 0.550, 0.700, 5.0,
    // FLB
    0.102, 0.063, 0.063, 4.00, 0.910, 0.627, 0.063, 0.00, 0.110, 0.165, 0.541, 10.00, 0.941, 0.753,
    0.125, 12.00, 0.478, 0.165, 0.690, 0.00, 0.541, 0.063, 0.063, 0.00, 0.690, 0.251, 0.063, 0.00,
    0.769, 0.353, 0.565, 0.00, 0.784, 0.784, 0.722, 0.00, 0.941, 0.816, 0.251, 4.00, 0.227, 0.478,
    0.165, 0.00, 0.957, 0.957, 1.000, 5.00, 0.353, 0.188, 0.063, 16.00, 0.478, 0.047, 0.047, 5.00,
    1.000, 0.816, 0.251, 5.00, 0.941, 0.847, 1.000, 0.00, 1.000, 1.000, 1.000, 6.00, 0.941, 0.753,
    0.251, 14.00, 0.722, 0.541, 0.063, 1.00, 1.000, 0.816, 0.251, 6.00, 0.541, 0.706, 0.478, 0.00,
    1.000, 0.541, 0.188, 0.00, 1.000, 0.816, 0.878, 8.00, 0.416, 0.290, 0.753, 0.55, 0.600, 0.560,
    0.440, 14.00, 0.988, 0.890, 0.290, 5.00, 0.910, 0.690, 0.063, 5.00, 0.957, 0.749, 0.847, 0.00,
    0.973, 0.784, 0.125, 8.00, 0.898, 0.871, 0.976, 0.50, 0.996, 0.906, 0.957, 0.45, 0.239, 0.420,
    0.180, 0.00, 0.620, 0.310, 0.094, 12.00, 0.180, 0.094, 0.047, 12.00, 0.929, 0.329, 0.031, 0.00,
    0.973, 0.808, 0.141, 12.00, 0.976, 0.690, 0.180, 0.00, 0.988, 0.651, 0.110, 6.00, 0.863, 0.831,
    0.580, 8.00, 0.988, 0.808, 0.157, 5.00, 0.957, 0.855, 0.494, 6.00, 0.890, 0.894, 0.937, 0.00,
    0.996, 0.988, 0.957, 12.00, 0.300, 0.050, 0.090, 6.00, 0.110, 0.090, 0.140, 0.00, 0.720, 0.760,
    0.920, 5.00, 0.400, 0.350, 0.600, 0.00, 0.957, 0.784, 0.851, 5.00, 0.950, 0.750, 0.200, 4.00,
    0.120, 0.100, 0.180, 6.00, 0.980, 0.820, 0.200, 6.00, 0.950, 0.650, 0.100, 5.00, 0.950, 0.750,
    0.150, 12.00, 0.400, 0.500, 0.900, 12.00, 0.300, 0.450, 0.200, 0.00, 0.550, 0.300, 0.550, 0.50,
    0.500, 0.060, 0.060, 0.45, 0.350, 0.450, 0.250, 0.00, 0.800, 0.820, 0.700, 0.00, 0.750, 0.850,
    0.350, 6.00, 1.000, 0.850, 0.300, 6.00, 0.250, 0.500, 0.600, 0.00, 0.950, 0.700, 0.100, 12.00,
    0.980, 0.950, 0.900, 0.00, 0.400, 0.350, 0.600, 6.00, 0.850, 0.800, 0.350, 5.00, 0.900, 0.700,
    0.100, 6.00, 0.950, 0.850, 0.400, 0.00, 0.600, 0.300, 0.100, 0.00, 0.980, 0.850, 0.880, 0.50,
    // FLC
    0.120, 0.450, 0.00, 0.0, 0.090, 0.250, 0.00, 0.0, 0.100, 0.500, 0.00, 0.0, 0.110, 0.450, 0.00,
    0.0, 0.130, 0.700, 0.00, 0.0, 0.090, 0.400, 0.00, 0.0, 0.090, 0.400, 0.00, 0.0, 0.090, 0.400,
    0.00, 0.0, 0.090, 0.400, 0.00, 0.0, 0.070, 0.200, 0.00, 0.0, 0.120, 0.300, 0.00, 0.0, 0.100,
    0.350, 0.00, 0.0, 0.260, 1.500, 0.00, 0.0, 0.100, 0.400, 0.00, 0.0, 0.120, 0.450, 1.00, 0.0,
    0.140, 0.600, 0.70, 0.0, 0.130, 0.350, 1.00, 0.0, 0.090, 0.500, 0.00, 0.0, 0.160, 0.700, 0.00,
    0.0, 0.100, 0.150, 0.00, 0.0, 0.080, 0.200, 0.00, 0.0, 0.100, 0.250, 0.40, 0.0, 0.140, 0.550,
    0.00, 0.0, 0.130, 0.550, 0.00, 0.0, 0.115, 0.560, 0.00, 0.0, 0.055, 0.220, 0.00, 0.0, 0.075,
    0.360, 0.00, 0.0, 0.085, 0.180, 0.00, 0.0, 0.125, 0.750, 0.00, 0.0, 0.160, 0.600, 0.00, 0.0,
    0.200, 0.800, 0.00, 0.0, 0.120, 0.300, 0.00, 0.0, 0.120, 0.650, 0.00, 0.0, 0.110, 0.550, 0.00,
    0.0, 0.090, 0.300, 0.00, 0.0, 0.060, 0.350, 0.00, 0.0, 0.070, 0.130, 0.00, 0.0, 0.110, 0.420,
    0.00, 0.0, 0.070, 0.200, 0.00, 0.0, 0.080, 0.180, 0.00, 0.0, 0.160, 0.750, 0.30, 0.0, 0.120,
    0.450, 0.15, 0.0, 0.130, 0.550, 0.50, 0.0, 0.100, 0.450, 0.00, 0.0, 0.110, 0.350, 0.25, 0.0,
    0.120, 0.500, 0.85, 0.0, 0.090, 0.550, 0.50, 0.0, 0.080, 0.450, 0.00, 0.0, 0.110, 0.350, 0.00,
    0.0, 0.100, 0.300, 0.00, 0.0, 0.100, 0.250, 0.00, 0.0, 0.085, 0.150, 0.00, 0.0, 0.120, 0.450,
    0.00, 0.0, 0.100, 0.600, 0.00, 0.0, 0.080, 0.350, 0.00, 0.0, 0.070, 0.300, 0.00, 0.0, 0.080,
    0.400, 0.00, 0.0, 0.110, 0.600, 0.00, 0.0, 0.070, 0.120, 0.00, 0.0, 0.070, 0.200, 0.00, 0.0,
    0.120, 0.500, 0.70, 0.0, 0.090, 0.450, 0.80, 0.0, 0.090, 0.300, 0.00, 0.0, 0.090, 0.150, 0.00,
    0.0, 0.100, 0.500, 0.45, 0.0, 0.100, 0.250, 0.00, 0.0, 0.070, 0.100, 0.00, 0.0, 0.080, 0.150,
    0.00, 0.0, 0.110, 0.400, 0.00, 0.0, 0.120, 1.000, 0.00, 0.0,
];

struct ProgramSpec {
    name: &'static str,
    vs_raw: String,
    fs_raw: String,
    attrib_zero: Option<&'static str>,
    tf_varyings: &'static [&'static str],
}

fn program_spec(prog_idx: usize) -> Result<ProgramSpec> {
    let sources = meadow_shader_sources();
    let (base_name, base_vs, base_fs) = match prog_idx {
        PROG_HM => ("hm", sources.hm.0, sources.hm.1),
        PROG_GROUND | PROG_GROUND_T0 => ("ground", sources.ground.0, sources.ground.1),
        PROG_GRASS_NEAR_BAKE | PROG_GRASS_CARD_BAKE | PROG_GRASS_CARD_T0 | PROG_GRASS_NEAR_DRAW
        | PROG_GRASS_CARD_DRAW => ("grass", sources.grass.0, sources.grass.1),
        PROG_TREE | PROG_TREE_T0 | PROG_TREE_FADE | PROG_TREE_PROP => {
            ("tree", sources.tree.0, sources.tree.1)
        }
        PROG_FLOWER_BAKE | PROG_FLOWER_FAR_DRAW | PROG_FLOWER_FAR_T0 | PROG_FLOWER_NEAR_DRAW => {
            ("flower", sources.flower.0, sources.flower.1)
        }
        PROG_BLOB_NEAR | PROG_BLOB_FAR | PROG_BLOB_FAR_T0 => {
            ("blob", sources.blob.0, sources.blob.1)
        }
        PROG_SHADOW => ("shadow", sources.shadow.0, sources.shadow.1),
        PROG_PART => ("part", sources.part.0, sources.part.1),
        PROG_SKY | PROG_SKY_T0 => ("sky", sources.sky.0, sources.sky.1),
        PROG_BRIGHT => ("bright", sources.bright.0, sources.bright.1),
        PROG_BLUR => ("blur", sources.blur.0, sources.blur.1),
        PROG_RAYS => ("rays", sources.rays.0, sources.rays.1),
        PROG_POST => ("post", sources.post.0, sources.post.1),
        _ => bail!("Invalid Meadow program index: {prog_idx}"),
    };

    let (name, vs_raw, fs_raw) = match prog_idx {
        PROG_GRASS_NEAR_BAKE => (
            "grass_near_bake",
            inject_define(
                base_vs,
                "#define MEADOW_GRASS_CARD 0\n#define MEADOW_GRASS_BAKE 1",
            ),
            inject_define(
                base_fs,
                "#define MEADOW_GRASS_CARD 0\n#define MEADOW_GRASS_BAKE 1",
            ),
        ),
        PROG_GRASS_CARD_BAKE => (
            "grass_card_bake",
            inject_define(
                base_vs,
                "#define MEADOW_GRASS_CARD 1\n#define MEADOW_GRASS_CARD_BAKE 1",
            ),
            inject_define(
                base_fs,
                "#define MEADOW_GRASS_CARD 1\n#define MEADOW_GRASS_CARD_BAKE 1",
            ),
        ),
        PROG_GRASS_CARD_DRAW => (
            "grass_card_draw",
            inject_define(
                base_vs,
                "#define MEADOW_GRASS_CARD 1\n#define MEADOW_GRASS_CARD_DRAW 1",
            ),
            inject_define(base_fs, "#define MEADOW_GRASS_CARD 1"),
        ),
        PROG_FLOWER_BAKE => (
            "flower_bake",
            inject_define(base_vs, "#define MEADOW_FLOWER_BAKE 1"),
            inject_define(base_fs, "#define MEADOW_FLOWER_BAKE 1"),
        ),
        PROG_FLOWER_NEAR_DRAW => (
            "flower_near_draw",
            inject_define(
                base_vs,
                "#define MEADOW_FLOWER_NEAR 1\n#define MEADOW_FLOWER_DRAW 1",
            ),
            inject_define(base_fs, "#define MEADOW_FLOWER_NEAR 1"),
        ),
        PROG_FLOWER_FAR_DRAW => (
            "flower_far_draw",
            inject_define(
                base_vs,
                "#define MEADOW_FLOWER_NEAR 0\n#define MEADOW_FLOWER_DRAW 1",
            ),
            inject_define(base_fs, "#define MEADOW_FLOWER_NEAR 0"),
        ),
        PROG_BLOB_NEAR => (
            "blob_near",
            inject_define(base_vs, "#define MEADOW_BLOB_FAR 0"),
            inject_define(base_fs, "#define MEADOW_BLOB_FAR 0"),
        ),
        PROG_BLOB_FAR => (
            "blob_far",
            inject_define(base_vs, "#define MEADOW_BLOB_FAR 1"),
            inject_define(base_fs, "#define MEADOW_BLOB_FAR 1"),
        ),
        PROG_GROUND_T0 => (
            "ground_t0",
            base_vs.to_string(),
            inject_define(base_fs, "#define MEADOW_T0 1"),
        ),
        PROG_TREE_T0 => (
            "tree_t0",
            base_vs.to_string(),
            inject_define(base_fs, "#define MEADOW_T0 1"),
        ),
        PROG_GRASS_CARD_T0 => (
            "grass_card_t0",
            inject_define(base_vs, "#define MEADOW_GRASS_CARD 1\n#define MEADOW_T0 1"),
            inject_define(base_fs, "#define MEADOW_GRASS_CARD 1\n#define MEADOW_T0 1"),
        ),
        PROG_BLOB_FAR_T0 => (
            "blob_far_t0",
            inject_define(base_vs, "#define MEADOW_BLOB_FAR 1\n#define MEADOW_T0 1"),
            inject_define(base_fs, "#define MEADOW_BLOB_FAR 1\n#define MEADOW_T0 1"),
        ),
        PROG_FLOWER_FAR_T0 => (
            "flower_far_t0",
            inject_define(base_vs, "#define MEADOW_FLOWER_NEAR 0\n#define MEADOW_T0 1"),
            inject_define(base_fs, "#define MEADOW_FLOWER_NEAR 0\n#define MEADOW_T0 1"),
        ),
        PROG_SKY_T0 => (
            "sky_t0",
            base_vs.to_string(),
            inject_define(base_fs, "#define MEADOW_T0 1"),
        ),
        PROG_TREE => (
            "tree",
            base_vs.to_string(),
            inject_define(base_fs, "#define MEADOW_TREE_WOOD 1"),
        ),
        PROG_TREE_PROP => (
            "tree_prop",
            base_vs.to_string(),
            inject_define(base_fs, "#define MEADOW_TREE_PROP 1"),
        ),
        PROG_TREE_FADE => (
            "tree_fade",
            base_vs.to_string(),
            inject_define(base_fs, "#define MEADOW_TREE_FADE 1"),
        ),
        PROG_GRASS_NEAR_DRAW => (
            "grass_near_draw",
            inject_define(
                base_vs,
                "#define MEADOW_GRASS_CARD 0\n#define MEADOW_GRASS_DRAW 1",
            ),
            inject_define(base_fs, "#define MEADOW_GRASS_CARD 0"),
        ),
        _ => (base_name, base_vs.to_string(), base_fs.to_string()),
    };

    let attrib_zero = match prog_idx {
        PROG_HM | PROG_GROUND | PROG_GROUND_T0 | PROG_SKY | PROG_SKY_T0 | PROG_BRIGHT
        | PROG_BLUR | PROG_RAYS | PROG_POST => Some("aP"),
        PROG_GRASS_NEAR_DRAW
        | PROG_GRASS_CARD_DRAW
        | PROG_GRASS_CARD_T0
        | PROG_FLOWER_NEAR_DRAW
        | PROG_FLOWER_FAR_DRAW
        | PROG_FLOWER_FAR_T0 => Some("aV"),
        PROG_TREE | PROG_TREE_PROP | PROG_TREE_T0 | PROG_TREE_FADE | PROG_BLOB_NEAR
        | PROG_BLOB_FAR | PROG_BLOB_FAR_T0 | PROG_SHADOW => Some("aC"),
        PROG_PART => Some("aQ"),
        _ => None,
    };

    let tf_varyings: &'static [&'static str] = match prog_idx {
        PROG_GRASS_NEAR_BAKE => &["tf0", "tf1", "tf2", "tf3", "tf4", "tf5"],
        PROG_FLOWER_BAKE => &["tf0", "tf1", "tf2", "tf3", "tf4", "tf5", "tf6"],
        PROG_GRASS_CARD_BAKE => &[
            "tf0", "tf1", "tf2", "tf3", "tf4", "tf5", "tf6", "tf7", "tf8",
        ],
        _ => &[],
    };

    Ok(ProgramSpec {
        name,
        vs_raw,
        fs_raw,
        attrib_zero,
        tf_varyings,
    })
}

impl MeadowGl {
    pub(crate) unsafe fn new(
        gl: &glow::Context,
        dialect: GlslDialect,
        cache: ProgramCache,
    ) -> Result<Self> {
        let programs: [Option<ProgramEntry>; NUM_PROGRAMS] = std::array::from_fn(|_| None);

        // 3-slot ring-buffered Themes UBOs (168 * 16 bytes)
        let th_ubos = [
            unsafe { gl.create_buffer() }
                .map_err(|e| anyhow::anyhow!("glCreateBuffer (Themes UBO 0) failed: {e}"))?,
            unsafe { gl.create_buffer() }
                .map_err(|e| anyhow::anyhow!("glCreateBuffer (Themes UBO 1) failed: {e}"))?,
            unsafe { gl.create_buffer() }
                .map_err(|e| anyhow::anyhow!("glCreateBuffer (Themes UBO 2) failed: {e}"))?,
        ];
        unsafe {
            for &ubo in &th_ubos {
                gl.bind_buffer(glow::UNIFORM_BUFFER, Some(ubo));
                gl.buffer_data_size(glow::UNIFORM_BUFFER, 168 * 16, glow::DYNAMIC_DRAW);
            }
            gl.bind_buffer_base(glow::UNIFORM_BUFFER, UBO_BINDING_THEMES, Some(th_ubos[0]));
        }

        // 3-slot ring-buffered Common UBOs (COMMON_UBO_FLOATS * 4 bytes)
        let common_ubos = [
            unsafe { gl.create_buffer() }
                .map_err(|e| anyhow::anyhow!("glCreateBuffer (Common UBO 0) failed: {e}"))?,
            unsafe { gl.create_buffer() }
                .map_err(|e| anyhow::anyhow!("glCreateBuffer (Common UBO 1) failed: {e}"))?,
            unsafe { gl.create_buffer() }
                .map_err(|e| anyhow::anyhow!("glCreateBuffer (Common UBO 2) failed: {e}"))?,
        ];
        unsafe {
            for &ubo in &common_ubos {
                gl.bind_buffer(glow::UNIFORM_BUFFER, Some(ubo));
                gl.buffer_data_size(
                    glow::UNIFORM_BUFFER,
                    (COMMON_UBO_FLOATS * 4) as i32,
                    glow::DYNAMIC_DRAW,
                );
            }
            gl.bind_buffer_base(
                glow::UNIFORM_BUFFER,
                UBO_BINDING_COMMON,
                Some(common_ubos[0]),
            );
        }

        // Fullscreen triangle VAO
        let tri_verts: [f32; 6] = [-1.0, -1.0, 3.0, -1.0, -1.0, 3.0];
        let tri_vao = unsafe { gl.create_vertex_array() }
            .map_err(|e| anyhow::anyhow!("glCreateVertexArray (tri) failed: {e}"))?;
        let tri_vbo = unsafe { gl.create_buffer() }
            .map_err(|e| anyhow::anyhow!("glCreateBuffer (tri) failed: {e}"))?;
        unsafe {
            gl.bind_vertex_array(Some(tri_vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(tri_vbo));
            gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                f32_as_bytes(&tri_verts),
                glow::STATIC_DRAW,
            );
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 8, 0);
            gl.bind_vertex_array(None);
        }

        // Ground meshes (full N=150 for T1-T3, coarse N=20 for T0)
        let (gv, gi) = build_ground_geometry(150, 236.0);
        let ground_mesh =
            unsafe { create_indexed_mesh_f32(gl, &gv, Some(&gi), None, &[(0, 2, 8, 0)]) }?;
        let (glv, gli) = build_ground_geometry(20, 100.0);
        let ground_lite_mesh =
            unsafe { create_indexed_mesh_f32(gl, &glv, Some(&gli), None, &[(0, 2, 8, 0)]) }?;

        // Grass meshes (`aV` at loc 0, `aBl` at loc 1)
        let (bn_v, bn_i) = build_blade_near_geometry();
        let blade_near = unsafe {
            create_indexed_mesh_f32(
                gl,
                &bn_v,
                None,
                Some(&bn_i),
                &[(0, 2, 12, 0), (1, 1, 12, 8)],
            )
        }?;
        let (gc_v, gc_i) = build_grass_card_geometry();
        let grass_card = unsafe {
            create_indexed_mesh_f32(
                gl,
                &gc_v,
                None,
                Some(&gc_i),
                &[(0, 2, 12, 0), (1, 1, 12, 8)],
            )
        }?;
        let (gcl_v, gcl_i) = build_grass_card_lite_geometry();
        let grass_card_lite = unsafe {
            create_indexed_mesh_f32(
                gl,
                &gcl_v,
                None,
                Some(&gcl_i),
                &[(0, 2, 12, 0), (1, 1, 12, 8)],
            )
        }?;

        // Flower meshes (`aV` at loc 0, `aBl` at loc 1)
        let (fl_v, fl_i) = build_flower_geometry(false);
        let flower_mesh = unsafe {
            create_indexed_mesh_f32(
                gl,
                &fl_v,
                None,
                Some(&fl_i),
                &[(0, 3, 16, 0), (1, 1, 16, 12)],
            )
        }?;
        let (fll_v, fll_i) = build_flower_lite_geometry();
        let flower_lite_mesh = unsafe {
            create_indexed_mesh_f32(
                gl,
                &fll_v,
                None,
                Some(&fll_i),
                &[(0, 3, 16, 0), (1, 1, 16, 12)],
            )
        }?;
        let (fln_v, fln_i) = build_flower_geometry(true);
        let flower_near_mesh = unsafe {
            create_indexed_mesh_f32(
                gl,
                &fln_v,
                None,
                Some(&fln_i),
                &[(0, 3, 16, 0), (1, 1, 16, 12)],
            )
        }?;

        // 3-slot ring-buffered per-instance visible cell coordinate VBOs (`aCell` at loc 2, divisor = 1)
        const INITIAL_CELL_VBO_CAP: usize = 4096;
        let cell_vbos = [
            unsafe { gl.create_buffer() }
                .map_err(|e| anyhow::anyhow!("glCreateBuffer (cell_vbo[0]) failed: {e}"))?,
            unsafe { gl.create_buffer() }
                .map_err(|e| anyhow::anyhow!("glCreateBuffer (cell_vbo[1]) failed: {e}"))?,
            unsafe { gl.create_buffer() }
                .map_err(|e| anyhow::anyhow!("glCreateBuffer (cell_vbo[2]) failed: {e}"))?,
        ];
        unsafe {
            for &vbo in &cell_vbos {
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
                gl.buffer_data_size(
                    glow::ARRAY_BUFFER,
                    INITIAL_CELL_VBO_CAP as i32,
                    glow::STREAM_DRAW,
                );
            }
            for vao in [
                blade_near.vao,
                grass_card.vao,
                grass_card_lite.vao,
                flower_mesh.vao,
                flower_lite_mesh.vao,
                flower_near_mesh.vao,
            ] {
                gl.bind_vertex_array(Some(vao));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(cell_vbos[0]));
                gl.enable_vertex_attrib_array(2);
                gl.vertex_attrib_pointer_f32(2, 2, glow::FLOAT, false, 8, 0);
                gl.vertex_attrib_divisor(2, 1);
            }
            gl.bind_vertex_array(None);
        }

        // Particle butterfly quad
        let part_verts: [f32; 12] = [
            -1.0, -1.0, 0.0, -1.0, 1.0, -1.0, -1.0, 1.0, 0.0, 1.0, 1.0, 1.0,
        ];
        let part_indices: [u16; 12] = [0, 1, 3, 1, 4, 3, 1, 2, 4, 2, 5, 4];
        let part_mesh = unsafe {
            create_indexed_mesh_f32(gl, &part_verts, None, Some(&part_indices), &[(0, 2, 8, 0)])
        }?;

        // 256x256 R8 LINEAR REPEAT noise texture
        let noise_tex = unsafe { gl.create_texture() }
            .map_err(|e| anyhow::anyhow!("glCreateTexture (noise) failed: {e}"))?;
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(noise_tex));
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::LINEAR as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::LINEAR as i32,
            );
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::REPEAT as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::REPEAT as i32);
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::R8 as i32,
                256,
                256,
                0,
                glow::RED,
                glow::UNSIGNED_BYTE,
                PixelUnpackData::Slice(None),
            );
        }

        // Static 70x3 RGBA32F flower LUT texture (row 0 = FLA, row 1 = FLB, row 2 = FLC)
        let flower_lut_tex = unsafe { gl.create_texture() }
            .map_err(|e| anyhow::anyhow!("glCreateTexture (flower_lut) failed: {e}"))?;
        unsafe {
            gl.active_texture(glow::TEXTURE0 + tu::FLOWER_LUT);
            gl.bind_texture(glow::TEXTURE_2D, Some(flower_lut_tex));
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA32F as i32,
                70,
                3,
                0,
                glow::RGBA,
                glow::FLOAT,
                PixelUnpackData::Slice(Some(f32_as_bytes(&FLOWER_LUT_DATA))),
            );
        }

        // 256x256 HM + Water MRT FBO
        let hm_tex = unsafe {
            create_2d_tex(
                gl,
                256,
                256,
                TextureFormat::Rgba8,
                TextureSampling::linear_clamp(),
            )
        }?;
        let water_tex = unsafe {
            create_2d_tex(
                gl,
                256,
                256,
                TextureFormat::Rgba8,
                TextureSampling::nearest_clamp(),
            )
        }?;
        let hm_fbo = unsafe { gl.create_framebuffer() }
            .map_err(|e| anyhow::anyhow!("glCreateFramebuffer (hm) failed: {e}"))?;
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(hm_fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(hm_tex),
                0,
            );
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT1,
                glow::TEXTURE_2D,
                Some(water_tex),
                0,
            );
            gl.draw_buffers(&[glow::COLOR_ATTACHMENT0, glow::COLOR_ATTACHMENT1]);
            let st = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            if st != glow::FRAMEBUFFER_COMPLETE {
                bail!("Incomplete hm_fbo: 0x{st:x}");
            }
        }

        // 512x512 R8 shadow FBO + DEPTH_COMPONENT16 renderbuffer for Hardware Early-Z
        let sh_tex = unsafe {
            create_2d_tex(
                gl,
                512,
                512,
                TextureFormat::R8,
                TextureSampling::linear_clamp(),
            )
        }?;
        let sh_depth_rbo = unsafe { gl.create_renderbuffer() }
            .map_err(|e| anyhow::anyhow!("glCreateRenderbuffer (sh_depth) failed: {e}"))?;
        let sh_fbo = unsafe { gl.create_framebuffer() }
            .map_err(|e| anyhow::anyhow!("glCreateFramebuffer (sh) failed: {e}"))?;
        unsafe {
            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(sh_depth_rbo));
            gl.renderbuffer_storage(glow::RENDERBUFFER, glow::DEPTH_COMPONENT16, 512, 512);
            gl.bind_renderbuffer(glow::RENDERBUFFER, None);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(sh_fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(sh_tex),
                0,
            );
            gl.framebuffer_renderbuffer(
                glow::FRAMEBUFFER,
                glow::DEPTH_ATTACHMENT,
                glow::RENDERBUFFER,
                Some(sh_depth_rbo),
            );
            gl.draw_buffers(&[glow::COLOR_ATTACHMENT0]);
            let st = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            if st != glow::FRAMEBUFFER_COMPLETE {
                bail!("Incomplete sh_fbo: 0x{st:x}");
            }
        }

        // Dedicated Transform Feedback buffers (5 slots: grass_near, grass_card R1/R2, flower near/far)
        // so all TF bakes run pre-scene with zero mid-FBO flushes or buffer hazards on TBDR GPUs.
        const INITIAL_TF_CAPS: [usize; 5] = [
            16_384 * 80,
            16_384 * 144,
            8_192 * 144,
            2_048 * 112,
            8_192 * 112,
        ];
        const GRASS_NEAR_TF_STRIDE_BYTES: i32 = 24 * 4;
        const GRASS_CARD_TF_STRIDE_BYTES: i32 = 36 * 4;
        const FLOWER_TF_STRIDE_BYTES: i32 = 28 * 4;
        let mut tf_vbos_vec = Vec::with_capacity(5);
        for &cap in &INITIAL_TF_CAPS {
            let vbo = unsafe { gl.create_buffer() }
                .map_err(|e| anyhow::anyhow!("glCreateBuffer (tf) failed: {e}"))?;
            unsafe {
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
                gl.buffer_data_size(glow::ARRAY_BUFFER, cap as i32, glow::STREAM_COPY);
            }
            tf_vbos_vec.push(vbo);
        }
        let tf_vbos: [Buffer; 5] = [
            tf_vbos_vec[0],
            tf_vbos_vec[1],
            tf_vbos_vec[2],
            tf_vbos_vec[3],
            tf_vbos_vec[4],
        ];

        let (bs_v, bs_i) = build_blade_single_geometry();
        let blade_single =
            unsafe { create_indexed_mesh_f32(gl, &bs_v, None, Some(&bs_i), &[(0, 2, 8, 0)]) }?;
        unsafe {
            gl.bind_vertex_array(Some(blade_single.vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(tf_vbos[0]));
            for slot in 0..6u32 {
                let loc = 1 + slot;
                gl.enable_vertex_attrib_array(loc);
                gl.vertex_attrib_pointer_f32(
                    loc,
                    4,
                    glow::FLOAT,
                    false,
                    GRASS_NEAR_TF_STRIDE_BYTES,
                    (slot as i32) * 16,
                );
                gl.vertex_attrib_divisor(loc, 1);
            }
            gl.bind_vertex_array(None);
        }

        let (cs_v, cs_i) = build_card_single_geometry();
        let mut card_single_vec = Vec::with_capacity(2);
        for ri in 0..2 {
            let mesh =
                unsafe { create_indexed_mesh_f32(gl, &cs_v, None, Some(&cs_i), &[(0, 2, 8, 0)]) }?;
            unsafe {
                gl.bind_vertex_array(Some(mesh.vao));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(tf_vbos[1 + ri]));
                for slot in 0..9u32 {
                    let loc = 1 + slot;
                    gl.enable_vertex_attrib_array(loc);
                    gl.vertex_attrib_pointer_f32(
                        loc,
                        4,
                        glow::FLOAT,
                        false,
                        GRASS_CARD_TF_STRIDE_BYTES,
                        (slot as i32) * 16,
                    );
                    gl.vertex_attrib_divisor(loc, 1);
                }
                gl.bind_vertex_array(None);
            }
            card_single_vec.push(mesh);
        }
        let mut card_iter = card_single_vec.into_iter();
        let card_single = [card_iter.next().unwrap(), card_iter.next().unwrap()];

        let (fs_v, fs_i) = build_flower_single_geometry(false);
        let flower_single =
            unsafe { create_indexed_mesh_f32(gl, &fs_v, None, Some(&fs_i), &[(0, 3, 12, 0)]) }?;
        unsafe {
            gl.bind_vertex_array(Some(flower_single.vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(tf_vbos[4]));
            for slot in 0..7u32 {
                let loc = 1 + slot;
                gl.enable_vertex_attrib_array(loc);
                gl.vertex_attrib_pointer_f32(
                    loc,
                    4,
                    glow::FLOAT,
                    false,
                    FLOWER_TF_STRIDE_BYTES,
                    (slot as i32) * 16,
                );
                gl.vertex_attrib_divisor(loc, 1);
            }
            gl.bind_vertex_array(None);
        }

        let (fns_v, fns_i) = build_flower_single_geometry(true);
        let flower_near_single =
            unsafe { create_indexed_mesh_f32(gl, &fns_v, None, Some(&fns_i), &[(0, 3, 12, 0)]) }?;
        unsafe {
            gl.bind_vertex_array(Some(flower_near_single.vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(tf_vbos[3]));
            for slot in 0..7u32 {
                let loc = 1 + slot;
                gl.enable_vertex_attrib_array(loc);
                gl.vertex_attrib_pointer_f32(
                    loc,
                    4,
                    glow::FLOAT,
                    false,
                    FLOWER_TF_STRIDE_BYTES,
                    (slot as i32) * 16,
                );
                gl.vertex_attrib_divisor(loc, 1);
            }
            gl.bind_vertex_array(None);
        }

        let grass_bake_vao = unsafe { gl.create_vertex_array() }
            .map_err(|e| anyhow::anyhow!("glCreateVertexArray (grass_bake) failed: {e}"))?;
        let grass_bake_bl_vbo = unsafe { gl.create_buffer() }
            .map_err(|e| anyhow::anyhow!("glCreateBuffer (grass_bake_bl) failed: {e}"))?;
        unsafe {
            gl.bind_vertex_array(Some(grass_bake_vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(cell_vbos[0]));
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 1, glow::FLOAT, false, 12, 0);
            gl.enable_vertex_attrib_array(2);
            gl.vertex_attrib_pointer_f32(2, 2, glow::FLOAT, false, 12, 4);
            gl.bind_vertex_array(None);
        }

        let mesh_stride = (MESH_STRIDE * 4) as i32;
        let mesh_attribs = [
            (0, 3, mesh_stride, 0),
            (1, 3, mesh_stride, 12),
            (2, 3, mesh_stride, 24),
            (3, 2, mesh_stride, 36),
            (4, 4, mesh_stride, 44),
        ];
        let tree_batch = unsafe { DynamicChunkBatch::create(gl, &mesh_attribs) }?;
        let blob_stride = (BLOB_STRIDE * 4) as i32;
        let blob_attribs = [
            (0, 3, blob_stride, 0),
            (1, 2, blob_stride, 12),
            (2, 4, blob_stride, 20),
            (3, 4, blob_stride, 36),
            (4, 4, blob_stride, 52),
        ];
        let blob_far_batch = unsafe { DynamicChunkBatch::create(gl, &blob_attribs) }?;

        Ok(Self {
            dialect,
            cache,
            programs,
            th_ubos,
            th_ubo_idx: 0,
            common_ubos,
            common_ubo_idx: 0,
            tri_vao,
            tri_vbo,
            ground_mesh,
            ground_lite_mesh,
            blade_near,
            grass_card,
            grass_card_lite,
            flower_mesh,
            flower_lite_mesh,
            flower_near_mesh,
            part_mesh,
            cell_vbos,
            cell_vbo_caps: [INITIAL_CELL_VBO_CAP; 3],
            cell_vbo_idx: 0,
            noise_tex,
            flower_lut_tex,
            hm_fbo,
            hm_tex,
            water_tex,
            sh_fbo,
            sh_tex,
            sh_depth_rbo,
            sh_size: 512,
            blade_single,
            card_single,
            flower_single,
            flower_near_single,
            grass_bake_vao,
            grass_bake_bl_vbo,
            tf_vbos,
            tf_caps: INITIAL_TF_CAPS,
            tree_batch,
            blob_far_batch,
            scene_target: None,
            bloom_targets: [None, None],
            rays_target: None,
            post_target: None,
            active_program: None,
            active_vao: None,
            depth_state: None,
            cull_face: None,
            blend_dither: None,
        })
    }

    pub(crate) unsafe fn upload_noise(&self, gl: &glow::Context, noise: &[u8]) {
        if noise.len() < 256 * 256 {
            return;
        }
        unsafe {
            gl.active_texture(glow::TEXTURE0 + tu::NOISE);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.noise_tex));
            gl.tex_sub_image_2d(
                glow::TEXTURE_2D,
                0,
                0,
                0,
                256,
                256,
                glow::RED,
                glow::UNSIGNED_BYTE,
                PixelUnpackData::Slice(Some(&noise[..256 * 256])),
            );
        }
    }

    pub(crate) unsafe fn upload_themes_ubo(&mut self, gl: &glow::Context, bytes_672_f32: &[f32]) {
        if bytes_672_f32.len() < 672 {
            return;
        }
        self.th_ubo_idx = (self.th_ubo_idx + 1) % self.th_ubos.len();
        let ubo = self.th_ubos[self.th_ubo_idx];
        unsafe {
            gl.bind_buffer(glow::UNIFORM_BUFFER, Some(ubo));
            gl.bind_buffer_base(glow::UNIFORM_BUFFER, UBO_BINDING_THEMES, Some(ubo));
            gl.buffer_sub_data_u8_slice(
                glow::UNIFORM_BUFFER,
                0,
                f32_as_bytes(&bytes_672_f32[..672]),
            );
        }
    }

    pub(crate) unsafe fn upload_common_ubo(
        &mut self,
        gl: &glow::Context,
        data: &[f32; COMMON_UBO_FLOATS],
    ) {
        self.common_ubo_idx = (self.common_ubo_idx + 1) % self.common_ubos.len();
        let ubo = self.common_ubos[self.common_ubo_idx];
        unsafe {
            gl.bind_buffer(glow::UNIFORM_BUFFER, Some(ubo));
            gl.bind_buffer_base(glow::UNIFORM_BUFFER, UBO_BINDING_COMMON, Some(ubo));
            gl.buffer_sub_data_u8_slice(glow::UNIFORM_BUFFER, 0, f32_as_bytes(data));
        }
    }

    pub(crate) unsafe fn ensure_resize_targets(
        &mut self,
        gl: &glow::Context,
        art_w: u32,
        art_h: u32,
        post_w: u32,
        post_h: u32,
    ) -> Result<()> {
        let need_scene = self
            .scene_target
            .as_ref()
            .is_none_or(|t| t.width != art_w || t.height != art_h);
        if need_scene {
            if let Some(old) = self.scene_target.take() {
                unsafe { old.destroy(gl) };
            }
            self.scene_target = Some(unsafe { DepthSceneTarget::create(gl, art_w, art_h) }?);
        }

        let bw = (art_w >> 1).max(1);
        let bh = (art_h >> 1).max(1);
        for slot in &mut self.bloom_targets {
            let need = slot
                .as_ref()
                .is_none_or(|t| t.width != bw || t.height != bh);
            if need {
                if let Some(old) = slot.take() {
                    unsafe { old.destroy(gl) };
                }
                *slot = Some(unsafe {
                    RenderTarget::create(gl, bw, bh, TextureSampling::linear_clamp())
                }?);
            }
        }

        let need_rays = self
            .rays_target
            .as_ref()
            .is_none_or(|t| t.width != bw || t.height != bh);
        if need_rays {
            if let Some(old) = self.rays_target.take() {
                unsafe { old.destroy(gl) };
            }
            self.rays_target =
                Some(unsafe { RenderTarget::create(gl, bw, bh, TextureSampling::linear_clamp()) }?);
        }

        let need_post = self
            .post_target
            .as_ref()
            .is_none_or(|t| t.width != post_w || t.height != post_h);
        if need_post {
            if let Some(old) = self.post_target.take() {
                unsafe { old.destroy(gl) };
            }
            self.post_target = Some(unsafe {
                RenderTarget::create(gl, post_w, post_h, TextureSampling::nearest_clamp())
            }?);
        }

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) unsafe fn upload_chunk(
        &self,
        gl: &glow::Context,
        mv: &[f32],
        mi: &[u32],
        bv: &[f32],
        bi: &[u32],
        fv: &[f32],
        fi: &[u32],
    ) -> Result<ChunkGpuBuffers> {
        type UploadedPart = (
            Option<VertexArray>,
            Option<Buffer>,
            Option<Buffer>,
            i32,
            u32,
        );
        let upload_part = |verts: &[f32],
                           indices: &[u32],
                           stride_floats: usize,
                           attribs: &[(u32, i32, i32, i32)]|
         -> Result<UploadedPart> {
            if indices.is_empty() || verts.is_empty() {
                return Ok((None, None, None, 0, glow::UNSIGNED_SHORT));
            }
            let vert_count = verts.len() / stride_floats;
            let m = if vert_count <= u16::MAX as usize + 1 {
                let idx16: Vec<u16> = indices.iter().map(|&i| i as u16).collect();
                unsafe { create_indexed_mesh_f32(gl, verts, None, Some(&idx16), attribs) }?
            } else {
                unsafe { create_indexed_mesh_f32(gl, verts, Some(indices), None, attribs) }?
            };
            Ok((
                Some(m.vao),
                Some(m.vbo),
                Some(m.ibo),
                m.index_count,
                m.index_type,
            ))
        };

        let mesh_stride = (MESH_STRIDE * 4) as i32;
        let (mesh_vao, mesh_vbo, mesh_ibo, mesh_count, mesh_index_type) = upload_part(
            mv,
            mi,
            MESH_STRIDE,
            &[
                (0, 3, mesh_stride, 0),
                (1, 3, mesh_stride, 12),
                (2, 3, mesh_stride, 24),
                (3, 2, mesh_stride, 36),
                (4, 4, mesh_stride, 44),
            ],
        )?;

        let blob_stride = (BLOB_STRIDE * 4) as i32;
        let blob_attribs = [
            (0, 3, blob_stride, 0),
            (1, 2, blob_stride, 12),
            (2, 4, blob_stride, 20),
            (3, 4, blob_stride, 36),
            (4, 4, blob_stride, 52),
        ];
        let (blob_vao, blob_vbo, blob_ibo, blob_count, blob_index_type) =
            upload_part(bv, bi, BLOB_STRIDE, &blob_attribs)?;
        let (far_vao, far_vbo, far_ibo, far_count, far_index_type) =
            upload_part(fv, fi, BLOB_STRIDE, &blob_attribs)?;

        Ok(ChunkGpuBuffers {
            mesh_vao,
            mesh_vbo,
            mesh_ibo,
            mesh_count,
            mesh_index_type,
            blob_vao,
            blob_vbo,
            blob_ibo,
            blob_count,
            blob_index_type,
            far_vao,
            far_vbo,
            far_ibo,
            far_count,
            far_index_type,
        })
    }

    pub(crate) unsafe fn destroy(&mut self, gl: &glow::Context) {
        unsafe {
            for slot in &mut self.programs {
                if let Some(entry) = slot.take() {
                    gl.delete_program(entry.program);
                }
            }
            self.active_program = None;
            for &ubo in &self.th_ubos {
                gl.delete_buffer(ubo);
            }
            for &ubo in &self.common_ubos {
                gl.delete_buffer(ubo);
            }
            gl.delete_vertex_array(self.tri_vao);
            gl.delete_buffer(self.tri_vbo);
            self.ground_mesh.destroy(gl);
            self.ground_lite_mesh.destroy(gl);
            self.blade_near.destroy(gl);
            self.grass_card.destroy(gl);
            self.grass_card_lite.destroy(gl);
            self.flower_mesh.destroy(gl);
            self.flower_lite_mesh.destroy(gl);
            self.flower_near_mesh.destroy(gl);
            self.part_mesh.destroy(gl);
            for &vbo in &self.cell_vbos {
                gl.delete_buffer(vbo);
            }
            gl.delete_texture(self.noise_tex);
            gl.delete_texture(self.flower_lut_tex);
            gl.delete_framebuffer(self.hm_fbo);
            gl.delete_texture(self.hm_tex);
            gl.delete_texture(self.water_tex);
            gl.delete_framebuffer(self.sh_fbo);
            gl.delete_texture(self.sh_tex);
            gl.delete_renderbuffer(self.sh_depth_rbo);
            self.blade_single.destroy(gl);
            for card in &self.card_single {
                card.destroy(gl);
            }
            self.flower_single.destroy(gl);
            self.flower_near_single.destroy(gl);
            gl.delete_vertex_array(self.grass_bake_vao);
            gl.delete_buffer(self.grass_bake_bl_vbo);
            for &vbo in &self.tf_vbos {
                gl.delete_buffer(vbo);
            }
            self.tree_batch.destroy(gl);
            self.blob_far_batch.destroy(gl);
            if let Some(t) = self.scene_target.take() {
                t.destroy(gl);
            }
            for slot in &mut self.bloom_targets {
                if let Some(t) = slot.take() {
                    t.destroy(gl);
                }
            }
            if let Some(t) = self.rays_target.take() {
                t.destroy(gl);
            }
            if let Some(t) = self.post_target.take() {
                t.destroy(gl);
            }
        }
    }
}

unsafe fn create_2d_tex(
    gl: &glow::Context,
    w: u32,
    h: u32,
    fmt: TextureFormat,
    sampling: TextureSampling,
) -> Result<Texture> {
    let (internal_fmt, pixel_fmt, pixel_type) = fmt.gl_params();
    let tex = unsafe { gl.create_texture() }
        .map_err(|e| anyhow::anyhow!("glCreateTexture failed: {e}"))?;
    unsafe {
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MIN_FILTER,
            sampling.min_filter as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MAG_FILTER,
            sampling.mag_filter as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_WRAP_S,
            sampling.wrap_s as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_WRAP_T,
            sampling.wrap_t as i32,
        );
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            internal_fmt,
            w as i32,
            h as i32,
            0,
            pixel_fmt,
            pixel_type,
            PixelUnpackData::Slice(None),
        );
    }
    Ok(tex)
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum StaticMeshId {
    Ground,
    GroundLite,
    BladeNear,
    GrassCard,
    GrassCardLite,
    Flower,
    FlowerLite,
    FlowerNear,
    Part,
}

impl MeadowGl {
    pub(crate) fn create(
        gl: &glow::Context,
        dialect: GlslDialect,
        cache: ProgramCache,
    ) -> Result<Self> {
        unsafe { Self::new(gl, dialect, cache) }
    }

    pub(crate) fn upload_noise_safe(&self, gl: &glow::Context, noise: &[u8]) {
        unsafe { self.upload_noise(gl, noise) };
    }

    pub(crate) fn upload_cells_safe(&mut self, gl: &glow::Context, cells: &[[f32; 2]]) {
        if cells.is_empty() {
            return;
        }
        self.cell_vbo_idx = (self.cell_vbo_idx + 1) % self.cell_vbos.len();
        let idx = self.cell_vbo_idx;
        let vbo = self.cell_vbos[idx];
        let bytes = unsafe {
            std::slice::from_raw_parts(cells.as_ptr() as *const u8, std::mem::size_of_val(cells))
        };
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            if bytes.len() <= self.cell_vbo_caps[idx] {
                gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, bytes);
            } else {
                let new_cap = (bytes.len() + bytes.len() / 2).max(4096);
                gl.buffer_data_size(glow::ARRAY_BUFFER, new_cap as i32, glow::STREAM_DRAW);
                gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, bytes);
                self.cell_vbo_caps[idx] = new_cap;
            }
        }
    }

    pub(crate) fn upload_bake_items_safe(&mut self, gl: &glow::Context, items: &[[f32; 3]]) {
        if items.is_empty() {
            return;
        }
        self.cell_vbo_idx = (self.cell_vbo_idx + 1) % self.cell_vbos.len();
        let idx = self.cell_vbo_idx;
        let vbo = self.cell_vbos[idx];
        let bytes = unsafe {
            std::slice::from_raw_parts(items.as_ptr() as *const u8, std::mem::size_of_val(items))
        };
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            if bytes.len() <= self.cell_vbo_caps[idx] {
                gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, bytes);
            } else {
                let new_cap = (bytes.len() + bytes.len() / 2).max(4096);
                gl.buffer_data_size(glow::ARRAY_BUFFER, new_cap as i32, glow::STREAM_DRAW);
                gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, bytes);
                self.cell_vbo_caps[idx] = new_cap;
            }
        }
    }

    pub(crate) fn ensure_shadow_size_safe(&mut self, gl: &glow::Context, size: u32) -> bool {
        let size = size.clamp(128, 1024);
        if self.sh_size == size {
            return false;
        }
        unsafe {
            gl.active_texture(glow::TEXTURE0 + tu::SHADOW);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.sh_tex));
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::R8 as i32,
                size as i32,
                size as i32,
                0,
                glow::RED,
                glow::UNSIGNED_BYTE,
                PixelUnpackData::Slice(None),
            );
            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(self.sh_depth_rbo));
            gl.renderbuffer_storage(
                glow::RENDERBUFFER,
                glow::DEPTH_COMPONENT16,
                size as i32,
                size as i32,
            );
            gl.bind_renderbuffer(glow::RENDERBUFFER, None);
        }
        self.sh_size = size;
        true
    }

    pub(crate) fn invalidate_color_attachments(&self, gl: &glow::Context, count: usize) {
        #[cfg(not(target_os = "macos"))]
        {
            unsafe {
                crate::fbo::invalidate_color_attachments(gl, count);
            }
        }
        #[cfg(target_os = "macos")]
        {
            let _ = (gl, count);
        }
    }

    pub(crate) fn invalidate_depth_attachment(&self, gl: &glow::Context, fbo: Framebuffer) {
        #[cfg(not(target_os = "macos"))]
        {
            if crate::fbo::supports_invalidate_framebuffer(gl) {
                unsafe {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
                    gl.invalidate_framebuffer(glow::FRAMEBUFFER, &[glow::DEPTH_ATTACHMENT]);
                }
            }
        }
        #[cfg(target_os = "macos")]
        {
            let _ = (gl, fbo);
        }
    }

    pub(crate) fn reset_state_cache(&mut self) {
        self.active_program = None;
        self.active_vao = None;
        self.depth_state = None;
        self.cull_face = None;
        self.blend_dither = None;
    }

    pub(crate) fn upload_themes_ubo_safe(&mut self, gl: &glow::Context, data: &[f32]) {
        unsafe { self.upload_themes_ubo(gl, data) };
    }

    pub(crate) fn upload_common_ubo_safe(
        &mut self,
        gl: &glow::Context,
        data: &[f32; COMMON_UBO_FLOATS],
    ) {
        unsafe { self.upload_common_ubo(gl, data) };
    }

    pub(crate) fn ensure_resize_targets_safe(
        &mut self,
        gl: &glow::Context,
        art_w: u32,
        art_h: u32,
        post_w: u32,
        post_h: u32,
    ) -> Result<()> {
        unsafe { self.ensure_resize_targets(gl, art_w, art_h, post_w, post_h) }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn upload_chunk_safe(
        &mut self,
        gl: &glow::Context,
        mv: &[f32],
        mi: &[u32],
        bv: &[f32],
        bi: &[u32],
        fv: &[f32],
        fi: &[u32],
    ) -> Result<ChunkGpuBuffers> {
        self.active_vao = None;
        unsafe { self.upload_chunk(gl, mv, mi, bv, bi, fv, fi) }
    }

    pub(crate) fn destroy_chunk_safe(&self, gl: &glow::Context, buf: &ChunkGpuBuffers) {
        unsafe { buf.destroy(gl) };
    }

    pub(crate) fn destroy_safe(&mut self, gl: &glow::Context) {
        unsafe { self.destroy(gl) };
    }

    fn ensure_program(&mut self, gl: &glow::Context, prog_idx: usize) -> Result<()> {
        if self.programs[prog_idx].is_some() {
            return Ok(());
        }
        let spec = program_spec(prog_idx)?;
        let vs_pre = preprocess_raw_glsl_es300(&spec.vs_raw, self.dialect);
        let fs_pre = preprocess_raw_glsl_es300(&spec.fs_raw, self.dialect);
        let (prog, binary_state) = unsafe {
            self.cache.compile_or_load_program_with_state_and_tf(
                gl,
                &vs_pre,
                &fs_pre,
                spec.attrib_zero,
                spec.tf_varyings,
            )
        }
        .with_context(|| format!("Failed to compile meadow/{}", spec.name))?;

        let locs = unsafe {
            gl.use_program(Some(prog));
            if let Some(bi) = gl.get_uniform_block_index(prog, "Themes") {
                gl.uniform_block_binding(prog, bi, UBO_BINDING_THEMES);
            }
            if let Some(bi) = gl.get_uniform_block_index(prog, "Common") {
                gl.uniform_block_binding(prog, bi, UBO_BINDING_COMMON);
            }
            match prog_idx {
                PROG_HM
                | PROG_GROUND
                | PROG_GROUND_T0
                | PROG_GRASS_NEAR_BAKE
                | PROG_GRASS_CARD_BAKE
                | PROG_GRASS_CARD_DRAW
                | PROG_GRASS_CARD_T0
                | PROG_FLOWER_BAKE
                | PROG_FLOWER_NEAR_DRAW
                | PROG_FLOWER_FAR_DRAW
                | PROG_FLOWER_FAR_T0
                | PROG_TREE
                | PROG_TREE_PROP
                | PROG_TREE_T0
                | PROG_TREE_FADE
                | PROG_BLOB_NEAR
                | PROG_BLOB_FAR
                | PROG_BLOB_FAR_T0
                | PROG_SHADOW
                | PROG_PART
                | PROG_SKY
                | PROG_SKY_T0 => {
                    bind_sampler_once(gl, prog, "uNoise", tu::NOISE as i32);
                    bind_sampler_once(gl, prog, "uHM", tu::HM as i32);
                    bind_sampler_once(gl, prog, "uShadow", tu::SHADOW as i32);
                    bind_sampler_once(gl, prog, "uWater", tu::WATER as i32);
                    bind_sampler_once(gl, prog, "uFlowerLut", tu::FLOWER_LUT as i32);
                }
                PROG_BRIGHT => {
                    bind_sampler_once(gl, prog, "uSrc", tu::SCENE as i32);
                }
                PROG_BLUR => {
                    bind_sampler_once(gl, prog, "uSrc", tu::BLOOM as i32);
                }
                PROG_RAYS => {
                    bind_sampler_once(gl, prog, "uSrc", tu::SCENE as i32);
                    bind_sampler_once(gl, prog, "uDepth", tu::DEPTH as i32);
                }
                PROG_POST => {
                    bind_sampler_once(gl, prog, "uScene", tu::SCENE as i32);
                    bind_sampler_once(gl, prog, "uB", tu::BLOOM as i32);
                    bind_sampler_once(gl, prog, "uR", tu::RAYS as i32);
                }
                _ => {}
            }
            ProgramLocs::query_for_program(gl, prog, prog_idx)
        };

        self.active_program = Some(prog_idx);
        self.programs[prog_idx] = Some(ProgramEntry {
            program: prog,
            locs,
            binary_state,
        });
        Ok(())
    }

    fn maybe_refresh_active_program_binary(&mut self, gl: &glow::Context) {
        if !self.cache.is_enabled() {
            return;
        }
        let Some(prog_idx) = self.active_program else {
            return;
        };
        let Some(entry) = self.programs[prog_idx].as_mut() else {
            return;
        };
        if entry.binary_state.is_post_draw_checked() {
            return;
        }
        unsafe {
            self.cache.refresh_program_binary_after_draw(
                gl,
                entry.program,
                &mut entry.binary_state,
            );
        }
    }

    pub(crate) fn use_program(&mut self, gl: &glow::Context, prog_idx: usize) -> Result<()> {
        if self.programs[prog_idx].is_none() {
            self.ensure_program(gl, prog_idx)?;
            return Ok(());
        }
        if self.active_program == Some(prog_idx) {
            return Ok(());
        }
        self.active_program = Some(prog_idx);
        let program = self.programs[prog_idx]
            .as_ref()
            .expect("program ensured")
            .program;
        unsafe { gl.use_program(Some(program)) };
        Ok(())
    }

    #[inline]
    fn bind_vao(&mut self, gl: &glow::Context, vao: VertexArray) {
        if self.active_vao == Some(vao) {
            return;
        }
        self.active_vao = Some(vao);
        unsafe { gl.bind_vertex_array(Some(vao)) };
    }

    #[inline]
    pub(crate) fn set_f32(&self, gl: &glow::Context, prog_idx: usize, slot: UniformSlot, v: f32) {
        if let Some(loc) = self.programs[prog_idx]
            .as_ref()
            .and_then(|e| e.locs.get(slot))
        {
            unsafe { gl.uniform_1_f32(Some(loc), v) };
        }
    }

    #[inline]
    pub(crate) fn set_i32(&self, gl: &glow::Context, prog_idx: usize, slot: UniformSlot, v: i32) {
        if let Some(loc) = self.programs[prog_idx]
            .as_ref()
            .and_then(|e| e.locs.get(slot))
        {
            unsafe { gl.uniform_1_i32(Some(loc), v) };
        }
    }

    #[inline]
    pub(crate) fn set_vec2(
        &self,
        gl: &glow::Context,
        prog_idx: usize,
        slot: UniformSlot,
        v: [f32; 2],
    ) {
        if let Some(loc) = self.programs[prog_idx]
            .as_ref()
            .and_then(|e| e.locs.get(slot))
        {
            unsafe { gl.uniform_2_f32(Some(loc), v[0], v[1]) };
        }
    }

    #[inline]
    pub(crate) fn set_vec3(
        &self,
        gl: &glow::Context,
        prog_idx: usize,
        slot: UniformSlot,
        v: [f32; 3],
    ) {
        if let Some(loc) = self.programs[prog_idx]
            .as_ref()
            .and_then(|e| e.locs.get(slot))
        {
            unsafe { gl.uniform_3_f32(Some(loc), v[0], v[1], v[2]) };
        }
    }

    #[inline]
    pub(crate) fn set_vec4(
        &self,
        gl: &glow::Context,
        prog_idx: usize,
        slot: UniformSlot,
        v: [f32; 4],
    ) {
        if let Some(loc) = self.programs[prog_idx]
            .as_ref()
            .and_then(|e| e.locs.get(slot))
        {
            unsafe { gl.uniform_4_f32(Some(loc), v[0], v[1], v[2], v[3]) };
        }
    }

    #[inline]
    pub(crate) fn set_f32_slice(
        &self,
        gl: &glow::Context,
        prog_idx: usize,
        slot: UniformSlot,
        v: &[f32],
    ) {
        if let Some(loc) = self.programs[prog_idx]
            .as_ref()
            .and_then(|e| e.locs.get(slot))
        {
            unsafe { gl.uniform_1_f32_slice(Some(loc), v) };
        }
    }

    #[inline]
    pub(crate) fn set_vec3_slice(
        &self,
        gl: &glow::Context,
        prog_idx: usize,
        slot: UniformSlot,
        v: &[f32],
    ) {
        if let Some(loc) = self.programs[prog_idx]
            .as_ref()
            .and_then(|e| e.locs.get(slot))
        {
            unsafe { gl.uniform_3_f32_slice(Some(loc), v) };
        }
    }

    #[inline]
    pub(crate) fn set_vec4_slice(
        &self,
        gl: &glow::Context,
        prog_idx: usize,
        slot: UniformSlot,
        v: &[f32],
    ) {
        if let Some(loc) = self.programs[prog_idx]
            .as_ref()
            .and_then(|e| e.locs.get(slot))
        {
            unsafe { gl.uniform_4_f32_slice(Some(loc), v) };
        }
    }

    pub(crate) fn bind_textures_hm(&self, gl: &glow::Context) {
        unsafe {
            gl.active_texture(glow::TEXTURE0 + tu::NOISE);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.noise_tex));
            gl.active_texture(glow::TEXTURE0 + tu::HM);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.active_texture(glow::TEXTURE0 + tu::WATER);
            gl.bind_texture(glow::TEXTURE_2D, None);
        }
    }

    pub(crate) fn bind_textures_3d(&self, gl: &glow::Context, bind_shadow: bool) {
        unsafe {
            gl.active_texture(glow::TEXTURE0 + tu::NOISE);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.noise_tex));
            gl.active_texture(glow::TEXTURE0 + tu::HM);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.hm_tex));
            gl.active_texture(glow::TEXTURE0 + tu::SHADOW);
            gl.bind_texture(
                glow::TEXTURE_2D,
                if bind_shadow { Some(self.sh_tex) } else { None },
            );
            gl.active_texture(glow::TEXTURE0 + tu::WATER);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.water_tex));
            gl.active_texture(glow::TEXTURE0 + tu::FLOWER_LUT);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.flower_lut_tex));
        }
    }

    pub(crate) fn bind_tex(&self, gl: &glow::Context, unit: u32, tex: Option<Texture>) {
        unsafe {
            gl.active_texture(glow::TEXTURE0 + unit);
            gl.bind_texture(glow::TEXTURE_2D, tex);
        }
    }

    pub(crate) fn bind_fbo(&self, gl: &glow::Context, fbo: Option<Framebuffer>, w: u32, h: u32) {
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, fbo);
            gl.viewport(0, 0, w as i32, h as i32);
        }
    }

    pub(crate) fn clear_buffers(
        &self,
        gl: &glow::Context,
        r: f32,
        g: f32,
        b: f32,
        a: f32,
        clear_depth: bool,
    ) {
        unsafe {
            gl.clear_color(r, g, b, a);
            let mask = if clear_depth {
                gl.clear_depth_f32(1.0);
                glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT
            } else {
                glow::COLOR_BUFFER_BIT
            };
            gl.clear(mask);
        }
    }

    pub(crate) fn set_depth_test(
        &mut self,
        gl: &glow::Context,
        enabled: bool,
        func: u32,
        mask: bool,
    ) {
        let next = (enabled, func, mask);
        if self.depth_state == Some(next) {
            return;
        }
        let prev = self.depth_state;
        self.depth_state = Some(next);
        unsafe {
            if prev.is_none_or(|p| p.0 != enabled) {
                if enabled {
                    gl.enable(glow::DEPTH_TEST);
                } else {
                    gl.disable(glow::DEPTH_TEST);
                }
            }
            if prev.is_none_or(|p| p.1 != func) {
                gl.depth_func(func);
            }
            if prev.is_none_or(|p| p.2 != mask) {
                gl.depth_mask(mask);
            }
        }
    }

    pub(crate) fn set_cull_face(&mut self, gl: &glow::Context, enabled: bool) {
        if self.cull_face == Some(enabled) {
            return;
        }
        self.cull_face = Some(enabled);
        unsafe {
            if enabled {
                gl.enable(glow::CULL_FACE);
                gl.cull_face(glow::BACK);
                gl.front_face(glow::CCW);
            } else {
                gl.disable(glow::CULL_FACE);
            }
        }
    }

    pub(crate) fn set_blend_dither(&mut self, gl: &glow::Context, blend: bool, dither: bool) {
        let next = (blend, dither);
        if self.blend_dither == Some(next) {
            return;
        }
        let prev = self.blend_dither;
        self.blend_dither = Some(next);
        unsafe {
            if prev.is_none_or(|p| p.0 != blend) {
                if blend {
                    gl.enable(glow::BLEND);
                } else {
                    gl.disable(glow::BLEND);
                }
            }
            if prev.is_none_or(|p| p.1 != dither) {
                if dither {
                    gl.enable(glow::DITHER);
                } else {
                    gl.disable(glow::DITHER);
                }
            }
        }
    }

    pub(crate) fn draw_tri(&mut self, gl: &glow::Context) {
        self.bind_vao(gl, self.tri_vao);
        unsafe {
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
        }
        self.maybe_refresh_active_program_binary(gl);
    }

    pub(crate) fn draw_static(
        &mut self,
        gl: &glow::Context,
        mesh_id: StaticMeshId,
        instances: Option<i32>,
    ) {
        let (vao, index_count, index_type) = match mesh_id {
            StaticMeshId::Ground => (
                self.ground_mesh.vao,
                self.ground_mesh.index_count,
                self.ground_mesh.index_type,
            ),
            StaticMeshId::GroundLite => (
                self.ground_lite_mesh.vao,
                self.ground_lite_mesh.index_count,
                self.ground_lite_mesh.index_type,
            ),
            StaticMeshId::BladeNear => (
                self.blade_near.vao,
                self.blade_near.index_count,
                self.blade_near.index_type,
            ),
            StaticMeshId::GrassCard => (
                self.grass_card.vao,
                self.grass_card.index_count,
                self.grass_card.index_type,
            ),
            StaticMeshId::GrassCardLite => (
                self.grass_card_lite.vao,
                self.grass_card_lite.index_count,
                self.grass_card_lite.index_type,
            ),
            StaticMeshId::Flower => (
                self.flower_mesh.vao,
                self.flower_mesh.index_count,
                self.flower_mesh.index_type,
            ),
            StaticMeshId::FlowerLite => (
                self.flower_lite_mesh.vao,
                self.flower_lite_mesh.index_count,
                self.flower_lite_mesh.index_type,
            ),
            StaticMeshId::FlowerNear => (
                self.flower_near_mesh.vao,
                self.flower_near_mesh.index_count,
                self.flower_near_mesh.index_type,
            ),
            StaticMeshId::Part => (
                self.part_mesh.vao,
                self.part_mesh.index_count,
                self.part_mesh.index_type,
            ),
        };
        if index_count <= 0 {
            return;
        }
        self.bind_vao(gl, vao);
        let mut drew = false;
        unsafe {
            if let Some(count) = instances {
                if count > 0 {
                    gl.draw_elements_instanced(glow::TRIANGLES, index_count, index_type, 0, count);
                    drew = true;
                }
            } else {
                gl.draw_elements(glow::TRIANGLES, index_count, index_type, 0);
                drew = true;
            }
        }
        if drew {
            self.maybe_refresh_active_program_binary(gl);
        }
    }

    pub(crate) fn draw_static_cells(
        &mut self,
        gl: &glow::Context,
        mesh_id: StaticMeshId,
        cell_offset: usize,
        instances: i32,
        index_count: usize,
    ) {
        if instances <= 0 || index_count == 0 {
            return;
        }
        let (vao, max_index_count, index_type) = match mesh_id {
            StaticMeshId::BladeNear => (
                self.blade_near.vao,
                self.blade_near.index_count,
                self.blade_near.index_type,
            ),
            StaticMeshId::GrassCard => (
                self.grass_card.vao,
                self.grass_card.index_count,
                self.grass_card.index_type,
            ),
            StaticMeshId::GrassCardLite => (
                self.grass_card_lite.vao,
                self.grass_card_lite.index_count,
                self.grass_card_lite.index_type,
            ),
            StaticMeshId::Flower => (
                self.flower_mesh.vao,
                self.flower_mesh.index_count,
                self.flower_mesh.index_type,
            ),
            StaticMeshId::FlowerLite => (
                self.flower_lite_mesh.vao,
                self.flower_lite_mesh.index_count,
                self.flower_lite_mesh.index_type,
            ),
            StaticMeshId::FlowerNear => (
                self.flower_near_mesh.vao,
                self.flower_near_mesh.index_count,
                self.flower_near_mesh.index_type,
            ),
            _ => return,
        };
        let draw_count = (index_count as i32).min(max_index_count);
        if draw_count <= 0 {
            return;
        }
        self.bind_vao(gl, vao);
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.cell_vbos[self.cell_vbo_idx]));
            gl.vertex_attrib_pointer_f32(2, 2, glow::FLOAT, false, 8, (cell_offset * 8) as i32);
            gl.draw_elements_instanced(glow::TRIANGLES, draw_count, index_type, 0, instances);
        }
        self.maybe_refresh_active_program_binary(gl);
    }

    fn ensure_tf_bytes(&mut self, gl: &glow::Context, slot: usize, required_bytes: usize) {
        if required_bytes <= self.tf_caps[slot] {
            return;
        }
        let new_cap = required_bytes.next_power_of_two().max(self.tf_caps[slot]);
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.tf_vbos[slot]));
            gl.buffer_data_size(glow::ARRAY_BUFFER, new_cap as i32, glow::STREAM_COPY);
        }
        self.tf_caps[slot] = new_cap;
    }

    pub(crate) fn bake_tf_items(
        &mut self,
        gl: &glow::Context,
        slot: usize,
        stride_bytes: usize,
        item_offset: usize,
        item_count: i32,
    ) -> i32 {
        if item_count <= 0 {
            return 0;
        }
        self.ensure_tf_bytes(gl, slot, (item_count as usize) * stride_bytes);
        self.bind_vao(gl, self.grass_bake_vao);
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.cell_vbos[self.cell_vbo_idx]));
            gl.vertex_attrib_pointer_f32(1, 1, glow::FLOAT, false, 12, 0);
            gl.vertex_attrib_pointer_f32(2, 2, glow::FLOAT, false, 12, 4);
            gl.enable(glow::RASTERIZER_DISCARD);
            gl.bind_buffer_base(glow::TRANSFORM_FEEDBACK_BUFFER, 0, Some(self.tf_vbos[slot]));
            gl.begin_transform_feedback(glow::POINTS);
            gl.draw_arrays(glow::POINTS, item_offset as i32, item_count);
            gl.end_transform_feedback();
            gl.bind_buffer_base(glow::TRANSFORM_FEEDBACK_BUFFER, 0, None);
            gl.disable(glow::RASTERIZER_DISCARD);
        }
        self.maybe_refresh_active_program_binary(gl);
        item_count
    }

    pub(crate) fn bake_grass_near(
        &mut self,
        gl: &glow::Context,
        item_offset: usize,
        item_count: i32,
    ) -> i32 {
        const GRASS_NEAR_TF_STRIDE_BYTES: usize = 24 * 4;
        self.bake_tf_items(gl, 0, GRASS_NEAR_TF_STRIDE_BYTES, item_offset, item_count)
    }

    pub(crate) fn draw_grass_near(&mut self, gl: &glow::Context, total_blades: i32) -> Result<()> {
        if total_blades <= 0 {
            return Ok(());
        }
        self.use_program(gl, PROG_GRASS_NEAR_DRAW)?;
        self.bind_vao(gl, self.blade_single.vao);
        unsafe {
            gl.draw_elements_instanced(
                glow::TRIANGLES,
                self.blade_single.index_count,
                self.blade_single.index_type,
                0,
                total_blades,
            );
        }
        self.maybe_refresh_active_program_binary(gl);
        Ok(())
    }

    pub(crate) fn bake_grass_card(
        &mut self,
        gl: &glow::Context,
        ring_idx: usize,
        item_offset: usize,
        item_count: i32,
    ) -> i32 {
        const GRASS_CARD_TF_STRIDE_BYTES: usize = 36 * 4;
        self.bake_tf_items(
            gl,
            1 + ring_idx,
            GRASS_CARD_TF_STRIDE_BYTES,
            item_offset,
            item_count,
        )
    }

    pub(crate) fn draw_grass_card(
        &mut self,
        gl: &glow::Context,
        ring_idx: usize,
        total_cards: i32,
        per: f32,
    ) -> Result<()> {
        if total_cards <= 0 {
            return Ok(());
        }
        self.use_program(gl, PROG_GRASS_CARD_DRAW)?;
        self.set_f32(gl, PROG_GRASS_CARD_DRAW, UniformSlot::GPer, per);
        let mesh = &self.card_single[ring_idx];
        let vao = mesh.vao;
        let index_count = mesh.index_count;
        let index_type = mesh.index_type;
        self.bind_vao(gl, vao);
        unsafe {
            gl.draw_elements_instanced(glow::TRIANGLES, index_count, index_type, 0, total_cards);
        }
        self.maybe_refresh_active_program_binary(gl);
        Ok(())
    }

    pub(crate) fn bake_flowers(
        &mut self,
        gl: &glow::Context,
        item_offset: usize,
        item_count: i32,
        near: bool,
    ) -> i32 {
        const FLOWER_TF_STRIDE_BYTES: usize = 28 * 4;
        let slot = if near { 3 } else { 4 };
        self.bake_tf_items(gl, slot, FLOWER_TF_STRIDE_BYTES, item_offset, item_count)
    }

    pub(crate) fn draw_flowers(
        &mut self,
        gl: &glow::Context,
        total_flowers: i32,
        near: bool,
    ) -> Result<()> {
        if total_flowers <= 0 {
            return Ok(());
        }
        let (prog, vao, index_count, index_type) = if near {
            (
                PROG_FLOWER_NEAR_DRAW,
                self.flower_near_single.vao,
                self.flower_near_single.index_count,
                self.flower_near_single.index_type,
            )
        } else {
            (
                PROG_FLOWER_FAR_DRAW,
                self.flower_single.vao,
                self.flower_single.index_count,
                self.flower_single.index_type,
            )
        };
        self.use_program(gl, prog)?;
        self.bind_vao(gl, vao);
        unsafe {
            gl.draw_elements_instanced(glow::TRIANGLES, index_count, index_type, 0, total_flowers);
        }
        self.maybe_refresh_active_program_binary(gl);
        Ok(())
    }

    pub(crate) fn upload_tree_batch(&mut self, gl: &glow::Context, verts: &[f32], indices: &[u32]) {
        self.active_vao = None;
        unsafe {
            self.tree_batch.upload(gl, verts, indices, MESH_STRIDE);
        }
    }

    pub(crate) fn draw_tree_batch(&mut self, gl: &glow::Context) {
        if self.tree_batch.index_count > 0 {
            let vao = self.tree_batch.vao;
            let count = self.tree_batch.index_count;
            let index_type = self.tree_batch.index_type;
            self.bind_vao(gl, vao);
            unsafe {
                gl.draw_elements(glow::TRIANGLES, count, index_type, 0);
            }
            self.maybe_refresh_active_program_binary(gl);
        }
    }

    pub(crate) fn draw_tree_batch_range(&mut self, gl: &glow::Context, start_idx: i32, count: i32) {
        if count > 0 {
            let vao = self.tree_batch.vao;
            let index_type = self.tree_batch.index_type;
            let elem_bytes = if index_type == glow::UNSIGNED_SHORT {
                2
            } else {
                4
            };
            self.bind_vao(gl, vao);
            unsafe {
                gl.draw_elements(glow::TRIANGLES, count, index_type, start_idx * elem_bytes);
            }
            self.maybe_refresh_active_program_binary(gl);
        }
    }

    pub(crate) fn upload_blob_far_batch(
        &mut self,
        gl: &glow::Context,
        verts: &[f32],
        indices: &[u32],
    ) {
        self.active_vao = None;
        unsafe {
            self.blob_far_batch.upload(gl, verts, indices, BLOB_STRIDE);
        }
    }

    pub(crate) fn draw_blob_far_batch(&mut self, gl: &glow::Context) {
        let (vao, count, index_type) = (
            self.blob_far_batch.vao,
            self.blob_far_batch.index_count,
            self.blob_far_batch.index_type,
        );
        if count > 0 {
            self.bind_vao(gl, vao);
            unsafe {
                gl.draw_elements(glow::TRIANGLES, count, index_type, 0);
            }
            self.maybe_refresh_active_program_binary(gl);
        }
    }

    pub(crate) fn draw_chunk_mesh(&mut self, gl: &glow::Context, buf: &ChunkGpuBuffers) {
        if let Some(vao) = buf.mesh_vao
            && buf.mesh_count > 0
        {
            self.bind_vao(gl, vao);
            unsafe {
                gl.draw_elements(glow::TRIANGLES, buf.mesh_count, buf.mesh_index_type, 0);
            }
            self.maybe_refresh_active_program_binary(gl);
        }
    }

    pub(crate) fn draw_chunk_blobs(
        &mut self,
        gl: &glow::Context,
        buf: &ChunkGpuBuffers,
        far: bool,
    ) {
        let (vao_opt, count, index_type) = if far {
            (buf.far_vao, buf.far_count, buf.far_index_type)
        } else {
            (buf.blob_vao, buf.blob_count, buf.blob_index_type)
        };
        if let Some(vao) = vao_opt
            && count > 0
        {
            self.bind_vao(gl, vao);
            unsafe {
                gl.draw_elements(glow::TRIANGLES, count, index_type, 0);
            }
            self.maybe_refresh_active_program_binary(gl);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::cache::compute_cache_key;

    #[test]
    fn all_program_specs_produce_unique_cache_keys_and_tf_assignments() {
        for dialect in [GlslDialect::Es300, GlslDialect::Core330] {
            let mut keys = HashSet::with_capacity(NUM_PROGRAMS);
            let mut tf_programs = Vec::new();
            for idx in 0..NUM_PROGRAMS {
                let spec = program_spec(idx).expect("valid meadow program spec");
                let vs = preprocess_raw_glsl_es300(&spec.vs_raw, dialect);
                let fs = preprocess_raw_glsl_es300(&spec.fs_raw, dialect);
                let key = compute_cache_key(&vs, &fs, spec.tf_varyings, "Mesa", "Radeon", "3.3");
                assert!(
                    keys.insert(key),
                    "Duplicate cache key for meadow/{} (idx={idx}, dialect={dialect:?})",
                    spec.name
                );
                if !spec.tf_varyings.is_empty() {
                    tf_programs.push(idx);
                }
            }
            assert_eq!(keys.len(), NUM_PROGRAMS);
            assert_eq!(
                tf_programs,
                vec![PROG_GRASS_NEAR_BAKE, PROG_FLOWER_BAKE, PROG_GRASS_CARD_BAKE]
            );
        }
    }
}
