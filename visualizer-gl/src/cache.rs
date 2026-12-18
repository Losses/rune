//! On-disk OpenGL program binary cache (`GL_ARB_get_program_binary` / GLES 3.0).
//!
//! Gracefully skips binary caching when `GL_NUM_PROGRAM_BINARY_FORMATS == 0`
//! (common on embedded Mesa/Panfrost drivers) and falls back to full GLSL
//! source compilation if a cached binary fails to link.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Result, bail};
use glow::{HasContext, ProgramBinary};
use log::{debug, warn};
use sha2::{Digest, Sha256};

const CACHE_MAGIC: &[u8; 4] = b"RGLB";
const CACHE_VERSION: u32 = 1;
const HEADER_LEN: usize = 16;

static CACHE_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn hash_len_prefixed(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
    hasher.update(b"\0");
}

/// Compute a deterministic SHA-256 hex key from the preprocessed vertex and
/// fragment shader sources, optional transform feedback varyings, and the
/// active GL driver identity strings.
pub fn compute_cache_key(
    preprocessed_vert_source: &str,
    preprocessed_frag_source: &str,
    tf_varyings: &[&str],
    gl_vendor: &str,
    gl_renderer: &str,
    gl_version: &str,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"rune-gl-prog-v2\0");
    hash_len_prefixed(&mut hasher, gl_vendor.as_bytes());
    hash_len_prefixed(&mut hasher, gl_renderer.as_bytes());
    hash_len_prefixed(&mut hasher, gl_version.as_bytes());
    hash_len_prefixed(&mut hasher, preprocessed_vert_source.as_bytes());
    hash_len_prefixed(&mut hasher, preprocessed_frag_source.as_bytes());
    hasher.update((tf_varyings.len() as u64).to_le_bytes());
    for varying in tf_varyings {
        hash_len_prefixed(&mut hasher, varying.as_bytes());
    }
    let digest = hasher.finalize();

    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Per-program binary cache state used to persist driver-specialized
/// executables (such as ANGLE D3D11 deferred MRT `PixelExecutable`s) after a
/// program's first draw call.
#[derive(Clone, Debug)]
pub struct ProgramBinaryState {
    cache_key: String,
    saved_binary_format: Option<u32>,
    saved_binary_len: usize,
    post_draw_checked: bool,
}

impl ProgramBinaryState {
    pub fn new(
        cache_key: String,
        saved_binary_format: Option<u32>,
        saved_binary_len: usize,
    ) -> Self {
        Self {
            cache_key,
            saved_binary_format,
            saved_binary_len,
            post_draw_checked: false,
        }
    }

    pub fn is_post_draw_checked(&self) -> bool {
        self.post_draw_checked
    }

    pub fn saved_binary_len(&self) -> usize {
        self.saved_binary_len
    }

    /// Run the post-draw binary refresh at most once per program lifetime.
    ///
    /// Returns `true` if an updated binary was atomically written to disk.
    pub fn refresh_with<F>(&mut self, cache: &ProgramCache, fetch_binary: F) -> bool
    where
        F: FnOnce() -> Option<(u32, Vec<u8>)>,
    {
        if self.post_draw_checked {
            return false;
        }
        self.post_draw_checked = true;

        if !cache.is_enabled() {
            return false;
        }

        let Some((format, data)) = fetch_binary() else {
            return false;
        };
        if data.is_empty() {
            return false;
        }

        let should_persist = self.saved_binary_len == 0
            || data.len() > self.saved_binary_len
            || self.saved_binary_format != Some(format);
        if !should_persist {
            return false;
        }

        if cache.write_cached_binary_checked(&self.cache_key, format, &data) {
            let prev_len = self.saved_binary_len;
            self.saved_binary_format = Some(format);
            self.saved_binary_len = data.len();
            debug!(
                "Persisted updated GL program binary after draw ({}: {} -> {} bytes)",
                self.cache_key, prev_len, self.saved_binary_len
            );
            return true;
        }
        false
    }
}

/// Manages cached compiled GL program binaries on disk.
#[derive(Clone, Debug)]
pub struct ProgramCache {
    cache_dir: Option<PathBuf>,
    gl_vendor: String,
    gl_renderer: String,
    gl_version: String,
    binary_formats_supported: bool,
}

impl ProgramCache {
    /// Create a cache bound to the current GL context's driver strings and binary
    /// format capabilities.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn from_gl(gl: &glow::Context, cache_dir: Option<PathBuf>) -> Self {
        let gl_vendor = unsafe { gl.get_parameter_string(glow::VENDOR) };
        let gl_renderer = unsafe { gl.get_parameter_string(glow::RENDERER) };
        let gl_version = unsafe { gl.get_parameter_string(glow::VERSION) };
        let num_formats = unsafe { gl.get_parameter_i32(glow::NUM_PROGRAM_BINARY_FORMATS) };
        let binary_formats_supported = num_formats > 0;

        if let Some(ref dir) = cache_dir
            && let Err(err) = fs::create_dir_all(dir)
        {
            warn!(
                "Could not create GL program cache dir {}: {err}",
                dir.display()
            );
        }

        Self {
            cache_dir,
            gl_vendor,
            gl_renderer,
            gl_version,
            binary_formats_supported,
        }
    }

    #[cfg(test)]
    fn for_test(cache_dir: Option<PathBuf>, binary_formats_supported: bool) -> Self {
        Self {
            cache_dir,
            gl_vendor: "TestVendor".to_string(),
            gl_renderer: "TestRenderer".to_string(),
            gl_version: "OpenGL ES 3.0 Test".to_string(),
            binary_formats_supported,
        }
    }

    pub fn cache_key_for(&self, vert_source: &str, frag_source: &str) -> String {
        self.cache_key_for_with_tf(vert_source, frag_source, &[])
    }

    pub fn cache_key_for_with_tf(
        &self,
        vert_source: &str,
        frag_source: &str,
        tf_varyings: &[&str],
    ) -> String {
        compute_cache_key(
            vert_source,
            frag_source,
            tf_varyings,
            &self.gl_vendor,
            &self.gl_renderer,
            &self.gl_version,
        )
    }

    /// Returns `true` when both `GL_NUM_PROGRAM_BINARY_FORMATS > 0` and an
    /// on-disk cache directory is configured.
    pub fn is_enabled(&self) -> bool {
        self.binary_formats_supported && self.cache_dir.is_some()
    }

    pub fn cache_dir(&self) -> Option<&Path> {
        self.cache_dir.as_deref()
    }

    pub fn gl_vendor(&self) -> &str {
        &self.gl_vendor
    }

    pub fn gl_renderer(&self) -> &str {
        &self.gl_renderer
    }

    pub fn gl_version(&self) -> &str {
        &self.gl_version
    }

    fn binary_path(&self, key: &str) -> Option<PathBuf> {
        self.cache_dir
            .as_ref()
            .map(|dir| dir.join(format!("{key}.bin")))
    }

    /// Read a cached program binary `(format, bytes)` if present and well-formed.
    pub fn read_cached_binary(&self, key: &str) -> Option<(u32, Vec<u8>)> {
        if !self.binary_formats_supported {
            return None;
        }
        let path = self.binary_path(key)?;
        let raw = fs::read(&path).ok()?;
        if raw.len() < HEADER_LEN {
            return None;
        }
        if &raw[0..4] != CACHE_MAGIC {
            return None;
        }
        let version = u32::from_le_bytes(raw[4..8].try_into().ok()?);
        if version != CACHE_VERSION {
            return None;
        }
        let format = u32::from_le_bytes(raw[8..12].try_into().ok()?);
        let payload_len = u32::from_le_bytes(raw[12..16].try_into().ok()?) as usize;
        if raw.len() != HEADER_LEN + payload_len {
            return None;
        }
        Some((format, raw[HEADER_LEN..].to_vec()))
    }

    /// Persist a compiled program binary atomically using a temporary file rename.
    pub fn write_cached_binary(&self, key: &str, format: u32, data: &[u8]) {
        let _ = self.write_cached_binary_checked(key, format, data);
    }

    fn write_cached_binary_checked(&self, key: &str, format: u32, data: &[u8]) -> bool {
        if !self.binary_formats_supported || data.is_empty() {
            return false;
        }
        let Some(path) = self.binary_path(key) else {
            return false;
        };
        let Ok(payload_len) = u32::try_from(data.len()) else {
            return false;
        };

        let mut buf = Vec::with_capacity(HEADER_LEN + data.len());
        buf.extend_from_slice(CACHE_MAGIC);
        buf.extend_from_slice(&CACHE_VERSION.to_le_bytes());
        buf.extend_from_slice(&format.to_le_bytes());
        buf.extend_from_slice(&payload_len.to_le_bytes());
        buf.extend_from_slice(data);

        let tmp_name = format!(
            "{key}.{}.{}.tmp",
            std::process::id(),
            CACHE_TMP_SEQ.fetch_add(1, Ordering::Relaxed)
        );
        let tmp_path = path.with_file_name(tmp_name);
        if fs::write(&tmp_path, &buf).is_err() {
            let _ = fs::remove_file(&tmp_path);
            return false;
        }
        if fs::rename(&tmp_path, &path).is_err() {
            let _ = fs::remove_file(&path);
            if fs::rename(&tmp_path, &path).is_err() {
                let _ = fs::remove_file(&tmp_path);
                return false;
            }
        }
        true
    }

    /// Load a linked GL program from cache if available, otherwise compile and link
    /// from GLSL sources and populate the cache.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn compile_or_load_program(
        &self,
        gl: &glow::Context,
        vert_source: &str,
        frag_source: &str,
    ) -> Result<glow::Program> {
        let (program, _) =
            unsafe { self.compile_or_load_program_with_state(gl, vert_source, frag_source) }?;
        Ok(program)
    }

    /// Load or compile a linked GL program along with its post-draw binary
    /// persistence state.
    ///
    /// `ProgramBinaryState::post_draw_checked` starts `false` for both fresh
    /// links and cached loads so stale pre-draw `.bin` files self-heal on first
    /// MRT draw.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn compile_or_load_program_with_state(
        &self,
        gl: &glow::Context,
        vert_source: &str,
        frag_source: &str,
    ) -> Result<(glow::Program, ProgramBinaryState)> {
        unsafe {
            self.compile_or_load_program_with_state_and_tf(gl, vert_source, frag_source, None, &[])
        }
    }

    /// Load or compile a linked GL program with optional attribute location 0
    /// binding and Transform Feedback varyings (`GL_INTERLEAVED_ATTRIBS`),
    /// returning both the program handle and its post-draw binary persistence
    /// state.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn compile_or_load_program_with_state_and_tf(
        &self,
        gl: &glow::Context,
        vert_source: &str,
        frag_source: &str,
        attrib_zero_name: Option<&str>,
        tf_varyings: &[&str],
    ) -> Result<(glow::Program, ProgramBinaryState)> {
        let key = self.cache_key_for_with_tf(vert_source, frag_source, tf_varyings);

        if let Some((format, binary)) = self.read_cached_binary(&key) {
            let saved_len = binary.len();
            let program = unsafe { gl.create_program() }
                .map_err(|e| anyhow::anyhow!("glCreateProgram failed: {e}"))?;
            let prog_bin = ProgramBinary {
                buffer: binary,
                format,
            };
            unsafe {
                gl.program_binary_retrievable_hint(program, true);
                gl.program_binary(program, &prog_bin);
            }
            if unsafe { gl.get_program_link_status(program) } {
                debug!("Loaded GL program binary from cache ({key}, {saved_len} bytes)");
                return Ok((
                    program,
                    ProgramBinaryState::new(key, Some(format), saved_len),
                ));
            }
            debug!("Cached GL program binary rejected by driver ({key}), recompiling");
            let _ = unsafe { drain_gl_errors(gl) };
            unsafe { gl.delete_program(program) };
        }

        let program = unsafe {
            compile_and_link(
                gl,
                vert_source,
                frag_source,
                attrib_zero_name,
                tf_varyings,
                self.binary_formats_supported,
            )
        }?;

        let mut saved_format = None;
        let mut saved_len = 0_usize;
        if self.is_enabled() {
            let prog_bin = unsafe { gl.get_program_binary(program) };
            let err = unsafe { drain_gl_errors(gl) };
            if err != glow::NO_ERROR {
                debug!(
                    "glGetProgramBinary after link reported GL error 0x{err:x}; skipping initial cache write"
                );
            } else if let Some(prog_bin) = prog_bin
                && self.write_cached_binary_checked(&key, prog_bin.format, &prog_bin.buffer)
            {
                saved_format = Some(prog_bin.format);
                saved_len = prog_bin.buffer.len();
            }
        }

        Ok((
            program,
            ProgramBinaryState::new(key, saved_format, saved_len),
        ))
    }

    /// Re-query `glGetProgramBinary` at most once after a program's first draw
    /// so drivers that defer specialization until draw time (such as ANGLE
    /// D3D11 compiling MRT `PixelExecutable`s) persist the updated binary.
    ///
    /// Returns `true` if an updated binary was written to disk.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context owning
    /// `program`.
    pub unsafe fn refresh_program_binary_after_draw(
        &self,
        gl: &glow::Context,
        program: glow::Program,
        state: &mut ProgramBinaryState,
    ) -> bool {
        state.refresh_with(self, || {
            let prog_bin = unsafe { gl.get_program_binary(program) };
            let err = unsafe { drain_gl_errors(gl) };
            if err != glow::NO_ERROR {
                debug!(
                    "glGetProgramBinary after draw reported GL error 0x{err:x}; skipping cache refresh"
                );
                return None;
            }
            prog_bin.map(|bin| (bin.format, bin.buffer))
        })
    }
}

/// Drain up to 8 queued GL errors so binary cache queries never leak an error
/// into caller/Skia GL state, while remaining bounded if a context is lost.
unsafe fn drain_gl_errors(gl: &glow::Context) -> u32 {
    let mut first_err = glow::NO_ERROR;
    for _ in 0..8 {
        let err = unsafe { gl.get_error() };
        if err == glow::NO_ERROR {
            break;
        }
        if first_err == glow::NO_ERROR {
            first_err = err;
        }
    }
    first_err
}

unsafe fn compile_shader(
    gl: &glow::Context,
    shader_type: u32,
    source: &str,
) -> Result<glow::Shader> {
    let shader = unsafe { gl.create_shader(shader_type) }
        .map_err(|e| anyhow::anyhow!("glCreateShader failed: {e}"))?;
    unsafe {
        gl.shader_source(shader, source);
        gl.compile_shader(shader);
    }
    if !unsafe { gl.get_shader_compile_status(shader) } {
        let log = unsafe { gl.get_shader_info_log(shader) };
        unsafe { gl.delete_shader(shader) };
        bail!("GLSL shader compilation failed:\n{log}");
    }
    Ok(shader)
}

unsafe fn compile_and_link(
    gl: &glow::Context,
    vert_source: &str,
    frag_source: &str,
    attrib_zero_name: Option<&str>,
    tf_varyings: &[&str],
    binary_retrievable: bool,
) -> Result<glow::Program> {
    let vert = unsafe { compile_shader(gl, glow::VERTEX_SHADER, vert_source) }?;
    let frag = match unsafe { compile_shader(gl, glow::FRAGMENT_SHADER, frag_source) } {
        Ok(shader) => shader,
        Err(err) => {
            unsafe { gl.delete_shader(vert) };
            return Err(err);
        }
    };

    let program = match unsafe { gl.create_program() } {
        Ok(program) => program,
        Err(err) => {
            unsafe {
                gl.delete_shader(vert);
                gl.delete_shader(frag);
            }
            bail!("glCreateProgram failed: {err}");
        }
    };

    unsafe {
        gl.attach_shader(program, vert);
        gl.attach_shader(program, frag);
        if let Some(attr_name) = attrib_zero_name {
            gl.bind_attrib_location(program, 0, attr_name);
        }
        if !tf_varyings.is_empty() {
            gl.transform_feedback_varyings(program, tf_varyings, glow::INTERLEAVED_ATTRIBS);
        }
        if binary_retrievable {
            gl.program_binary_retrievable_hint(program, true);
        }
        gl.link_program(program);
        gl.detach_shader(program, vert);
        gl.detach_shader(program, frag);
        gl.delete_shader(vert);
        gl.delete_shader(frag);
    }

    if !unsafe { gl.get_program_link_status(program) } {
        let log = unsafe { gl.get_program_info_log(program) };
        unsafe { gl.delete_program(program) };
        bail!("GLSL program link failed:\n{log}");
    }
    Ok(program)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn cache_key_is_deterministic_and_sensitive_to_all_inputs() {
        let k1 = compute_cache_key(
            "void main() { gl_Position = vec4(0.0); }",
            "void main() {}",
            &[],
            "Mesa",
            "Radeon",
            "3.3 Core",
        );
        let k2 = compute_cache_key(
            "void main() { gl_Position = vec4(0.0); }",
            "void main() {}",
            &[],
            "Mesa",
            "Radeon",
            "3.3 Core",
        );
        let k_diff_vert = compute_cache_key(
            "void main() { gl_Position = vec4(1.0); }",
            "void main() {}",
            &[],
            "Mesa",
            "Radeon",
            "3.3 Core",
        );
        let k_diff_frag = compute_cache_key(
            "void main() { gl_Position = vec4(0.0); }",
            "void main() { }",
            &[],
            "Mesa",
            "Radeon",
            "3.3 Core",
        );
        let k_diff_tf = compute_cache_key(
            "void main() { gl_Position = vec4(0.0); }",
            "void main() {}",
            &["tf0", "tf1"],
            "Mesa",
            "Radeon",
            "3.3 Core",
        );
        let k_diff_tf_order = compute_cache_key(
            "void main() { gl_Position = vec4(0.0); }",
            "void main() {}",
            &["tf1", "tf0"],
            "Mesa",
            "Radeon",
            "3.3 Core",
        );
        let k_diff_tf_split = compute_cache_key(
            "void main() { gl_Position = vec4(0.0); }",
            "void main() {}",
            &["tf0tf1"],
            "Mesa",
            "Radeon",
            "3.3 Core",
        );
        let k_diff_driver = compute_cache_key(
            "void main() { gl_Position = vec4(0.0); }",
            "void main() {}",
            &[],
            "NVIDIA",
            "Radeon",
            "3.3 Core",
        );
        // Guard against boundary collisions between vert and frag sources.
        let k_boundary_a = compute_cache_key("ab", "c", &[], "Mesa", "Radeon", "3.3 Core");
        let k_boundary_b = compute_cache_key("a", "bc", &[], "Mesa", "Radeon", "3.3 Core");

        assert_eq!(k1, k2);
        assert_eq!(k1.len(), 64);
        assert_ne!(k1, k_diff_vert);
        assert_ne!(k1, k_diff_frag);
        assert_ne!(k1, k_diff_tf);
        assert_ne!(k_diff_tf, k_diff_tf_order);
        assert_ne!(k_diff_tf, k_diff_tf_split);
        assert_ne!(k1, k_diff_driver);
        assert_ne!(k_boundary_a, k_boundary_b);
    }

    #[test]
    fn cache_roundtrip_and_corruption_handling() {
        let dir = TempDir::new().expect("tempdir");
        let cache = ProgramCache::for_test(Some(dir.path().to_path_buf()), true);
        let key = cache.cache_key_for("vert_src", "frag_src");

        assert!(cache.read_cached_binary(&key).is_none());

        let payload = vec![0xDE, 0xAD, 0xBE, 0xEF, 0x42];
        cache.write_cached_binary(&key, 0x8741, &payload);
        let (fmt, read_back) = cache
            .read_cached_binary(&key)
            .expect("cached binary should load");
        assert_eq!(fmt, 0x8741);
        assert_eq!(read_back, payload);

        // Corrupt magic header
        let bin_path = dir.path().join(format!("{key}.bin"));
        fs::write(&bin_path, b"BAD!1234567890123456").unwrap();
        assert!(cache.read_cached_binary(&key).is_none());

        // Truncated payload
        let mut truncated = Vec::new();
        truncated.extend_from_slice(CACHE_MAGIC);
        truncated.extend_from_slice(&CACHE_VERSION.to_le_bytes());
        truncated.extend_from_slice(&1_u32.to_le_bytes());
        truncated.extend_from_slice(&100_u32.to_le_bytes());
        truncated.extend_from_slice(&[1, 2, 3]);
        fs::write(&bin_path, &truncated).unwrap();
        assert!(cache.read_cached_binary(&key).is_none());

        // Disabled when GL_NUM_PROGRAM_BINARY_FORMATS == 0
        let disabled = ProgramCache::for_test(Some(dir.path().to_path_buf()), false);
        disabled.write_cached_binary("disabled_key", 1, &[1, 2, 3]);
        assert!(disabled.read_cached_binary("disabled_key").is_none());
    }

    #[test]
    fn post_draw_refresh_triggers_at_most_once_and_persists_larger_binary() {
        let dir = TempDir::new().expect("tempdir");
        let cache = ProgramCache::for_test(Some(dir.path().to_path_buf()), true);
        let key = cache.cache_key_for("fullscreen.vert", "neon_street_arch.frag");

        let pre_draw_binary = vec![0xAA; 16];
        cache.write_cached_binary(&key, 0x8741, &pre_draw_binary);

        let mut state = ProgramBinaryState::new(key.clone(), Some(0x8741), pre_draw_binary.len());
        assert!(!state.is_post_draw_checked());

        let mut fetch_calls = 0_usize;
        let mrt_binary = vec![0xBB; 64];
        let refreshed = state.refresh_with(&cache, || {
            fetch_calls += 1;
            Some((0x8741, mrt_binary.clone()))
        });
        assert!(refreshed, "larger post-draw binary should be persisted");
        assert!(state.is_post_draw_checked());
        assert_eq!(state.saved_binary_len(), mrt_binary.len());
        assert_eq!(fetch_calls, 1);

        let (fmt, on_disk) = cache
            .read_cached_binary(&key)
            .expect("updated binary should be readable");
        assert_eq!(fmt, 0x8741);
        assert_eq!(on_disk, mrt_binary);

        // Subsequent draws must not invoke the fetcher or rewrite disk.
        let refreshed_again = state.refresh_with(&cache, || {
            fetch_calls += 1;
            Some((0x8741, vec![0xCC; 128]))
        });
        assert!(!refreshed_again);
        assert_eq!(fetch_calls, 1);
        let (_, still_on_disk) = cache
            .read_cached_binary(&key)
            .expect("binary should remain unchanged");
        assert_eq!(still_on_disk, mrt_binary);
    }

    #[test]
    fn post_draw_refresh_skips_write_when_size_not_larger_and_same_format() {
        let dir = TempDir::new().expect("tempdir");
        let cache = ProgramCache::for_test(Some(dir.path().to_path_buf()), true);
        let key = cache.cache_key_for("fullscreen.vert", "neon_street_ground.frag");

        let initial = vec![0x11; 32];
        cache.write_cached_binary(&key, 0x8741, &initial);

        // Same size, same format: skip disk write.
        let mut same_size_state = ProgramBinaryState::new(key.clone(), Some(0x8741), initial.len());
        let mut fetch_calls = 0_usize;
        let wrote_same = same_size_state.refresh_with(&cache, || {
            fetch_calls += 1;
            Some((0x8741, vec![0x22; 32]))
        });
        assert!(!wrote_same);
        assert!(same_size_state.is_post_draw_checked());
        assert_eq!(fetch_calls, 1);
        let (_, on_disk) = cache.read_cached_binary(&key).expect("initial binary");
        assert_eq!(on_disk, initial);

        // Smaller size, same format: skip disk write.
        let mut smaller_state = ProgramBinaryState::new(key.clone(), Some(0x8741), initial.len());
        let wrote_smaller = smaller_state.refresh_with(&cache, || Some((0x8741, vec![0x33; 16])));
        assert!(!wrote_smaller);
        assert!(smaller_state.is_post_draw_checked());
        let (_, still_initial) = cache.read_cached_binary(&key).expect("initial binary");
        assert_eq!(still_initial, initial);
    }

    #[test]
    fn post_draw_refresh_persists_when_format_changes_or_not_yet_saved() {
        let dir = TempDir::new().expect("tempdir");
        let cache = ProgramCache::for_test(Some(dir.path().to_path_buf()), true);
        let key = cache.cache_key_for("fullscreen.vert", "format_change.frag");

        // Not yet saved (`saved_binary_len == 0`) -> persists on first draw.
        let mut unsaved = ProgramBinaryState::new(key.clone(), None, 0);
        assert!(unsaved.refresh_with(&cache, || Some((0x8741, vec![0x44; 24]))));
        assert_eq!(unsaved.saved_binary_len(), 24);
        assert_eq!(
            cache.read_cached_binary(&key),
            Some((0x8741, vec![0x44; 24]))
        );

        // Different binary format -> persists even with same length.
        let mut new_fmt = ProgramBinaryState::new(key.clone(), Some(0x8741), 24);
        assert!(new_fmt.refresh_with(&cache, || Some((0x8742, vec![0x55; 24]))));
        assert_eq!(
            cache.read_cached_binary(&key),
            Some((0x8742, vec![0x55; 24]))
        );
    }

    #[test]
    fn post_draw_refresh_skips_fetch_when_cache_disabled() {
        let dir = TempDir::new().expect("tempdir");
        let unsupported = ProgramCache::for_test(Some(dir.path().to_path_buf()), false);
        let no_dir = ProgramCache::for_test(None, true);

        for cache in [unsupported, no_dir] {
            let mut state = ProgramBinaryState::new("disabled".to_string(), None, 0);
            let mut fetch_calls = 0_usize;
            let wrote = state.refresh_with(&cache, || {
                fetch_calls += 1;
                Some((0x8741, vec![0x99; 32]))
            });
            assert!(!wrote);
            assert!(state.is_post_draw_checked());
            assert_eq!(fetch_calls, 0);
        }
    }
}
