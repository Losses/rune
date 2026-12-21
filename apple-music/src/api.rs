//! Endpoint methods of [`AppleMusicClient`].

use std::collections::HashSet;

use futures_util::stream::{self, BoxStream};
use futures_util::{StreamExt, TryStreamExt};
use reqwest::Method;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::client::{AppleMusicClient, Auth};
use crate::error::{Error, Result};
use crate::models::{
    Album, AlbumWithTracks, Artist, ArtistWithViews, CatalogSearchResults, CatalogSearchType,
    LibraryAlbum, LibraryArtist, LibraryEntry, LibraryPlaylist, LibraryPlaylistFolder,
    LibrarySearchResults, LibrarySearchType, LibrarySong, Page, Playlist, PlaylistFolderChild,
    Rating, Recommendation, Song, SongWithArtists, Storefront, TrackRef, View,
};
use crate::{
    CATALOG_ALBUMS_BATCH, CATALOG_ARTIST_ALBUMS_MAX_PAGES, CATALOG_SEARCH_LIMIT,
    CATALOG_SONGS_BATCH, ID_BATCH, LIBRARY_PAGE_SIZE, LIBRARY_SEARCH_LIMIT, LIBRARY_SONGS_BATCH,
    PLAYLIST_TRACKS_BATCH, RECENTLY_ADDED_LIMIT, RECENTLY_ADDED_MAX_PAGES, RECOMMENDATIONS_LIMIT,
    RECOMMENDATIONS_MAX_PAGES,
};

/// How many batches of catalog songs [`AppleMusicClient::catalog_songs_with_artists`] reads at
/// once. The client caps the requests in flight as well.
const CATALOG_SONG_READS: usize = 4;

/// The id prefix of a catalog playlist that is a personal mix.
const PERSONAL_MIX: &str = "pl.pm-";

/// Percent-encodes `s`; `keep` lists extra bytes left as they are.
fn encode(s: &str, keep: &[u8], space_as_plus: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) || keep.contains(&b) {
            out.push(b as char);
        } else if b == b' ' && space_as_plus {
            out.push('+');
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn segment(s: &str) -> String {
    encode(s, &[], false)
}

/// Appends a query string to `path`. Keys and values keep `,[]` as Apple's
/// examples write them; spaces become `+`.
fn target(path: &str, query: &[(&str, String)]) -> String {
    if query.is_empty() {
        return path.to_owned();
    }
    let pairs: Vec<String> = query
        .iter()
        .map(|(k, v)| format!("{}={}", encode(k, b",[]", true), encode(v, b",[]", true)))
        .collect();
    format!("{path}?{}", pairs.join("&"))
}

/// Adds the pairs of `carry` whose keys a `next` subpath lacks: Apple's `next`
/// links keep the offset but drop `limit` and `include`.
fn carry_query(next: &str, carry: &[(&str, String)]) -> String {
    let query = next.split_once('?').map_or("", |(_, query)| query);
    let mut out = next.to_owned();
    for (key, value) in carry {
        let key = encode(key, b",[]", true);
        if query
            .split('&')
            .any(|pair| pair.split('=').next() == Some(&key))
        {
            continue;
        }
        out.push(if out.contains('?') { '&' } else { '?' });
        out.push_str(&format!("{key}={}", encode(value, b",[]", true)));
    }
    out
}

/// The `offset` a `next` subpath asks for.
fn next_offset(next: &str) -> Option<u32> {
    let (_, query) = next.split_once('?')?;
    query
        .split('&')
        .find_map(|pair| pair.strip_prefix("offset="))?
        .parse()
        .ok()
}

fn include_query(include: &[&str]) -> Option<(&'static str, String)> {
    (!include.is_empty()).then(|| ("include", include.join(",")))
}

fn first_of<T>(page: Page<T>, what: &str) -> Result<T> {
    page.data
        .into_iter()
        .next()
        .ok_or_else(|| Error::NotFound(what.to_owned()))
}

/// The catalog needs only the developer token; personal mixes belong to the user.
fn catalog_auth(kind: &str, id: &str) -> Auth {
    if kind == "playlists" && id.starts_with(PERSONAL_MIX) {
        Auth::User
    } else {
        Auth::Developer
    }
}

impl AppleMusicClient {
    /// Follows `next` links and yields every page of a collection. `carry` lists
    /// query pairs that every page must keep.
    fn page_stream<T>(
        &self,
        auth: Auth,
        first: String,
        carry: Vec<(&'static str, String)>,
    ) -> BoxStream<'static, Result<Vec<T>>>
    where
        T: DeserializeOwned + Send + 'static,
    {
        let client = self.clone();
        stream::try_unfold((Some(first), HashSet::new()), move |(current, mut seen)| {
            let client = client.clone();
            let carry = carry.clone();
            async move {
                let Some(current) = current else {
                    return Ok::<_, Error>(None);
                };
                let page: Page<T> = client
                    .execute_json(Method::GET, &current, None, auth)
                    .await?;
                seen.insert(current);
                let next = page
                    .next
                    .filter(|next| !next.is_empty())
                    .map(|next| carry_query(&next, &carry))
                    .filter(|next| !seen.contains(next));
                Ok(Some((page.data, (next, seen))))
            }
        })
        .boxed()
    }

    /// Follows `next` links and yields every item of a collection.
    fn paged<T>(
        &self,
        auth: Auth,
        first: String,
        carry: Vec<(&'static str, String)>,
    ) -> BoxStream<'static, Result<T>>
    where
        T: DeserializeOwned + Send + 'static,
    {
        self.page_stream(auth, first, carry)
            .map_ok(|items| stream::iter(items.into_iter().map(Ok::<T, Error>)))
            .try_flatten()
            .boxed()
    }

    /// Every page of a library collection, in order. When the first page states the
    /// collection's total and its `next` offset, the other pages are read by offset,
    /// `parallel` at a time; otherwise `next` is followed one page after another.
    fn library_pages<T>(
        &self,
        path: &str,
        include: &[&str],
        parallel: usize,
    ) -> BoxStream<'static, Result<Vec<T>>>
    where
        T: DeserializeOwned + Send + 'static,
    {
        let mut carry = vec![("limit", LIBRARY_PAGE_SIZE.to_string())];
        carry.extend(include_query(include));
        let first = target(path, &carry);
        let path = path.to_owned();
        let client = self.clone();
        stream::once(async move {
            let page: Page<T> = client
                .execute_json(Method::GET, &first, None, Auth::User)
                .await?;
            let total = page.meta.as_ref().and_then(|meta| meta.total);
            let next = page.next.as_deref().filter(|next| !next.is_empty());
            let step = next.and_then(next_offset);
            let rest = match (next, total, step) {
                (Some(_), Some(total), Some(step)) if step > 0 => {
                    let offsets = (1..)
                        .map_while(move |n: u32| step.checked_mul(n))
                        .take_while(move |offset| *offset < total);
                    stream::iter(offsets)
                        .map(move |offset| {
                            let client = client.clone();
                            let page = carry_query(&format!("{path}?offset={offset}"), &carry);
                            async move {
                                client
                                    .execute_json::<Page<T>>(Method::GET, &page, None, Auth::User)
                                    .await
                                    .map(|page| page.data)
                            }
                        })
                        .buffered(parallel.max(1))
                        .boxed()
                }
                (Some(next), _, _) => {
                    client.page_stream(Auth::User, carry_query(next, &carry), carry)
                }
                (None, _, _) => stream::empty().boxed(),
            };
            Ok::<_, Error>(stream::once(async move { Ok(page.data) }).chain(rest))
        })
        .try_flatten()
        .boxed()
    }

    fn library_collection<T>(&self, path: &str, include: &[&str]) -> BoxStream<'static, Result<T>>
    where
        T: DeserializeOwned + Send + 'static,
    {
        let mut q = vec![("limit", LIBRARY_PAGE_SIZE.to_string())];
        q.extend(include_query(include));
        self.paged(Auth::User, target(path, &q), q)
    }

    async fn library_resource<T>(&self, path: &str, include: &[&str], what: &str) -> Result<T>
    where
        T: DeserializeOwned,
    {
        let q: Vec<_> = include_query(include).into_iter().collect();
        let page: Page<T> = self
            .execute_json(Method::GET, &target(path, &q), None, Auth::User)
            .await?;
        first_of(page, what)
    }

    // Storefront -----------------------------------------------------------

    /// `GET /v1/me/storefront`: the user's storefront. Needs a user token.
    pub async fn user_storefront(&self) -> Result<Storefront> {
        let page: Page<Storefront> = self
            .execute_json(Method::GET, "/v1/me/storefront", None, Auth::User)
            .await?;
        first_of(page, "storefront")
    }

    /// `GET /v1/storefronts/{id}`: a storefront with the language tags it supports. Needs the
    /// developer token only.
    pub async fn catalog_storefront(&self, id: &str) -> Result<Storefront> {
        let page: Page<Storefront> = self
            .execute_json(
                Method::GET,
                &format!("/v1/storefronts/{}", segment(id)),
                None,
                Auth::Developer,
            )
            .await?;
        first_of(page, "storefront")
    }

    /// The storefront used for catalog calls: the configured one, else the
    /// user's, which is looked up once and cached.
    pub async fn storefront(&self) -> Result<String> {
        let (epoch, cached) = self.cached_storefront();
        if let Some(s) = cached {
            return Ok(s);
        }
        let id = self.user_storefront().await?.id;
        self.set_storefront(epoch, id.clone());
        Ok(id)
    }

    // Library reads --------------------------------------------------------

    /// The pages of the library's songs, in order, read `parallel` at a time when Apple
    /// states the total. `include` names relationships to include.
    pub fn library_song_pages(
        &self,
        include: &[&str],
        parallel: usize,
    ) -> BoxStream<'static, Result<Vec<LibrarySong>>> {
        self.library_pages("/v1/me/library/songs", include, parallel)
    }

    /// `GET /v1/me/library/songs?ids=...`: library songs by id, 300 per request.
    /// `include` names relationships to include, for example `["catalog"]`. Ids the library
    /// does not hold are absent from the result.
    pub async fn library_songs_by_ids(
        &self,
        ids: &[String],
        include: &[&str],
    ) -> Result<Vec<LibrarySong>> {
        let include_joined = (!include.is_empty()).then(|| include.join(","));
        let targets: Vec<String> = ids
            .chunks(LIBRARY_SONGS_BATCH)
            .map(|chunk| {
                let mut q = vec![("ids", chunk.join(","))];
                if let Some(include_val) = &include_joined {
                    q.push(("include", include_val.clone()));
                }
                target("/v1/me/library/songs", &q)
            })
            .collect();
        let pages: Vec<Vec<LibrarySong>> = stream::iter(targets)
            .map(|target| async move {
                let page: Result<Page<LibrarySong>> = self
                    .execute_json(Method::GET, &target, None, Auth::User)
                    .await;
                match page {
                    Ok(page) => Ok(page.data),
                    // Apple answers 404 for a batch when it holds none of its ids.
                    Err(Error::NotFound(_)) => Ok(Vec::new()),
                    Err(error) => Err(error),
                }
            })
            .buffered(CATALOG_SONG_READS)
            .try_collect()
            .await?;
        Ok(pages.into_iter().flatten().collect())
    }

    /// The pages of the library's albums, in order, read `parallel` at a time
    /// when Apple states the total.
    pub fn library_album_pages(
        &self,
        include: &[&str],
        parallel: usize,
    ) -> BoxStream<'static, Result<Vec<LibraryAlbum>>> {
        self.library_pages("/v1/me/library/albums", include, parallel)
    }

    /// `GET /v1/me/library/albums/{id}`: one library album.
    pub async fn library_album(&self, id: &str, include: &[&str]) -> Result<LibraryAlbum> {
        let path = format!("/v1/me/library/albums/{}", segment(id));
        self.library_resource(&path, include, "library album").await
    }

    /// `GET /v1/me/library/albums/{id}/tracks`: the tracks of a library album,
    /// 100 per request.
    pub fn library_album_tracks(&self, id: &str) -> BoxStream<'static, Result<LibrarySong>> {
        let path = format!("/v1/me/library/albums/{}/tracks", segment(id));
        self.library_collection(&path, &[])
    }

    /// `GET /v1/me/library/artists?include=catalog`: every artist, 100 per request, with the
    /// catalog artist each belongs to, whose picture a library artist does not have.
    pub fn library_artists(&self) -> BoxStream<'static, Result<LibraryArtist>> {
        self.library_collection("/v1/me/library/artists", &["catalog"])
    }

    /// `GET /v1/me/library/artists/{id}`: one library artist.
    pub async fn library_artist(&self, id: &str) -> Result<LibraryArtist> {
        let path = format!("/v1/me/library/artists/{}", segment(id));
        self.library_resource(&path, &[], "library artist").await
    }

    /// `GET /v1/me/library/artists/{id}/albums`: the library albums of an artist,
    /// 100 per request.
    pub fn library_artist_albums(&self, id: &str) -> BoxStream<'static, Result<LibraryAlbum>> {
        let path = format!("/v1/me/library/artists/{}/albums", segment(id));
        self.library_collection(&path, &[])
    }

    /// `GET /v1/me/library/playlists`: every playlist, 100 per request.
    pub fn library_playlists(&self) -> BoxStream<'static, Result<LibraryPlaylist>> {
        self.library_collection("/v1/me/library/playlists", &[])
    }

    /// `GET /v1/me/library/playlists/{id}`: one library playlist, without its tracks.
    pub async fn library_playlist(&self, id: &str) -> Result<LibraryPlaylist> {
        let path = format!("/v1/me/library/playlists/{}", segment(id));
        self.library_resource(&path, &[], "library playlist").await
    }

    /// `GET /v1/me/library/playlists/{id}`: whether the library holds the playlist, which is
    /// None only when Apple answers 404: an answer without the playlist that is not a 404 tells
    /// nothing, and fails as an unexpected answer.
    pub async fn find_library_playlist(&self, id: &str) -> Result<Option<LibraryPlaylist>> {
        let path = format!("/v1/me/library/playlists/{}", segment(id));
        match self
            .execute_json::<Page<LibraryPlaylist>>(Method::GET, &path, None, Auth::User)
            .await
        {
            Ok(page) => match page.data.into_iter().next() {
                Some(playlist) => Ok(Some(playlist)),
                None => Err(Error::Api {
                    status: 200,
                    errors: Vec::new(),
                }),
            },
            Err(Error::NotFound(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// `GET /v1/me/library/playlists/{id}/tracks`: the tracks of a playlist,
    /// 100 per request. Apple answers 404 for a playlist without tracks.
    pub fn library_playlist_tracks(&self, id: &str) -> BoxStream<'static, Result<LibrarySong>> {
        let path = format!("/v1/me/library/playlists/{}/tracks", segment(id));
        self.library_collection(&path, &[])
    }

    /// `GET /v1/me/library/search`: searches the library for `types`. Apple applies
    /// `limit` (at most [`LIBRARY_SEARCH_LIMIT`]) and `offset` to every type.
    pub async fn search_library(
        &self,
        term: &str,
        types: &[LibrarySearchType],
        limit: u32,
        offset: u32,
    ) -> Result<LibrarySearchResults> {
        #[derive(Deserialize)]
        struct Response {
            #[serde(default)]
            results: Results,
        }
        #[derive(Default, Deserialize)]
        struct Results {
            #[serde(default, rename = "library-songs")]
            songs: Page<LibrarySong>,
            #[serde(default, rename = "library-albums")]
            albums: Page<LibraryAlbum>,
            #[serde(default, rename = "library-artists")]
            artists: Page<LibraryArtist>,
            #[serde(default, rename = "library-playlists")]
            playlists: Page<LibraryPlaylist>,
        }
        let types = types
            .iter()
            .map(|kind| kind.as_str())
            .collect::<Vec<_>>()
            .join(",");
        let q = [
            ("term", term.to_owned()),
            ("types", types),
            ("limit", limit.min(LIBRARY_SEARCH_LIMIT).to_string()),
            ("offset", offset.to_string()),
        ];
        let response: Response = self
            .execute_json(
                Method::GET,
                &target("/v1/me/library/search", &q),
                None,
                Auth::User,
            )
            .await?;
        let results = response.results;
        Ok(LibrarySearchResults {
            songs: results.songs,
            albums: results.albums,
            artists: results.artists,
            playlists: results.playlists,
        })
    }

    /// `GET /v1/me/library/recently-added`: recently added albums and playlists,
    /// newest first, [`RECENTLY_ADDED_LIMIT`] per page, for at most
    /// [`RECENTLY_ADDED_MAX_PAGES`] pages.
    pub fn recently_added(&self) -> BoxStream<'static, Result<LibraryEntry>> {
        let q = vec![("limit", RECENTLY_ADDED_LIMIT.to_string())];
        self.page_stream(Auth::User, target("/v1/me/library/recently-added", &q), q)
            .take(RECENTLY_ADDED_MAX_PAGES)
            .map_ok(|items| stream::iter(items.into_iter().map(Ok::<LibraryEntry, Error>)))
            .try_flatten()
            .boxed()
    }

    // Catalog reads --------------------------------------------------------

    /// `GET /v1/catalog/{storefront}/search`: searches the catalog for `types`. Apple applies
    /// `limit` (at most [`CATALOG_SEARCH_LIMIT`]) and `offset` to every type. Needs only the
    /// developer token.
    pub async fn search_catalog(
        &self,
        term: &str,
        types: &[CatalogSearchType],
        limit: u32,
        offset: u32,
    ) -> Result<CatalogSearchResults> {
        #[derive(Deserialize)]
        struct Response {
            #[serde(default)]
            results: Results,
        }
        #[derive(Default, Deserialize)]
        struct Results {
            #[serde(default)]
            songs: Page<Song>,
            #[serde(default)]
            albums: Page<Album>,
            #[serde(default)]
            artists: Page<Artist>,
        }
        let storefront = self.storefront().await?;
        let types = types
            .iter()
            .map(|kind| kind.as_str())
            .collect::<Vec<_>>()
            .join(",");
        let q = [
            ("term", term.to_owned()),
            ("types", types),
            ("limit", limit.min(CATALOG_SEARCH_LIMIT).to_string()),
            ("offset", offset.to_string()),
        ];
        let response: Response = self
            .execute_json(
                Method::GET,
                &target(&format!("/v1/catalog/{}/search", segment(&storefront)), &q),
                None,
                Auth::Developer,
            )
            .await?;
        let results = response.results;
        Ok(CatalogSearchResults {
            songs: results.songs,
            albums: results.albums,
            artists: results.artists,
        })
    }

    /// `GET /v1/catalog/{storefront}/songs?ids=...`: catalog songs by id, in
    /// batches of 300. Ids the catalog does not know are absent from the result.
    pub async fn catalog_songs(&self, ids: &[String]) -> Result<Vec<Song>> {
        let storefront = self.storefront().await?;
        let path = format!("/v1/catalog/{}/songs", segment(&storefront));
        let targets: Vec<String> = ids
            .chunks(CATALOG_SONGS_BATCH)
            .map(|chunk| {
                let q = [("ids", chunk.join(","))];
                target(&path, &q)
            })
            .collect();
        let pages: Vec<Page<Song>> = stream::iter(targets)
            .map(|target| async move {
                self.execute_json(Method::GET, &target, None, Auth::Developer)
                    .await
            })
            .buffered(CATALOG_SONG_READS)
            .try_collect()
            .await?;
        Ok(pages.into_iter().flat_map(|page| page.data).collect())
    }

    /// `GET /v1/catalog/{storefront}/songs?ids={id}&include=albums,artists`: one catalog song
    /// with its catalog album and artist, which a catalog search leaves out. `None` when the
    /// catalog does not know the song.
    pub async fn catalog_song_with_relations(&self, id: &str) -> Result<Option<Song>> {
        let storefront = self.storefront().await?;
        let path = format!("/v1/catalog/{}/songs", segment(&storefront));
        let q = [
            ("ids", id.to_owned()),
            ("include", "albums,artists".to_owned()),
        ];
        let page: Page<Song> = self
            .execute_json(Method::GET, &target(&path, &q), None, Auth::Developer)
            .await?;
        Ok(page.data.into_iter().next())
    }

    /// `GET /v1/catalog/{storefront}/songs?ids=...&include=artists`: catalog songs by id with
    /// their catalog artists, in batches of 300 read [`CATALOG_SONG_READS`] at a time and joined
    /// in order. Ids the catalog does not know are absent from the result.
    pub async fn catalog_songs_with_artists(&self, ids: &[String]) -> Result<Vec<SongWithArtists>> {
        let storefront = self.storefront().await?;
        let path = format!("/v1/catalog/{}/songs", segment(&storefront));
        // Owned targets: closures taking borrowed batches here fail the callers' Send checks.
        let targets: Vec<String> = ids
            .chunks(CATALOG_SONGS_BATCH)
            .map(|chunk| {
                let q = [("ids", chunk.join(",")), ("include", "artists".to_owned())];
                target(&path, &q)
            })
            .collect();
        let pages: Vec<Page<SongWithArtists>> = stream::iter(targets)
            .map(|target| async move {
                self.execute_json(Method::GET, &target, None, Auth::Developer)
                    .await
            })
            .buffered(CATALOG_SONG_READS)
            .try_collect()
            .await?;
        Ok(pages.into_iter().flat_map(|page| page.data).collect())
    }

    /// `GET /v1/catalog/{storefront}/songs?ids=...&include=albums`: catalog songs by id with
    /// their catalog albums, in batches of 300 read [`CATALOG_SONG_READS`] at a time and joined
    /// in order. Ids the catalog does not know are absent from the result.
    pub async fn catalog_songs_with_albums(&self, ids: &[String]) -> Result<Vec<Song>> {
        let storefront = self.storefront().await?;
        let path = format!("/v1/catalog/{}/songs", segment(&storefront));
        // Owned targets: closures taking borrowed batches here fail the callers' Send checks.
        let targets: Vec<String> = ids
            .chunks(CATALOG_SONGS_BATCH)
            .map(|chunk| {
                let q = [("ids", chunk.join(",")), ("include", "albums".to_owned())];
                target(&path, &q)
            })
            .collect();
        let pages: Vec<Page<Song>> = stream::iter(targets)
            .map(|target| async move {
                self.execute_json(Method::GET, &target, None, Auth::Developer)
                    .await
            })
            .buffered(CATALOG_SONG_READS)
            .try_collect()
            .await?;
        Ok(pages.into_iter().flat_map(|page| page.data).collect())
    }

    /// `GET /v1/catalog/{storefront}/albums?ids=...&include=artists`: catalog albums by id with
    /// their catalog artists, in batches of [`CATALOG_ALBUMS_BATCH`], read [`CATALOG_SONG_READS`]
    /// at a time and joined in order. Ids the catalog does not know are absent from the result.
    pub async fn catalog_albums_with_artists(&self, ids: &[String]) -> Result<Vec<Album>> {
        let storefront = self.storefront().await?;
        let path = format!("/v1/catalog/{}/albums", segment(&storefront));
        let targets: Vec<String> = ids
            .chunks(CATALOG_ALBUMS_BATCH)
            .map(|chunk| {
                let q = [("ids", chunk.join(",")), ("include", "artists".to_owned())];
                target(&path, &q)
            })
            .collect();
        let pages: Vec<Page<Album>> = stream::iter(targets)
            .map(|target| async move {
                self.execute_json(Method::GET, &target, None, Auth::Developer)
                    .await
            })
            .buffered(CATALOG_SONG_READS)
            .try_collect()
            .await?;
        Ok(pages.into_iter().flat_map(|page| page.data).collect())
    }

    /// `GET /v1/catalog/{storefront}/albums?ids=...&include=artists,tracks`: catalog albums by id
    /// with their artists and songs, in batches of [`CATALOG_ALBUMS_BATCH`] read
    /// [`CATALOG_SONG_READS`] at a time and joined in order. The songs of an album longer than
    /// what Apple gives with it are read to their end, following `next`. Music videos are
    /// skipped. Ids the catalog does not know are absent from the result.
    pub async fn catalog_albums_with_tracks(&self, ids: &[String]) -> Result<Vec<AlbumWithTracks>> {
        let storefront = self.storefront().await?;
        let path = format!("/v1/catalog/{}/albums", segment(&storefront));
        // Owned targets: closures taking borrowed batches here fail the callers' Send checks.
        let targets: Vec<String> = ids
            .chunks(CATALOG_ALBUMS_BATCH)
            .map(|chunk| {
                let q = [
                    ("ids", chunk.join(",")),
                    ("include", "artists,tracks".to_owned()),
                ];
                target(&path, &q)
            })
            .collect();
        let pages: Vec<Page<AlbumWithTracks>> = stream::iter(targets)
            .map(|target| async move {
                self.execute_json(Method::GET, &target, None, Auth::Developer)
                    .await
            })
            .buffered(CATALOG_SONG_READS)
            .try_collect()
            .await?;
        let mut albums: Vec<AlbumWithTracks> =
            pages.into_iter().flat_map(|page| page.data).collect();
        for album in &mut albums {
            let Some(tracks) = album
                .relationships
                .as_mut()
                .and_then(|relationships| relationships.tracks.as_mut())
            else {
                continue;
            };
            if let Some(next) = tracks.next.take().filter(|next| !next.is_empty()) {
                let rest: Vec<Song> = self
                    .paged(Auth::Developer, next, Vec::new())
                    .try_collect()
                    .await?;
                tracks.data.extend(rest);
            }
            tracks.data.retain(|song| song.kind == "songs");
        }
        Ok(albums)
    }

    /// `GET /v1/me/recommendations`: the user's personal recommendations in Apple's order,
    /// following `next` for at most [`RECOMMENDATIONS_MAX_PAGES`] pages. Needs a user token.
    pub async fn recommendations(&self) -> Result<Vec<Recommendation>> {
        let q = [("limit", RECOMMENDATIONS_LIMIT.to_string())];
        let mut current = target("/v1/me/recommendations", &q);
        let mut out = Vec::new();
        for _ in 0..RECOMMENDATIONS_MAX_PAGES {
            let page: Page<Recommendation> = self
                .execute_json(Method::GET, &current, None, Auth::User)
                .await?;
            let empty = page.data.is_empty();
            out.extend(page.data);
            match page.next.map(|n| carry_query(&n, &q)) {
                Some(next) if !empty && next != current => current = next,
                _ => break,
            }
        }
        Ok(out)
    }

    /// `GET /v1/catalog/{storefront}/playlists/{id}/tracks`: the songs of a catalog playlist,
    /// following `next`. Music videos are skipped. Personal mixes need a user token.
    pub async fn catalog_playlist_tracks(&self, id: &str) -> Result<Vec<Song>> {
        let storefront = self.storefront().await?;
        self.catalog_songs_of(
            catalog_auth("playlists", id),
            format!(
                "/v1/catalog/{}/playlists/{}/tracks",
                segment(&storefront),
                segment(id)
            ),
        )
        .await
    }

    /// `GET /v1/catalog/{storefront}/albums/{id}/tracks`: the songs of a catalog album,
    /// following `next`. Music videos are skipped.
    pub async fn catalog_album_tracks(&self, id: &str) -> Result<Vec<Song>> {
        let storefront = self.storefront().await?;
        self.catalog_songs_of(
            Auth::Developer,
            format!(
                "/v1/catalog/{}/albums/{}/tracks",
                segment(&storefront),
                segment(id)
            ),
        )
        .await
    }

    /// `GET /v1/catalog/{storefront}/playlists/{id}`: a catalog playlist without its tracks.
    /// A personal mix (`pl.pm-` id) is read with the user token, other playlists without it.
    pub async fn catalog_playlist(&self, id: &str) -> Result<Playlist> {
        self.catalog_resource("playlists", id, &[], "catalog playlist")
            .await
    }

    /// `GET /v1/catalog/{storefront}/albums/{id}?include=artists`: a catalog album with its
    /// artists. Read its tracks with [`Self::catalog_album_tracks`].
    pub async fn catalog_album(&self, id: &str) -> Result<Album> {
        self.catalog_resource("albums", id, &["artists"], "catalog album")
            .await
    }

    /// `GET /v1/catalog/{storefront}/artists/{id}`: a catalog artist.
    pub async fn catalog_artist(&self, id: &str) -> Result<Artist> {
        self.catalog_resource("artists", id, &[], "catalog artist")
            .await
    }

    /// `GET /v1/catalog/{storefront}/artists/{id}/albums`: every album of a catalog artist, in
    /// the pages Apple gives, following `next` for at most [`CATALOG_ARTIST_ALBUMS_MAX_PAGES`]
    /// pages. No page size is asked for: Apple documents none for this relationship.
    pub async fn catalog_artist_albums(&self, id: &str) -> Result<Vec<Album>> {
        let mut pages = self.catalog_artist_album_pages(id).await?;
        let mut albums = Vec::new();
        let mut read = 0;
        while let Some(page) = pages.try_next().await? {
            albums.extend(page);
            read += 1;
            if read == CATALOG_ARTIST_ALBUMS_MAX_PAGES {
                log::warn!(
                    "Stopped reading the albums of a catalog artist after {read} pages, \
                     so the list may be incomplete"
                );
                break;
            }
        }
        Ok(albums)
    }

    /// Every page of a catalog artist's albums, in Apple's order, for reads that must not be
    /// truncated to the browsing limit.
    pub async fn catalog_artist_album_pages(
        &self,
        id: &str,
    ) -> Result<BoxStream<'static, Result<Vec<Album>>>> {
        let storefront = self.storefront().await?;
        let path = format!(
            "/v1/catalog/{}/artists/{}/albums",
            segment(&storefront),
            segment(id)
        );
        Ok(self.page_stream(Auth::Developer, path, Vec::new()))
    }

    /// Reads a catalog artist with the release views `views`, asking Apple for its texts in
    /// `language` (`l=<tag>`) when given. The tag must be one the storefront supports (see
    /// [`Self::catalog_storefront`]); Apple answers in the storefront's default otherwise.
    pub async fn catalog_artist_with_views_in(
        &self,
        id: &str,
        views: &[&str],
        language: Option<&str>,
    ) -> Result<ArtistWithViews> {
        let storefront = self.storefront().await?;
        let path = format!(
            "/v1/catalog/{}/artists/{}",
            segment(&storefront),
            segment(id)
        );
        let mut q = vec![("views", views.join(","))];
        if let Some(language) = language {
            q.push(("l", language.to_owned()));
        }
        let page: Page<ArtistWithViews> = self
            .execute_json(Method::GET, &target(&path, &q), None, Auth::Developer)
            .await?;
        first_of(page, "catalog artist")
    }

    /// `GET {next}`: the page of a catalog view that the `next` of an earlier page names,
    /// which is a subpath of Apple's, such as `/v1/catalog/us/artists/8002/view/top-songs?offset=10`.
    /// Its items are kept as they came, as [`View`] keeps them.
    pub async fn catalog_view_page(&self, next: &str) -> Result<View> {
        let page: Page<Value> = self
            .execute_json(Method::GET, next, None, Auth::Developer)
            .await?;
        Ok(View {
            next: page
                .next
                .filter(|next| !page.data.is_empty() && !next.is_empty()),
            data: page.data,
            attributes: None,
        })
    }

    async fn catalog_resource<T: DeserializeOwned>(
        &self,
        kind: &str,
        id: &str,
        include: &[&str],
        what: &str,
    ) -> Result<T> {
        let storefront = self.storefront().await?;
        let path = format!(
            "/v1/catalog/{}/{kind}/{}",
            segment(&storefront),
            segment(id)
        );
        let q: Vec<_> = include_query(include).into_iter().collect();
        // The catalog needs only the developer token; personal mixes belong to the user.
        let page: Page<T> = self
            .execute_json(
                Method::GET,
                &target(&path, &q),
                None,
                catalog_auth(kind, id),
            )
            .await?;
        first_of(page, what)
    }

    async fn catalog_songs_of(&self, auth: Auth, path: String) -> Result<Vec<Song>> {
        let songs: Vec<Song> = self.paged(auth, path, Vec::new()).try_collect().await?;
        Ok(songs
            .into_iter()
            .filter(|song| song.kind == "songs")
            .collect())
    }

    // Ratings --------------------------------------------------------------

    async fn ratings(&self, path: &str, ids: &[String]) -> Result<Vec<Rating>> {
        let targets: Vec<String> = ids
            .chunks(ID_BATCH)
            .map(|chunk| {
                let q = [("ids", chunk.join(","))];
                target(path, &q)
            })
            .collect();
        let pages: Vec<Vec<Rating>> = stream::iter(targets)
            .map(|target| async move {
                let page: Result<Page<Rating>> = self
                    .execute_json(Method::GET, &target, None, Auth::User)
                    .await;
                match page {
                    Ok(page) => Ok(page.data),
                    // Apple answers 404 for a batch when it holds a rating for none of its ids.
                    Err(Error::NotFound(_)) => Ok(Vec::new()),
                    Err(error) => Err(error),
                }
            })
            .buffered(CATALOG_SONG_READS)
            .try_collect()
            .await?;
        Ok(pages.into_iter().flatten().collect())
    }

    /// `GET /v1/me/ratings/library-songs?ids=...`: ratings of library songs.
    /// Unrated songs are absent from the result or carry no value.
    pub async fn library_song_ratings(&self, ids: &[String]) -> Result<Vec<Rating>> {
        self.ratings("/v1/me/ratings/library-songs", ids).await
    }

    /// `GET /v1/me/ratings/songs?ids=...`: ratings of catalog songs.
    pub async fn catalog_song_ratings(&self, ids: &[String]) -> Result<Vec<Rating>> {
        self.ratings("/v1/me/ratings/songs", ids).await
    }

    /// `PUT {path}/{id}` with `value`: rates one song. Apple answers 200 with the rating, or
    /// 204; a PUT is idempotent, so the client retries it after a server error or a lost answer.
    async fn put_rating(&self, path: &str, id: &str, value: i8) -> Result<()> {
        let body = serde_json::json!({"type": "ratings", "attributes": {"value": value}});
        self.execute(
            Method::PUT,
            &format!("{path}/{}", segment(id)),
            Some(&body),
            Auth::User,
        )
        .await
        .map(drop)
    }

    /// `DELETE {path}/{id}`: removes the rating of one song. Answers whether there was one: Apple
    /// answers 404 for a song that carries no rating, which leaves the song as asked, so it is
    /// no failure. A DELETE is idempotent, so the client retries it as it retries a PUT.
    async fn delete_rating(&self, path: &str, id: &str) -> Result<bool> {
        match self
            .execute(
                Method::DELETE,
                &format!("{path}/{}", segment(id)),
                None,
                Auth::User,
            )
            .await
        {
            Ok(_) => Ok(true),
            Err(Error::NotFound(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// `PUT /v1/me/ratings/library-songs/{id}`: rates a library song, `1` for a like and `-1`
    /// for a dislike.
    pub async fn set_library_song_rating(&self, id: &str, value: i8) -> Result<()> {
        self.put_rating("/v1/me/ratings/library-songs", id, value)
            .await
    }

    /// `DELETE /v1/me/ratings/library-songs/{id}`: removes the rating of a library song.
    /// Answers whether the song carried one (see `delete_rating`).
    pub async fn delete_library_song_rating(&self, id: &str) -> Result<bool> {
        self.delete_rating("/v1/me/ratings/library-songs", id).await
    }

    /// `PUT /v1/me/ratings/songs/{id}`: rates a catalog song, `1` for a like and `-1` for a
    /// dislike.
    pub async fn set_catalog_song_rating(&self, id: &str, value: i8) -> Result<()> {
        self.put_rating("/v1/me/ratings/songs", id, value).await
    }

    /// `DELETE /v1/me/ratings/songs/{id}`: removes the rating of a catalog song. Answers whether
    /// the song carried one (see `delete_rating`).
    pub async fn delete_catalog_song_rating(&self, id: &str) -> Result<bool> {
        self.delete_rating("/v1/me/ratings/songs", id).await
    }

    // Playlist folders and playlist writes ---------------------------------

    /// `GET /v1/me/library/playlist-folders?filter[identity]=playlistsroot`: the root folder of
    /// the library's playlists, which holds those in no other folder.
    pub async fn library_playlist_root_folder(&self) -> Result<LibraryPlaylistFolder> {
        let q = [("filter[identity]", "playlistsroot".to_owned())];
        let page: Page<LibraryPlaylistFolder> = self
            .execute_json(
                Method::GET,
                &target("/v1/me/library/playlist-folders", &q),
                None,
                Auth::User,
            )
            .await?;
        first_of(page, "root playlist folder")
    }

    /// `GET /v1/me/library/playlist-folders/{id}/children`: the folders and playlists in a
    /// folder, 100 per request, following `next`. None for an empty folder, for which Apple
    /// answers 404.
    pub async fn library_playlist_folder_children(
        &self,
        id: &str,
    ) -> Result<Vec<PlaylistFolderChild>> {
        let path = format!("/v1/me/library/playlist-folders/{}/children", segment(id));
        match self.library_collection(&path, &[]).try_collect().await {
            Ok(children) => Ok(children),
            Err(Error::NotFound(_)) => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    /// `POST /v1/me/library/playlist-folders`: makes a folder named `name` in the folder
    /// `parent`, or in the root folder when it is None, and answers it. Like every POST, it is
    /// not sent again after a server error or a lost answer, which may have made it.
    pub async fn create_library_playlist_folder(
        &self,
        name: &str,
        parent: Option<&str>,
    ) -> Result<LibraryPlaylistFolder> {
        let mut body = serde_json::json!({"attributes": {"name": name}});
        if let Some(parent) = parent {
            body["relationships"] = serde_json::json!({"parent": parent_relationship(parent)});
        }
        let page: Page<LibraryPlaylistFolder> = self
            .execute_json(
                Method::POST,
                "/v1/me/library/playlist-folders",
                Some(&body),
                Auth::User,
            )
            .await?;
        first_of(page, "new playlist folder")
    }

    /// `POST /v1/me/library/playlists`: makes a playlist named `name`, with `description` when
    /// given, in the folder `parent`, or in the root folder when it is None, holding the first
    /// [`PLAYLIST_TRACKS_BATCH`] of `tracks`, and answers it. The rest are left to
    /// [`Self::add_library_playlist_tracks`], which the caller sends once it has kept the new
    /// playlist's id, so a failed append never leaves a playlist it does not know of. Like every
    /// POST, it is not sent again after a server error or a lost answer, which may have made it.
    pub async fn create_library_playlist(
        &self,
        name: &str,
        description: Option<&str>,
        parent: Option<&str>,
        tracks: &[TrackRef],
    ) -> Result<LibraryPlaylist> {
        let mut attributes = serde_json::json!({"name": name});
        if let Some(description) = description {
            attributes["description"] = Value::from(description);
        }
        let mut relationships = serde_json::Map::new();
        if let Some(parent) = parent {
            relationships.insert("parent".to_owned(), parent_relationship(parent));
        }
        let first = &tracks[..tracks.len().min(PLAYLIST_TRACKS_BATCH)];
        if !first.is_empty() {
            relationships.insert("tracks".to_owned(), serde_json::json!({"data": first}));
        }
        let mut body = serde_json::json!({"attributes": attributes});
        if !relationships.is_empty() {
            body["relationships"] = Value::Object(relationships);
        }
        let page: Page<LibraryPlaylist> = self
            .execute_json(
                Method::POST,
                "/v1/me/library/playlists",
                Some(&body),
                Auth::User,
            )
            .await?;
        first_of(page, "new library playlist")
    }

    /// `POST /v1/me/library/playlists/{id}/tracks`: appends `tracks` to the end of a playlist the
    /// user can edit, [`PLAYLIST_TRACKS_BATCH`] per request, one after another. A request that
    /// fails ends it, with the batches before it appended; like every POST, it is not sent again
    /// after a server error or a lost answer, which may have appended its tracks. Callers that
    /// must know how far it got send one batch at a time.
    pub async fn add_library_playlist_tracks(&self, id: &str, tracks: &[TrackRef]) -> Result<()> {
        let path = format!("/v1/me/library/playlists/{}/tracks", segment(id));
        for chunk in tracks.chunks(PLAYLIST_TRACKS_BATCH) {
            let body = serde_json::json!({"data": chunk});
            self.execute(Method::POST, &path, Some(&body), Auth::User)
                .await?;
        }
        Ok(())
    }
}

/// The `parent` relationship that puts a new playlist or folder into the folder `id`.
fn parent_relationship(id: &str) -> Value {
    serde_json::json!({"data": [{"id": id, "type": "library-playlist-folders"}]})
}
