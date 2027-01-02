use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, GenericImageView, ImageFormat};
use palette_extract::{Color, get_palette_rgb};

use ::fsio::FsIo;

use crate::crc::media_crc32;
use crate::taglib::{self, ReadFields};

/// Maximum width or height (in pixels) stored for normalized cover art.
///
/// Bounding cover art to 1024px on the longest edge keeps artwork crisp on
/// HiDPI displays while capping decoded RGBA memory at 4 MiB per cover
/// (versus 64–152 MiB for 4K–6K embedded scans).
pub const MAX_COVER_ART_DIMENSION: u32 = 1024;

/// Byte threshold above which even <=1024px covers are re-encoded to keep the
/// SQLite `media_cover_art` table compact.
pub const COVER_ART_REENCODE_BYTES: usize = 256 * 1024;

/// JPEG quality used when normalizing opaque cover art.
const NORMALIZED_JPEG_QUALITY: u8 = 88;

#[derive(Clone)]
pub struct CoverArt {
    pub crc: String,
    pub data: Vec<u8>,
    pub primary_color: i32,
}

fn thumbnail_rgb_16(img: &DynamicImage) -> Vec<u8> {
    img.resize_exact(16, 16, FilterType::Triangle)
        .to_rgb8()
        .into_raw()
}

fn decode_image(image_data: &[u8]) -> Result<Vec<u8>> {
    let img = image::load_from_memory(image_data)?;
    Ok(thumbnail_rgb_16(&img))
}

fn has_transparency(img: &DynamicImage) -> bool {
    match img {
        DynamicImage::ImageRgba8(buf) => buf.pixels().any(|p| p[3] < 255),
        DynamicImage::ImageLumaA8(buf) => buf.pixels().any(|p| p[1] < 255),
        DynamicImage::ImageRgba16(buf) => buf.pixels().any(|p| p[3] < u16::MAX),
        DynamicImage::ImageLumaA16(buf) => buf.pixels().any(|p| p[1] < u16::MAX),
        _ if !img.color().has_alpha() => false,
        _ => img.to_rgba8().pixels().any(|p| p[3] < 255),
    }
}

fn is_complete_rgb_or_gray_jpeg(bytes: &[u8]) -> bool {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return false;
    }

    let mut pos = 2;
    let mut saw_valid_sof = false;

    while pos < bytes.len() {
        if bytes[pos] != 0xFF {
            return false;
        }
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            return false;
        }

        let marker = bytes[pos];
        pos += 1;

        match marker {
            // Standalone markers without a length field.
            0x01 | 0xD0..=0xD7 => continue,
            // EOI before any SOS means no image scan data.
            0xD9 => return false,
            _ => {}
        }

        if pos + 2 > bytes.len() {
            return false;
        }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > bytes.len() {
            return false;
        }
        let seg_payload = &bytes[pos + 2..pos + seg_len];
        let seg_end = pos + seg_len;

        match marker {
            // Start of Frame markers (baseline, extended, progressive, lossless, etc.).
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                if seg_payload.len() < 6 {
                    return false;
                }
                let components = seg_payload[5];
                if components != 1 && components != 3 {
                    return false;
                }
                saw_valid_sof = true;
            }
            // Start of Scan: verify a real EOI marker exists after the scan header.
            // Literal 0xFF bytes inside entropy-coded scans are stuffed as 0xFF 0x00,
            // so 0xFF 0xD9 can only appear as a genuine EOI marker.
            0xDA => {
                let tail = &bytes[seg_end..];
                return saw_valid_sof
                    && (tail.ends_with(&[0xFF, 0xD9])
                        || tail.windows(2).rev().any(|window| window == [0xFF, 0xD9]));
            }
            _ => {}
        }

        pos = seg_end;
    }

    false
}

/// Returns whether `bytes` are already in a well-formed, Flutter/Skia-safe
/// image format that can be preserved without re-encoding.
///
/// Forces re-encoding for:
/// - Formats Skia does not universally decode (for example, BMP, TIFF, TGA, QOI).
/// - Truncated JPEGs missing the `0xFF 0xD9` End-of-Image marker (such as ID3v2
///   APIC frames with an off-by-two length), which Rust's lenient JPEG decoder
///   accepts but Flutter's Skia codec rejects.
/// - 4-component (CMYK / YCCK) JPEGs.
fn is_flutter_safe_encoded(bytes: &[u8]) -> bool {
    match image::guess_format(bytes) {
        Ok(ImageFormat::Png | ImageFormat::WebP | ImageFormat::Gif) => true,
        Ok(ImageFormat::Jpeg) => is_complete_rgb_or_gray_jpeg(bytes),
        _ => false,
    }
}

fn normalize_decoded_cover(img: &DynamicImage, original: Vec<u8>) -> Result<Vec<u8>> {
    let (width, height) = img.dimensions();
    let needs_resize = width > MAX_COVER_ART_DIMENSION || height > MAX_COVER_ART_DIMENSION;
    let must_reencode = needs_resize || !is_flutter_safe_encoded(&original);
    if !needs_resize && !must_reencode && original.len() <= COVER_ART_REENCODE_BYTES {
        return Ok(original);
    }

    let resized;
    let target = if needs_resize {
        resized = img.resize(
            MAX_COVER_ART_DIMENSION,
            MAX_COVER_ART_DIMENSION,
            FilterType::CatmullRom,
        );
        &resized
    } else {
        img
    };

    let mut encoded = Vec::new();
    if has_transparency(target) {
        target.write_to(&mut Cursor::new(&mut encoded), ImageFormat::Png)?;
    } else {
        let mut encoder = JpegEncoder::new_with_quality(&mut encoded, NORMALIZED_JPEG_QUALITY);
        if let Some(rgb) = target.as_rgb8() {
            encoder.encode_image(rgb)?;
        } else {
            let rgb = target.to_rgb8();
            encoder.encode_image(&rgb)?;
        }
    }

    if !needs_resize && !must_reencode && encoded.len() >= original.len() {
        return Ok(original);
    }

    Ok(encoded)
}

/// Resize and re-encode oversized, non-standard, or malformed cover art bytes
/// for storage and rendering.
///
/// Well-formed Flutter-safe images already within [`MAX_COVER_ART_DIMENSION`]
/// and [`COVER_ART_REENCODE_BYTES`] are returned untouched.
pub fn normalize_cover_art_bytes(data: Vec<u8>) -> Result<Vec<u8>> {
    anyhow::ensure!(!data.is_empty(), "empty artwork");
    let img = image::load_from_memory(&data)?;
    normalize_decoded_cover(&img, data)
}

pub fn get_primary_color(x: &[u8]) -> Option<i32> {
    if x.is_empty() {
        return None;
    }
    let decoded_image = decode_image(x);
    match decoded_image {
        Ok(x) => {
            let primary_color = get_palette_rgb(&x)[0];
            Some(color_to_int(&primary_color))
        }
        Err(_) => None,
    }
}

pub fn color_to_int(color: &Color) -> i32 {
    let alpha: i32 = 0xFF;
    let r: i32 = (color.r as i32) & 0xFF;
    let g: i32 = (color.g as i32) & 0xFF;
    let b: i32 = (color.b as i32) & 0xFF;

    (alpha << 24) | (r << 16) | (g << 8) | b
}

pub fn extract_cover_art_binary<P: AsRef<Path>>(
    fsio: &FsIo,
    lib_path: Option<&Path>,
    file_path: &P,
) -> Option<CoverArt> {
    extract_cover_art_binary_checked(fsio, lib_path, file_path)
        .ok()
        .flatten()
}

/// Maximum number of directory cover lookup results kept in [`ExternalCoverCache`].
const MAX_DIR_COVER_ENTRIES: usize = 1024;
/// Maximum number of decoded external cover images kept in [`ExternalCoverCache`].
const MAX_DECODED_EXTERNAL_COVERS: usize = 64;

/// Bounded LRU map that evicts only the single least-recently-used entry at
/// capacity, avoiding full-cache clear thrashing during large library scans.
struct LruMap<K, V> {
    cap: usize,
    tick: u64,
    entries: HashMap<K, (u64, V)>,
}

impl<K: std::hash::Hash + Eq + Clone, V> LruMap<K, V> {
    fn new(cap: usize) -> Self {
        Self {
            cap,
            tick: 0,
            entries: HashMap::new(),
        }
    }

    fn next_tick(&mut self) -> u64 {
        self.tick = self.tick.wrapping_add(1);
        self.tick
    }

    fn get<Q>(&mut self, key: &Q) -> Option<&V>
    where
        K: std::borrow::Borrow<Q>,
        Q: std::hash::Hash + Eq + ?Sized,
    {
        if let Some((last_used, value)) = self.entries.get_mut(key) {
            self.tick = self.tick.wrapping_add(1);
            *last_used = self.tick;
            Some(value)
        } else {
            None
        }
    }

    fn insert(&mut self, key: K, value: V) {
        if self.cap == 0 {
            return;
        }
        let stamp = self.next_tick();
        if self.entries.len() >= self.cap
            && !self.entries.contains_key(&key)
            && let Some(evict_key) = self
                .entries
                .iter()
                .min_by_key(|(_, (last_used, _))| *last_used)
                .map(|(k, _)| k.clone())
        {
            self.entries.remove(&evict_key);
        }
        self.entries.insert(key, (stamp, value));
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Scan-scoped cache for external cover art discovery and decoding.
///
/// Caches both the highest-priority external artwork path per directory
/// (resolved via a single `read_dir` call per unique directory instead of
/// probing all 36 `EXTERNAL_COVER_NAMES` per track) and the decoded/normalized
/// [`CoverArt`] per external artwork file path so albums with many tracks
/// sharing a single `cover.jpg` decode and encode it only once.
pub struct ExternalCoverCache {
    dir_entries: Mutex<LruMap<PathBuf, Option<PathBuf>>>,
    dir_listings: Mutex<LruMap<PathBuf, Arc<Vec<::fsio::FsNode>>>>,
    decoded_covers: Mutex<LruMap<PathBuf, std::result::Result<Arc<CoverArt>, String>>>,
    cover_metadata: Mutex<LruMap<PathBuf, (String, u32, u32)>>,
}

impl Default for ExternalCoverCache {
    fn default() -> Self {
        Self::new()
    }
}

impl ExternalCoverCache {
    pub fn new() -> Self {
        Self {
            dir_entries: Mutex::new(LruMap::new(MAX_DIR_COVER_ENTRIES)),
            dir_listings: Mutex::new(LruMap::new(MAX_DIR_COVER_ENTRIES)),
            decoded_covers: Mutex::new(LruMap::new(MAX_DECODED_EXTERNAL_COVERS)),
            cover_metadata: Mutex::new(LruMap::new(MAX_DIR_COVER_ENTRIES)),
        }
    }

    pub(crate) fn get_cached_dir_listing(
        &self,
        directory: &Path,
    ) -> Option<Arc<Vec<::fsio::FsNode>>> {
        self.dir_listings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(directory)
            .cloned()
    }

    fn insert_dir_listing_inner(
        &self,
        directory: &Path,
        mut entries: Vec<::fsio::FsNode>,
    ) -> (Arc<Vec<::fsio::FsNode>>, Option<PathBuf>) {
        entries.sort_unstable_by(|a, b| a.filename.cmp(&b.filename));
        let selected = select_external_cover_from_entries(&entries);
        let shared = Arc::new(entries);
        {
            let mut dir_listings = self.dir_listings.lock().unwrap_or_else(|e| e.into_inner());
            dir_listings.insert(directory.to_path_buf(), Arc::clone(&shared));
        }
        {
            let mut dir_entries = self.dir_entries.lock().unwrap_or_else(|e| e.into_inner());
            dir_entries.insert(directory.to_path_buf(), selected.clone());
        }
        (shared, selected)
    }

    pub(crate) fn insert_dir_listing(
        &self,
        directory: &Path,
        entries: Vec<::fsio::FsNode>,
    ) -> Arc<Vec<::fsio::FsNode>> {
        self.insert_dir_listing_inner(directory, entries).0
    }

    pub(crate) fn get_cover_metadata(&self, cover_path: &Path) -> Option<(String, u32, u32)> {
        self.cover_metadata
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(cover_path)
            .cloned()
    }

    pub(crate) fn insert_cover_metadata(
        &self,
        cover_path: &Path,
        mime_type: String,
        width: u32,
        height: u32,
    ) {
        let mut cover_metadata = self
            .cover_metadata
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        cover_metadata.insert(cover_path.to_path_buf(), (mime_type, width, height));
    }

    pub fn find_in_directory(&self, fsio: &FsIo, directory: &Path) -> Result<Option<PathBuf>> {
        if let Some(cached) = self
            .dir_entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(directory)
        {
            return Ok(cached.clone());
        }
        let dir_key = directory.to_path_buf();
        if let Some(entries) = self.get_cached_dir_listing(directory) {
            let resolved = select_external_cover_from_entries(&entries);
            let mut dir_entries = self.dir_entries.lock().unwrap_or_else(|e| e.into_inner());
            dir_entries.insert(dir_key, resolved.clone());
            return Ok(resolved);
        }
        let entries = match read_dir_blocking(fsio, directory) {
            Ok(entries) => entries,
            Err(::fsio::FileIoError::PathNotFound(_)) => {
                let mut dir_entries = self.dir_entries.lock().unwrap_or_else(|e| e.into_inner());
                dir_entries.insert(dir_key, None);
                return Ok(None);
            }
            Err(::fsio::FileIoError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut dir_entries = self.dir_entries.lock().unwrap_or_else(|e| e.into_inner());
                dir_entries.insert(dir_key, None);
                return Ok(None);
            }
            Err(e) => return Err(e.into()),
        };
        Ok(self.insert_dir_listing_inner(directory, entries).1)
    }

    pub fn read_cover(&self, fsio: &FsIo, cover_path: &Path) -> Result<Arc<CoverArt>> {
        if let Some(cached) = self
            .decoded_covers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(cover_path)
        {
            return match cached {
                Ok(art) => Ok(Arc::clone(art)),
                Err(message) => Err(anyhow::anyhow!("{message}")),
            };
        }
        let cover_key = cover_path.to_path_buf();
        let result = (|| -> Result<Arc<CoverArt>> {
            let raw = fsio.read(cover_path)?;
            if let Some((mime_type, width, height)) = probe_image_metadata_bytes(&raw) {
                self.insert_cover_metadata(cover_path, mime_type, width, height);
            }
            cover_from_bytes(raw).map(Arc::new)
        })();
        let cache_entry = match &result {
            Ok(art) => Ok(Arc::clone(art)),
            Err(error) => Err(format!("{error:#}")),
        };
        let mut decoded_covers = self
            .decoded_covers
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        decoded_covers.insert(cover_key, cache_entry);
        result
    }
}

fn probe_image_metadata_bytes(bytes: &[u8]) -> Option<(String, u32, u32)> {
    let reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mime_type = reader.format()?.to_mime_type().to_owned();
    let (width, height) = reader.into_dimensions().ok()?;
    Some((mime_type, width, height))
}

/// Inspect embedded and external artwork, keeping inspection errors distinct from absence.
pub fn extract_cover_art_binary_checked<P: AsRef<Path>>(
    fsio: &FsIo,
    lib_path: Option<&Path>,
    file_path: &P,
) -> Result<Option<CoverArt>> {
    let snapshot = taglib::read_file(fsio, file_path.as_ref(), ReadFields::Pictures)?;
    if let Some(picture) = snapshot.pictures.into_iter().next() {
        return cover_from_bytes(picture.data).map(Some);
    }
    match lib_path {
        Some(root) => fallback_to_external_cover(fsio, file_path.as_ref(), root),
        None => Ok(None),
    }
}

/// Inspect embedded and external artwork using a scan-scoped [`ExternalCoverCache`]
/// to avoid redundant directory probes and external artwork decodes.
pub fn extract_cover_art_binary_checked_with_cache<P: AsRef<Path>>(
    fsio: &FsIo,
    lib_path: Option<&Path>,
    file_path: &P,
    cache: &ExternalCoverCache,
) -> Result<Option<CoverArt>> {
    let snapshot = taglib::read_file(fsio, file_path.as_ref(), ReadFields::Pictures)?;
    if let Some(picture) = snapshot.pictures.into_iter().next() {
        return cover_from_bytes(picture.data).map(Some);
    }
    match lib_path {
        Some(root) => fallback_to_external_cover_with_cache(fsio, file_path.as_ref(), root, cache),
        None => Ok(None),
    }
}

/// Inspect embedded artwork from already-read file bytes and fall back to a
/// scan-scoped [`ExternalCoverCache`] when no embedded picture is present.
pub fn extract_cover_art_from_bytes_checked_with_cache<P: AsRef<Path>>(
    fsio: &FsIo,
    lib_path: Option<&Path>,
    file_path: &P,
    bytes: Vec<u8>,
    cache: &ExternalCoverCache,
) -> Result<Option<CoverArt>> {
    let path = file_path.as_ref();
    let name = path
        .file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy();
    let snapshot = taglib::read(Cursor::new(bytes), &name, ReadFields::Pictures)
        .with_context(|| format!("reading audio metadata from {}", path.display()))?;
    if let Some(picture) = snapshot.pictures.into_iter().next() {
        return cover_from_bytes(picture.data).map(Some);
    }
    match lib_path {
        Some(root) => fallback_to_external_cover_with_cache(fsio, path, root, cache),
        None => Ok(None),
    }
}

pub async fn extract_cover_art_from_stream(
    source: impl std::io::Read + std::io::Seek + Send + 'static,
    hint: &str,
) -> Result<CoverArt> {
    let hint = hint.to_owned();
    tokio::task::spawn_blocking(move || {
        let snapshot = taglib::read(source, &hint, ReadFields::Pictures)?;
        let picture = snapshot
            .pictures
            .into_iter()
            .next()
            .context("No cover art found in stream")?;
        cover_from_bytes(picture.data)
    })
    .await
    .context("TagLib stream reader failed")?
}

/// Validate an image, normalize oversized artwork, and derive cover metadata.
pub fn cover_from_bytes(data: Vec<u8>) -> Result<CoverArt> {
    anyhow::ensure!(!data.is_empty(), "empty artwork");
    let img = image::load_from_memory(&data)?;
    let rgb = thumbnail_rgb_16(&img);
    let crc = media_crc32(&rgb, 0, 0, rgb.len());
    anyhow::ensure!(crc != 0, "invalid artwork CRC");
    let primary_color = color_to_int(&get_palette_rgb(&rgb)[0]);
    let normalized = normalize_decoded_cover(&img, data)?;
    Ok(CoverArt {
        crc: format!("{crc:08x}"),
        data: normalized,
        primary_color,
    })
}

const EXTERNAL_COVER_NAMES: &[&str] = &[
    "cover.png",
    "cover.jpg",
    "cover.jpeg",
    "folder.png",
    "folder.jpg",
    "folder.jpeg",
    "Cover.png",
    "Cover.jpg",
    "Cover.jpeg",
    "Folder.png",
    "Folder.jpg",
    "Folder.jpeg",
    "front.png",
    "front.jpg",
    "front.jpeg",
    "Front.png",
    "Front.jpg",
    "Front.jpeg",
    "albumart.png",
    "albumart.jpg",
    "albumart.jpeg",
    "AlbumArt.png",
    "AlbumArt.jpg",
    "AlbumArt.jpeg",
    "Albumart.png",
    "Albumart.jpg",
    "Albumart.jpeg",
    "coverart.png",
    "coverart.jpg",
    "coverart.jpeg",
    "CoverArt.png",
    "CoverArt.jpg",
    "CoverArt.jpeg",
    "Coverart.png",
    "Coverart.jpg",
    "Coverart.jpeg",
];

pub(crate) fn resembles_external_cover(name: &str) -> bool {
    EXTERNAL_COVER_NAMES
        .iter()
        .any(|expected| name.eq_ignore_ascii_case(expected))
}

/// Use the backend's case rules and the same order as fallback extraction.
pub fn find_external_cover_in_directory(fsio: &FsIo, directory: &Path) -> Result<Option<PathBuf>> {
    if fsio.storage() == ::fsio::StorageLocation::Local {
        let read_dir = match std::fs::read_dir(directory) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let mut files: HashMap<String, PathBuf> = HashMap::new();
        let case_insensitive = cfg!(any(target_os = "windows", target_os = "macos"));
        for entry in read_dir {
            let entry = entry?;
            let is_dir = match entry.file_type() {
                Ok(ft) if ft.is_dir() => true,
                Ok(ft) if ft.is_symlink() => {
                    std::fs::metadata(entry.path()).is_ok_and(|m| m.is_dir())
                }
                Ok(_) => false,
                Err(_) => entry.path().is_dir(),
            };
            if is_dir {
                continue;
            }
            if let Some(name) = entry.file_name().to_str() {
                let key = if case_insensitive {
                    name.to_ascii_lowercase()
                } else {
                    name.to_owned()
                };
                files.entry(key).or_insert_with(|| entry.path());
            }
        }
        for expected in EXTERNAL_COVER_NAMES {
            if case_insensitive {
                let key = expected.to_ascii_lowercase();
                if let Some(path) = files.get(&key) {
                    return Ok(Some(path.clone()));
                }
            } else if let Some(path) = files.get(*expected) {
                return Ok(Some(path.clone()));
            }
        }
        return Ok(None);
    }

    let entries = match read_dir_blocking(fsio, directory) {
        Ok(entries) => entries,
        Err(::fsio::FileIoError::PathNotFound(_)) => return Ok(None),
        Err(::fsio::FileIoError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(e) => return Err(e.into()),
    };
    Ok(select_external_cover_from_entries(&entries))
}

fn read_dir_blocking(
    fsio: &FsIo,
    directory: &Path,
) -> std::result::Result<Vec<::fsio::FsNode>, ::fsio::FileIoError> {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(|| handle.block_on(fsio.read_dir(directory)))
        }
        Ok(_) => std::thread::scope(|s| {
            s.spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(::fsio::FileIoError::Io)?
                    .block_on(fsio.read_dir(directory))
            })
            .join()
            .map_err(|_| {
                ::fsio::FileIoError::Io(std::io::Error::other("read_dir thread panicked"))
            })?
        }),
        Err(_) => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(::fsio::FileIoError::Io)?
            .block_on(fsio.read_dir(directory)),
    }
}

fn select_external_cover_from_entries(entries: &[::fsio::FsNode]) -> Option<PathBuf> {
    if cfg!(any(target_os = "windows", target_os = "macos")) {
        for expected in EXTERNAL_COVER_NAMES {
            if let Some(entry) = entries
                .iter()
                .find(|entry| !entry.is_dir && entry.filename.eq_ignore_ascii_case(expected))
            {
                return Some(entry.path.clone());
            }
        }
        None
    } else {
        let by_name: HashMap<&str, &PathBuf> = entries
            .iter()
            .filter(|entry| !entry.is_dir)
            .map(|entry| (entry.filename.as_str(), &entry.path))
            .collect();
        for expected in EXTERNAL_COVER_NAMES {
            if let Some(path) = by_name.get(expected) {
                return Some((*path).clone());
            }
        }
        None
    }
}

fn fallback_to_external_cover(
    fsio: &FsIo,
    file_path: &Path,
    lib_path: &Path,
) -> Result<Option<CoverArt>> {
    anyhow::ensure!(
        file_path.starts_with(lib_path),
        "file path is not within library"
    );

    let mut current_dir = file_path.parent().context("file has no parent directory")?;

    while current_dir.starts_with(lib_path) {
        if let Some(path) = find_external_cover_in_directory(fsio, current_dir)? {
            return Ok(Some(read_external_cover(fsio, &path)?));
        }
        let Some(parent) = current_dir.parent() else {
            break;
        };
        current_dir = parent;
    }
    Ok(None)
}

pub fn fallback_to_external_cover_with_cache(
    fsio: &FsIo,
    file_path: &Path,
    lib_path: &Path,
    cache: &ExternalCoverCache,
) -> Result<Option<CoverArt>> {
    anyhow::ensure!(
        file_path.starts_with(lib_path),
        "file path is not within library"
    );

    let mut current_dir = file_path.parent().context("file has no parent directory")?;

    while current_dir.starts_with(lib_path) {
        if let Some(path) = cache.find_in_directory(fsio, current_dir)? {
            let art = cache.read_cover(fsio, &path)?;
            return Ok(Some(CoverArt::clone(&art)));
        }
        let Some(parent) = current_dir.parent() else {
            break;
        };
        current_dir = parent;
    }
    Ok(None)
}

fn read_external_cover(fsio: &FsIo, cover_path: &Path) -> Result<CoverArt> {
    cover_from_bytes(fsio.read(cover_path)?)
}

#[cfg(test)]
mod inspection_tests {
    use super::*;
    use image::{Rgb, RgbImage, Rgba, RgbaImage};
    use std::env;
    use std::process as std_process;

    #[test]
    fn missing_or_unreadable_audio_is_an_error_not_confirmed_absence() {
        let fs = FsIo::new();
        let missing = env::temp_dir().join(format!("rune-missing-art-{}", std_process::id()));
        assert!(extract_cover_art_binary_checked(&fs, missing.parent(), &missing).is_err());
    }

    #[test]
    fn oversized_opaque_cover_is_downscaled_and_jpeg_encoded() {
        let img = RgbImage::from_fn(2048, 1536, |x, y| {
            Rgb([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8])
        });
        let mut png_bytes = Vec::new();
        DynamicImage::ImageRgb8(img)
            .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
            .unwrap();

        let cover = cover_from_bytes(png_bytes.clone()).unwrap();
        let decoded = image::load_from_memory(&cover.data).unwrap();
        assert_eq!(decoded.dimensions(), (1024, 768));
        assert!(cover.data.starts_with(&[0xFF, 0xD8]));
        assert!(cover.data.len() < png_bytes.len());
    }

    #[test]
    fn small_cover_is_preserved_untouched() {
        let img = RgbImage::from_fn(256, 256, |x, y| Rgb([x as u8, y as u8, 128]));
        let mut jpeg_bytes = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg_bytes, 85)
            .encode_image(&img)
            .unwrap();
        assert!(jpeg_bytes.len() < COVER_ART_REENCODE_BYTES);

        let cover = cover_from_bytes(jpeg_bytes.clone()).unwrap();
        assert_eq!(cover.data, jpeg_bytes);
    }

    #[test]
    fn oversized_transparent_cover_stays_png_and_downscales() {
        let img = RgbaImage::from_fn(1600, 1600, |x, y| {
            Rgba([
                (x % 256) as u8,
                (y % 256) as u8,
                200,
                if x < 800 { 128 } else { 255 },
            ])
        });
        let mut png_bytes = Vec::new();
        DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
            .unwrap();

        let cover = cover_from_bytes(png_bytes).unwrap();
        let decoded = image::load_from_memory(&cover.data).unwrap();
        assert_eq!(decoded.dimensions(), (1024, 1024));
        assert!(cover.data.starts_with(&[0x89, b'P', b'N', b'G']));
        assert!(has_transparency(&decoded));
    }

    #[test]
    fn truncated_small_jpeg_missing_eoi_is_reencoded_with_eoi() {
        let img = RgbImage::from_fn(256, 256, |x, y| Rgb([x as u8, y as u8, 128]));
        let mut jpeg_bytes = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg_bytes, 85)
            .encode_image(&img)
            .unwrap();
        assert!(jpeg_bytes.len() < COVER_ART_REENCODE_BYTES);
        assert!(jpeg_bytes.ends_with(&[0xFF, 0xD9]));

        let mut truncated = jpeg_bytes;
        truncated.truncate(truncated.len() - 2);
        assert!(!is_flutter_safe_encoded(&truncated));

        let cover = cover_from_bytes(truncated).unwrap();
        assert!(cover.data.starts_with(&[0xFF, 0xD8]));
        assert!(cover.data.ends_with(&[0xFF, 0xD9]));
        assert!(is_flutter_safe_encoded(&cover.data));
        let decoded = image::load_from_memory(&cover.data).unwrap();
        assert_eq!(decoded.dimensions(), (256, 256));
    }

    #[test]
    fn non_skia_format_small_cover_is_reencoded_to_jpeg() {
        let img = RgbImage::from_fn(64, 64, |x, y| Rgb([(x * 4) as u8, (y * 4) as u8, 96]));
        let mut bmp_bytes = Vec::new();
        DynamicImage::ImageRgb8(img)
            .write_to(&mut Cursor::new(&mut bmp_bytes), ImageFormat::Bmp)
            .unwrap();
        assert!(bmp_bytes.len() < COVER_ART_REENCODE_BYTES);
        assert!(!is_flutter_safe_encoded(&bmp_bytes));

        let cover = cover_from_bytes(bmp_bytes).unwrap();
        assert!(cover.data.starts_with(&[0xFF, 0xD8]));
        assert!(cover.data.ends_with(&[0xFF, 0xD9]));
        assert!(is_flutter_safe_encoded(&cover.data));
    }

    #[test]
    fn cmyk_jpeg_header_is_rejected_as_not_flutter_safe() {
        // Minimal synthetic JPEG header with SOF0 claiming 4 components (CMYK).
        let cmyk_jpeg = [
            0xFF, 0xD8, // SOI
            0xFF, 0xC0, 0x00, 0x14, // SOF0, len = 20
            0x08, // 8-bit precision
            0x00, 0x01, 0x00, 0x01, // 1x1
            0x04, // 4 components (CMYK)
            0x01, 0x11, 0x00, // C
            0x02, 0x11, 0x00, // M
            0x03, 0x11, 0x00, // Y
            0x04, 0x11, 0x00, // K
            0xFF, 0xDA, 0x00, 0x04, 0x00, 0x00, // SOS
            0xFF, 0xD9, // EOI
        ];
        assert!(!is_complete_rgb_or_gray_jpeg(&cmyk_jpeg));
    }

    #[tokio::test]
    async fn external_cover_cache_reuses_directory_listing_and_decoded_art() {
        let dir = env::temp_dir().join(format!("rune-ext-cover-cache-{}", std_process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let img = RgbImage::from_fn(64, 64, |x, y| Rgb([(x * 4) as u8, (y * 4) as u8, 128]));
        let mut jpeg_bytes = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg_bytes, 85)
            .encode_image(&img)
            .unwrap();
        let cover_path = dir.join("cover.jpg");
        std::fs::write(&cover_path, &jpeg_bytes).unwrap();
        std::fs::write(dir.join("folder.jpg"), &jpeg_bytes).unwrap();

        let fs = FsIo::new();
        let cache = ExternalCoverCache::new();
        let dir_for_task = dir.clone();
        let cover_path_expected = cover_path.clone();

        let (found_first, found_second, art_first, art_second) =
            tokio::task::spawn_blocking(move || {
                let first = cache.find_in_directory(&fs, &dir_for_task).unwrap();
                assert_eq!(first.as_deref(), Some(cover_path_expected.as_path()));
                let art1 = cache.read_cover(&fs, first.as_ref().unwrap()).unwrap();

                // Remove the file from disk; subsequent cache lookups must hit memory.
                std::fs::remove_file(&cover_path_expected).unwrap();
                let second = cache.find_in_directory(&fs, &dir_for_task).unwrap();
                let art2 = cache.read_cover(&fs, second.as_ref().unwrap()).unwrap();
                (first, second, art1, art2)
            })
            .await
            .unwrap();

        assert_eq!(found_first, found_second);
        assert!(Arc::ptr_eq(&art_first, &art_second));
        assert_eq!(art_first.crc, art_second.crc);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn external_cover_cache_bounds_decoded_covers() {
        let dir = env::temp_dir().join(format!("rune-ext-cover-bound-{}", std_process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let img = RgbImage::from_fn(16, 16, |x, y| Rgb([(x * 8) as u8, (y * 8) as u8, 64]));
        let mut jpeg_bytes = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg_bytes, 80)
            .encode_image(&img)
            .unwrap();

        let total = MAX_DECODED_EXTERNAL_COVERS + 16;
        let mut paths = Vec::with_capacity(total);
        for i in 0..total {
            let path = dir.join(format!("cover_{i}.jpg"));
            std::fs::write(&path, &jpeg_bytes).unwrap();
            paths.push(path);
        }

        let fs = FsIo::new();
        let cache = ExternalCoverCache::new();
        let paths_for_task = paths.clone();

        let (
            len_after_fill,
            len_after_overflow,
            art_first,
            art_first_kept,
            art_second,
            art_second_reloaded,
        ) = tokio::task::spawn_blocking(move || {
            let first = cache.read_cover(&fs, &paths_for_task[0]).unwrap();
            let second = cache.read_cover(&fs, &paths_for_task[1]).unwrap();
            for path in &paths_for_task[2..MAX_DECODED_EXTERNAL_COVERS] {
                let _ = cache.read_cover(&fs, path).unwrap();
            }
            let len_at_cap = cache
                .decoded_covers
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .len();
            // Touch entry 0 so entry 1 becomes the least recently used.
            let _ = cache.read_cover(&fs, &paths_for_task[0]).unwrap();
            // Insert one more entry; only entry 1 should be evicted.
            let _ = cache
                .read_cover(&fs, &paths_for_task[MAX_DECODED_EXTERNAL_COVERS])
                .unwrap();
            let len_after = cache
                .decoded_covers
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .len();
            let first_kept = cache.read_cover(&fs, &paths_for_task[0]).unwrap();
            let second_reloaded = cache.read_cover(&fs, &paths_for_task[1]).unwrap();
            (
                len_at_cap,
                len_after,
                first,
                first_kept,
                second,
                second_reloaded,
            )
        })
        .await
        .unwrap();

        assert_eq!(len_after_fill, MAX_DECODED_EXTERNAL_COVERS);
        assert_eq!(len_after_overflow, MAX_DECODED_EXTERNAL_COVERS);
        assert!(Arc::ptr_eq(&art_first, &art_first_kept));
        assert!(!Arc::ptr_eq(&art_second, &art_second_reloaded));
        assert_eq!(art_first.crc, art_first_kept.crc);
        assert_eq!(art_second.crc, art_second_reloaded.crc);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn thumbnail_rgb_16_matches_pixel_conversion() {
        let img = DynamicImage::ImageRgba8(RgbaImage::from_fn(64, 48, |x, y| {
            Rgba([
                (x * 4) as u8,
                (y * 5) as u8,
                ((x + y) * 2) as u8,
                if x % 2 == 0 { 255 } else { 180 },
            ])
        }));
        let resized = img.resize_exact(16, 16, FilterType::Triangle);
        let mut expected = Vec::with_capacity(16 * 16 * 3);
        for y in 0..16 {
            for x in 0..16 {
                let rgb = resized.get_pixel(x, y).0;
                expected.extend_from_slice(&rgb[..3]);
            }
        }
        assert_eq!(thumbnail_rgb_16(&img), expected);
    }

    #[test]
    fn find_external_cover_skips_dir_symlinks_and_respects_case_sensitivity() {
        let dir =
            env::temp_dir().join(format!("rune-ext-cover-symlink-case-{}", std_process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let sub = dir.join("subdir");
        std::fs::create_dir_all(&sub).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&sub, dir.join("cover.png")).unwrap();

        // COVER.PNG is not in EXTERNAL_COVER_NAMES with exact casing.
        let upper_cover = dir.join("COVER.PNG");
        std::fs::write(&upper_cover, b"dummy").unwrap();
        let fallback_jpg = dir.join("cover.jpg");
        std::fs::write(&fallback_jpg, b"dummy").unwrap();

        let fs = FsIo::new();
        let found = find_external_cover_in_directory(&fs, &dir).unwrap();
        if cfg!(any(target_os = "windows", target_os = "macos")) {
            assert_eq!(found.as_deref(), Some(upper_cover.as_path()));
        } else {
            assert_eq!(found.as_deref(), Some(fallback_jpg.as_path()));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
