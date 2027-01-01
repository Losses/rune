use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use log::{error, warn};

use ::database::{
    connection::MainDbConnection, playing_item::dispatcher::PlayingItemActionDispatcher,
};
use ::fsio::FsIo;
use ::lyric::{
    lrc::parse_lrc, parser::parse_audio_lyrics, srt::parse_srt, ttml::parse_ttml, types::LyricFile,
    vtt::parse_vtt,
};
use ::metadata::{
    reader::extract_lyrics,
    taglib::{self, ReadFields, Snapshot},
};

use crate::{
    Session, Signal, TypedRequest,
    handlers::playback::{
        ItemRoutingParams, item_service_binding, item_service_slots, local_item_library,
        playing_item_from_request, reject_remote_independent_item,
    },
    library_pool::LibraryHandle,
    messages::*,
    node::NodeContext,
    request_error::{ExpectedRequestError, classify},
    rpc::{Slot, TargetRequest},
    service::{
        ServiceBinding,
        lrclib::{self, SongQuery},
    },
    utils::{GlobalParams, ParamsExtractor, require_library},
};

impl ParamsExtractor for GetLyricByTrackIdRequest {
    type Params = ItemRoutingParams;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        (
            all_params.library.clone(),
            all_params.node.clone(),
            all_params.library_pool.clone(),
        )
    }
}

impl Signal for GetLyricByTrackIdRequest {
    type Params = ItemRoutingParams;
    type Response = GetLyricByTrackIdResponse;

    async fn handle(
        &self,
        (library, node, pool): Self::Params,
        session: Option<Session>,
        dart_signal: &Self,
    ) -> Result<Option<Self::Response>> {
        let Some(item) = &dart_signal.item else {
            require_library(library)?;
            return Ok(None);
        };
        reject_remote_independent_item(session.as_ref(), item)?;
        // A streaming library's item is answered as its library declares for its items,
        // whichever library is open: by that library's binding, online via LRCLIB, or as
        // unsupported.
        if let Some(slots) = item_service_slots(&node, library.as_ref(), item)? {
            let mut slot = GetLyricByTrackIdRequest::slot(&slots);
            let mut binding = None;
            if matches!(slot, Slot::Translate | Slot::Native) {
                let resolved = item_service_binding(&node, library.as_ref(), item)
                    .await?
                    .context("Streaming library is not available")?;
                // Re-evaluate against the resolved binding's dynamic item slots so unopened
                // capability-driven bindings (e.g. remote streaming services without native
                // lyrics) honor online lyrics promotion consistently with item capabilities.
                slot = GetLyricByTrackIdRequest::slot(
                    &resolved.item_slots(node.online_lyrics.allowed()),
                );
                binding = Some(resolved);
            }
            return match slot {
                Slot::Translate => {
                    let binding = binding.context("Streaming library is not available")?;
                    match binding
                        .translate_get_lyric_by_track_id_request(dart_signal)
                        .await
                    {
                        Ok(Some(mut response)) => {
                            if response.lines.is_empty() && node.online_lyrics.allowed() {
                                response.lines =
                                    online_lyrics_for_service(&node, binding.as_ref(), item).await;
                            }
                            Ok(Some(response))
                        }
                        Ok(None) => Ok(None),
                        Err(err)
                            if node.online_lyrics.allowed()
                                && classify(&err) == RequestErrorKind::Unavailable =>
                        {
                            let lines =
                                online_lyrics_for_service(&node, binding.as_ref(), item).await;
                            if !lines.is_empty() {
                                return Ok(Some(GetLyricByTrackIdResponse {
                                    call_id: None,
                                    item: item.clone(),
                                    lines,
                                }));
                            }
                            Err(err)
                        }
                        Err(err) => Err(err),
                    }
                }
                Slot::Native => {
                    let binding = binding.context("Streaming library is not available")?;
                    let lines = online_lyrics_for_service(&node, binding.as_ref(), item).await;
                    Ok(Some(GetLyricByTrackIdResponse {
                        call_id: None,
                        item: item.clone(),
                        lines,
                    }))
                }
                Slot::Unsupported { reason } => Err(ExpectedRequestError::Unsupported {
                    request: GetLyricByTrackIdRequest::wire_name(),
                    reason,
                }
                .into()),
                Slot::Forward => {
                    anyhow::bail!("A streaming library does not forward lyrics requests")
                }
            };
        }
        let library = local_item_library(library, &pool, item).await?;
        let fsio = &library.fsio;
        let media_root = &library.media_root;
        let main_db = &library.main_db;

        let lines = match load_local_lyrics(fsio, media_root, main_db, item, &library).await {
            Ok(LocalLyrics::Own(lines)) => lines,
            Ok(LocalLyrics::Missing(Some(query))) if node.online_lyrics.allowed() => {
                online_lyrics_for_query(&node, &query).await
            }
            Ok(LocalLyrics::Missing(_)) => Vec::new(),
            Err(err) => {
                error!("Unable to load lyric: item={item:#?}: {err:#}");
                Vec::new()
            }
        };

        Ok(Some(GetLyricByTrackIdResponse {
            call_id: None,
            item: item.clone(),
            lines,
        }))
    }
}

impl ParamsExtractor for GetOnlineLyricsRequest {
    type Params = Arc<NodeContext>;

    fn extract_params(&self, params: &GlobalParams) -> Self::Params {
        params.node.clone()
    }
}

impl Signal for GetOnlineLyricsRequest {
    type Params = Arc<NodeContext>;
    type Response = GetOnlineLyricsResponse;

    async fn handle(
        &self,
        node: Self::Params,
        _: Option<Session>,
        _: &Self,
    ) -> Result<Option<Self::Response>> {
        let stats = node.online_lyrics.cache_stats().await;
        Ok(Some(GetOnlineLyricsResponse {
            enabled: node.online_lyrics.allowed(),
            cached_tracks: stats.cached_tracks,
            cache_entries: stats.cache_entries,
            cache_size_bytes: stats.cache_size_bytes,
            call_id: None,
        }))
    }
}

impl ParamsExtractor for SetOnlineLyricsRequest {
    type Params = Arc<NodeContext>;

    fn extract_params(&self, params: &GlobalParams) -> Self::Params {
        params.node.clone()
    }
}

impl Signal for SetOnlineLyricsRequest {
    type Params = Arc<NodeContext>;
    type Response = SetOnlineLyricsResponse;

    /// Keeps whether this device may look lyrics up online when a track has none of its own,
    /// refreshes item capabilities, and notifies open UI views.
    async fn handle(
        &self,
        node: Self::Params,
        _: Option<Session>,
        request: &Self,
    ) -> Result<Option<Self::Response>> {
        if request.clear_cache && !request.enabled {
            node.reset_online_lyrics().await?;
            return Ok(Some(SetOnlineLyricsResponse { call_id: None }));
        }
        let _guard = node.online_lyrics_update.lock().await;
        if request.clear_cache {
            let clear_result = node.online_lyrics.clear_cache().await;
            let stats = match &clear_result {
                Ok(stats) => *stats,
                Err(_) => node.online_lyrics.cache_stats().await,
            };
            node.gui_broadcaster
                .broadcast(&OnlineLyricsSettingsUpdated {
                    enabled: node.online_lyrics.allowed(),
                    cached_tracks: stats.cached_tracks,
                    cache_entries: stats.cache_entries,
                    cache_size_bytes: stats.cache_size_bytes,
                    cache_generation: node.online_lyrics.cache_generation(),
                });
            clear_result?;
        }
        let enabled = request.enabled;
        node.online_lyrics.persist_allowed(enabled).await?;
        node.item_capabilities_changed();
        let stats = node.online_lyrics.cache_stats().await;
        node.gui_broadcaster
            .broadcast(&OnlineLyricsSettingsUpdated {
                enabled,
                cached_tracks: stats.cached_tracks,
                cache_entries: stats.cache_entries,
                cache_size_bytes: stats.cache_size_bytes,
                cache_generation: node.online_lyrics.cache_generation(),
            });
        Ok(Some(SetOnlineLyricsResponse { call_id: None }))
    }
}

impl ParamsExtractor for ClearOnlineLyricsCacheRequest {
    type Params = Arc<NodeContext>;

    fn extract_params(&self, params: &GlobalParams) -> Self::Params {
        params.node.clone()
    }
}

impl Signal for ClearOnlineLyricsCacheRequest {
    type Params = Arc<NodeContext>;
    type Response = ClearOnlineLyricsCacheResponse;

    /// Removes cached online lyrics on disk and in memory while preserving user consent.
    async fn handle(
        &self,
        node: Self::Params,
        _: Option<Session>,
        _: &Self,
    ) -> Result<Option<Self::Response>> {
        let _guard = node.online_lyrics_update.lock().await;
        let before_enabled = node.online_lyrics.allowed();
        let clear_result = node.online_lyrics.clear_cache().await;
        let stats = match &clear_result {
            Ok(stats) => *stats,
            Err(_) => node.online_lyrics.cache_stats().await,
        };
        let enabled = node.online_lyrics.allowed();
        if enabled != before_enabled {
            node.item_capabilities_changed();
        }
        node.gui_broadcaster
            .broadcast(&OnlineLyricsSettingsUpdated {
                enabled,
                cached_tracks: stats.cached_tracks,
                cache_entries: stats.cache_entries,
                cache_size_bytes: stats.cache_size_bytes,
                cache_generation: node.online_lyrics.cache_generation(),
            });
        let stats = clear_result?;
        Ok(Some(ClearOnlineLyricsCacheResponse {
            enabled,
            cached_tracks: stats.cached_tracks,
            cache_entries: stats.cache_entries,
            cache_size_bytes: stats.cache_size_bytes,
            call_id: None,
        }))
    }
}

async fn online_lyrics_for_query(node: &NodeContext, query: &SongQuery) -> Vec<LyricContentLine> {
    node.online_lyrics
        .lyrics_of(query)
        .await
        .map(|lyrics| lrclib::lines(&lyrics))
        .unwrap_or_default()
}

async fn online_lyrics_for_service(
    node: &NodeContext,
    binding: &dyn ServiceBinding,
    item: &PlayingItemRef,
) -> Vec<LyricContentLine> {
    let PlayingItemRef::LibraryTrack { track, .. } = item else {
        return Vec::new();
    };
    let query = match binding.lyric_query(track).await {
        Ok(Some(query)) => query,
        Ok(None) => return Vec::new(),
        Err(error) => {
            warn!("Lyrics were not looked up, as the song could not be read: {error:#}");
            return Vec::new();
        }
    };
    online_lyrics_for_query(node, &query).await
}

enum LocalLyrics {
    Own(Vec<LyricContentLine>),
    /// Loading succeeded without finding the track's own lyrics; carries the raw tag query when
    /// the file's own tags are sufficient for an online lookup.
    Missing(Option<SongQuery>),
}

/// Builds an LRCLIB query strictly from the audio file's own raw tags and stream duration, never
/// from directory names, filename stems, or scanner placeholders.
fn song_query_from_snapshot(snapshot: &Snapshot) -> Option<SongQuery> {
    fn first_tag(snapshot: &Snapshot, keys: &[&str]) -> Option<String> {
        keys.iter().find_map(|key| {
            snapshot.tags.get(*key)?.iter().find_map(|value| {
                let trimmed = value.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_owned())
            })
        })
    }

    fn joined_tag(snapshot: &Snapshot, keys: &[&str]) -> Option<String> {
        keys.iter().find_map(|key| {
            let values: Vec<&str> = snapshot
                .tags
                .get(*key)?
                .iter()
                .map(|value| value.trim())
                .filter(|value| !value.is_empty())
                .collect();
            (!values.is_empty()).then(|| values.join(", "))
        })
    }

    // TagLib's property map normalizes these fields to uppercase standard keys across formats.
    let title = first_tag(snapshot, &["TITLE"])?;
    let artist = joined_tag(snapshot, &["ARTIST"])?;
    let album = first_tag(snapshot, &["ALBUM"]);
    let duration = snapshot
        .duration_ms
        .filter(|&ms| ms > 0)
        .map(Duration::from_millis);
    Some(SongQuery {
        title,
        artist,
        album,
        duration,
    })
}

async fn load_local_lyrics(
    fsio: &FsIo,
    media_root: &String,
    main_db: &MainDbConnection,
    item: &PlayingItemRef,
    library: &LibraryHandle,
) -> Result<LocalLyrics> {
    let parsed_item = playing_item_from_request(item.clone(), Some(library)).await?;
    let dispatcher = PlayingItemActionDispatcher::new();

    let paths = dispatcher
        .get_file_path(fsio, media_root, main_db, [parsed_item.clone()].as_ref())
        .await?;

    let Some(path) = paths.get(&parsed_item) else {
        return Ok(LocalLyrics::Missing(None));
    };

    // Reading raw tags, embedded lyrics, and the sidecar search are synchronous filesystem
    // work: on OpenDAL backends they block the calling thread on a runtime, which must not be
    // an async worker, so all run on one blocking worker in a single pass.
    let worker_fsio = fsio.clone();
    let worker_path = path.to_path_buf();
    tokio::task::spawn_blocking(move || -> Result<LocalLyrics> {
        let snapshot = match taglib::read_file(&worker_fsio, &worker_path, ReadFields::Tags) {
            Ok(snapshot) => Some(snapshot),
            Err(err) => {
                error!("Unable to read embedded lyric: path={worker_path:?}: {err:#}");
                None
            }
        };

        let embedded = snapshot
            .as_ref()
            .and_then(|snapshot| extract_lyrics(&snapshot.tags));
        let has_embedded = embedded.is_some();
        if let Some(content) = embedded {
            match parse_embedded_lyric(&content) {
                Ok(file) if !file.lyrics.is_empty() => {
                    return Ok(LocalLyrics::Own(content_lines(file)));
                }
                Ok(_) => {
                    warn!("Embedded lyric has no timed lines, falling back: path={worker_path:?}")
                }
                Err(err) => {
                    warn!(
                        "Unable to parse embedded lyric, falling back: path={worker_path:?}: {err:#}"
                    )
                }
            }
        }

        match parse_audio_lyrics(&worker_fsio, worker_path) {
            Some(Ok(file)) => Ok(LocalLyrics::Own(content_lines(file))),
            Some(Err(err)) => Err(err.context("Unable to parse sidecar lyric")),
            // When the file carries its own embedded lyrics tag (even untimed or malformed), do
            // not overwrite it with LRCLIB once no local sidecar was found.
            None if has_embedded => Ok(LocalLyrics::Missing(None)),
            None => Ok(LocalLyrics::Missing(
                snapshot.as_ref().and_then(song_query_from_snapshot),
            )),
        }
    })
    .await?
}

fn content_lines(lyric: LyricFile) -> Vec<LyricContentLine> {
    lyric
        .lyrics
        .into_iter()
        .map(|x| {
            // A line without word timing is one section as long as the line
            let word_time_tags = if x.word_time_tags.is_empty() && !x.text.is_empty() {
                vec![(x.start_time, x.end_time, x.text)]
            } else {
                x.word_time_tags
            };

            LyricContentLine {
                start_time: x.start_time.into(),
                end_time: x.end_time.into(),
                sections: word_time_tags
                    .into_iter()
                    .map(|tag| LyricContentLineSection {
                        start_time: tag.0.into(),
                        end_time: tag.1.into(),
                        content: tag.2,
                    })
                    .collect(),
            }
        })
        .collect()
}

fn parse_embedded_lyric(content: &str) -> Result<LyricFile> {
    let content = content.trim_start_matches('\u{feff}');
    let trimmed = content.trim_start();

    // LRC lines start with `[`, so anything starting with markup is TTML
    if trimmed.starts_with('<') {
        parse_ttml(content)
    } else if trimmed.starts_with("WEBVTT") {
        parse_vtt(trimmed)
    } else if looks_like_srt(trimmed) {
        parse_srt(trimmed)
    } else {
        parse_lrc(content)
    }
}

fn looks_like_srt(content: &str) -> bool {
    let mut lines = content.lines();
    let first = lines.next().map(str::trim).unwrap_or_default();
    let second = lines.next().map(str::trim).unwrap_or_default();
    !first.is_empty()
        && first.chars().all(|c| c.is_ascii_digit())
        && second.contains("-->")
        && second.contains(',')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_untimed_words_become_one_section() {
        let lyric = parse_ttml(
            r#"<tt><body><div><p begin="00:01.000" end="00:02.000">Hello</p></div></body></tt>"#,
        )
        .unwrap();
        let lines = content_lines(lyric);
        assert_eq!(lines.len(), 1);
        let sections = &lines[0].sections;
        assert_eq!(sections.len(), 1);
        assert_eq!(
            (
                sections[0].start_time,
                sections[0].end_time,
                sections[0].content.as_str()
            ),
            (1000, 2000, "Hello")
        );
    }
}
