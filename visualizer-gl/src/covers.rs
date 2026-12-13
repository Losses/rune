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

/// Decode a [`CoverPayload`] into CPU RGBA8 buffers matching Flutter's `CoverAtlas`.
pub fn decode_cover_payload(payload: &CoverPayload) -> DecodedCoverBuffers {
    let playing_img = payload
        .playing_cover
        .as_deref()
        .and_then(|bytes| decode_resized_rgba(bytes, PLAYING_COVER_SIZE));

    let playing_cell = playing_img.as_ref().map(|img| {
        image::imageops::resize(
            img,
            COVER_CELL_SIZE as u32,
            COVER_CELL_SIZE as u32,
            FilterType::Triangle,
        )
    });

    let mut library_cells = Vec::new();
    for bytes in payload.covers.iter().take(COVER_MAX_CELLS - 1) {
        if let Some(cell) = decode_resized_rgba(bytes, COVER_CELL_SIZE as u32) {
            library_cells.push(cell);
        }
    }

    let atlas_rgba = if playing_cell.is_none() && library_cells.is_empty() {
        None
    } else {
        // Transparent black everywhere so slot 0 has alpha == 0 when no playing cover exists.
        let mut atlas = vec![0_u8; COVER_ATLAS_SIZE * COVER_ATLAS_SIZE * 4];
        if let Some(ref cell) = playing_cell {
            blit_cell(&mut atlas, 0, cell);
        }
        for (i, cell) in library_cells.iter().enumerate() {
            if i + 1 >= COVER_MAX_CELLS {
                break;
            }
            blit_cell(&mut atlas, i + 1, cell);
        }
        Some(atlas)
    };

    let playing_rgba = playing_img.map(image::RgbaImage::into_raw);
    DecodedCoverBuffers {
        atlas_rgba,
        playing_rgba,
    }
}

/// GPU-side 8x8 cover atlas and playing-cover textures.
#[derive(Default)]
pub struct CoverAtlasGpu {
    last_generation: u64,
    atlas_tex: Option<Texture>,
    playing_tex: Option<Texture>,
}

impl CoverAtlasGpu {
    pub fn new() -> Self {
        Self::default()
    }

    /// Synchronize GPU cover textures with the latest published [`CoverPayload`].
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn sync_if_changed(&mut self, gl: &glow::Context) {
        let Some(published) = latest_covers() else {
            if self.last_generation != 0 {
                unsafe { self.destroy(gl) };
                self.last_generation = 0;
            }
            return;
        };

        if published.generation == self.last_generation {
            return;
        }
        self.last_generation = published.generation;

        let decoded = decode_cover_payload(&published.payload);

        match decoded.atlas_rgba {
            Some(bytes) => unsafe {
                upload_or_replace_rgba(
                    gl,
                    &mut self.atlas_tex,
                    COVER_ATLAS_SIZE as u32,
                    COVER_ATLAS_SIZE as u32,
                    &bytes,
                );
            },
            None => {
                if let Some(tex) = self.atlas_tex.take() {
                    unsafe { gl.delete_texture(tex) };
                }
            }
        }

        match decoded.playing_rgba {
            Some(bytes) => unsafe {
                upload_or_replace_rgba(
                    gl,
                    &mut self.playing_tex,
                    PLAYING_COVER_SIZE,
                    PLAYING_COVER_SIZE,
                    &bytes,
                );
            },
            None => {
                if let Some(tex) = self.playing_tex.take() {
                    unsafe { gl.delete_texture(tex) };
                }
            }
        }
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
    }
}

unsafe fn upload_or_replace_rgba(
    gl: &glow::Context,
    slot: &mut Option<Texture>,
    width: u32,
    height: u32,
    bytes: &[u8],
) {
    let tex = match *slot {
        Some(existing) => existing,
        None => match unsafe { gl.create_texture() } {
            Ok(created) => {
                *slot = Some(created);
                created
            }
            Err(err) => {
                warn!("glCreateTexture (cover atlas) failed: {err}");
                return;
            }
        },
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
