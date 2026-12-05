use std::io::Cursor;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, GenericImageView, ImageBuffer, ImageFormat, Pixel};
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
    // Resize the image to 16x16 pixels
    let resized = img.resize_exact(16, 16, FilterType::Lanczos3);

    // Create a new RGB image buffer
    let mut rgb_image = ImageBuffer::new(16, 16);

    // Copy the resized image into the RGB buffer
    for (x, y, pixel) in resized.pixels() {
        let rgb = pixel.to_rgb();
        rgb_image.put_pixel(x, y, rgb);
    }

    // Convert the RGB image into a flat RGB sequence
    rgb_image.into_raw()
}

fn decode_image(image_data: &[u8]) -> Result<Vec<u8>> {
    let img = image::load_from_memory(image_data)?;
    Ok(thumbnail_rgb_16(&img))
}

fn has_transparency(img: &DynamicImage) -> bool {
    if !img.color().has_alpha() {
        return false;
    }
    img.to_rgba8().pixels().any(|p| p[3] < 255)
}

fn normalize_decoded_cover(img: &DynamicImage, original: Vec<u8>) -> Result<Vec<u8>> {
    let (width, height) = img.dimensions();
    let needs_resize = width > MAX_COVER_ART_DIMENSION || height > MAX_COVER_ART_DIMENSION;
    if !needs_resize && original.len() <= COVER_ART_REENCODE_BYTES {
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
        let rgb = target.to_rgb8();
        let mut encoder = JpegEncoder::new_with_quality(&mut encoded, NORMALIZED_JPEG_QUALITY);
        encoder.encode_image(&rgb)?;
    }

    if !needs_resize && encoded.len() >= original.len() {
        return Ok(original);
    }

    Ok(encoded)
}

/// Resize and re-encode oversized cover art bytes for storage and rendering.
///
/// Images already within [`MAX_COVER_ART_DIMENSION`] and
/// [`COVER_ART_REENCODE_BYTES`] are returned untouched.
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

pub async fn extract_cover_art_from_stream(
    source: impl std::io::Read + std::io::Seek + Send + 'static,
    hint: &str,
) -> Result<CoverArt> {
    let hint = hint.to_owned();
    let snapshot =
        tokio::task::spawn_blocking(move || taglib::read(source, &hint, ReadFields::Pictures))
            .await
            .context("TagLib stream reader failed")??;
    let picture = snapshot
        .pictures
        .into_iter()
        .next()
        .context("No cover art found in stream")?;
    cover_from_bytes(picture.data)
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
    for name in EXTERNAL_COVER_NAMES {
        let path = directory.join(name);
        if fsio.exists(&path)? {
            return Ok(Some(path));
        }
    }
    Ok(None)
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
}
