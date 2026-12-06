//! Imports the playlists and the liked songs of the user's Apple Music library into Rune's
//! playlists and likes kept on this device, each once per library. After that, Apple Music and
//! Rune change each other only when the user syncs them (see `apple_music_sync`), which the
//! import leaves a base for, so the first sync does not take back what was removed since.

use std::sync::Arc;

use anyhow::{Context, Result};
use apple_music::models::LibraryPlaylist;
use uuid::Uuid;

use crate::apple_music_account;
use crate::apple_music_binding::{
    AppleMusicBinding, AppleSongs, SongRef, is_library_song, listed_track,
};
use crate::apple_music_sync::{self, ImportSignIn, state::SyncState};
use crate::apple_music_translate::{APPLE_MUSIC_PLAYLIST_GROUP, track_about};
use crate::service::rune_playlists::{StoredEntry, StoredPlaylist, TrackAbout};

/// How many songs of the library have their ratings read in one step.
const RATING_BATCH: usize = 400;

/// Formats a secret-free warning for a single playlist import failure.
/// Never includes the playlist's name or ID.
fn playlist_import_failure_warning(
    index: usize,
    total: usize,
    playlist: &LibraryPlaylist,
    error: &anyhow::Error,
) -> String {
    let attributes = playlist.attributes.as_ref();
    let can_edit = attributes.and_then(|attributes| attributes.can_edit);
    let has_catalog = attributes.and_then(|attributes| attributes.has_catalog);
    format!(
        "Could not import an Apple Music playlist (playlist {index}/{total}, \
         can_edit={can_edit:?}, has_catalog={has_catalog:?}), trying again at the next \
         sign-in: {error:#}"
    )
}

/// Imports what comes in from Apple once: first the Rune playlists, mixes and likes that a
/// removed library of the same account left are taken over, with the notes that they were
/// imported (see `apple_music_account::attach`); then the library's playlists, unless they were
/// imported before (see `import_playlists`); then its likes, unless they were imported before
/// (see `import_likes`). When no sync was made yet, what came in is kept as the base of the first
/// sync: each playlist before it is made (see `apple_music_sync::journal_import`), and the likes
/// before they are noted as imported (see `apple_music_sync::note_import`); last, the ids of the
/// account are kept beside the records (see `apple_music_account::note`). Each step that fails
/// is logged and left for the next sign-in; so is everything while the sync state cannot be
/// read, as it may note playlists that are not to come in, and nothing can be noted in it: a
/// like that came into Rune without the base it came with would be taken for one Rune made, and
/// go back to Apple once Apple unliked it.
pub(crate) async fn import(binding: &AppleMusicBinding) {
    let sign_in = ImportSignIn::of(binding);
    let changes = sign_in.changes;
    let (ready, mut read) = apple_music_account::attach(binding).await;
    if !ready {
        return;
    }
    // The playlist that holds the catalog songs of Rune's mixes is Rune's, not one of the
    // user's, and a playlist a sync noted as deleted in Rune stays out.
    let synced = match apple_music_sync::state::read(binding).await {
        Ok(state) => state.unwrap_or_default(),
        Err(error) => {
            log::warn!(
                "Could not read the Apple Music sync state; the playlists and the likes are \
                 imported at a later sign-in: {error:#}"
            );
            return;
        }
    };
    // The library's songs, once read under this sign-in, which tell the account of the
    // playlists noted as the base of the first sync (see `apple_music_sync::journal_import`),
    // and which the likes are read of.
    let mut songs = None;
    let mut unread = false;
    if !binding.rune_playlists.imported().await {
        if !synced.synced {
            match binding.read_current_songs().await {
                Ok(list) if binding.token_changes() == changes => songs = Some(list),
                Ok(_) => return,
                Err(error) => {
                    log::warn!(
                        "Could not read the Apple Music songs; the likes, and the playlists that \
                         cannot be told to be of the account of the sync state, are imported at a \
                         later sign-in: {error}"
                    );
                    unread = true;
                }
            }
        }
        match import_playlists(binding, &sign_in, read.take(), &synced, songs.as_deref()).await {
            Ok((complete, playlists)) => {
                read = Some(playlists);
                if complete
                    && let Err(error) = binding
                        .rune_playlists
                        .mark_imported_fenced(binding.fence(changes))
                        .await
                {
                    log::warn!(
                        "Could not note that the Apple Music playlists were imported: {error:#}"
                    );
                }
            }
            Err(error) => log::warn!(
                "Could not import the Apple Music playlists, trying again at the next sign-in: {error:#}"
            ),
        }
    }
    if !unread && !binding.rune_likes.imported().await {
        match import_likes(binding, changes, &mut songs).await {
            // Noted as the base of the first sync before they come into Rune, so likes that
            // came in always have the base they came in with: an import cut short and run again
            // keeps the first one. Noted as imported once they came in, else imported again at
            // the next sign-in, which adds nothing twice.
            Ok(Some(tracks)) => {
                if binding.token_changes() == changes
                    && apple_music_sync::note_import(
                        binding,
                        &sign_in,
                        songs.as_deref(),
                        Some(&tracks),
                        read.as_deref(),
                    )
                    .await
                    && let Some(songs) = songs.as_deref()
                    && let Err(error) = keep_imported_likes(binding, &sign_in, songs, &tracks).await
                {
                    log::warn!(
                        "Could not import the Apple Music likes, trying again at the next \
                         sign-in: {error:#}"
                    );
                }
            }
            Ok(None) => {}
            Err(error) => log::warn!(
                "Could not import the Apple Music likes, trying again at the next sign-in: {error:#}"
            ),
        }
    }
    // What was read may be of the account that signed in before; the import that the new
    // sign-in starts notes its own.
    if binding.token_changes() == changes {
        apple_music_sync::note_import(binding, &sign_in, songs.as_deref(), None, read.as_deref())
            .await;
        apple_music_account::note(
            binding,
            changes,
            songs
                .iter()
                .flat_map(|songs| apple_music_account::library_song_ids(songs)),
            read.iter().flatten().map(|playlist| playlist.id.clone()),
        )
        .await;
    }
}

/// Imports the playlists of the library into Rune's, with their names and their songs in order,
/// in the group of Apple Music's playlists, from `read` or else as Apple has them now. Every
/// playlist of the library comes in, those the user cannot change too, as the Favourite Songs or
/// one subscribed to, but the one that holds the catalog songs of Rune's mixes (see
/// `apple_music_sync::is_holding_playlist`) and those a sync noted as deleted in Rune, both as
/// `synced`, the sync state, says. Each is
/// written whole as it is imported, so an import cut short imports what is still missing at the
/// next sign-in and nothing twice, and the lists that show the playlists reload. The playlists
/// are read one after another, so the import adds little to what Apple is asked at once. One
/// that fails is logged and left for the next sign-in. A change of the sign-in stops it:
/// `sign_in` is the sign-in the import began under, taken before `read` was read, and `songs` the
/// library's songs it read, which tell the account with the playlists. Answers whether every
/// playlist is in, and Apple's playlists.
async fn import_playlists(
    binding: &AppleMusicBinding,
    sign_in: &ImportSignIn,
    read: Option<Vec<LibraryPlaylist>>,
    synced: &SyncState,
    songs: Option<&AppleSongs>,
) -> Result<(bool, Vec<LibraryPlaylist>)> {
    let playlists = match read {
        Some(playlists) => playlists,
        None => binding
            .read_library_playlists()
            .await
            .context("reading library playlist list")?,
    };
    // One the user removed before the import was finished stays removed.
    let imported = binding
        .rune_playlists
        .imported_sources()
        .await
        .context("reading imported playlist sources")?;
    // The playlists an import made before whose note of being made was lost are noted now; the
    // import is not done until they are.
    let mut complete = true;
    if !synced.synced
        && let Err(error) = apple_music_sync::confirm_imports(binding, sign_in).await
    {
        log::warn!("Could not note the Apple Music playlists imported before: {error:#}");
        complete = false;
    }
    let total = playlists.len();
    for (idx, playlist) in playlists.iter().enumerate() {
        if imported.contains(&playlist.id)
            || synced.deleted_apple_playlists.contains(&playlist.id)
            || is_asked_for(playlist, synced)
            || apple_music_sync::is_holding_playlist(
                playlist,
                synced.holding_playlist_id.as_deref(),
            )
        {
            continue;
        }
        if binding.token_changes() != sign_in.changes {
            log::info!("Stopped importing the Apple Music playlists: the sign-in changed");
            return Ok((false, playlists));
        }
        let index = idx + 1;
        match import_playlist(
            binding,
            playlist,
            sign_in,
            (!synced.synced).then_some((playlists.as_slice(), songs)),
        )
        .await
        {
            Ok(true) => binding.content_changed(),
            Ok(false) => {}
            Err(error) => {
                log::warn!(
                    "{}",
                    playlist_import_failure_warning(index, total, playlist, &error)
                );
                complete = false;
            }
        }
    }
    Ok((
        complete && binding.token_changes() == sign_in.changes,
        playlists,
    ))
}

/// Whether `playlist` may be one a sync asked Apple to make and never heard back about (see
/// `SyncState::pending_creates`), which the next sync binds to its Rune playlist rather than
/// bring in. An import does not read the folders, so the name alone tells; one there was before
/// the request is not its answer.
fn is_asked_for(playlist: &LibraryPlaylist, synced: &SyncState) -> bool {
    let name = playlist
        .attributes
        .as_ref()
        .and_then(|attributes| attributes.name.as_deref());
    synced
        .pending_creates
        .iter()
        .any(|create| Some(create.name.as_str()) == name && !create.before.contains(&playlist.id))
}

/// Imports one playlist for the sign-in `sign_in`, and, when it is to be the base of the
/// first sync (`as_base`, the playlists Apple lists, which tell the account), notes it as such
/// before it is made, so a playlist made is never left without its base; answers whether it was made, which it is not when it was imported
/// meanwhile, or when the sign-in changed while its songs were read: they may be another
/// account's.
async fn import_playlist(
    binding: &AppleMusicBinding,
    playlist: &LibraryPlaylist,
    sign_in: &ImportSignIn,
    as_base: Option<(&[LibraryPlaylist], Option<&AppleSongs>)>,
) -> Result<bool> {
    let songs = binding
        .read_library_playlist_songs(&playlist.id)
        .await
        .context("reading playlist tracks")?;
    if binding.token_changes() != sign_in.changes {
        return Ok(false);
    }
    let tracks: Vec<(String, TrackAbout)> = songs
        .iter()
        .filter_map(|song| {
            let track = listed_track(song)?;
            let about = track_about(&track, SongRef::Library(song));
            Some((track, about))
        })
        .collect();
    let name = playlist
        .attributes
        .as_ref()
        .and_then(|attributes| attributes.name.as_deref())
        .unwrap_or_default();
    let id = Uuid::new_v4().to_string();
    // The entries are made with occurrences known before, which the base notes, so the first
    // sync tells each entry by its occurrence.
    let occurrences: Vec<String> = tracks.iter().map(|_| Uuid::new_v4().to_string()).collect();
    if let Some((listed, songs)) = as_base {
        apple_music_sync::journal_import(
            binding,
            sign_in,
            listed,
            songs,
            playlist,
            &id,
            name,
            &tracks,
            &occurrences,
        )
        .await
        .context("noting the imported playlist as the base of the first sync")?;
    }
    let entries = tracks
        .into_iter()
        .zip(occurrences)
        .map(|((track, about), occurrence)| StoredEntry {
            occurrence,
            track,
            about,
        })
        .collect();
    let made = binding
        .rune_playlists
        .bring_in(
            StoredPlaylist {
                id: id.clone(),
                name: name.to_owned(),
                group: APPLE_MUSIC_PLAYLIST_GROUP.to_owned(),
                entries,
                imported_from: Some(playlist.id.clone()),
                merged_by: None,
            },
            Some(binding.fence(sign_in.changes)),
        )
        .await
        .context("saving imported playlist")?
        .is_some();
    // What was noted is done: the base tells the playlist was made.
    if made && as_base.is_some() {
        apple_music_sync::confirm_imports(binding, sign_in)
            .await
            .context("noting that the imported playlist was made")?;
    }
    Ok(made)
}

/// Reads the songs the user likes on Apple, to import into Rune's likes (see `keep_imported_likes`).
/// Apple has no list of liked songs, only a rating per song, so the ratings of the library's
/// songs are read in steps, in the order the library lists them, which is the order they were
/// added in. The songs are those Apple lists now, as `songs` holds them once read under the
/// sign-in, never a list kept from before, which may lack songs added since. Answers None when
/// the sign-in `changes` counts changed meanwhile, which stops it. A step that fails fails it,
/// and the next sign-in reads everything again. The songs read go to `songs` once they are read
/// under the sign-in, also when a later step fails. Answers the library songs liked on Apple, by
/// track, once every step was read.
async fn import_likes(
    binding: &AppleMusicBinding,
    changes: u64,
    songs: &mut Option<Arc<AppleSongs>>,
) -> Result<Option<Vec<String>>> {
    let list = match songs {
        Some(list) => Arc::clone(list),
        None => {
            let list = binding
                .read_current_songs()
                .await
                .context("reading current library songs")?;
            if binding.token_changes() != changes {
                return Ok(None);
            }
            *songs = Some(Arc::clone(&list));
            list
        }
    };
    let tracks: Vec<String> = list
        .entries()
        .filter(|(_, song)| is_library_song(song))
        .map(|(track, _)| track.to_owned())
        .collect();
    let library_song_count = tracks.len();
    let total_batches = tracks.len().div_ceil(RATING_BATCH);
    let mut liked = Vec::new();
    for (batch_idx, batch) in tracks.chunks(RATING_BATCH).enumerate() {
        let batch_index = batch_idx + 1;
        let rated = binding.liked_library_songs(batch).await.with_context(|| {
            format!(
                "reading library song ratings for batch {batch_index}/{total_batches} \
                 ({library_song_count} library songs)"
            )
        })?;
        if binding.token_changes() != changes {
            log::info!("Stopped importing the Apple Music likes: the sign-in changed");
            return Ok(None);
        }
        liked.extend(batch.iter().filter(|track| rated.contains(*track)).cloned());
    }
    Ok(Some(liked))
}

/// Keeps the songs `liked`, by track, as `import_likes` read them of `songs` under `sign_in`, in
/// Rune's likes, once they were noted as the base of the first sync: as older than every song
/// Rune's likes know, so a song liked or unliked in Rune meanwhile or before keeps what the user
/// made of it, under either key of the song. Then notes the likes as imported once every like
/// noted as a base, by this import or one before it or a sync, is in Rune: one Apple did not show
/// this time waits for a sync that asks Apple about it. Each is written under the sign-in alone,
/// as it is written: nothing is once another signed in, as what was read is another account's.
async fn keep_imported_likes(
    binding: &AppleMusicBinding,
    sign_in: &ImportSignIn,
    songs: &AppleSongs,
    liked: &[String],
) -> Result<()> {
    // Each write is made under the sign-in alone, as it is made (see `AppleMusicBinding::fence`).
    if !liked.is_empty()
        && binding
            .rune_likes
            .import_fenced(
                liked.iter().map(|track| binding.like_keys(track)).collect(),
                binding.fence(sign_in.changes),
            )
            .await
            .context("saving imported likes")?
            .is_none()
    {
        return Ok(());
    }
    let noted = apple_music_sync::state::read(binding)
        .await?
        .and_then(|state| state.likes)
        .unwrap_or_default();
    let keys = apple_music_sync::state::SongKeys::of_songs(songs);
    let decided: std::collections::HashSet<String> = binding
        .rune_likes
        .list()
        .await?
        .iter()
        .map(|like| keys.key(&like.id))
        .collect();
    if !noted.iter().all(|key| decided.contains(key)) {
        log::info!("Some Apple Music likes noted are not in Rune yet; a sync brings them in");
        return Ok(());
    }
    binding
        .rune_likes
        .mark_imported_fenced(binding.fence(sign_in.changes))
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    use apple_music::models::LibraryPlaylistAttributes;
    use apple_music::test_fixtures::{FixtureServer, Reply};
    use apple_music::{AppleMusicClient, RetryPolicy};
    use serde_json::json;
    use tempfile::TempDir;
    use tokio::sync::oneshot;
    use uuid::Uuid;

    use super::*;
    use crate::apple_music_binding::Tokens;
    use crate::service::registry::SystemClock;
    use crate::utils::{Broadcaster, RinfRustSignal};

    const SECRET_DEV_TOKEN: &str = "secret-dev-token-999";
    const SECRET_USER_TOKEN: &str = "secret-user-token-999";

    struct NoopBroadcaster;

    impl Broadcaster for NoopBroadcaster {
        fn broadcast(&self, _signal: &dyn RinfRustSignal) {}
    }

    fn fast_retry() -> RetryPolicy {
        RetryPolicy {
            max_attempts: 2,
            base_delay: Duration::from_millis(5),
            max_delay: Duration::from_millis(20),
            max_retry_after: Duration::from_secs(1),
        }
    }

    fn signed_in_binding(fixtures: &FixtureServer) -> (TempDir, Arc<AppleMusicBinding>) {
        let dir = tempfile::tempdir().unwrap();
        let base_url = fixtures.base_url.clone();
        let binding = AppleMusicBinding::new(
            Uuid::new_v4(),
            move |tokens| {
                AppleMusicClient::builder(tokens)
                    .base_url(base_url.clone())
                    .storefront("us")
                    .retry_policy(fast_retry())
                    .build()
            },
            dir.path(),
            Arc::new(NoopBroadcaster),
            Arc::new(SystemClock),
        );
        binding.sign_in(Tokens::new(SECRET_DEV_TOKEN, SECRET_USER_TOKEN).unwrap());
        (dir, binding)
    }

    fn playlist_fixture(
        id: &str,
        name: &str,
        can_edit: Option<bool>,
        has_catalog: Option<bool>,
    ) -> LibraryPlaylist {
        LibraryPlaylist {
            id: id.to_owned(),
            kind: "library-playlists".to_owned(),
            href: None,
            attributes: Some(LibraryPlaylistAttributes {
                can_edit,
                has_catalog,
                name: Some(name.to_owned()),
                ..LibraryPlaylistAttributes::default()
            }),
            relationships: None,
        }
    }

    /// CodeRabbit 4809028967: likes read under a sign-in that another replaces while their write
    /// waits for the store are not kept in Rune.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn likes_whose_write_waits_while_another_signs_in_are_not_kept() {
        let fixtures = FixtureServer::start().await;
        fixtures.on(
            "GET",
            "/v1/me/storefront",
            Reply::fixture("storefront.json"),
        );
        let (_dir, binding) = signed_in_binding(&fixtures);
        let sign_in = ImportSignIn::of(&binding);
        // Another write holds the store of the likes.
        let (go, wait) = mpsc::channel::<()>();
        let (held, holding) = oneshot::channel::<()>();
        let holder = tokio::spawn({
            let binding = Arc::clone(&binding);
            async move {
                binding
                    .rune_likes
                    .store()
                    .change(move |_| {
                        let _ = held.send(());
                        let _ = wait.recv();
                        Ok(())
                    })
                    .await
            }
        });
        holding.await.unwrap();
        let keeping = tokio::spawn({
            let binding = Arc::clone(&binding);
            async move {
                keep_imported_likes(
                    &binding,
                    &sign_in,
                    &AppleSongs::default(),
                    &["i.1".to_owned()],
                )
                .await
            }
        });
        // The import checked the sign-in, and waits for the store; another account signs in.
        tokio::time::sleep(Duration::from_millis(300)).await;
        binding.sign_in(Tokens::new("another-dev-token", "another-user-token").unwrap());
        go.send(()).unwrap();
        holder.await.unwrap().unwrap();
        let _ = keeping.await.unwrap();
        assert!(!binding.rune_likes.is_liked(&["i.1"]).await.unwrap());
        assert!(!binding.rune_likes.imported().await);
    }

    /// CodeRabbit 4798947518: likes read under a sign-in that another replaced since are neither
    /// kept in Rune nor noted as imported, so the next sign-in imports its own.
    #[tokio::test]
    async fn likes_read_under_a_sign_in_another_replaced_are_neither_kept_nor_noted_imported() {
        let fixtures = FixtureServer::start().await;
        fixtures.on(
            "GET",
            "/v1/me/storefront",
            Reply::fixture("storefront.json"),
        );
        let (_dir, binding) = signed_in_binding(&fixtures);
        let sign_in = ImportSignIn::of(&binding);
        binding.sign_in(Tokens::new("another-dev-token", "another-user-token").unwrap());
        keep_imported_likes(
            &binding,
            &sign_in,
            &AppleSongs::default(),
            &["i.1".to_owned()],
        )
        .await
        .unwrap();
        assert!(!binding.rune_likes.is_liked(&["i.1"]).await.unwrap());
        assert!(!binding.rune_likes.imported().await);
    }

    #[tokio::test]
    async fn playlist_list_failure_logs_direct_apple_error_and_step() {
        let fixtures = FixtureServer::start().await;
        fixtures
            .on(
                "GET",
                "/v1/me/library/playlists",
                Reply::fixture_status(401, "error_unauthorized.json"),
            )
            .on(
                "GET",
                "/v1/me/storefront",
                Reply::fixture("storefront.json"),
            );
        let (_dir, binding) = signed_in_binding(&fixtures);

        let err = import_playlists(
            &binding,
            &ImportSignIn::of(&binding),
            None,
            &SyncState::default(),
            None,
        )
        .await
        .unwrap_err();
        let text = format!("{err:#}");
        assert!(text.contains("reading library playlist list"), "{text}");
        assert!(text.contains("Apple Music refused the request"), "{text}");
        assert!(!text.contains(SECRET_DEV_TOKEN), "{text}");
        assert!(!text.contains(SECRET_USER_TOKEN), "{text}");
    }

    #[tokio::test]
    async fn playlist_tracks_failure_carries_index_attributes_and_redacts_private_fields() {
        let fixtures = FixtureServer::start().await;
        fixtures
            .on(
                "GET",
                "/v1/me/library/playlists/p.secretDiary/tracks",
                Reply::fixture_status(401, "error_unauthorized.json"),
            )
            .on(
                "GET",
                "/v1/me/storefront",
                Reply::fixture("storefront.json"),
            );
        let (_dir, binding) = signed_in_binding(&fixtures);
        let playlist = playlist_fixture(
            "p.secretDiary",
            "My Secret Diary Playlist",
            Some(false),
            Some(true),
        );

        let err = import_playlist(&binding, &playlist, &ImportSignIn::of(&binding), None)
            .await
            .unwrap_err();
        let warning = playlist_import_failure_warning(2, 5, &playlist, &err);
        assert!(warning.contains("playlist 2/5"), "{warning}");
        assert!(warning.contains("can_edit=Some(false)"), "{warning}");
        assert!(warning.contains("has_catalog=Some(true)"), "{warning}");
        assert!(warning.contains("reading playlist tracks"), "{warning}");
        assert!(
            warning.contains("Apple Music refused the request"),
            "{warning}"
        );
        for secret in [
            "My Secret Diary Playlist",
            "p.secretDiary",
            SECRET_DEV_TOKEN,
            SECRET_USER_TOKEN,
        ] {
            assert!(!warning.contains(secret), "leaked {secret:?}: {warning}");
        }
    }

    #[tokio::test]
    async fn import_likes_distinguishes_current_songs_failure_from_ratings_batch_failure() {
        // Case 1: current_songs fails with 401 + storefront 401 -> SignedOut.
        let songs_fail = FixtureServer::start().await;
        songs_fail
            .on(
                "GET",
                "/v1/me/library/songs",
                Reply::fixture_status(401, "error_unauthorized.json"),
            )
            .on(
                "GET",
                "/v1/me/library/playlists",
                Reply::json(json!({"data": []})),
            )
            .on(
                "GET",
                "/v1/me/storefront",
                Reply::fixture_status(401, "error_unauthorized.json"),
            );
        let (_dir1, binding1) = signed_in_binding(&songs_fail);

        let err1 = import_likes(&binding1, binding1.token_changes(), &mut None)
            .await
            .unwrap_err();
        let text1 = format!("{err1:#}");
        assert!(text1.contains("reading current library songs"), "{text1}");
        assert!(text1.contains("Apple Music is not signed in"), "{text1}");
        assert!(!text1.contains("batch"), "{text1}");
        assert!(!text1.contains(SECRET_DEV_TOKEN), "{text1}");
        assert!(!text1.contains(SECRET_USER_TOKEN), "{text1}");

        // Case 2: current_songs succeeds with RATING_BATCH + 1 library songs,
        // batch 1 ratings succeed, batch 2 ratings fail with 401 (Refused).
        let ratings_fail = FixtureServer::start().await;
        let songs: Vec<_> = (0..(RATING_BATCH + 1))
            .map(|n| {
                let id = format!("i.secretSong{n:04}");
                json!({
                    "id": id,
                    "type": "library-songs",
                    "attributes": {
                        "name": format!("Secret Song {n}"),
                        "albumName": "Album",
                        "artistName": "Artist",
                        "durationInMillis": 120000,
                        "playParams": {"id": id, "kind": "song", "isLibrary": true}
                    }
                })
            })
            .collect();
        ratings_fail
            .on(
                "GET",
                "/v1/me/library/songs",
                Reply::json(json!({"data": songs})),
            )
            .on(
                "GET",
                "/v1/me/library/playlists",
                Reply::json(json!({"data": []})),
            );
        for _ in 0..RATING_BATCH.div_ceil(apple_music::ID_BATCH) {
            ratings_fail.on(
                "GET",
                "/v1/me/ratings/library-songs",
                Reply::json(json!({"data": []})),
            );
        }
        ratings_fail
            .on(
                "GET",
                "/v1/me/ratings/library-songs",
                Reply::fixture_status(401, "error_unauthorized.json"),
            )
            .on(
                "GET",
                "/v1/me/storefront",
                Reply::fixture("storefront.json"),
            );
        let (_dir2, binding2) = signed_in_binding(&ratings_fail);

        let err2 = import_likes(&binding2, binding2.token_changes(), &mut None)
            .await
            .unwrap_err();
        let text2 = format!("{err2:#}");
        assert!(
            text2.contains("reading library song ratings for batch 2/2 (401 library songs)"),
            "{text2}"
        );
        assert!(text2.contains("Apple Music refused the request"), "{text2}");
        for secret in [
            "i.secretSong",
            "Secret Song",
            SECRET_DEV_TOKEN,
            SECRET_USER_TOKEN,
        ] {
            assert!(!text2.contains(secret), "leaked {secret:?}: {text2}");
        }
    }
}
