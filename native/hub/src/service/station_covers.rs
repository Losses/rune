//! Deterministic generative cover art rendering and disk/memory caching for the 13
//! canonical semantic radio stations.

use std::collections::HashMap;
use std::fs;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context, Result};
use generative_art::{
    LightPosition, LightSource, Ramp, RampName, Style, WindowLight, WindowScene, render,
    seed_from_key,
};
use tokio::task;
use uuid::Uuid;

use crate::service::covers::cover_primary_color;

/// Bump when default station style parameters or rendering rules change so cached PNGs
/// regenerate cleanly without stale collisions.
pub const STATION_COVER_RENDER_VERSION: u32 = 1;

/// Default square cover dimension in pixels when callers omit an explicit size.
pub const DEFAULT_STATION_COVER_SIZE: u32 = 512;

/// Upper bound for requested station cover dimensions to avoid excessive CPU/memory use.
pub const MAX_STATION_COVER_SIZE: u32 = 2048;

/// All 13 canonical semantic station slugs in canonical order.
pub const CANONICAL_STATION_SLUGS: [&str; 13] = [
    "morning",
    "daytime",
    "evening",
    "night",
    "midnight",
    "energetic",
    "relax",
    "upbeat",
    "mellow",
    "lounge",
    "emotional",
    "dance",
    "extreme",
];

/// Map a canonical semantic station slug to its matching built-in `generative_art::RampName`.
pub fn station_ramp(slug: &str) -> Option<RampName> {
    match slug.trim().to_ascii_lowercase().as_str() {
        "morning" => Some(RampName::Dawn),
        "daytime" => Some(RampName::Day),
        "evening" => Some(RampName::Dusk),
        "night" => Some(RampName::Night),
        "midnight" => Some(RampName::Midnight),
        "energetic" => Some(RampName::Energy),
        "relax" => Some(RampName::Relax),
        "upbeat" => Some(RampName::Happy),
        "mellow" => Some(RampName::Soft),
        "lounge" => Some(RampName::Jazz),
        "emotional" => Some(RampName::Lyric),
        "dance" => Some(RampName::Dance),
        "extreme" => Some(RampName::Burn),
        _ => None,
    }
}

/// Curated default style and seed key prefix for each of the 13 canonical semantic stations,
/// following `documents/station-covers.md` (`window_light` scenes and light positions).
pub fn station_default_style(slug: &str) -> Option<(Style, &'static str)> {
    let (window, light, light_pos, slats, slat_open, softness, intensity, wind) =
        match slug.trim().to_ascii_lowercase().as_str() {
            "morning" => (
                WindowScene::Curtain,
                LightSource::LowSun,
                LightPosition::LowLeft,
                0.45,
                0.70,
                0.55,
                0.55,
                0.25,
            ),
            "daytime" => (
                WindowScene::Cross,
                LightSource::HighSun,
                LightPosition::High,
                0.50,
                0.75,
                0.40,
                0.70,
                0.30,
            ),
            "evening" => (
                WindowScene::Blinds,
                LightSource::LowSun,
                LightPosition::LowRight,
                0.55,
                0.55,
                0.55,
                0.50,
                0.25,
            ),
            "night" => (
                WindowScene::Rain,
                LightSource::Lamp,
                LightPosition::Below,
                0.45,
                0.40,
                0.65,
                0.35,
                0.20,
            ),
            "midnight" => (
                WindowScene::Round,
                LightSource::Moon,
                LightPosition::Top,
                0.40,
                0.35,
                0.70,
                0.30,
                0.20,
            ),
            "energetic" => (
                WindowScene::Leaves,
                LightSource::Sun,
                LightPosition::Anywhere,
                0.70,
                0.75,
                0.25,
                0.85,
                0.75,
            ),
            "relax" => (
                WindowScene::Pool,
                LightSource::Sun,
                LightPosition::Anywhere,
                0.35,
                0.65,
                0.75,
                0.35,
                0.20,
            ),
            "upbeat" => (
                WindowScene::StainedGlass,
                LightSource::Sun,
                LightPosition::Anywhere,
                0.75,
                0.85,
                0.30,
                0.75,
                0.45,
            ),
            "mellow" => (
                WindowScene::Shoji,
                LightSource::Sun,
                LightPosition::Anywhere,
                0.40,
                0.55,
                0.80,
                0.35,
                0.20,
            ),
            "lounge" => (
                WindowScene::Shutters,
                LightSource::Sun,
                LightPosition::Anywhere,
                0.55,
                0.50,
                0.60,
                0.45,
                0.25,
            ),
            "emotional" => (
                WindowScene::Arch,
                LightSource::Sun,
                LightPosition::Anywhere,
                0.45,
                0.45,
                0.70,
                0.45,
                0.30,
            ),
            "dance" => (
                WindowScene::GlassBlock,
                LightSource::Sun,
                LightPosition::Anywhere,
                0.85,
                0.80,
                0.20,
                0.85,
                0.55,
            ),
            "extreme" => (
                WindowScene::Bands,
                LightSource::Sun,
                LightPosition::Anywhere,
                0.80,
                0.65,
                0.15,
                0.95,
                0.85,
            ),
            _ => return None,
        };

    Some((
        Style::WindowLight(WindowLight {
            window,
            light,
            light_pos,
            slats,
            slat_open,
            softness,
            intensity,
            wind,
        }),
        "blinds",
    ))
}

/// Parameters identifying a single deterministic station cover render.
#[derive(Clone, Debug)]
pub struct StationCoverRequest {
    pub slug: String,
    pub size: u32,
    pub variant: u32,
    pub style_override: Option<Style>,
}

impl StationCoverRequest {
    /// Build a default request for a canonical station slug at `size` pixels (variant `1`).
    pub fn for_station(slug: impl Into<String>, size: u32) -> Self {
        Self {
            slug: slug.into(),
            size,
            variant: 1,
            style_override: None,
        }
    }

    fn normalized_size(&self) -> u32 {
        if self.size == 0 {
            DEFAULT_STATION_COVER_SIZE
        } else {
            self.size.min(MAX_STATION_COVER_SIZE)
        }
    }

    fn normalized_variant(&self) -> u32 {
        self.variant.max(1)
    }
}

/// Returns `true` when `file_name` matches the deterministic PNG naming convention produced by
/// [`StationCoverCache`] (`<canonical_slug>-v<version>-<size>-<variant>-<16hex>.png`) with no
/// path separators or traversal segments.
pub fn is_station_cover_filename(file_name: &str) -> bool {
    if file_name.contains('/') || file_name.contains('\\') || file_name.contains("..") {
        return false;
    }
    let Some(stem) = file_name.strip_suffix(".png") else {
        return false;
    };
    let Some((slug, rest)) = stem.split_once("-v") else {
        return false;
    };
    if !CANONICAL_STATION_SLUGS.contains(&slug) {
        return false;
    }
    let mut parts = rest.split('-');
    let (Some(ver), Some(size), Some(variant), Some(hex), None) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return false;
    };
    ver.parse::<u32>().is_ok()
        && size.parse::<u32>().is_ok()
        && variant.parse::<u32>().is_ok()
        && hex.len() == 16
        && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Two-tier (in-memory + on-disk PNG) deterministic cache for generative station covers.
///
/// Repeated requests for the same `(slug, size, variant, style, version)` return the cached
/// file path immediately without re-running CPU art generation.
pub struct StationCoverCache {
    root: PathBuf,
    memory: Mutex<HashMap<String, PathBuf>>,
    renders: AtomicUsize,
}

impl StationCoverCache {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            memory: Mutex::new(HashMap::new()),
            renders: AtomicUsize::new(0),
        }
    }

    /// Number of CPU renders executed by this cache instance (useful for diagnostics and tests).
    pub fn render_count(&self) -> usize {
        self.renders.load(Ordering::SeqCst)
    }

    /// Deterministic cache key and PNG path for `request`, or `None` if `slug` is not one of
    /// the 13 canonical semantic stations.
    pub fn resolve_cache_key(
        &self,
        request: &StationCoverRequest,
    ) -> Result<Option<(String, PathBuf)>> {
        let slug = request.slug.trim().to_ascii_lowercase();
        let Some(ramp_name) = station_ramp(&slug) else {
            return Ok(None);
        };
        let Some((default_style, default_key)) = station_default_style(&slug) else {
            return Ok(None);
        };
        let style = request.style_override.clone().unwrap_or(default_style);
        let style_json = serde_json::to_string(&style)?;
        let ramp_json = serde_json::to_string(&ramp_name)?;
        let size = request.normalized_size();
        let variant = request.normalized_variant();

        let mut hasher = blake3::Hasher::new();
        hasher.update(&STATION_COVER_RENDER_VERSION.to_le_bytes());
        hasher.update(slug.as_bytes());
        hasher.update(b"|");
        hasher.update(default_key.as_bytes());
        hasher.update(b"|");
        hasher.update(&size.to_le_bytes());
        hasher.update(&variant.to_le_bytes());
        hasher.update(ramp_json.as_bytes());
        hasher.update(style_json.as_bytes());
        let digest = hasher.finalize().to_hex();
        let short_hex = &digest.as_str()[..16];

        let cache_key =
            format!("{slug}-v{STATION_COVER_RENDER_VERSION}-{size}-{variant}-{short_hex}");
        let path = self.root.join(format!("{cache_key}.png"));
        Ok(Some((cache_key, path)))
    }

    /// Synchronously return the cached PNG path for `request`, rendering and atomically persisting
    /// it on cache miss. Returns `Ok(None)` for unknown station slugs.
    pub fn get_or_render_sync(&self, request: &StationCoverRequest) -> Result<Option<PathBuf>> {
        let slug = request.slug.trim().to_ascii_lowercase();
        let Some(ramp_name) = station_ramp(&slug) else {
            return Ok(None);
        };
        let Some((default_style, style_key)) = station_default_style(&slug) else {
            return Ok(None);
        };
        let Some((cache_key, path)) = self.resolve_cache_key(request)? else {
            return Ok(None);
        };

        // Fast path 1: in-memory hit (verify file still exists on disk).
        if let Some(cached) = self
            .memory
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&cache_key)
            .cloned()
            && is_non_empty_file(&cached)
        {
            return Ok(Some(cached));
        }

        // Fast path 2: on-disk cache hit across app restarts.
        if is_non_empty_file(&path) {
            self.memory
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(cache_key, path.clone());
            return Ok(Some(path));
        }

        // Cache miss: render deterministically on CPU and persist atomically.
        let style = request.style_override.clone().unwrap_or(default_style);
        let size = request.normalized_size();
        let variant = request.normalized_variant();
        let seed_key = format!("{style_key}/{slug}/{variant}");
        let seed = seed_from_key(&seed_key);
        let ramp = Ramp::named(ramp_name);
        let cover = render(&style, &ramp, seed, size);
        self.renders.fetch_add(1, Ordering::SeqCst);

        write_cover_png_atomic(&self.root, &path, cover.width, cover.height, &cover.rgba)?;

        self.memory
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(cache_key, path.clone());
        Ok(Some(path))
    }

    /// Async wrapper running CPU rendering off the Tokio async runtime.
    pub async fn get_or_render(
        self: &Arc<Self>,
        request: StationCoverRequest,
    ) -> Result<Option<PathBuf>> {
        let cache = Arc::clone(self);
        task::spawn_blocking(move || cache.get_or_render_sync(&request))
            .await
            .context("Station cover render worker failed")?
    }

    /// Return the cached primary color for a station cover, rendering and caching the cover
    /// first if needed.
    pub async fn station_cover_primary_color(
        self: &Arc<Self>,
        request: StationCoverRequest,
    ) -> Result<Option<i32>> {
        let Some(path) = self.get_or_render(request).await? else {
            return Ok(None);
        };
        let Some(path_str) = path.to_str() else {
            return Ok(None);
        };
        Ok(cover_primary_color(path_str).await)
    }
}

fn is_non_empty_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() > 0)
}

fn write_cover_png_atomic(
    root: &Path,
    target: &Path,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<()> {
    fs::create_dir_all(root)?;
    let temporary = target.with_extension(format!("{}.tmp", Uuid::new_v4().simple()));
    let write_result = (|| -> Result<()> {
        let file = fs::File::create(&temporary)?;
        let writer = BufWriter::new(file);
        let mut encoder = png::Encoder::new(writer, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut png_writer = encoder.write_header()?;
        png_writer.write_image_data(rgba)?;
        png_writer.finish()?;
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    if let Err(error) = fs::rename(&temporary, target) {
        let _ = fs::remove_file(&temporary);
        if is_non_empty_file(target) {
            return Ok(());
        }
        return Err(error.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fs;
    use std::path::Path;
    use std::sync::Arc;

    use anyhow::Result;
    use tempfile::TempDir;
    use uuid::Uuid;

    use super::{
        CANONICAL_STATION_SLUGS, StationCoverCache, StationCoverRequest, is_station_cover_filename,
        station_default_style, station_ramp,
    };

    #[test]
    fn all_13_canonical_stations_map_to_distinct_ramps_and_render_pngs() -> Result<()> {
        let dir = TempDir::new()?;
        let cache = StationCoverCache::new(dir.path().to_path_buf());
        let mut seen_ramps = std::collections::HashSet::new();

        for slug in CANONICAL_STATION_SLUGS {
            let ramp = station_ramp(slug).expect("canonical station must map to a ramp");
            assert!(
                seen_ramps.insert(ramp),
                "duplicate ramp for station '{slug}'"
            );
            assert!(station_default_style(slug).is_some());

            let path = cache
                .get_or_render_sync(&StationCoverRequest::for_station(slug, 64))?
                .expect("canonical station must render");
            let bytes = fs::read(&path)?;
            assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        }
        assert_eq!(cache.render_count(), 13);
        Ok(())
    }

    #[tokio::test]
    async fn deterministic_station_cover_hits_memory_and_disk_cache() -> Result<()> {
        let dir = TempDir::new()?;
        let cache = Arc::new(StationCoverCache::new(dir.path().to_path_buf()));
        let req = StationCoverRequest::for_station("night", 96);

        // Cold render
        let first_path = cache
            .get_or_render(req.clone())
            .await?
            .expect("night station cover");
        assert_eq!(cache.render_count(), 1);
        let first_bytes = fs::read(&first_path)?;

        // Repeated request hits memory cache without re-rendering
        let second_path = cache
            .get_or_render(req.clone())
            .await?
            .expect("night station cover");
        assert_eq!(first_path, second_path);
        assert_eq!(cache.render_count(), 1);

        // Fresh cache instance on same disk folder hits disk cache (0 CPU renders)
        let restarted_cache = Arc::new(StationCoverCache::new(dir.path().to_path_buf()));
        let third_path = restarted_cache
            .get_or_render(req.clone())
            .await?
            .expect("night station cover from disk");
        assert_eq!(third_path, first_path);
        assert_eq!(restarted_cache.render_count(), 0);
        assert_eq!(fs::read(&third_path)?, first_bytes);

        // Different size or variant produces distinct deterministic cache entries
        let bigger_path = cache
            .get_or_render(StationCoverRequest::for_station("night", 128))
            .await?
            .expect("night 128px cover");
        assert_ne!(bigger_path, first_path);
        assert_eq!(cache.render_count(), 2);

        // Primary color extraction works on the cached PNG
        let color = restarted_cache.station_cover_primary_color(req).await?;
        assert!(color.is_some());

        // Unknown station returns None cleanly
        assert!(
            cache
                .get_or_render(StationCoverRequest::for_station("nonexistent", 64))
                .await?
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn validates_station_cover_filenames() {
        assert!(is_station_cover_filename(
            "morning-v1-512-1-0123456789abcdef.png"
        ));
        assert!(is_station_cover_filename(
            "extreme-v2-256-3-fedcba9876543210.png"
        ));
        assert!(!is_station_cover_filename(
            "../morning-v1-512-1-0123456789abcdef.png"
        ));
        assert!(!is_station_cover_filename(
            "unknown-v1-512-1-0123456789abcdef.png"
        ));
        assert!(!is_station_cover_filename(
            "morning-v1-512-1-0123456789abcdef.jpg"
        ));
        assert!(!is_station_cover_filename("morning-v1-512-1-short.png"));
    }

    #[tokio::test]
    async fn live_inject_cover_art_map_serves_cached_station_png() -> Result<()> {
        use crate::messages::{Collection, CollectionType, MixQuery};
        use crate::utils::{CollectionCoverOptions, inject_cover_art_map};
        use ::database::connection::RecommendationDbConnection;
        use ::fsio::FsIo;
        use sea_orm::Database;

        let dir = tempfile::tempdir()?;
        let cache = Arc::new(StationCoverCache::new(dir.path().to_path_buf()));
        let main_db = Database::connect("sqlite::memory:").await?;
        let recommend_db = Arc::new(RecommendationDbConnection::new());
        let fsio = FsIo::new();
        let library_id = Uuid::new_v4();

        let station_mix = Collection {
            id: 42,
            name: "\u{200B}Evening".to_owned(),
            queries: vec![
                MixQuery {
                    operator: "lib::all".to_owned(),
                    parameter: "true".to_owned(),
                },
                MixQuery {
                    operator: "pipe::limit".to_owned(),
                    parameter: "50".to_owned(),
                },
                MixQuery {
                    operator: "pipe::station".to_owned(),
                    parameter: "evening".to_owned(),
                },
            ],
            collection_type: CollectionType::Mix,
            cover_art_map: HashMap::new(),
            readonly: true,
        };

        let first = inject_cover_art_map(
            &fsio,
            &main_db,
            Arc::clone(&recommend_db),
            station_mix.clone(),
            None,
            CollectionCoverOptions {
                bake: true,
                library_id,
                session: None,
                playback_queue: &[],
                station_covers: Some(&cache),
            },
        )
        .await?;

        let cover_path = first
            .cover_art_map
            .get(&0)
            .expect("station mix must receive a deterministic cover path");
        assert!(Path::new(cover_path).is_file());
        let file_name = Path::new(cover_path)
            .file_name()
            .and_then(|n| n.to_str())
            .expect("cover filename");
        assert!(is_station_cover_filename(file_name));
        assert_eq!(cache.render_count(), 1);

        // Second call serves from cache with zero additional renders.
        let second = inject_cover_art_map(
            &fsio,
            &main_db,
            recommend_db,
            station_mix,
            None,
            CollectionCoverOptions {
                bake: true,
                library_id,
                session: None,
                playback_queue: &[],
                station_covers: Some(&cache),
            },
        )
        .await?;
        assert_eq!(second.cover_art_map.get(&0), Some(cover_path));
        assert_eq!(cache.render_count(), 1);
        Ok(())
    }
}
