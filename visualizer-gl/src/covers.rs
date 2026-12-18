//! 8x8 RGBA8 album cover atlas and playing-track cover texture management
//! matching `lib/widgets/visualizer/engine/cover_atlas.dart` 1:1.

use glow::{HasContext, PixelUnpackData, Texture};
use image::imageops::FilterType;
use log::warn;
use visualizer::CoverPayload;

use crate::state::latest_covers;

pub const COVER_GRID_SIDE: usize = 8;
pub const COVER_MAX_CELLS: usize = COVER_GRID_SIDE * COVER_GRID_SIDE; // 64
pub const COVER_CELL_SIZE: usize = 128;
pub const COVER_ATLAS_SIZE: usize = COVER_GRID_SIDE * COVER_CELL_SIZE; // 1024
pub const PLAYING_COVER_SIZE: u32 = 256;

/// Decoded CPU buffers ready for GPU upload:
/// - `atlas_rgba`: optional `1024x1024` RGBA8 atlas (slot 0 = playing cover,
///   slots 1..63 = library covers; unoccupied slots stay transparent black so
///   `texture(uCovers, vec2(0.0625)).a > 0.5` accurately detects a playing cover).
/// - `playing_rgba`: optional `256x256` RGBA8 playing cover for `composite.frag`.
pub struct DecodedCoverBuffers {
    pub atlas_rgba: Option<Vec<u8>>,
    pub playing_rgba: Option<Vec<u8>>,
}

fn decode_resized_rgba(bytes: &[u8], target_size: u32) -> Option<image::RgbaImage> {
    if bytes.is_empty() {
        return None;
    }
    let decoded = image::load_from_memory(bytes).ok()?;
    let resized = decoded.resize_exact(target_size, target_size, FilterType::Triangle);
    Some(resized.to_rgba8())
}

fn blit_cell(atlas: &mut [u8], slot: usize, cell: &image::RgbaImage) {
    let gx = slot % COVER_GRID_SIDE;
    let gy = slot / COVER_GRID_SIDE;
    let dst_x0 = gx * COVER_CELL_SIZE;
    let dst_y0 = gy * COVER_CELL_SIZE;
    let raw = cell.as_raw();
    let row_bytes = COVER_CELL_SIZE * 4;
    for y in 0..COVER_CELL_SIZE {
        let src_off = y * row_bytes;
        let dst_off = ((dst_y0 + y) * COVER_ATLAS_SIZE + dst_x0) * 4;
        atlas[dst_off..dst_off + row_bytes].copy_from_slice(&raw[src_off..src_off + row_bytes]);
    }
}

/// Decode a playing track cover into `(playing_rgba_256, slot0_cell_rgba_128)`.
pub fn decode_playing_cover_rgba(bytes: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let playing_img = decode_resized_rgba(bytes, PLAYING_COVER_SIZE)?;
    let playing_cell = image::imageops::resize(
        &playing_img,
        COVER_CELL_SIZE as u32,
        COVER_CELL_SIZE as u32,
        FilterType::Triangle,
    );
    Some((playing_img.into_raw(), playing_cell.into_raw()))
}

/// Decode library cover images (up to 63 slots) into a `1024x1024` RGBA8 atlas
/// with slot 0 left transparent black and slots `1..63` populated.
/// Returns `None` if no library covers decoded successfully.
pub fn decode_library_atlas_rgba(covers: &[Vec<u8>]) -> Option<Vec<u8>> {
    let mut library_cells = Vec::new();
    for bytes in covers.iter().take(COVER_MAX_CELLS - 1) {
        if let Some(cell) = decode_resized_rgba(bytes, COVER_CELL_SIZE as u32) {
            library_cells.push(cell);
        }
    }
    if library_cells.is_empty() {
        return None;
    }
    let mut atlas = vec![0_u8; COVER_ATLAS_SIZE * COVER_ATLAS_SIZE * 4];
    for (i, cell) in library_cells.iter().enumerate() {
        if i + 1 >= COVER_MAX_CELLS {
            break;
        }
        blit_cell(&mut atlas, i + 1, cell);
    }
    Some(atlas)
}

/// Decode a [`CoverPayload`] into CPU RGBA8 buffers matching Flutter's `CoverAtlas`.
pub fn decode_cover_payload(payload: &CoverPayload) -> DecodedCoverBuffers {
    let playing = payload
        .playing_cover
        .as_deref()
        .and_then(decode_playing_cover_rgba);

    let library_atlas = decode_library_atlas_rgba(&payload.covers);

    let atlas_rgba = match (library_atlas, playing.as_ref()) {
        (None, None) => None,
        (Some(mut atlas), Some((_, cell_raw))) => {
            blit_cell_raw(&mut atlas, 0, cell_raw);
            Some(atlas)
        }
        (Some(atlas), None) => Some(atlas),
        (None, Some((_, cell_raw))) => {
            let mut atlas = vec![0_u8; COVER_ATLAS_SIZE * COVER_ATLAS_SIZE * 4];
            blit_cell_raw(&mut atlas, 0, cell_raw);
            Some(atlas)
        }
    };

    let playing_rgba = playing.map(|(full, _)| full);
    DecodedCoverBuffers {
        atlas_rgba,
        playing_rgba,
    }
}

fn blit_cell_raw(atlas: &mut [u8], slot: usize, raw: &[u8]) {
    let gx = slot % COVER_GRID_SIDE;
    let gy = slot / COVER_GRID_SIDE;
    let dst_x0 = gx * COVER_CELL_SIZE;
    let dst_y0 = gy * COVER_CELL_SIZE;
    let row_bytes = COVER_CELL_SIZE * 4;
    for y in 0..COVER_CELL_SIZE {
        let src_off = y * row_bytes;
        let dst_off = ((dst_y0 + y) * COVER_ATLAS_SIZE + dst_x0) * 4;
        atlas[dst_off..dst_off + row_bytes].copy_from_slice(&raw[src_off..src_off + row_bytes]);
    }
}

/// GPU-side 8x8 cover atlas and playing-cover textures.
pub struct CoverAtlasGpu {
    last_playing_generation: u64,
    last_library_generation: u64,
    atlas_tex: Option<Texture>,
    playing_tex: Option<Texture>,
    /// Precomputed 4-tap linear-RGB average for each of the 64 atlas slots
    /// (matching `channelGlow` in `crt_wall/rast_common.glsl`), updated only
    /// when cover uploads occur.
    slot_avg_linear: [[f32; 3]; COVER_MAX_CELLS],
    /// Whether slot 0 (now-playing cell) has alpha > 0.5 at its center.
    covers_playing: bool,
}

impl Default for CoverAtlasGpu {
    fn default() -> Self {
        Self {
            last_playing_generation: 0,
            last_library_generation: 0,
            atlas_tex: None,
            playing_tex: None,
            slot_avg_linear: [[0.0; 3]; COVER_MAX_CELLS],
            covers_playing: false,
        }
    }
}

#[inline]
fn srgb_to_linear_channel(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).max(1e-12).powf(2.4)
    }
}

fn sample_rgba_bilinear(
    rgba: &[u8],
    stride_px: usize,
    origin_x: usize,
    origin_y: usize,
    cell_size: usize,
    u: f32,
    v: f32,
) -> [f32; 4] {
    let fx = (u * cell_size as f32 - 0.5).clamp(0.0, (cell_size - 1) as f32);
    let fy = (v * cell_size as f32 - 0.5).clamp(0.0, (cell_size - 1) as f32);
    let x0 = fx.floor() as usize;
    let y0 = fy.floor() as usize;
    let x1 = (x0 + 1).min(cell_size - 1);
    let y1 = (y0 + 1).min(cell_size - 1);
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;

    let idx = |x: usize, y: usize| ((origin_y + y) * stride_px + (origin_x + x)) * 4;
    let i00 = idx(x0, y0);
    let i10 = idx(x1, y0);
    let i01 = idx(x0, y1);
    let i11 = idx(x1, y1);

    let inv255 = 1.0 / 255.0;
    let mut out = [0.0_f32; 4];
    for c in 0..4 {
        let p00 = rgba[i00 + c] as f32 * inv255;
        let p10 = rgba[i10 + c] as f32 * inv255;
        let p01 = rgba[i01 + c] as f32 * inv255;
        let p11 = rgba[i11 + c] as f32 * inv255;
        let top = p00 + (p10 - p00) * tx;
        let bot = p01 + (p11 - p01) * tx;
        out[c] = top + (bot - top) * ty;
    }
    out
}

fn compute_cell_avg_linear(
    rgba: &[u8],
    stride_px: usize,
    origin_x: usize,
    origin_y: usize,
) -> [f32; 3] {
    const TAPS: [(f32, f32); 4] = [(0.3, 0.3), (0.7, 0.3), (0.3, 0.7), (0.7, 0.7)];
    let mut sum = [0.0_f32; 3];
    for (u, v) in TAPS {
        let s = sample_rgba_bilinear(rgba, stride_px, origin_x, origin_y, COVER_CELL_SIZE, u, v);
        sum[0] += srgb_to_linear_channel(s[0]);
        sum[1] += srgb_to_linear_channel(s[1]);
        sum[2] += srgb_to_linear_channel(s[2]);
    }
    [sum[0] * 0.25, sum[1] * 0.25, sum[2] * 0.25]
}

impl CoverAtlasGpu {
    pub fn new() -> Self {
        Self::default()
    }

    /// Synchronize GPU cover textures with the latest published [`CoverPayload`].
    ///
    /// All CPU image decoding happens off the GL thread inside `publish_covers`;
    /// this method only performs GPU texture uploads (`glTexImage2D` / `glTexSubImage2D`).
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn sync_if_changed(&mut self, gl: &glow::Context) {
        let Some(published) = latest_covers() else {
            if self.last_playing_generation != 0 || self.last_library_generation != 0 {
                unsafe { self.destroy(gl) };
                self.last_playing_generation = 0;
                self.last_library_generation = 0;
            }
            return;
        };

        let playing_changed = published.playing_generation != self.last_playing_generation;
        let library_changed = published.library_generation != self.last_library_generation;
        if !playing_changed && !library_changed {
            return;
        }

        if playing_changed {
            match published.playing_rgba.as_deref() {
                Some(bytes) => unsafe {
                    upload_or_update_rgba(
                        gl,
                        &mut self.playing_tex,
                        PLAYING_COVER_SIZE,
                        PLAYING_COVER_SIZE,
                        bytes,
                    );
                },
                None => {
                    if let Some(tex) = self.playing_tex.take() {
                        unsafe { gl.delete_texture(tex) };
                    }
                }
            }
        }

        let need_atlas =
            published.library_atlas_rgba.is_some() || published.playing_cell_rgba.is_some();
        if !need_atlas {
            if let Some(tex) = self.atlas_tex.take() {
                unsafe { gl.delete_texture(tex) };
            }
            self.slot_avg_linear = [[0.0; 3]; COVER_MAX_CELLS];
            self.covers_playing = false;
        } else if library_changed || self.atlas_tex.is_none() {
            let empty_atlas;
            let base_bytes: &[u8] = match published.library_atlas_rgba.as_deref() {
                Some(bytes) => bytes,
                None => {
                    empty_atlas = vec![0_u8; COVER_ATLAS_SIZE * COVER_ATLAS_SIZE * 4];
                    &empty_atlas
                }
            };
            unsafe {
                upload_or_update_rgba(
                    gl,
                    &mut self.atlas_tex,
                    COVER_ATLAS_SIZE as u32,
                    COVER_ATLAS_SIZE as u32,
                    base_bytes,
                );
            }
            // Recompute CPU 4-tap linear-RGB average for all 64 atlas slots.
            for (slot, avg_linear) in self
                .slot_avg_linear
                .iter_mut()
                .enumerate()
                .take(COVER_MAX_CELLS)
            {
                let gx = slot % COVER_GRID_SIDE;
                let gy = slot / COVER_GRID_SIDE;
                *avg_linear = compute_cell_avg_linear(
                    base_bytes,
                    COVER_ATLAS_SIZE,
                    gx * COVER_CELL_SIZE,
                    gy * COVER_CELL_SIZE,
                );
            }
            if let (Some(tex), Some(cell_bytes)) =
                (self.atlas_tex, published.playing_cell_rgba.as_deref())
            {
                unsafe {
                    upload_sub_rgba(
                        gl,
                        tex,
                        0,
                        0,
                        COVER_CELL_SIZE as u32,
                        COVER_CELL_SIZE as u32,
                        cell_bytes,
                    );
                }
                self.slot_avg_linear[0] =
                    compute_cell_avg_linear(cell_bytes, COVER_CELL_SIZE, 0, 0);
                let center = sample_rgba_bilinear(
                    cell_bytes,
                    COVER_CELL_SIZE,
                    0,
                    0,
                    COVER_CELL_SIZE,
                    0.5,
                    0.5,
                );
                self.covers_playing = center[3] > 0.5;
            } else {
                let center = sample_rgba_bilinear(
                    base_bytes,
                    COVER_ATLAS_SIZE,
                    0,
                    0,
                    COVER_CELL_SIZE,
                    0.5,
                    0.5,
                );
                self.covers_playing = center[3] > 0.5;
            }
        } else if playing_changed && let Some(tex) = self.atlas_tex {
            match published.playing_cell_rgba.as_deref() {
                Some(cell_bytes) => {
                    unsafe {
                        upload_sub_rgba(
                            gl,
                            tex,
                            0,
                            0,
                            COVER_CELL_SIZE as u32,
                            COVER_CELL_SIZE as u32,
                            cell_bytes,
                        );
                    }
                    self.slot_avg_linear[0] =
                        compute_cell_avg_linear(cell_bytes, COVER_CELL_SIZE, 0, 0);
                    let center = sample_rgba_bilinear(
                        cell_bytes,
                        COVER_CELL_SIZE,
                        0,
                        0,
                        COVER_CELL_SIZE,
                        0.5,
                        0.5,
                    );
                    self.covers_playing = center[3] > 0.5;
                }
                None => {
                    let transparent_cell = vec![0_u8; COVER_CELL_SIZE * COVER_CELL_SIZE * 4];
                    unsafe {
                        upload_sub_rgba(
                            gl,
                            tex,
                            0,
                            0,
                            COVER_CELL_SIZE as u32,
                            COVER_CELL_SIZE as u32,
                            &transparent_cell,
                        );
                    }
                    self.slot_avg_linear[0] = [0.0; 3];
                    self.covers_playing = false;
                }
            }
        }

        self.last_playing_generation = published.playing_generation;
        self.last_library_generation = published.library_generation;
    }

    /// Returns the 8x8 cover atlas texture, or `transparent_fallback` when no
    /// covers are loaded (keeping `coversPlaying == false` in `crt_wall_view`).
    pub fn atlas_texture(&self, transparent_fallback: Texture) -> Texture {
        self.atlas_tex.unwrap_or(transparent_fallback)
    }

    /// Returns `(playing_cover_texture, has_playing_cover)`.
    pub fn playing_texture(&self, fallback: Texture) -> (Texture, bool) {
        match self.playing_tex {
            Some(tex) => (tex, true),
            None => (fallback, false),
        }
    }

    /// Precomputed 4-tap linear-RGB average colors for all 64 cover atlas slots.
    pub fn slot_avg_linear(&self) -> &[[f32; 3]; COVER_MAX_CELLS] {
        &self.slot_avg_linear
    }

    /// Returns `true` when slot 0 (now-playing cell) has alpha > 0.5 at its center.
    pub fn covers_playing(&self) -> bool {
        self.covers_playing
    }

    /// Release GPU cover textures.
    ///
    /// # Safety
    /// Must be called with the owning OpenGL / OpenGL ES context current.
    pub unsafe fn destroy(&mut self, gl: &glow::Context) {
        if let Some(tex) = self.atlas_tex.take() {
            unsafe { gl.delete_texture(tex) };
        }
        if let Some(tex) = self.playing_tex.take() {
            unsafe { gl.delete_texture(tex) };
        }
        self.slot_avg_linear = [[0.0; 3]; COVER_MAX_CELLS];
        self.covers_playing = false;
    }
}

unsafe fn upload_or_update_rgba(
    gl: &glow::Context,
    slot: &mut Option<Texture>,
    width: u32,
    height: u32,
    bytes: &[u8],
) {
    if let Some(existing) = *slot {
        unsafe { upload_sub_rgba(gl, existing, 0, 0, width, height, bytes) };
        return;
    }
    let tex = match unsafe { gl.create_texture() } {
        Ok(created) => {
            *slot = Some(created);
            created
        }
        Err(err) => {
            warn!("glCreateTexture (cover atlas) failed: {err}");
            return;
        }
    };
    unsafe {
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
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
            glow::RGBA8 as i32,
            width as i32,
            height as i32,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            PixelUnpackData::Slice(Some(bytes)),
        );
    }
}

unsafe fn upload_sub_rgba(
    gl: &glow::Context,
    tex: Texture,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    bytes: &[u8],
) {
    unsafe {
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        gl.tex_sub_image_2d(
            glow::TEXTURE_2D,
            0,
            x,
            y,
            width as i32,
            height as i32,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            PixelUnpackData::Slice(Some(bytes)),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn solid_png(r: u8, g: u8, b: u8) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([r, g, b, 255]));
        let mut buf = Cursor::new(Vec::new());
        img.write_to(&mut buf, image::ImageFormat::Png)
            .expect("encode png");
        buf.into_inner()
    }

    #[test]
    fn empty_payload_produces_no_buffers() {
        let decoded = decode_cover_payload(&CoverPayload::default());
        assert!(decoded.atlas_rgba.is_none());
        assert!(decoded.playing_rgba.is_none());
    }

    #[test]
    fn library_only_payload_leaves_slot_zero_transparent() {
        let payload = CoverPayload {
            playing_cover: None,
            covers: vec![solid_png(10, 200, 30)],
        };
        let decoded = decode_cover_payload(&payload);
        assert!(decoded.playing_rgba.is_none());
        let atlas = decoded.atlas_rgba.expect("atlas should be generated");
        assert_eq!(atlas.len(), COVER_ATLAS_SIZE * COVER_ATLAS_SIZE * 4);

        // Slot 0 center (64, 64) must be transparent black (alpha == 0).
        let s0 = (64 * COVER_ATLAS_SIZE + 64) * 4;
        assert_eq!(atlas[s0 + 3], 0);

        // Slot 1 center (128 + 64, 64) must hold the green library cover.
        let s1 = (64 * COVER_ATLAS_SIZE + COVER_CELL_SIZE + 64) * 4;
        assert_eq!(&atlas[s1..s1 + 4], &[10, 200, 30, 255]);
    }

    #[test]
    fn playing_and_library_covers_populate_slots_zero_and_one() {
        let payload = CoverPayload {
            playing_cover: Some(solid_png(220, 40, 80)),
            covers: vec![solid_png(30, 60, 240)],
        };
        let decoded = decode_cover_payload(&payload);
        let playing = decoded.playing_rgba.expect("playing cover should decode");
        assert_eq!(
            playing.len(),
            (PLAYING_COVER_SIZE * PLAYING_COVER_SIZE * 4) as usize
        );
        let atlas = decoded.atlas_rgba.expect("atlas should be generated");

        let s0 = (64 * COVER_ATLAS_SIZE + 64) * 4;
        assert_eq!(&atlas[s0..s0 + 4], &[220, 40, 80, 255]);

        let s1 = (64 * COVER_ATLAS_SIZE + COVER_CELL_SIZE + 64) * 4;
        assert_eq!(&atlas[s1..s1 + 4], &[30, 60, 240, 255]);
    }
}
