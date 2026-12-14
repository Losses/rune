//! In-process `FrameSnapshot` bridge and Float24 `uState` / uniform packer.
//!
//! Layout and encoding match `lib/widgets/visualizer/engine/scene_uniforms.dart`
//! and `lib/widgets/visualizer/engine/state_packer.dart` 1:1.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use visualizer::{CoverPayload, FrameSnapshot};

use crate::covers::{decode_library_atlas_rgba, decode_playing_cover_rgba};

/// Width of the RGBA8 `uState` texture in texels.
pub const STATE_TEXTURE_WIDTH: usize = 256;
/// Maximum height of the RGBA8 `uState` texture in texels.
pub const STATE_TEXTURE_MAX_HEIGHT: usize = 256;
/// First texture row reserved for linear scene state floats (`rows 4..255`).
pub const STATE_DATA_START_ROW: usize = 4;
/// Maximum number of custom scene state floats (`252 * 256 = 64,512`).
pub const MAX_CUSTOM_STATE_FLOATS: usize =
    (STATE_TEXTURE_MAX_HEIGHT - STATE_DATA_START_ROW) * STATE_TEXTURE_WIDTH;

/// Number of floats in `uniform vec4 uFrame[60]`.
pub const SCENE_FRAME_FLOATS: usize = 240;
/// Number of floats in `uniform vec4 uHead[136]`.
pub const SCENE_HEAD_FLOATS: usize = 544;

const PARAMS_AT: usize = 0;
const PARAMS_LEN: usize = 128;
const INPUTS_AT: usize = 128;
const INPUTS_LEN: usize = 32;
const SHOT_AT: usize = 160;
const SHOT_LEN: usize = 16;
const LOOK_AT: usize = 176;
const LOOK_LEN: usize = 8;
const POST_AT: usize = 184;
const POST_LEN: usize = 24;
const CORE_AT: usize = 208;
const CORE_LEN: usize = 32;

/// Latest published snapshot tagged with a monotonic generation counter.
#[derive(Clone, Debug)]
pub struct PublishedSnapshot {
    pub generation: u64,
    pub snapshot: Arc<FrameSnapshot>,
}

/// Latest published album cover payload with pre-decoded RGBA8 buffers and
/// independent monotonic generation counters for the playing track cover and
/// the 63-slot library cover atlas.
#[derive(Clone, Debug)]
pub struct PublishedCovers {
    pub generation: u64,
    pub playing_generation: u64,
    pub library_generation: u64,
    pub payload: Arc<CoverPayload>,
    /// Pre-decoded `256x256` RGBA8 playing cover for `composite.frag`.
    pub playing_rgba: Option<Arc<Vec<u8>>>,
    /// Pre-decoded `128x128` RGBA8 playing cover for slot 0 of `uCovers`.
    pub playing_cell_rgba: Option<Arc<Vec<u8>>>,
    /// Pre-decoded `1024x1024` RGBA8 library atlas (slot 0 transparent, slots `1..63` populated).
    pub library_atlas_rgba: Option<Arc<Vec<u8>>>,
}

static LATEST_SNAPSHOT: OnceLock<RwLock<Option<PublishedSnapshot>>> = OnceLock::new();
static SNAPSHOT_GENERATION: AtomicU64 = AtomicU64::new(0);
static LATEST_COVERS: OnceLock<RwLock<Option<PublishedCovers>>> = OnceLock::new();
static PUBLISH_COVERS_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static COVERS_GENERATION: AtomicU64 = AtomicU64::new(0);
static PLAYING_COVER_GENERATION: AtomicU64 = AtomicU64::new(0);
static LIBRARY_COVERS_GENERATION: AtomicU64 = AtomicU64::new(0);
static ACTIVE_RENDERER_COUNT: AtomicUsize = AtomicUsize::new(0);

/// Increment the count of active native GL renderer instances.
pub fn increment_active_renderers() -> usize {
    ACTIVE_RENDERER_COUNT.fetch_add(1, Ordering::Relaxed) + 1
}

/// Decrement the count of active native GL renderer instances (saturating at 0).
// fetch_update is renamed to try_update on newer stable (CI), but the pinned
// devshell toolchain predates try_update; allow the deprecation until they align.
#[allow(deprecated)]
pub fn decrement_active_renderers() -> usize {
    ACTIVE_RENDERER_COUNT
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
            Some(count.saturating_sub(1))
        })
        .map(|prev| prev.saturating_sub(1))
        .unwrap_or(0)
}

/// Returns `true` when at least one native GL renderer is currently alive.
pub fn has_active_renderers() -> bool {
    ACTIVE_RENDERER_COUNT.load(Ordering::Relaxed) > 0
}

fn snapshot_slot() -> &'static RwLock<Option<PublishedSnapshot>> {
    LATEST_SNAPSHOT.get_or_init(|| RwLock::new(None))
}

/// Publish a newly evaluated `FrameSnapshot` from the visualizer engine in-process.
/// Returns the monotonic generation assigned to this snapshot.
pub fn publish_snapshot(snapshot: Arc<FrameSnapshot>) -> u64 {
    let generation = SNAPSHOT_GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
    let mut guard = snapshot_slot()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *guard = Some(PublishedSnapshot {
        generation,
        snapshot,
    });
    generation
}

/// Read the latest published `FrameSnapshot`, if any.
pub fn latest_snapshot() -> Option<PublishedSnapshot> {
    let guard = snapshot_slot()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.clone()
}

/// Clear the published snapshot slot (for example when the visualizer stops).
pub fn clear_snapshot() {
    let mut guard = snapshot_slot()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *guard = None;
}

fn covers_slot() -> &'static RwLock<Option<PublishedCovers>> {
    LATEST_COVERS.get_or_init(|| RwLock::new(None))
}

fn publish_covers_lock() -> &'static Mutex<()> {
    PUBLISH_COVERS_LOCK.get_or_init(|| Mutex::new(()))
}

/// Publish updated album cover bytes in-process for `CRT Wall` and cut-in transitions.
///
/// Pre-decodes the playing track cover (`256x256` RGBA8 + `128x128` slot-0 RGBA8)
/// and library covers (`1024x1024` RGBA8 atlas) off the GL/raster thread. Tracks
/// `playing_cover` and library `covers` independently so track switches only
/// re-decode the single playing cover without re-decoding all 63 library covers.
///
/// Returns the monotonic generation assigned to this cover payload.
pub fn publish_covers(payload: Arc<CoverPayload>) -> u64 {
    let _publish_guard = publish_covers_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    let prev = {
        let guard = covers_slot()
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.clone()
    };

    let playing_changed = prev
        .as_ref()
        .is_none_or(|p| p.payload.playing_cover != payload.playing_cover);
    let library_changed = prev
        .as_ref()
        .is_none_or(|p| p.payload.covers != payload.covers);

    let (playing_generation, playing_rgba, playing_cell_rgba) = if playing_changed {
        let playing_gen = PLAYING_COVER_GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
        match payload
            .playing_cover
            .as_deref()
            .and_then(decode_playing_cover_rgba)
        {
            Some((full, cell)) => (playing_gen, Some(Arc::new(full)), Some(Arc::new(cell))),
            None => (playing_gen, None, None),
        }
    } else {
        let p = prev.as_ref().expect("prev exists when unchanged");
        (
            p.playing_generation,
            p.playing_rgba.clone(),
            p.playing_cell_rgba.clone(),
        )
    };

    let (library_generation, library_atlas_rgba) = if library_changed {
        let library_gen = LIBRARY_COVERS_GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
        let atlas = decode_library_atlas_rgba(&payload.covers).map(Arc::new);
        (library_gen, atlas)
    } else {
        let p = prev.as_ref().expect("prev exists when unchanged");
        (p.library_generation, p.library_atlas_rgba.clone())
    };

    let generation = COVERS_GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
    let mut guard = covers_slot()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *guard = Some(PublishedCovers {
        generation,
        playing_generation,
        library_generation,
        payload,
        playing_rgba,
        playing_cell_rgba,
        library_atlas_rgba,
    });
    generation
}

/// Read the latest published [`CoverPayload`], if any.
pub fn latest_covers() -> Option<PublishedCovers> {
    let guard = covers_slot()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.clone()
}

/// Clear the published album cover payload (for example when the visualizer stops).
pub fn clear_covers() {
    let _publish_guard = publish_covers_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut guard = covers_slot()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *guard = None;
}

/// Compute the smallest power-of-two texture height in `{32, 64, 128, 256}`
/// capable of storing rows `0..3` plus `custom_state_len` state floats.
pub fn required_state_height(custom_state_len: usize) -> usize {
    let clamped = custom_state_len.min(MAX_CUSTOM_STATE_FLOATS);
    let rows = STATE_DATA_START_ROW + ((clamped + STATE_TEXTURE_WIDTH - 1) >> 8);
    if rows <= 32 {
        32
    } else if rows <= 64 {
        64
    } else if rows <= 128 {
        128
    } else {
        STATE_TEXTURE_MAX_HEIGHT
    }
}

/// Compute the number of populated rows (`1..=256`) covering row 0 (audio/music
/// vectors) and all populated custom scene state rows starting at
/// [`STATE_DATA_START_ROW`].
pub fn used_state_rows(custom_state_len: usize) -> usize {
    let clamped = custom_state_len.min(MAX_CUSTOM_STATE_FLOATS);
    if clamped == 0 {
        1
    } else {
        STATE_DATA_START_ROW + ((clamped + STATE_TEXTURE_WIDTH - 1) >> 8)
    }
}

/// Encode a single scalar into custom `Float24` RGBA8 (`R = sign(1) | biasedExp(7)`,
/// `G:B = 16-bit normalized mantissa`, `A = 255`), matching `StatePacker.packCell`.
pub fn pack_float24(value: f64) -> [u8; 4] {
    let bits = value.to_bits();
    let hi = (bits >> 32) as u32;
    let lo = (bits & 0xFFFF_FFFF) as u32;
    let exp = (((hi >> 20) & 0x7FF) as i32) - 1023;

    // Zero, subnormals, NaN, infinity, and magnitudes below 2^-62 encode as zero.
    if !(-62..=1023).contains(&exp) {
        return [0, 0, 0, 255];
    }

    let sign_bit = ((hi >> 31) << 7) as u8;
    let (exp_biased, q) = if exp > 63 {
        (126_u8, 65535_u32)
    } else {
        let mut eb = (exp + 63) as u32;
        let mant52: u64 = ((u64::from(hi & 0xFFFFF)) << 32) | u64::from(lo);
        let mut q = ((mant52 + (1_u64 << 35)) >> 36) as u32;
        if q >= 65536 {
            q = 0;
            eb += 1;
            if eb > 126 {
                eb = 126;
                q = 65535;
            }
        }
        (eb as u8, q)
    };

    [
        sign_bit | exp_biased,
        ((q >> 8) & 0xFF) as u8,
        (q & 0xFF) as u8,
        255,
    ]
}

/// Decode a Float24 RGBA8 texel back to `f64`, matching `rvUnpackFloat24` in
/// `prelude.glsl` and `StatePacker.unpackCell` in `state_packer.dart`.
pub fn unpack_float24(rgba: [u8; 4]) -> f64 {
    let r = rgba[0];
    let g = rgba[1];
    let b = rgba[2];
    let sign = if (r & 128) != 0 { -1.0 } else { 1.0 };
    let exp_biased = (r & 127) as i32;
    if exp_biased == 0 {
        return 0.0;
    }
    let exp = exp_biased - 63;
    let mant = f64::from((u32::from(g) << 8) | u32::from(b)) / 65536.0;
    sign * (1.0 + mant) * 2.0_f64.powi(exp)
}

/// Packed `uState` RGBA8 bytes and uniform arrays ready for GPU upload.
#[derive(Clone, Debug)]
pub struct PackedFrameData {
    pub state_bytes: Vec<u8>,
    pub state_height: usize,
    pub used_rows: usize,
    pub u_frame: [f32; SCENE_FRAME_FLOATS],
    pub u_head: [f32; SCENE_HEAD_FLOATS],
    pub normalized_post: [f32; 16],
}

impl Default for PackedFrameData {
    fn default() -> Self {
        Self {
            state_bytes: Vec::new(),
            state_height: 0,
            used_rows: 0,
            u_frame: [0.0; SCENE_FRAME_FLOATS],
            u_head: [0.0; SCENE_HEAD_FLOATS],
            normalized_post: [0.0; 16],
        }
    }
}

fn fill_slice(dst: &mut [f32], src: &[f32]) {
    let count = src.len().min(dst.len());
    for i in 0..count {
        let v = src[i];
        dst[i] = if v.is_finite() { v } else { 0.0 };
    }
    for slot in &mut dst[count..] {
        *slot = 0.0;
    }
}

fn pack_row(bytes: &mut [u8], row: usize, values: &[f32], start_col: usize, max_cols: usize) {
    let count = values.len().min(max_cols);
    for (i, &value) in values.iter().enumerate().take(count) {
        let offset = (row * STATE_TEXTURE_WIDTH + start_col + i) * 4;
        bytes[offset..offset + 4].copy_from_slice(&pack_float24(f64::from(value)));
    }
    for i in count..max_cols {
        let offset = (row * STATE_TEXTURE_WIDTH + start_col + i) * 4;
        bytes[offset..offset + 4].copy_from_slice(&[0, 0, 0, 255]);
    }
}

/// Normalize the 16 post-processing parameters with the exact defaults from
/// `shader_graph_renderer.dart`.
pub fn normalize_post(raw_post: &[f32]) -> [f32; 16] {
    const DEFAULTS: [f32; 16] = [
        0.0,  // 0: exposure
        0.25, // 1: bloomIntensity
        0.72, // 2: bloomThreshold
        0.0,  // 3: reserved
        0.0,  // 4: chromatic
        0.22, // 5: vignette
        0.0,  // 6: grain
        1.0,  // 7: contrast
        1.0,  // 8: saturation
        0.0,  // 9: flare
        0.0,  // 10: reserved
        0.0,  // 11: reserved
        0.0,  // 12: leak
        0.5,  // 13: leakX
        0.5,  // 14: leakY
        0.0,  // 15: reserved
    ];
    let mut out = DEFAULTS;
    for (i, slot) in out.iter_mut().enumerate() {
        if let Some(&v) = raw_post.get(i)
            && v.is_finite()
        {
            *slot = v;
        }
    }
    out
}

/// Pack a [`FrameSnapshot`] into an existing [`PackedFrameData`] scratch buffer,
/// reusing `out.state_bytes` to avoid per-frame heap allocations.
pub fn pack_frame_snapshot_into(
    snapshot: &FrameSnapshot,
    tier_number: f32,
    max_raymarch_steps: f32,
    render_scale: f32,
    aspect: f32,
    out: &mut PackedFrameData,
) {
    out.normalized_post = normalize_post(&snapshot.post);
    let seed_norm = f32::from((snapshot.seed & 0xFFFF) as u16) / 65535.0;
    let song_seed_norm = f32::from((snapshot.song_seed & 0xFFFF) as u16) / 65535.0;

    fill_slice(
        &mut out.u_frame[PARAMS_AT..PARAMS_AT + PARAMS_LEN],
        &snapshot.params,
    );
    fill_slice(
        &mut out.u_frame[INPUTS_AT..INPUTS_AT + INPUTS_LEN],
        &snapshot.inputs,
    );
    fill_slice(
        &mut out.u_frame[SHOT_AT..SHOT_AT + SHOT_LEN],
        &snapshot.shot,
    );
    fill_slice(
        &mut out.u_frame[LOOK_AT..LOOK_AT + LOOK_LEN],
        &snapshot.look,
    );
    fill_slice(
        &mut out.u_frame[POST_AT..POST_AT + POST_LEN],
        &out.normalized_post,
    );

    let core: [f32; 25] = [
        snapshot.time,
        snapshot.dt,
        snapshot.song_time,
        seed_norm,
        snapshot.accent[0],
        snapshot.accent[1],
        snapshot.accent[2],
        if snapshot.has_accent { 1.0 } else { 0.0 },
        snapshot.music.energy,
        snapshot.music.bass,
        snapshot.music.mids,
        snapshot.music.treble,
        snapshot.music.pulse,
        snapshot.music.beat,
        snapshot.music.tempo,
        snapshot.music.hit,
        tier_number,
        max_raymarch_steps,
        render_scale,
        aspect,
        snapshot.frame_index as f32,
        if snapshot.first_frame { 1.0 } else { 0.0 },
        song_seed_norm,
        snapshot.covers_count as f32,
        snapshot.quality,
    ];
    fill_slice(&mut out.u_frame[CORE_AT..CORE_AT + CORE_LEN], &core);

    fill_slice(&mut out.u_head, &snapshot.state);

    let state_count = snapshot.state.len().min(MAX_CUSTOM_STATE_FLOATS);
    let state_height = required_state_height(state_count);
    let used_rows = used_state_rows(state_count);
    let required_bytes = STATE_TEXTURE_WIDTH * state_height * 4;

    if out.state_bytes.len() != required_bytes {
        out.state_bytes.clear();
        out.state_bytes.resize(required_bytes, 0);
        for chunk in out.state_bytes.as_chunks_mut::<4>().0 {
            chunk[3] = 255;
        }
    } else {
        // Clear any trailing custom-state texels from the end of the new data
        // through the previous high-water mark so reused rows never leak stale
        // values when `snapshot.state.len()` shrinks.
        let prev_end_row = out.used_rows.max(used_rows).min(state_height);
        if prev_end_row > STATE_DATA_START_ROW {
            let start_texel = STATE_DATA_START_ROW * STATE_TEXTURE_WIDTH + state_count;
            let end_texel = prev_end_row * STATE_TEXTURE_WIDTH;
            if start_texel < end_texel {
                for chunk in out.state_bytes[start_texel * 4..end_texel * 4]
                    .as_chunks_mut::<4>()
                    .0
                {
                    *chunk = [0, 0, 0, 255];
                }
            }
        }
    }

    pack_row(&mut out.state_bytes, 0, &snapshot.spectrum, 0, 64);
    pack_row(&mut out.state_bytes, 0, &snapshot.waveform, 64, 64);
    pack_row(&mut out.state_bytes, 0, &snapshot.music_floats, 128, 64);

    for (i, &val) in snapshot.state.iter().take(state_count).enumerate() {
        let col = i & 0xFF;
        let row = STATE_DATA_START_ROW + (i >> 8);
        let offset = (row * STATE_TEXTURE_WIDTH + col) * 4;
        out.state_bytes[offset..offset + 4].copy_from_slice(&pack_float24(f64::from(val)));
    }

    out.state_height = state_height;
    out.used_rows = used_rows;
}

/// Pack a [`FrameSnapshot`] into `uState` RGBA8 bytes and `uFrame`/`uHead`
/// uniform arrays matching Flutter's `StatePacker` and `SceneUniforms`.
pub fn pack_frame_snapshot(
    snapshot: &FrameSnapshot,
    tier_number: f32,
    max_raymarch_steps: f32,
    render_scale: f32,
    aspect: f32,
) -> PackedFrameData {
    let mut out = PackedFrameData::default();
    pack_frame_snapshot_into(
        snapshot,
        tier_number,
        max_raymarch_steps,
        render_scale,
        aspect,
        &mut out,
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn float24_matches_state_packer_reference_values() {
        assert_eq!(pack_float24(0.0), [0, 0, 0, 255]);
        assert_eq!(pack_float24(-0.0), [0, 0, 0, 255]);
        assert_eq!(pack_float24(f64::NAN), [0, 0, 0, 255]);
        assert_eq!(pack_float24(f64::INFINITY), [0, 0, 0, 255]);
        assert_eq!(pack_float24(f64::NEG_INFINITY), [0, 0, 0, 255]);
        assert_eq!(pack_float24(1e-30), [0, 0, 0, 255]);

        // 1.0: exp = 0 -> biased = 63, mantissa = 0
        assert_eq!(pack_float24(1.0), [63, 0, 0, 255]);
        // -1.0: sign = 128 | 63 = 191, mantissa = 0
        assert_eq!(pack_float24(-1.0), [191, 0, 0, 255]);
        // 0.5: exp = -1 -> biased = 62, mantissa = 0
        assert_eq!(pack_float24(0.5), [62, 0, 0, 255]);
        // 1.5: exp = 0 -> biased = 63, mantissa = 0.5 -> q = 32768 = 0x8000
        assert_eq!(pack_float24(1.5), [63, 0x80, 0x00, 255]);

        let samples = [
            0.001,
            0.25,
            1.0,
            -1.0,
            std::f64::consts::PI,
            -42.25,
            12345.625,
            -987654.5,
            1e15,
        ];
        for &v in &samples {
            let packed = pack_float24(v);
            assert_eq!(packed[3], 255, "alpha must always be 255");
            let unpacked = unpack_float24(packed);
            let rel_err = (unpacked - v).abs() / v.abs();
            assert!(
                rel_err < 2e-5,
                "Float24 roundtrip error too large for {v}: got {unpacked} (rel_err={rel_err})"
            );
        }
    }

    #[test]
    fn required_height_steps_at_power_of_two_boundaries() {
        assert_eq!(required_state_height(0), 32);
        assert_eq!(required_state_height(28 * 256), 32);
        assert_eq!(required_state_height(28 * 256 + 1), 64);
        assert_eq!(required_state_height(60 * 256), 64);
        assert_eq!(required_state_height(60 * 256 + 1), 128);
        assert_eq!(required_state_height(124 * 256), 128);
        assert_eq!(required_state_height(124 * 256 + 1), 256);
    }

    #[test]
    fn used_state_rows_tracks_populated_rows_accurately() {
        assert_eq!(used_state_rows(0), 1);
        assert_eq!(used_state_rows(1), 5);
        assert_eq!(used_state_rows(256), 5);
        assert_eq!(used_state_rows(257), 6);
        assert_eq!(used_state_rows(MAX_CUSTOM_STATE_FLOATS), 256);
        assert_eq!(used_state_rows(MAX_CUSTOM_STATE_FLOATS + 100), 256);
    }

    #[test]
    fn pack_frame_snapshot_into_reuses_buffer_and_matches_fresh_pack() {
        let mut scratch = PackedFrameData::default();

        // 1. Initial pack with 600 floats (rows 0..7, height 32)
        let mut snap = FrameSnapshot::cover_wall();
        snap.is_cover_wall = false;
        snap.spectrum = vec![0.1, 0.2, 0.3];
        snap.state = (0..600).map(|i| i as f32 * 0.5).collect();
        pack_frame_snapshot_into(&snap, 2.0, 48.0, 0.85, 16.0 / 9.0, &mut scratch);
        let fresh = pack_frame_snapshot(&snap, 2.0, 48.0, 0.85, 16.0 / 9.0);
        assert_eq!(scratch.state_height, 32);
        assert_eq!(scratch.used_rows, 7);
        assert_eq!(scratch.state_bytes, fresh.state_bytes);
        let ptr_before = scratch.state_bytes.as_ptr();
        let cap_before = scratch.state_bytes.capacity();

        // 2. Shrink state within the same height (must reuse allocation and zero stale tail)
        snap.state = vec![42.0, -7.5];
        pack_frame_snapshot_into(&snap, 2.0, 48.0, 0.85, 16.0 / 9.0, &mut scratch);
        let fresh_shrunk = pack_frame_snapshot(&snap, 2.0, 48.0, 0.85, 16.0 / 9.0);
        assert_eq!(scratch.state_bytes.as_ptr(), ptr_before);
        assert_eq!(scratch.state_bytes.capacity(), cap_before);
        assert_eq!(scratch.used_rows, 5);
        assert_eq!(scratch.state_bytes, fresh_shrunk.state_bytes);

        // 3. Empty state within the same height
        snap.state.clear();
        pack_frame_snapshot_into(&snap, 2.0, 48.0, 0.85, 16.0 / 9.0, &mut scratch);
        let fresh_empty = pack_frame_snapshot(&snap, 2.0, 48.0, 0.85, 16.0 / 9.0);
        assert_eq!(scratch.state_bytes.as_ptr(), ptr_before);
        assert_eq!(scratch.used_rows, 1);
        assert_eq!(scratch.state_bytes, fresh_empty.state_bytes);

        // 4. Grow beyond height 32 -> 64, then shrink back to 32 without reallocating
        snap.state = vec![1.25; 28 * 256 + 10];
        pack_frame_snapshot_into(&snap, 2.0, 48.0, 0.85, 16.0 / 9.0, &mut scratch);
        let fresh_grown = pack_frame_snapshot(&snap, 2.0, 48.0, 0.85, 16.0 / 9.0);
        assert_eq!(scratch.state_height, 64);
        assert_eq!(scratch.state_bytes, fresh_grown.state_bytes);
        let grown_cap = scratch.state_bytes.capacity();

        snap.state = vec![3.5; 10];
        pack_frame_snapshot_into(&snap, 2.0, 48.0, 0.85, 16.0 / 9.0, &mut scratch);
        let fresh_back = pack_frame_snapshot(&snap, 2.0, 48.0, 0.85, 16.0 / 9.0);
        assert_eq!(scratch.state_height, 32);
        assert_eq!(scratch.state_bytes.capacity(), grown_cap);
        assert_eq!(scratch.state_bytes, fresh_back.state_bytes);
    }

    #[test]
    fn packs_snapshot_uniforms_and_state_texels() {
        let mut snap = FrameSnapshot::cover_wall();
        snap.is_cover_wall = false;
        snap.scene_name = "Growth".to_string();
        snap.time = 12.5;
        snap.quality = 0.75;
        snap.params = vec![1.0, 2.0, 3.0];
        snap.spectrum = vec![0.25, 0.5];
        snap.waveform = vec![-0.5];
        snap.music_floats = vec![0.75];
        snap.state = vec![10.0, -20.0, 30.0];

        let packed = pack_frame_snapshot(&snap, 2.0, 64.0, 0.75, 16.0 / 9.0);
        assert_eq!(packed.state_height, 32);
        assert_eq!(packed.u_frame[0], 1.0);
        assert_eq!(packed.u_frame[2], 3.0);
        assert_eq!(packed.u_frame[CORE_AT], 12.5);
        assert_eq!(packed.u_frame[CORE_AT + 24], 0.75);
        assert_eq!(packed.u_head[0], 10.0);
        assert_eq!(packed.u_head[1], -20.0);

        let read_cell = |col: usize, row: usize| -> f64 {
            let off = (row * STATE_TEXTURE_WIDTH + col) * 4;
            unpack_float24([
                packed.state_bytes[off],
                packed.state_bytes[off + 1],
                packed.state_bytes[off + 2],
                packed.state_bytes[off + 3],
            ])
        };
        assert!((read_cell(0, 0) - 0.25).abs() < 1e-4);
        assert!((read_cell(64, 0) - (-0.5)).abs() < 1e-4);
        assert!((read_cell(128, 0) - 0.75).abs() < 1e-4);
        assert!((read_cell(0, 4) - 10.0).abs() < 1e-3);
        assert!((read_cell(1, 4) - (-20.0)).abs() < 1e-3);
    }

    #[test]
    fn publish_and_read_snapshot_increments_generation() {
        let g1 = publish_snapshot(Arc::new(FrameSnapshot::cover_wall()));
        let g2 = publish_snapshot(Arc::new(FrameSnapshot::cover_wall()));
        assert!(g2 > g1);
        let latest = latest_snapshot().expect("snapshot should be present");
        assert_eq!(latest.generation, g2);
    }

    #[test]
    fn publish_covers_tracks_playing_and_library_generations_independently() {
        use std::io::Cursor;

        fn tiny_png(r: u8, g: u8, b: u8) -> Vec<u8> {
            let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([r, g, b, 255]));
            let mut buf = Cursor::new(Vec::new());
            img.write_to(&mut buf, image::ImageFormat::Png)
                .expect("encode png");
            buf.into_inner()
        }

        clear_covers();
        let lib = vec![tiny_png(10, 20, 30)];
        let track_a = tiny_png(200, 10, 10);
        let track_b = tiny_png(10, 200, 10);

        publish_covers(Arc::new(CoverPayload {
            playing_cover: Some(track_a),
            covers: lib.clone(),
        }));
        let first = latest_covers().expect("first covers");
        assert!(first.playing_rgba.is_some());
        assert!(first.playing_cell_rgba.is_some());
        assert!(first.library_atlas_rgba.is_some());

        // Switching track with the same library covers must update playing_generation
        // without re-decoding or bumping library_generation.
        publish_covers(Arc::new(CoverPayload {
            playing_cover: Some(track_b),
            covers: lib,
        }));
        let second = latest_covers().expect("second covers");
        assert!(second.playing_generation > first.playing_generation);
        assert_eq!(second.library_generation, first.library_generation);
        assert!(Arc::ptr_eq(
            first.library_atlas_rgba.as_ref().unwrap(),
            second.library_atlas_rgba.as_ref().unwrap(),
        ));

        clear_covers();
    }
}
