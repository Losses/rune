// Device-wide online lyrics looked up at a fake LRCLIB once the user allows it, across Apple
// Music, Subsonic, and local libraries.

use crate::messages::{
    GetOnlineLyricsRequest, LyricContentLine, OnlineLyricsSettingsUpdated, SetOnlineLyricsRequest,
};

const SYNCED_LYRICS: &str = r#"{"duration":200.0,"instrumental":false,"plainLyrics":"one\ntwo","syncedLyrics":"[00:01.00]one\n[00:03.50]two"}"#;

/// Reads whether this device allows looking up lyrics online.
async fn get_online_lyrics(node: &Arc<NodeContext>) -> Result<bool> {
    let request = GetOnlineLyricsRequest { call_id: None };
    Ok(request
        .handle(node.clone(), None, &request)
        .await?
        .context("get online lyrics response")?
        .enabled)
}

/// Allows or stops device-wide online lyrics lookups, as Settings > Playback > Online Services
/// does.
async fn set_online_lyrics(node: &Arc<NodeContext>, enabled: bool) -> Result<()> {
    let request = SetOnlineLyricsRequest {
        enabled,
        clear_cache: false,
        call_id: None,
    };
    request.handle(node.clone(), None, &request).await?;
    Ok(())
}

/// Resets device-wide online lyrics consent and deletes the kept cache, as Factory Reset does.
async fn reset_online_lyrics_request(node: &Arc<NodeContext>) -> Result<()> {
    let request = SetOnlineLyricsRequest {
        enabled: false,
        clear_cache: true,
        call_id: None,
    };
    request.handle(node.clone(), None, &request).await?;
    Ok(())
}

/// Writes a minimal FLAC file `seconds` long with Vorbis comments `tags` so TagLib reads exact
/// native tags without relying on path/directory fallbacks.
fn write_tagged_flac(path: &Path, seconds: u32, tags: &[(&str, &str)]) -> Result<()> {
    const SAMPLE_RATE: u64 = 44_100;
    fn block(output: &mut Vec<u8>, kind: u8, last: bool, body: &[u8]) -> Result<()> {
        let length = u32::try_from(body.len())?;
        anyhow::ensure!(length < 1 << 24, "a FLAC metadata block is too long");
        output.push(kind | if last { 0x80 } else { 0 });
        output.extend(&length.to_be_bytes()[1..]);
        output.extend(body);
        Ok(())
    }

    let mut info = Vec::new();
    info.extend(4096u16.to_be_bytes());
    info.extend(4096u16.to_be_bytes());
    info.extend([0; 6]);
    let samples = SAMPLE_RATE * u64::from(seconds);
    info.extend(((SAMPLE_RATE << 44) | (15 << 36) | samples).to_be_bytes());
    info.extend([0; 16]);

    let mut comments = Vec::new();
    let vendor = b"rune test fixture";
    comments.extend(u32::try_from(vendor.len())?.to_le_bytes());
    comments.extend(vendor);
    comments.extend(u32::try_from(tags.len())?.to_le_bytes());
    for (key, value) in tags {
        let comment = format!("{key}={value}");
        comments.extend(u32::try_from(comment.len())?.to_le_bytes());
        comments.extend(comment.as_bytes());
    }

    let mut file = b"fLaC".to_vec();
    block(&mut file, 0, false, &info)?;
    block(&mut file, 4, false, &comments)?;
    // Keep the file above 128 bytes so TagLib's ID3v1 tail probe can seek on macOS.
    block(&mut file, 1, true, &[0; 128])?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, file)?;
    Ok(())
}

/// An Apple Music library on a node whose user allowed device-wide online lyrics, and the fake
/// LRCLIB it looks them up at.
async fn open_apple_with_lyrics(dir: &Path) -> Result<(OpenApple, Arc<FakeLrclib>)> {
    let apple = open_apple(dir).await?;
    set_online_lyrics(&apple.node, true).await?;
    let lrclib = apple.lrclib.clone();
    Ok((apple, lrclib))
}

async fn lyric_lines(apple: &OpenApple, track: &str) -> Result<Vec<LyricContentLine>> {
    Ok(dispatch_gui_request(
        &apple.fixture.global_params,
        &GetLyricByTrackIdRequest {
            call_id: None,
            item: Some(song_ref(apple, track)),
        },
    )
    .await?
    .context("lyrics")?
    .lines)
}

/// What the binding of `apple` declares for the lyrics of its items under `apple.node`'s online
/// lyrics setting.
fn lyric_capability(apple: &OpenApple) -> RequestCapability {
    use crate::macros::item_capability_snapshot;
    use crate::request_owner::Implementation;

    item_capability_snapshot(
        None,
        &Implementation::Service(apple.binding.clone())
            .item_slots(apple.node.online_lyrics.allowed()),
    )
    .get_lyric_by_track_id_request
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_apple_song_gets_its_synced_lyrics_from_lrclib_and_keeps_them() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (apple, lrclib) = open_apple_with_lyrics(dir.path()).await?;
    lrclib.answer("/api/get", Some((200, SYNCED_LYRICS)));
    let lines = lyric_lines(&apple, "i.s1").await?;
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].sections[0].content, "one");
    assert_eq!(lines[1].start_time, 3500);
    let asked = lrclib.asked();
    assert_eq!(asked.len(), 1, "{asked:?}");
    // The song is asked for by its title, credit, album and length.
    assert!(
        asked[0].contains("track_name=First+Light&artist_name=Artist+One&album_name=Dawn+Album"),
        "{asked:?}"
    );
    assert!(asked[0].ends_with("&duration=200"), "{asked:?}");
    // A replay does not ask again, even when LRCLIB is gone.
    lrclib.answer("/api/get", None);
    assert_eq!(lyric_lines(&apple, "i.s1").await?.len(), 2);
    assert_eq!(lrclib.asked().len(), 1);
    apple.finish().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_an_exact_match_the_search_picks_the_result_of_the_songs_length() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (apple, lrclib) = open_apple_with_lyrics(dir.path()).await?;
    lrclib.answer("/api/get", Some((404, "{}")));
    lrclib.answer(
        "/api/search",
        Some((
            200,
            r#"[
                {"trackName":"First Light","duration":260,"instrumental":false,"plainLyrics":"wrong","syncedLyrics":null},
                {"trackName":"first light","duration":201,"instrumental":false,"plainLyrics":"right","syncedLyrics":null}
            ]"#,
        )),
    );
    let lines = lyric_lines(&apple, "i.s1").await?;
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].sections[0].content, "right");
    assert_eq!(lrclib.asked().len(), 2);
    apple.finish().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn plain_lyrics_show_untimed_and_an_instrumental_has_no_lines_and_is_not_asked_again()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let (apple, lrclib) = open_apple_with_lyrics(dir.path()).await?;
    lrclib.answer(
        "/api/get",
        Some((
            200,
            r#"{"duration":200,"instrumental":false,"plainLyrics":"one\ntwo","syncedLyrics":null}"#,
        )),
    );
    let lines = lyric_lines(&apple, "i.s1").await?;
    assert_eq!(lines.len(), 2);
    assert_eq!((lines[0].start_time, lines[0].end_time), (0, 0));
    lrclib.answer(
        "/api/get",
        Some((
            200,
            r#"{"duration":200,"instrumental":true,"plainLyrics":null,"syncedLyrics":null}"#,
        )),
    );
    assert!(lyric_lines(&apple, "i.s2").await?.is_empty());
    let asked = lrclib.asked().len();
    assert!(lyric_lines(&apple, "i.s2").await?.is_empty());
    assert_eq!(lrclib.asked().len(), asked);
    apple.finish().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_miss_is_kept_but_a_failure_to_ask_is_not() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (apple, lrclib) = open_apple_with_lyrics(dir.path()).await?;
    lrclib.answer("/api/get", Some((404, "{}")));
    lrclib.answer("/api/search", Some((200, "[]")));
    assert!(lyric_lines(&apple, "i.s1").await?.is_empty());
    assert_eq!(lrclib.asked().len(), 2);
    assert!(lyric_lines(&apple, "i.s1").await?.is_empty());
    assert_eq!(lrclib.asked().len(), 2, "a miss was asked for again");

    // Offline: no lines and no error, and the song is asked about again once back online.
    lrclib.answer("/api/get", None);
    assert!(lyric_lines(&apple, "i.s2").await?.is_empty());
    assert!(lyric_lines(&apple, "i.s2").await?.is_empty());
    assert_eq!(lrclib.asked().len(), 4);
    lrclib.answer("/api/get", Some((200, SYNCED_LYRICS)));
    assert_eq!(lyric_lines(&apple, "i.s2").await?.len(), 2);
    apple.finish().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rate_limit_is_not_a_miss_and_holds_back_every_lookup_for_a_while() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (apple, lrclib) = open_apple_with_lyrics(dir.path()).await?;
    lrclib.answer("/api/get", Some((429, "")));
    assert!(lyric_lines(&apple, "i.s1").await?.is_empty());
    assert_eq!(lrclib.asked().len(), 1, "a lookup was retried");
    // Another song is not asked about while LRCLIB asked to be left alone.
    lrclib.answer("/api/get", Some((200, SYNCED_LYRICS)));
    assert!(lyric_lines(&apple, "i.s2").await?.is_empty());
    assert_eq!(lrclib.asked().len(), 1);
    // Once the wait is over, the songs are asked about again: the refusal was no answer.
    apple.clock.advance(std::time::Duration::from_secs(61));
    assert_eq!(lyric_lines(&apple, "i.s1").await?.len(), 2);
    assert_eq!(lrclib.asked().len(), 2);
    apple.finish().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_apple_song_has_no_lyrics_and_asks_no_one_until_the_user_allows_the_lookups()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let heard = Arc::new(Heard::default());
    let apple = open_apple_with(
        dir.path(),
        AppleOptions {
            heard: Some(heard.clone()),
            ..AppleOptions::default()
        },
    )
    .await?;
    let node = &apple.node;
    let lrclib = apple.lrclib.clone();
    lrclib.answer("/api/get", Some((200, SYNCED_LYRICS)));
    let announced = || {
        heard
            .placed::<OnlineLyricsSettingsUpdated>("OnlineLyricsSettingsUpdated")
            .into_iter()
            .map(|(_, updated)| updated.enabled)
            .next_back()
    };

    // Device-wide online lyrics default to off, so Apple songs have no lyrics and nothing goes to
    // LRCLIB.
    assert!(apple.binding.is_signed_in());
    assert!(!get_online_lyrics(node).await?);
    assert_eq!(lyric_capability(&apple), RequestCapability::Hidden);
    let refused = lyric_lines(&apple, "i.s1")
        .await
        .err()
        .context("lyrics before the lookups were allowed")?;
    assert!(unsupported(&refused), "{refused:#}");
    assert!(lrclib.asked().is_empty());

    // The user allows online lyrics: Apple songs gain lyrics, UI hears the update, and LRCLIB is
    // queried.
    set_online_lyrics(node, true).await?;
    assert!(get_online_lyrics(node).await?);
    assert_eq!(lyric_capability(&apple), RequestCapability::Available);
    assert_eq!(announced(), Some(true));
    assert_eq!(lyric_lines(&apple, "i.s1").await?.len(), 2);
    assert_eq!(lrclib.asked().len(), 1);

    // The user stops them: Apple songs lose lyrics again and nothing is asked.
    set_online_lyrics(node, false).await?;
    assert!(!get_online_lyrics(node).await?);
    assert_eq!(lyric_capability(&apple), RequestCapability::Hidden);
    assert_eq!(announced(), Some(false));
    for track in ["i.s1", "i.s2"] {
        let refused = lyric_lines(&apple, track)
            .await
            .err()
            .context("lyrics after the lookups were stopped")?;
        assert!(unsupported(&refused), "{refused:#}");
    }
    assert_eq!(lrclib.asked().len(), 1);
    apple.finish().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_ui_hears_whether_the_playing_apple_song_has_lyrics_when_the_user_changes_the_lookups()
-> Result<()> {
    use crate::messages::{LoadPlay, PlayingItemCapabilities};

    let dir = tempfile::tempdir()?;
    let (apple, heard) = open_apple_heard(dir.path()).await?;
    let song = song_ref(&apple, "i.s1");
    apple
        .run(&load_items(vec![song.clone()], LoadPlay::Pause, 30.0))
        .await?;
    let told = told_before_its_status(&heard, &song).await?;
    assert_eq!(
        told.get_lyric_by_track_id_request,
        RequestCapability::Hidden,
        "{told:?}"
    );
    // The rest is as for any signed-in Apple Music library.
    assert_eq!(told.get_liked_request, RequestCapability::Available);

    for (enabled, capability) in [
        (true, RequestCapability::Available),
        (false, RequestCapability::Hidden),
    ] {
        set_online_lyrics(&apple.node, enabled).await?;
        wait_until("the UI to hear whether the song has lyrics", || async {
            Ok(heard
                .placed::<PlayingItemCapabilities>("PlayingItemCapabilities")
                .into_iter()
                .map(|(_, told)| told)
                .rfind(|told| told.item.as_ref() == Some(&song))
                .filter(|told| told.get_lyric_by_track_id_request == capability)
                .map(|_| ()))
        })
        .await?;
    }
    apple.finish().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn allowed_lookups_of_lyrics_survive_a_restart_and_a_sign_out() -> Result<()> {
    use crate::macros::item_capability_snapshot;
    use crate::messages::SignOutServiceLibraryRequest;
    use crate::request_owner::Implementation;
    use crate::service::item_slots;
    use crate::utils::sign_out_service_library_on_node;

    let dir = tempfile::tempdir()?;
    let apple = open_apple(dir.path()).await?;
    let record = apple.record;
    let id = record.0.to_string();
    set_online_lyrics(&apple.node, true).await?;

    // The app quits and starts again, and holds no binding for the library yet: global online
    // lyrics consent stays on.
    let restarted = restart_apple(apple).await?;
    let node = &restarted.node;
    assert!(node.services.apple_music_binding(record).is_none());
    assert!(get_online_lyrics(node).await?);
    let unbound = |node: &NodeContext| {
        let slots = item_slots(ServiceKind::AppleMusic, node.online_lyrics.allowed());
        item_capability_snapshot(None, &slots).get_lyric_by_track_id_request
    };
    assert_eq!(unbound(node), RequestCapability::Available);

    // Signing in and signing out keep the device-wide choice.
    restarted.sign_in(USER_TOKEN).await?;
    let binding = node
        .services
        .apple_music_binding(record)
        .context("signed-in binding")?;
    let sign_out = SignOutServiceLibraryRequest {
        record_id: id.clone(),
        call_id: None,
    };
    sign_out_service_library_on_node(&sign_out, node).await?;
    let held = || {
        item_capability_snapshot(
            None,
            &Implementation::Service(binding.clone()).item_slots(node.online_lyrics.allowed()),
        )
        .get_lyric_by_track_id_request
    };
    assert_eq!(held(), RequestCapability::Available);
    assert!(get_online_lyrics(node).await?);

    // Stopping lookups is kept too, and slots follow it immediately.
    set_online_lyrics(node, false).await?;
    assert_eq!(held(), RequestCapability::Hidden);
    assert_eq!(unbound(node), RequestCapability::Hidden);
    assert!(!get_online_lyrics(node).await?);
    restarted.finish().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removing_one_library_keeps_global_online_lyrics_while_factory_reset_clears_them()
-> Result<()> {
    use crate::service::online_lyrics::{allowed, kept_lyrics_folder};

    let dir = tempfile::tempdir()?;
    let heard = Arc::new(Heard::default());
    let apple = open_apple_with(
        dir.path(),
        AppleOptions {
            heard: Some(heard.clone()),
            ..AppleOptions::default()
        },
    )
    .await?;
    set_online_lyrics(&apple.node, true).await?;
    apple.lrclib.answer("/api/get", Some((200, SYNCED_LYRICS)));
    assert_eq!(lyric_lines(&apple, "i.s1").await?.len(), 2);
    use crate::service::online_lyrics::cache_root;
    let config = Path::new(&*apple.node.config_path).to_owned();
    let cache = Path::new(&*apple.node.cache_path).to_owned();
    let folder = kept_lyrics_folder(&config);
    let cache_folder = cache_root(&cache);
    assert!(cache_folder.join("entries").is_dir());

    // Removing a single service library record does not erase device-wide online lyrics.
    remove_apple(&apple, apple.record, false).await?;
    assert!(folder.exists());
    assert!(cache_folder.exists());
    assert!(allowed(&config));
    assert!(get_online_lyrics(&apple.node).await?);

    // A factory reset (clear_cache: true) deletes both config and cache online-lyrics folders,
    // disables lookups, and notifies the UI even when no library records remain.
    reset_online_lyrics_request(&apple.node).await?;
    assert!(!folder.exists());
    assert!(!cache_folder.exists());
    assert!(!allowed(&config));
    assert!(!get_online_lyrics(&apple.node).await?);
    let last_update = heard
        .placed::<OnlineLyricsSettingsUpdated>("OnlineLyricsSettingsUpdated")
        .into_iter()
        .map(|(_, updated)| updated.enabled)
        .next_back();
    assert_eq!(last_update, Some(false));
    apple.finish().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn local_tracks_prefer_own_lyrics_and_fall_back_to_lrclib_without_placeholders() -> Result<()>
{
    use ::database::actions::metadata::scan_audio_file;
    use ::database::entities::media_files::{self, Column};
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

    let dir = tempfile::tempdir()?;
    let (apple, lrclib) = open_apple_with_lyrics(dir.path()).await?;
    lrclib.answer("/api/get", Some((200, SYNCED_LYRICS)));
    let library = apple.fixture.global_params.test_library();
    let library_id = library.library_id;
    let media_root = Path::new(&library.media_root);

    let local_lyrics = |uuid: String| {
        let params = apple.fixture.global_params.clone();
        async move {
            Ok::<_, anyhow::Error>(
                dispatch_gui_request(
                    &params,
                    &GetLyricByTrackIdRequest {
                        call_id: None,
                        item: Some(PlayingItemRef::LibraryTrack {
                            library_id: library_id.to_string(),
                            track: uuid,
                        }),
                    },
                )
                .await?
                .context("local lyrics response")?
                .lines,
            )
        }
    };

    let independent_lyrics = |path: &Path| {
        let params = apple.fixture.global_params.clone();
        let path_str = path.to_string_lossy().into_owned();
        async move {
            Ok::<_, anyhow::Error>(
                dispatch_gui_request(
                    &params,
                    &GetLyricByTrackIdRequest {
                        call_id: None,
                        item: Some(PlayingItemRef::IndependentFile { path: path_str }),
                    },
                )
                .await?
                .context("independent lyrics response")?
                .lines,
            )
        }
    };

    // 1. Embedded lyrics win over LRCLIB even when online lyrics are enabled.
    let embedded_target = media_root.join("embedded-local.ogg");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/embedded-lyrics.ogg"),
        &embedded_target,
    )?;
    Box::pin(scan_audio_file(
        &library.fsio,
        &library.main_db,
        &apple.fixture.global_params.node_id,
        media_root,
        &embedded_target,
        &library.library_sync.record_store(),
    ))
    .await?;
    let embedded_file = media_files::Entity::find()
        .filter(Column::FileName.eq("embedded-local.ogg"))
        .one(&*library.main_db)
        .await?
        .context("embedded track")?;
    let lines = local_lyrics(embedded_file.source_uuid).await?;
    assert!(!lines.is_empty());
    assert!(lrclib.asked().is_empty(), "embedded lyrics should win");

    // 2. Sidecar lyrics win over LRCLIB even when online lyrics are enabled.
    let sidecar_target = media_root.join("sidecar-local.flac");
    write_tagged_flac(
        &sidecar_target,
        200,
        &[("TITLE", "Sidecar Song"), ("ARTIST", "Artist One")],
    )?;
    std::fs::write(
        sidecar_target.with_extension("lrc"),
        "[00:01.00]From Sidecar\n",
    )?;
    Box::pin(scan_audio_file(
        &library.fsio,
        &library.main_db,
        &apple.fixture.global_params.node_id,
        media_root,
        &sidecar_target,
        &library.library_sync.record_store(),
    ))
    .await?;
    let sidecar_file = media_files::Entity::find()
        .filter(Column::FileName.eq("sidecar-local.flac"))
        .one(&*library.main_db)
        .await?
        .context("sidecar track")?;
    let lines = local_lyrics(sidecar_file.source_uuid).await?;
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].sections[0].content, "From Sidecar");
    assert!(lrclib.asked().is_empty(), "sidecar lyrics should win");

    // 3. A malformed sidecar lyric file is NOT replaced by LRCLIB.
    let broken_sidecar = media_root.join("broken-sidecar.flac");
    write_tagged_flac(
        &broken_sidecar,
        200,
        &[("TITLE", "Broken Sidecar"), ("ARTIST", "Artist One")],
    )?;
    std::fs::write(broken_sidecar.with_extension("ttml"), "<tt><unclosed")?;
    Box::pin(scan_audio_file(
        &library.fsio,
        &library.main_db,
        &apple.fixture.global_params.node_id,
        media_root,
        &broken_sidecar,
        &library.library_sync.record_store(),
    ))
    .await?;
    let broken_file = media_files::Entity::find()
        .filter(Column::FileName.eq("broken-sidecar.flac"))
        .one(&*library.main_db)
        .await?
        .context("broken sidecar track")?;
    assert!(local_lyrics(broken_file.source_uuid).await?.is_empty());
    assert!(
        lrclib.asked().is_empty(),
        "malformed own sidecar must not fall back to LRCLIB: {:?}",
        lrclib.asked()
    );

    // 3b. An unreadable sidecar (e.g. a directory / I/O error on read) and a track with its own
    // untimed/malformed embedded LYRICS tag do NOT fall back to LRCLIB.
    let unreadable_sidecar = media_root.join("unreadable-sidecar.flac");
    write_tagged_flac(
        &unreadable_sidecar,
        200,
        &[("TITLE", "Unreadable Sidecar"), ("ARTIST", "Artist One")],
    )?;
    std::fs::create_dir_all(unreadable_sidecar.with_extension("lrc"))?;
    Box::pin(scan_audio_file(
        &library.fsio,
        &library.main_db,
        &apple.fixture.global_params.node_id,
        media_root,
        &unreadable_sidecar,
        &library.library_sync.record_store(),
    ))
    .await?;
    let unreadable_file = media_files::Entity::find()
        .filter(Column::FileName.eq("unreadable-sidecar.flac"))
        .one(&*library.main_db)
        .await?
        .context("unreadable sidecar track")?;
    assert!(local_lyrics(unreadable_file.source_uuid).await?.is_empty());
    assert!(
        lrclib.asked().is_empty(),
        "unreadable sidecar must not fall back to LRCLIB: {:?}",
        lrclib.asked()
    );

    let untimed_embedded = media_root.join("untimed-embedded.flac");
    write_tagged_flac(
        &untimed_embedded,
        200,
        &[
            ("TITLE", "Untimed Own"),
            ("ARTIST", "Artist One"),
            ("LYRICS", "Plain text own lyrics without timestamps"),
        ],
    )?;
    Box::pin(scan_audio_file(
        &library.fsio,
        &library.main_db,
        &apple.fixture.global_params.node_id,
        media_root,
        &untimed_embedded,
        &library.library_sync.record_store(),
    ))
    .await?;
    let untimed_file = media_files::Entity::find()
        .filter(Column::FileName.eq("untimed-embedded.flac"))
        .one(&*library.main_db)
        .await?
        .context("untimed embedded track")?;
    assert!(local_lyrics(untimed_file.source_uuid).await?.is_empty());
    assert!(
        lrclib.asked().is_empty(),
        "untimed/malformed embedded lyrics must not fall back to LRCLIB: {:?}",
        lrclib.asked()
    );

    // 4. A numbered file with an ARTIST tag but NO TITLE tag never leaks its filename stem or
    // parent folder name to LRCLIB (even though the library scanner derives title from filename).
    let numbered_target = media_root.join("Private Memos/03 - Secret Diary.flac");
    write_tagged_flac(&numbered_target, 180, &[("ARTIST", "Artist One")])?;
    Box::pin(scan_audio_file(
        &library.fsio,
        &library.main_db,
        &apple.fixture.global_params.node_id,
        media_root,
        &numbered_target,
        &library.library_sync.record_store(),
    ))
    .await?;
    let numbered_file = media_files::Entity::find()
        .filter(Column::FileName.eq("03 - Secret Diary.flac"))
        .one(&*library.main_db)
        .await?
        .context("numbered untitled track")?;
    assert!(local_lyrics(numbered_file.source_uuid).await?.is_empty());
    assert!(
        lrclib.asked().is_empty(),
        "numbered untitled file must not leak filename stem: {:?}",
        lrclib.asked()
    );

    // 5. A file in a named folder with TITLE + ARTIST but NO ALBUM tag queries LRCLIB without
    // sending the parent folder name as album_name, and only when online lyrics are enabled.
    let no_album_target = media_root.join("Personal Downloads/no-album.flac");
    write_tagged_flac(
        &no_album_target,
        195,
        &[("TITLE", "First Light"), ("ARTIST", "Artist One")],
    )?;
    Box::pin(scan_audio_file(
        &library.fsio,
        &library.main_db,
        &apple.fixture.global_params.node_id,
        media_root,
        &no_album_target,
        &library.library_sync.record_store(),
    ))
    .await?;
    let no_album_file = media_files::Entity::find()
        .filter(Column::FileName.eq("no-album.flac"))
        .one(&*library.main_db)
        .await?
        .context("no-album track")?;

    set_online_lyrics(&apple.node, false).await?;
    assert!(
        local_lyrics(no_album_file.source_uuid.clone())
            .await?
            .is_empty()
    );
    assert!(lrclib.asked().is_empty());

    set_online_lyrics(&apple.node, true).await?;
    let lines = local_lyrics(no_album_file.source_uuid).await?;
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].sections[0].content, "one");
    let asked = lrclib.asked();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert!(asked[0].contains("track_name=First+Light&artist_name=Artist+One"));
    assert!(
        !asked[0].contains("album_name=") && !asked[0].contains("Personal"),
        "folder name must not be sent as album_name: {asked:?}"
    );

    // 6. Cross-library cache deduplication: a tagged local file with the same metadata as Apple
    // Music's `i.s1` ("First Light", "Artist One", "Dawn Album", 200s) reuses the cached entry
    // without hitting LRCLIB again.
    let matching_target = media_root.join("Dawn/dawn.flac");
    write_tagged_flac(
        &matching_target,
        200,
        &[
            ("TITLE", "First Light"),
            ("ARTIST", "Artist One"),
            ("ALBUM", "Dawn Album"),
        ],
    )?;
    Box::pin(scan_audio_file(
        &library.fsio,
        &library.main_db,
        &apple.fixture.global_params.node_id,
        media_root,
        &matching_target,
        &library.library_sync.record_store(),
    ))
    .await?;
    let matching_file = media_files::Entity::find()
        .filter(Column::FileName.eq("dawn.flac"))
        .one(&*library.main_db)
        .await?
        .context("matching track")?;
    // Apple Music looks up `i.s1` (Dawn Album, 200s): 1 new LRCLIB request (total 2).
    assert_eq!(lyric_lines(&apple, "i.s1").await?.len(), 2);
    assert_eq!(lrclib.asked().len(), 2);
    // Local track with the exact same tags hits the shared cache: still 2 LRCLIB requests!
    lrclib.answer("/api/get", None);
    assert_eq!(local_lyrics(matching_file.source_uuid).await?.len(), 2);
    assert_eq!(lrclib.asked().len(), 2);

    // 7. Multi-artist files join all ARTIST tags identically for both LibraryTrack and
    // IndependentFile, sharing one cache entry.
    lrclib.answer("/api/get", Some((200, SYNCED_LYRICS)));
    let multi_artist = media_root.join("Split/collab.flac");
    write_tagged_flac(
        &multi_artist,
        180,
        &[
            ("TITLE", "Collab"),
            ("ARTIST", "Alice"),
            ("ARTIST", "Bob"),
            ("ALBUM", "Split Album"),
        ],
    )?;
    Box::pin(scan_audio_file(
        &library.fsio,
        &library.main_db,
        &apple.fixture.global_params.node_id,
        media_root,
        &multi_artist,
        &library.library_sync.record_store(),
    ))
    .await?;
    let multi_file = media_files::Entity::find()
        .filter(Column::FileName.eq("collab.flac"))
        .one(&*library.main_db)
        .await?
        .context("multi-artist track")?;
    assert_eq!(local_lyrics(multi_file.source_uuid).await?.len(), 2);
    let asked = lrclib.asked();
    assert_eq!(asked.len(), 3, "{asked:?}");
    assert!(
        asked[2].contains("artist_name=Alice%2C+Bob"),
        "expected joined multi-artist tag: {asked:?}"
    );
    // Querying the same file as IndependentFile hits the exact same cache key.
    lrclib.answer("/api/get", None);
    assert_eq!(independent_lyrics(&multi_artist).await?.len(), 2);
    assert_eq!(lrclib.asked().len(), 3);

    apple.finish().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn subsonic_tracks_prefer_server_lyrics_and_fall_back_to_lrclib_when_empty() -> Result<()> {
    use crate::service::lrclib::SongQuery;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    struct SubsonicLyricsStandIn {
        library_id: uuid::Uuid,
        server_has_lyrics: AtomicBool,
    }

    impl crate::macros::RequestTranslator for SubsonicLyricsStandIn {
        fn translate_get_lyric_by_track_id_request<'a>(
            &'a self,
            request: &'a GetLyricByTrackIdRequest,
        ) -> crate::rpc::RequestTranslationFuture<'a, GetLyricByTrackIdResponse> {
            Box::pin(async move {
                let lines = if self.server_has_lyrics.load(Ordering::SeqCst) {
                    vec![LyricContentLine {
                        start_time: 1000,
                        end_time: 2000,
                        sections: vec![crate::messages::LyricContentLineSection {
                            start_time: 1000,
                            end_time: 2000,
                            content: "From Subsonic".into(),
                        }],
                    }]
                } else {
                    Vec::new()
                };
                Ok(Some(GetLyricByTrackIdResponse {
                    item: request.item.clone().context("subsonic item")?,
                    lines,
                    call_id: None,
                }))
            })
        }
    }

    impl crate::service::ServiceBinding for SubsonicLyricsStandIn {
        fn library_id(&self) -> uuid::Uuid {
            self.library_id
        }

        fn slots(&self) -> RequestSlots {
            subsonic_slots()
        }

        fn service(&self) -> ServiceKind {
            ServiceKind::Subsonic
        }

        fn lyric_query<'a>(
            &'a self,
            _track: &'a str,
        ) -> crate::service::ServiceFuture<'a, Option<SongQuery>> {
            Box::pin(async {
                Ok(Some(SongQuery {
                    title: "Subsonic Track".into(),
                    artist: "Subsonic Artist".into(),
                    album: Some("Subsonic Album".into()),
                    duration: Some(Duration::from_secs(200)),
                }))
            })
        }

        fn item_metadata<'a>(
            &'a self,
            _track: &'a str,
            _with_cover: bool,
        ) -> crate::service::ServiceFuture<
            'a,
            (
                ::database::playing_item::PlayingItemMetadataSummary,
                Option<String>,
            ),
        > {
            Box::pin(async { anyhow::bail!("unused") })
        }

        fn visualizer_covers<'a>(
            &'a self,
            _track: &'a str,
        ) -> crate::service::ServiceFuture<'a, (Option<String>, Vec<String>)> {
            Box::pin(async { Ok((None, Vec::new())) })
        }

        fn playback_source<'a>(
            &'a self,
            _track: &'a str,
        ) -> crate::service::ServiceFuture<'a, ::playback::player::ServiceTarget> {
            Box::pin(async { anyhow::bail!("unused") })
        }
    }

    let dir = tempfile::tempdir()?;
    let (apple, lrclib) = open_apple_with_lyrics(dir.path()).await?;
    lrclib.answer("/api/get", Some((200, SYNCED_LYRICS)));
    let subsonic_record = write_subsonic_record(&apple.node, "http://127.0.0.1:9".into()).await?;
    let binding = Arc::new(SubsonicLyricsStandIn {
        library_id: subsonic_record.0,
        server_has_lyrics: AtomicBool::new(true),
    });
    apple
        .node
        .open_service_catalog(Some(subsonic_record), binding.clone())
        .await?;
    let ui = apple.node.current_ui().await.context("subsonic ui")?;
    let item = PlayingItemRef::LibraryTrack {
        library_id: subsonic_record.0.to_string(),
        track: "sub-1".into(),
    };

    // 1. Subsonic server lyrics win; LRCLIB is not asked even when online lyrics are enabled.
    let lines = dispatch_gui_request(
        &ui,
        &GetLyricByTrackIdRequest {
            call_id: None,
            item: Some(item.clone()),
        },
    )
    .await?
    .context("subsonic lyrics")?
    .lines;
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].sections[0].content, "From Subsonic");
    assert!(lrclib.asked().is_empty());

    // 2. When Subsonic returns empty lyrics and online lyrics are off, LRCLIB is not asked.
    binding.server_has_lyrics.store(false, Ordering::SeqCst);
    set_online_lyrics(&apple.node, false).await?;
    let lines = dispatch_gui_request(
        &ui,
        &GetLyricByTrackIdRequest {
            call_id: None,
            item: Some(item.clone()),
        },
    )
    .await?
    .context("subsonic empty lyrics")?
    .lines;
    assert!(lines.is_empty());
    assert!(lrclib.asked().is_empty());

    // 3. When Subsonic returns empty lyrics and online lyrics are on, LRCLIB provides them.
    set_online_lyrics(&apple.node, true).await?;
    let lines = dispatch_gui_request(
        &ui,
        &GetLyricByTrackIdRequest {
            call_id: None,
            item: Some(item),
        },
    )
    .await?
    .context("subsonic fallback lyrics")?
    .lines;
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].sections[0].content, "one");
    assert_eq!(lrclib.asked().len(), 1);
    assert!(lrclib.asked()[0].contains("track_name=Subsonic+Track&artist_name=Subsonic+Artist"));

    apple.finish().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn subsonic_offline_falls_back_to_cached_online_lyrics_and_clear_cache_keeps_consent()
-> Result<()> {
    use crate::messages::{ClearOnlineLyricsCacheRequest, GetOnlineLyricsRequest};
    use crate::service::lrclib::SongQuery;
    use crate::service::online_lyrics::allowed;

    struct OfflineSubsonicStandIn {
        library_id: uuid::Uuid,
        offline: AtomicBool,
    }

    impl crate::macros::RequestTranslator for OfflineSubsonicStandIn {
        fn translate_get_lyric_by_track_id_request<'a>(
            &'a self,
            request: &'a GetLyricByTrackIdRequest,
        ) -> crate::service::ServiceFuture<'a, Option<GetLyricByTrackIdResponse>> {
            Box::pin(async move {
                if self.offline.load(Ordering::SeqCst) {
                    return Err(crate::request_error::ExpectedRequestError::Unavailable {
                        what: "subsonic server",
                    }
                    .into());
                }
                Ok(Some(GetLyricByTrackIdResponse {
                    item: request.item.clone().context("item")?,
                    lines: Vec::new(),
                    call_id: None,
                }))
            })
        }
    }

    impl crate::service::ServiceBinding for OfflineSubsonicStandIn {
        fn library_id(&self) -> uuid::Uuid {
            self.library_id
        }
        fn slots(&self) -> RequestSlots {
            subsonic_slots()
        }
        fn service(&self) -> ServiceKind {
            ServiceKind::Subsonic
        }
        fn lyric_query<'a>(
            &'a self,
            _track: &'a str,
        ) -> crate::service::ServiceFuture<'a, Option<SongQuery>> {
            Box::pin(async {
                Ok(Some(SongQuery {
                    title: "Offline Track".into(),
                    artist: "Offline Artist".into(),
                    album: Some("Offline Album".into()),
                    duration: Some(Duration::from_secs(200)),
                }))
            })
        }
        fn item_metadata<'a>(
            &'a self,
            _track: &'a str,
            _with_cover: bool,
        ) -> crate::service::ServiceFuture<
            'a,
            (
                ::database::playing_item::PlayingItemMetadataSummary,
                Option<String>,
            ),
        > {
            Box::pin(async { anyhow::bail!("unused") })
        }
        fn visualizer_covers<'a>(
            &'a self,
            _track: &'a str,
        ) -> crate::service::ServiceFuture<'a, (Option<String>, Vec<String>)> {
            Box::pin(async { Ok((None, Vec::new())) })
        }
        fn playback_source<'a>(
            &'a self,
            _track: &'a str,
        ) -> crate::service::ServiceFuture<'a, ::playback::player::ServiceTarget> {
            Box::pin(async { anyhow::bail!("unused") })
        }
    }

    let dir = tempfile::tempdir()?;
    let heard = Arc::new(Heard::default());
    let apple = open_apple_with(
        dir.path(),
        AppleOptions {
            heard: Some(heard.clone()),
            ..AppleOptions::default()
        },
    )
    .await?;
    set_online_lyrics(&apple.node, true).await?;
    apple.lrclib.answer("/api/get", Some((200, SYNCED_LYRICS)));
    let subsonic_record = write_subsonic_record(&apple.node, "http://127.0.0.1:9".into()).await?;
    let binding = Arc::new(OfflineSubsonicStandIn {
        library_id: subsonic_record.0,
        offline: AtomicBool::new(false),
    });
    apple
        .node
        .open_service_catalog(Some(subsonic_record), binding.clone())
        .await?;
    let ui = apple.node.current_ui().await.context("subsonic ui")?;
    let item = PlayingItemRef::LibraryTrack {
        library_id: subsonic_record.0.to_string(),
        track: "sub-off".into(),
    };

    // Populate the online lyrics cache while the server returns empty lyrics.
    let online_lines = dispatch_gui_request(
        &ui,
        &GetLyricByTrackIdRequest {
            call_id: None,
            item: Some(item.clone()),
        },
    )
    .await?
    .context("online lyrics")?
    .lines;
    assert_eq!(online_lines.len(), 2);

    // Now the remote server becomes unreachable (Unavailable). Cached online lyrics must still
    // be served without contacting LRCLIB again.
    binding.offline.store(true, Ordering::SeqCst);
    apple.lrclib.answer("/api/get", None);
    let offline_lines = dispatch_gui_request(
        &ui,
        &GetLyricByTrackIdRequest {
            call_id: None,
            item: Some(item.clone()),
        },
    )
    .await?
    .context("offline cached fallback")?
    .lines;
    assert_eq!(offline_lines.len(), 2);
    assert_eq!(offline_lines[0].sections[0].content, "one");

    // Verify GetOnlineLyricsRequest reports live cache stats.
    let status = GetOnlineLyricsRequest { call_id: None }
        .handle(
            apple.node.clone(),
            None,
            &GetOnlineLyricsRequest { call_id: None },
        )
        .await?
        .context("status")?;
    assert!(status.enabled);
    assert_eq!(status.cached_tracks, 1);
    assert_eq!(status.cache_entries, 1);
    assert!(status.cache_size_bytes > 0);

    // Clear cache preserves consent while zeroing cache stats and bumping cache_generation.
    let cleared = ClearOnlineLyricsCacheRequest { call_id: None }
        .handle(
            apple.node.clone(),
            None,
            &ClearOnlineLyricsCacheRequest { call_id: None },
        )
        .await?
        .context("clear response")?;
    assert!(cleared.enabled);
    assert_eq!(cleared.cached_tracks, 0);
    assert_eq!(cleared.cache_entries, 0);
    assert_eq!(cleared.cache_size_bytes, 0);
    assert!(get_online_lyrics(&apple.node).await?);
    assert!(allowed(Path::new(&*apple.node.config_path)));

    let updates = heard.placed::<OnlineLyricsSettingsUpdated>("OnlineLyricsSettingsUpdated");
    let (_, last_update) = updates.last().context("broadcast update")?;
    assert!(last_update.enabled);
    assert_eq!(last_update.cache_entries, 0);
    assert!(last_update.cache_generation >= 1);

    // With cache cleared and both remote & LRCLIB unreachable, the Unavailable error propagates.
    let err = dispatch_gui_request(
        &ui,
        &GetLyricByTrackIdRequest {
            call_id: None,
            item: Some(item),
        },
    )
    .await;
    assert!(err.is_err());

    apple.finish().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clear_cache_partial_failure_still_broadcasts_updated_stats_and_generation() -> Result<()> {
    use crate::messages::ClearOnlineLyricsCacheRequest;
    use crate::service::online_lyrics::{LEGACY_LYRICS_FILE, kept_lyrics_folder};

    let dir = tempfile::tempdir()?;
    let heard = Arc::new(Heard::default());
    let apple = open_apple_with(
        dir.path(),
        AppleOptions {
            heard: Some(heard.clone()),
            ..AppleOptions::default()
        },
    )
    .await?;
    set_online_lyrics(&apple.node, true).await?;
    apple.lrclib.answer("/api/get", Some((200, SYNCED_LYRICS)));
    assert_eq!(lyric_lines(&apple, "i.s1").await?.len(), 2);

    // Block legacy `lyrics.json` deletion with a non-empty directory so clear_cache partially
    // succeeds (removes entries/) and then returns an error.
    let legacy_blocker =
        kept_lyrics_folder(Path::new(&*apple.node.config_path)).join(LEGACY_LYRICS_FILE);
    std::fs::create_dir_all(legacy_blocker.join("inner"))?;

    let err = ClearOnlineLyricsCacheRequest { call_id: None }
        .handle(
            apple.node.clone(),
            None,
            &ClearOnlineLyricsCacheRequest { call_id: None },
        )
        .await;
    assert!(err.is_err());

    let updates = heard.placed::<OnlineLyricsSettingsUpdated>("OnlineLyricsSettingsUpdated");
    let (_, last_update) = updates.last().context("broadcast update on partial fail")?;
    assert!(last_update.enabled);
    assert_eq!(last_update.cache_entries, 0);
    assert!(last_update.cache_generation >= 1);

    apple.finish().await
}
