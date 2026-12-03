//! Text export of Apple Music collections, before the songs lose their Apple identities.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::time::Duration;

use anyhow::Result;

use super::{
    CollectionRead, Listed, RUNE_PAGE_STEP, apple_song, collection_songs,
    mix_collections::mix_queries, mix_item_tracks, mix_query_page, rune_playlist_target,
    rune_songs, song_has_cover,
};
use crate::TypedRequest;
use crate::apple_music_binding::{
    AppleIdKind, AppleMusicBinding, SongRef, is_library_song, song_of_track,
};
use crate::messages::{BuildCollectionM3u8Request, BuildCollectionM3u8Response, CollectionType};
use crate::request_error::ExpectedRequestError;
use crate::service::mixes::{self, MixItem, MixTarget, Plan, QueryPlan, unsupported_query};
use crate::service::rune_playlists::StoredEntry;

/// One deadline for the storefront and all pages, rather than a GUI timeout on one reply.
const EXPORT_TIMEOUT: Duration = Duration::from_secs(10 * 60);

pub(super) async fn build_collection_m3u8_request(
    binding: &AppleMusicBinding,
    request: &BuildCollectionM3u8Request,
) -> Result<Option<BuildCollectionM3u8Response>> {
    let contents = tokio::time::timeout(EXPORT_TIMEOUT, build_m3u8(binding, request))
        .await
        .map_err(|_| ExpectedRequestError::Unavailable {
            what: "Apple Music export",
        })??;
    Ok(Some(BuildCollectionM3u8Response {
        contents,
        call_id: request.call_id,
    }))
}

async fn build_m3u8(
    binding: &AppleMusicBinding,
    request: &BuildCollectionM3u8Request,
) -> Result<String> {
    let id = request.collection_id;
    let name = BuildCollectionM3u8Request::wire_name();
    let mut export = Export {
        contents: String::from("#EXTM3U\n"),
        storefront: binding.storefront().await?,
        cover_only: false,
        seen: None,
    };
    let target = match request.collection_type {
        CollectionType::Playlist => MixTarget::Playlist(id),
        CollectionType::Album => MixTarget::Album(id),
        CollectionType::Artist => MixTarget::Artist(id),
        CollectionType::Mix => {
            let queries = mix_queries(binding, id).await?;
            if !queries.is_empty() {
                export
                    .write_mix(binding, mixes::plan(&queries, name)?)
                    .await?;
            }
            return Ok(export.contents);
        }
        // Apple Music does not currently expose genre or directory collections in Rune.
        _ => return Err(unsupported_query(name)),
    };
    export.write_collection(binding, target).await?;
    Ok(export.contents)
}

struct Export {
    contents: String,
    storefront: String,
    cover_only: bool,
    /// A mix of several items lists each resolved track once, but keeps unavailable occurrences.
    seen: Option<HashSet<String>>,
}

impl Export {
    fn write_listed(&mut self, (track, song): Listed) -> Result<()> {
        if self.seen.as_mut().is_none_or(|seen| seen.insert(track))
            && (!self.cover_only || song_has_cover(&song))
        {
            write_song(&mut self.contents, &self.storefront, song.as_ref())?;
        }
        Ok(())
    }

    /// Uses one ordered snapshot for a Rune playlist, whether exported directly or in a mix.
    async fn write_collection(
        &mut self,
        binding: &AppleMusicBinding,
        target: MixTarget,
    ) -> Result<()> {
        if let Some(stored) = rune_playlist_target(binding, target) {
            let playlist = binding.rune_playlists.playlist(&stored).await?;
            for entries in playlist.entries.chunks(RUNE_PAGE_STEP) {
                let songs = rune_songs(binding, entries, true).await?;
                for (entry, song) in entries.iter().zip(songs) {
                    match song {
                        Some(song) => self.write_listed(song)?,
                        None if !self.cover_only => {
                            write_remembered(&mut self.contents, &self.storefront, entry)?;
                        }
                        None => {}
                    }
                }
            }
        } else {
            for song in collection_songs(binding, target, CollectionRead::Export).await? {
                self.write_listed(song)?;
            }
        }
        Ok(())
    }

    async fn write_mix(&mut self, binding: &AppleMusicBinding, planned: QueryPlan) -> Result<()> {
        self.cover_only = planned.cover_only;
        match planned.plan {
            Plan::Collection(target) => self.write_collection(binding, target).await?,
            Plan::Items(items) => {
                self.seen = Some(HashSet::new());
                binding
                    .try_read_unknown_tracks(mix_item_tracks(binding, &items))
                    .await
                    .map_err(|error| binding.request_error(error, "Apple Music song"))?;
                for item in mixes::union_order(&items) {
                    match item {
                        MixItem::Collection(target) => {
                            self.write_collection(binding, target).await?
                        }
                        MixItem::Track(id) => {
                            if let Ok(track) = binding.resolve_track(id)
                                && let Some(song) = apple_song(binding, &track).await?
                            {
                                self.write_listed((track, song))?;
                            }
                        }
                    }
                }
            }
            // Resolve once so sorting and any random draw stay consistent across the export.
            _ => {
                for (_, song) in mix_query_page(
                    binding,
                    planned,
                    0,
                    usize::MAX,
                    None,
                    CollectionRead::Export,
                )
                .await?
                {
                    write_song(&mut self.contents, &self.storefront, song.as_ref())?;
                }
            }
        }
        Ok(())
    }
}

fn song_url(storefront: &str, id: &str) -> String {
    format!(
        "https://music.apple.com/{}/song/{}",
        urlencoding::encode(storefront),
        urlencoding::encode(id)
    )
}

fn library_uri(id: &str) -> String {
    format!("apple-music:library-song/{}", urlencoding::encode(id))
}

fn write_song(out: &mut String, storefront: &str, song: SongRef<'_>) -> Result<()> {
    let catalog_location = |url: Option<&str>, id: &str| {
        url.map(str::trim)
            .filter(|url| !url.is_empty() && !url.contains(['\r', '\n']))
            .map_or_else(|| song_url(storefront, id), str::to_owned)
    };
    let location = match song {
        SongRef::Catalog(song) => catalog_location(
            song.attributes.as_ref().and_then(|a| a.url.as_deref()),
            &song.id,
        ),
        // The library's song list can represent a catalog-only song in a library-shaped row.
        SongRef::Library(song) if !is_library_song(song) => catalog_location(
            song.attributes.as_ref().and_then(|a| a.url.as_deref()),
            song.store_id()
                .filter(|id| !id.is_empty())
                .unwrap_or(&song.id),
        ),
        SongRef::Library(song) => match song.store_id().filter(|id| !id.is_empty()) {
            Some(id) => song_url(storefront, id),
            None => library_uri(&song.id),
        },
    };
    write_entry(
        out,
        song.duration(),
        song.artist().unwrap_or_default(),
        song.title(),
        &location,
    )
}

/// An occurrence can outlive the song it names; keep its identity and the metadata it remembered.
fn write_remembered(out: &mut String, storefront: &str, entry: &StoredEntry) -> Result<()> {
    let location = match song_of_track(&entry.track) {
        Some((AppleIdKind::CatalogSong, id)) => song_url(storefront, id),
        Some((AppleIdKind::LibrarySong, id)) => match entry
            .about
            .catalog_id
            .as_deref()
            .filter(|id| !id.is_empty())
        {
            Some(store_id) => song_url(storefront, store_id),
            None => library_uri(id),
        },
        _ => return Err(ExpectedRequestError::invalid_input("Not an Apple Music track").into()),
    };
    write_entry(
        out,
        0.0,
        entry.about.artist.as_deref().unwrap_or_default(),
        entry.about.title.as_deref().unwrap_or(&entry.track),
        &location,
    )
}

fn write_entry(
    out: &mut String,
    duration: f64,
    artist: &str,
    title: &str,
    location: &str,
) -> Result<()> {
    let seconds = if duration == 0.0 {
        -1.0
    } else {
        duration.round()
    };
    let artist = artist.replace("\r\n", " ").replace(['\r', '\n'], " ");
    let title = title.replace("\r\n", " ").replace(['\r', '\n'], " ");
    let artist = artist.trim();
    let separator = if artist.is_empty() { "" } else { " - " };
    writeln!(
        out,
        "#EXTINF:{seconds:.0},{artist}{separator}{}\n{location}",
        title.trim()
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use apple_music::models::{LibrarySong, Song};
    use serde_json::json;

    use super::*;

    #[test]
    fn catalog_export_prefers_the_url_and_sanitizes_metadata() -> Result<()> {
        let with_url: Song = serde_json::from_value(json!({
            "id": "1440857781", "type": "songs", "attributes": {
                "url": "https://music.apple.com/us/album/album/1440857780?i=1440857781",
                "artistName": "Björk\r\nLive", "name": "Track\rTitle\nAgain", "durationInMillis": 214_501,
            },
        }))?;
        let no_url: Song = serde_json::from_value(json!({
            "id": "11", "type": "songs", "attributes": { "name": "Title only" },
        }))?;
        let mut out = String::new();
        write_song(&mut out, "it", SongRef::Catalog(&with_url))?;
        write_song(&mut out, "it", SongRef::Catalog(&no_url))?;
        assert_eq!(
            out,
            concat!(
                "#EXTINF:215,Björk Live - Track Title Again\n",
                "https://music.apple.com/us/album/album/1440857780?i=1440857781\n",
                "#EXTINF:-1,Title only\nhttps://music.apple.com/it/song/11\n",
            )
        );
        Ok(())
    }

    #[test]
    fn library_export_uses_the_store_id_or_an_uploaded_song_uri() -> Result<()> {
        let mut out = String::new();
        for (id, catalog, purchased, title, duration) in [
            ("i.matched", Some("21"), None, "Matched", 199_499),
            ("i.purchased", None, Some("22"), "Purchased", 199_500),
            ("i.uploaded", None, None, "Uploaded", 0),
        ] {
            let song: LibrarySong = serde_json::from_value(json!({
                "id": id, "type": "library-songs", "attributes": {
                    "name": title, "durationInMillis": duration, "artistName": "\r\n",
                    "playParams": { "id": id, "catalogId": catalog, "purchasedId": purchased },
                },
            }))?;
            write_song(&mut out, "gb", SongRef::Library(&song))?;
        }
        assert_eq!(
            out,
            concat!(
                "#EXTINF:199,Matched\nhttps://music.apple.com/gb/song/21\n",
                "#EXTINF:200,Purchased\nhttps://music.apple.com/gb/song/22\n",
                "#EXTINF:-1,Uploaded\napple-music:library-song/i.uploaded\n",
            )
        );
        Ok(())
    }
}
