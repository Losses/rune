//! Writes and playlist folders: ratings set and removed, folders read and made, playlists made
//! and appended to; their paths, bodies, batching, statuses and retries.

mod common;

use apple_music::models::{PlaylistFolderChild, TrackKind, TrackRef};
use apple_music::{Error, PLAYLIST_TRACKS_BATCH};
use common::{FixtureServer, Reply, TestTokens, client};
use serde_json::{Value, json};

fn body(seen: &apple_music::test_fixtures::Seen) -> Value {
    serde_json::from_str(&seen.body).unwrap()
}

fn tracks(n: usize) -> Vec<TrackRef> {
    (0..n)
        .map(|i| {
            if i % 2 == 0 {
                TrackRef::library(format!("i.{i}"))
            } else {
                TrackRef::catalog(format!("{}", 1000 + i))
            }
        })
        .collect()
}

#[tokio::test]
async fn ratings_are_put_and_deleted_with_the_documented_requests() {
    let server = FixtureServer::start().await;
    server
        .on(
            "PUT",
            "/v1/me/ratings/library-songs/i.1",
            Reply::json(json!({"data": [{"id": "i.1", "type": "ratings",
                "attributes": {"value": 1}}]})),
        )
        .on("PUT", "/v1/me/ratings/songs/100", Reply::status(204))
        .on(
            "DELETE",
            "/v1/me/ratings/library-songs/i.1",
            Reply::status(204),
        )
        .on("DELETE", "/v1/me/ratings/songs/100", Reply::status(200));
    let c = client(&server, TestTokens::new());

    c.set_library_song_rating("i.1", 1).await.unwrap();
    c.set_catalog_song_rating("100", 1).await.unwrap();
    assert!(c.delete_library_song_rating("i.1").await.unwrap());
    assert!(c.delete_catalog_song_rating("100").await.unwrap());

    let seen = server.seen();
    assert_eq!(seen.len(), 4);
    for put in &seen[..2] {
        assert_eq!(put.method, "PUT");
        assert_eq!(
            body(put),
            json!({"type": "ratings", "attributes": {"value": 1}})
        );
        assert_eq!(put.user_token.as_deref(), Some("user-0"));
    }
    assert_eq!(seen[0].target, "/v1/me/ratings/library-songs/i.1");
    assert_eq!(seen[1].target, "/v1/me/ratings/songs/100");
    for delete in &seen[2..] {
        assert_eq!(delete.method, "DELETE");
        assert!(delete.body.is_empty());
        assert_eq!(delete.user_token.as_deref(), Some("user-0"));
    }
}

#[tokio::test]
async fn deleting_a_rating_a_song_does_not_carry_is_no_failure() {
    let server = FixtureServer::start().await;
    server
        .on(
            "DELETE",
            "/v1/me/ratings/library-songs/i.none",
            Reply::fixture_status(404, "error_not_found.json"),
        )
        .on(
            "DELETE",
            "/v1/me/ratings/songs/200",
            Reply::fixture_status(404, "error_not_found.json"),
        );
    let c = client(&server, TestTokens::new());

    assert!(!c.delete_library_song_rating("i.none").await.unwrap());
    assert!(!c.delete_catalog_song_rating("200").await.unwrap());
    // A 404 is an answer, not a failure to retry.
    assert_eq!(server.seen().len(), 2);
}

#[tokio::test]
async fn rating_writes_are_idempotent_so_server_errors_are_retried() {
    let server = FixtureServer::start().await;
    server
        .on(
            "DELETE",
            "/v1/me/ratings/songs/300",
            Reply::fixture_status(503, "error_server.json"),
        )
        .on("DELETE", "/v1/me/ratings/songs/300", Reply::status(204))
        .on(
            "PUT",
            "/v1/me/ratings/songs/300",
            Reply::fixture_status(500, "error_server.json"),
        )
        .on("PUT", "/v1/me/ratings/songs/300", Reply::status(204));
    let c = client(&server, TestTokens::new());

    assert!(c.delete_catalog_song_rating("300").await.unwrap());
    c.set_catalog_song_rating("300", 1).await.unwrap();
    assert_eq!(
        server.seen_for("DELETE", "/v1/me/ratings/songs/300").len(),
        2
    );
    assert_eq!(server.seen_for("PUT", "/v1/me/ratings/songs/300").len(), 2);
}

/// A write whose earlier attempt may have been made fails as that attempt did, though a retry
/// was refused since: the refusal of a retry does not tell the first attempt was not made.
#[tokio::test]
async fn a_rating_write_refused_after_a_server_error_fails_as_one_that_may_be_made() {
    let server = FixtureServer::start().await;
    server
        .on(
            "PUT",
            "/v1/me/ratings/songs/500",
            Reply::fixture_status(500, "error_server.json"),
        )
        .on(
            "PUT",
            "/v1/me/ratings/songs/500",
            Reply::json_status(400, json!({"errors": []})),
        )
        .on(
            "DELETE",
            "/v1/me/ratings/songs/500",
            Reply::fixture_status(503, "error_server.json"),
        )
        .on(
            "DELETE",
            "/v1/me/ratings/songs/500",
            Reply::status(429).header("Retry-After", "600"),
        );
    let c = client(&server, TestTokens::new());

    assert!(matches!(
        c.set_catalog_song_rating("500", 1).await,
        Err(Error::Server { status: 500, .. })
    ));
    assert!(matches!(
        c.delete_catalog_song_rating("500").await,
        Err(Error::Server { status: 503, .. })
    ));
    assert_eq!(server.seen_for("PUT", "/v1/me/ratings/songs/500").len(), 2);
}

/// A 404 that tells the developer client is not registered tells nothing of the rating, so it
/// does not tell an earlier attempt that may have been made was not.
#[tokio::test]
async fn a_rating_write_answered_client_not_found_after_a_server_error_may_be_made() {
    let server = FixtureServer::start().await;
    server
        .on(
            "PUT",
            "/v1/me/ratings/songs/600",
            Reply::fixture_status(500, "error_server.json"),
        )
        .on(
            "PUT",
            "/v1/me/ratings/songs/600",
            Reply::fixture_status(404, "error_client_not_found.json"),
        )
        .on(
            "DELETE",
            "/v1/me/ratings/songs/600",
            Reply::fixture_status(503, "error_server.json"),
        )
        .on(
            "DELETE",
            "/v1/me/ratings/songs/600",
            Reply::fixture_status(404, "error_client_not_found.json"),
        );
    let c = client(&server, TestTokens::new());

    assert!(matches!(
        c.set_catalog_song_rating("600", 1).await,
        Err(Error::Server { status: 500, .. })
    ));
    assert!(matches!(
        c.delete_catalog_song_rating("600").await,
        Err(Error::Server { status: 503, .. })
    ));
    assert_eq!(server.seen_for("PUT", "/v1/me/ratings/songs/600").len(), 2);
    assert_eq!(
        server.seen_for("DELETE", "/v1/me/ratings/songs/600").len(),
        2
    );
}

#[tokio::test]
async fn rating_writes_fail_typed() {
    let server = FixtureServer::start().await;
    server
        .on(
            "PUT",
            "/v1/me/ratings/songs/401",
            Reply::fixture_status(401, "error_unauthorized.json"),
        )
        .on(
            "PUT",
            "/v1/me/ratings/songs/403",
            Reply::fixture_status(403, "error_forbidden.json"),
        )
        .on(
            "DELETE",
            "/v1/me/ratings/songs/429",
            Reply::status(429).header("Retry-After", "600"),
        );
    let c = client(&server, TestTokens::new());

    assert!(matches!(
        c.set_catalog_song_rating("401", 1).await,
        Err(Error::Unauthorized)
    ));
    assert!(matches!(
        c.set_catalog_song_rating("403", 1).await,
        Err(Error::Forbidden)
    ));
    // A wait longer than the policy allows is left to the caller.
    assert!(matches!(
        c.delete_catalog_song_rating("429").await,
        Err(Error::RateLimited { .. })
    ));
}

#[tokio::test]
async fn a_ratings_batch_apple_holds_no_rating_for_reads_as_unrated() {
    let server = FixtureServer::start().await;
    for reply in [
        Reply::fixture("ratings_library_songs.json"),
        Reply::fixture_status(404, "error_not_found.json"),
    ] {
        server.on("GET", "/v1/me/ratings/library-songs", reply);
    }
    let c = client(&server, TestTokens::new());
    let ids: Vec<String> = (0..150).map(|i| format!("i.{i}")).collect();

    let ratings = c.library_song_ratings(&ids).await.unwrap();

    assert_eq!(ratings.len(), 2);
    assert_eq!(server.seen().len(), 2);
}

#[tokio::test]
async fn the_root_folder_is_read_by_its_identity() {
    let server = FixtureServer::start().await;
    server.on(
        "GET",
        "/v1/me/library/playlist-folders",
        Reply::json(json!({"data": [{"id": "p.playlistsroot",
            "type": "library-playlist-folders", "attributes": {"name": "Playlists"}}]})),
    );
    let c = client(&server, TestTokens::new());

    let root = c.library_playlist_root_folder().await.unwrap();

    assert_eq!(root.id, "p.playlistsroot");
    assert_eq!(
        server.seen()[0].target,
        "/v1/me/library/playlist-folders?filter[identity]=playlistsroot"
    );
    assert_eq!(server.seen()[0].user_token.as_deref(), Some("user-0"));
}

#[tokio::test]
async fn folder_children_list_nested_folders_and_playlists_across_pages() {
    let server = FixtureServer::start().await;
    server
        .on(
            "GET",
            "/v1/me/library/playlist-folders/p.root/children",
            Reply::json(json!({
                "data": [
                    {"id": "p.work", "type": "library-playlist-folders",
                     "attributes": {"name": "Work"}},
                    {"id": "p.a", "type": "library-playlists", "attributes": {"name": "A"}}
                ],
                "next": "/v1/me/library/playlist-folders/p.root/children?offset=2"
            })),
        )
        .on(
            "GET",
            "/v1/me/library/playlist-folders/p.root/children",
            Reply::json(json!({"data": [
                {"id": "p.b", "type": "library-playlists", "attributes": {"canEdit": true}}
            ]})),
        )
        .on(
            "GET",
            "/v1/me/library/playlist-folders/p.empty/children",
            Reply::fixture_status(404, "error_not_found.json"),
        );
    let c = client(&server, TestTokens::new());

    let children = c.library_playlist_folder_children("p.root").await.unwrap();
    let empty = c.library_playlist_folder_children("p.empty").await.unwrap();

    let ids: Vec<&str> = children
        .iter()
        .map(|child| match child {
            PlaylistFolderChild::Folder(folder) => folder.id.as_str(),
            PlaylistFolderChild::Playlist(playlist) => playlist.id.as_str(),
            PlaylistFolderChild::Other(_) => "other",
        })
        .collect();
    assert_eq!(ids, ["p.work", "p.a", "p.b"]);
    assert!(matches!(&children[0], PlaylistFolderChild::Folder(f) if f.name() == "Work"));
    assert!(empty.is_empty());
    let pages = server.seen_for("GET", "/v1/me/library/playlist-folders/p.root/children");
    assert_eq!(
        pages[0].target,
        "/v1/me/library/playlist-folders/p.root/children?limit=100"
    );
    assert_eq!(
        pages[1].target,
        "/v1/me/library/playlist-folders/p.root/children?offset=2&limit=100"
    );
}

#[tokio::test]
async fn a_folder_is_made_in_its_parent() {
    let server = FixtureServer::start().await;
    server.on(
        "POST",
        "/v1/me/library/playlist-folders",
        Reply::json_status(
            201,
            json!({"data": [{"id": "p.new", "type": "library-playlist-folders",
                "attributes": {"name": "Work"}}]}),
        ),
    );
    let c = client(&server, TestTokens::new());

    let made = c
        .create_library_playlist_folder("Work", Some("p.parent"))
        .await
        .unwrap();
    c.create_library_playlist_folder("Top", None).await.unwrap();

    assert_eq!(made.id, "p.new");
    let seen = server.seen();
    assert_eq!(
        body(&seen[0]),
        json!({"attributes": {"name": "Work"}, "relationships": {"parent": {"data": [
            {"id": "p.parent", "type": "library-playlist-folders"}
        ]}}})
    );
    assert_eq!(body(&seen[1]), json!({"attributes": {"name": "Top"}}));
}

#[tokio::test]
async fn a_playlist_is_made_with_its_first_batch_of_tracks_only() {
    let server = FixtureServer::start().await;
    server.on(
        "POST",
        "/v1/me/library/playlists",
        Reply::json_status(
            201,
            json!({"data": [{"id": "p.made", "type": "library-playlists",
                "attributes": {"name": "Road", "canEdit": true}}]}),
        ),
    );
    let c = client(&server, TestTokens::new());
    let all = tracks(PLAYLIST_TRACKS_BATCH * 2 + 50);

    let made = c
        .create_library_playlist("Road", Some("Made in Rune"), Some("p.folder"), &all)
        .await
        .unwrap();
    c.create_library_playlist("Bare", None, None, &[])
        .await
        .unwrap();

    assert_eq!(made.id, "p.made");
    assert!(made.can_append());
    let seen = server.seen_for("POST", "/v1/me/library/playlists");
    let first = body(&seen[0]);
    assert_eq!(
        first["attributes"],
        json!({"name": "Road", "description": "Made in Rune"})
    );
    assert_eq!(
        first["relationships"]["parent"],
        json!({"data": [{"id": "p.folder", "type": "library-playlist-folders"}]})
    );
    let sent = first["relationships"]["tracks"]["data"].as_array().unwrap();
    assert_eq!(sent.len(), PLAYLIST_TRACKS_BATCH);
    assert_eq!(sent[0], json!({"id": "i.0", "type": "library-songs"}));
    assert_eq!(sent[1], json!({"id": "1001", "type": "songs"}));
    assert_eq!(body(&seen[1]), json!({"attributes": {"name": "Bare"}}));
}

#[tokio::test]
async fn tracks_are_appended_in_batches() {
    let server = FixtureServer::start().await;
    server.on(
        "POST",
        "/v1/me/library/playlists/p.mine/tracks",
        Reply::status(204),
    );
    let c = client(&server, TestTokens::new());
    let all = tracks(PLAYLIST_TRACKS_BATCH * 2 + 50);

    c.add_library_playlist_tracks("p.mine", &all).await.unwrap();

    let seen = server.seen_for("POST", "/v1/me/library/playlists/p.mine/tracks");
    let sizes: Vec<usize> = seen
        .iter()
        .map(|seen| body(seen)["data"].as_array().unwrap().len())
        .collect();
    assert_eq!(sizes, [100, 100, 50]);
    let last: Vec<TrackRef> = serde_json::from_value(body(&seen[2])["data"].clone()).unwrap();
    assert_eq!(last, all[200..]);
    assert_eq!(last[1].kind, TrackKind::CatalogSong);
}

#[tokio::test]
async fn posts_that_may_have_been_applied_are_not_sent_again() {
    let server = FixtureServer::start().await;
    server
        .on(
            "POST",
            "/v1/me/library/playlists",
            Reply::fixture_status(500, "error_server.json"),
        )
        .on(
            "POST",
            "/v1/me/library/playlists/p.mine/tracks",
            Reply::fixture_status(503, "error_server.json"),
        );
    let c = client(&server, TestTokens::new());

    let made = c
        .create_library_playlist("Road", None, None, &tracks(3))
        .await;
    let appended = c.add_library_playlist_tracks("p.mine", &tracks(250)).await;

    assert!(matches!(made, Err(Error::Server { status: 500, .. })));
    assert!(matches!(appended, Err(Error::Server { status: 503, .. })));
    // One request each: the first batch failed, so the others were not sent.
    assert_eq!(server.seen().len(), 2);
}

#[tokio::test]
async fn a_rate_limited_append_was_not_applied_and_is_retried() {
    let server = FixtureServer::start().await;
    server
        .on(
            "POST",
            "/v1/me/library/playlists/p.mine/tracks",
            Reply::status(429).header("Retry-After", "0"),
        )
        .on(
            "POST",
            "/v1/me/library/playlists/p.mine/tracks",
            Reply::status(204),
        );
    let c = client(&server, TestTokens::new());

    c.add_library_playlist_tracks("p.mine", &tracks(2))
        .await
        .unwrap();

    assert_eq!(server.seen().len(), 2);
}

#[tokio::test]
async fn a_playlist_that_cannot_be_appended_to_fails_typed() {
    let server = FixtureServer::start().await;
    server
        .on(
            "POST",
            "/v1/me/library/playlists/p.favorites/tracks",
            Reply::fixture_status(403, "error_forbidden.json"),
        )
        .on(
            "POST",
            "/v1/me/library/playlists/p.gone/tracks",
            Reply::fixture_status(404, "error_not_found.json"),
        );
    let c = client(&server, TestTokens::new());

    assert!(matches!(
        c.add_library_playlist_tracks("p.favorites", &tracks(1))
            .await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        c.add_library_playlist_tracks("p.gone", &tracks(1)).await,
        Err(Error::NotFound(_))
    ));
}

#[tokio::test]
async fn a_playlist_is_gone_only_when_apple_answers_404() {
    let server = FixtureServer::start().await;
    server
        .on(
            "GET",
            "/v1/me/library/playlists/p.there",
            Reply::json(json!({"data": [{"id": "p.there", "type": "library-playlists"}]})),
        )
        .on(
            "GET",
            "/v1/me/library/playlists/p.gone",
            Reply::fixture_status(404, "error_not_found.json"),
        )
        .on(
            "GET",
            "/v1/me/library/playlists/p.blank",
            Reply::json(json!({"data": []})),
        )
        .on(
            "GET",
            "/v1/me/library/playlists/p.down",
            Reply::fixture_status(503, "error_server.json"),
        );
    let c = client(&server, TestTokens::new());

    assert_eq!(
        c.find_library_playlist("p.there")
            .await
            .unwrap()
            .map(|p| p.id),
        Some("p.there".to_owned())
    );
    assert!(c.find_library_playlist("p.gone").await.unwrap().is_none());
    assert!(matches!(
        c.find_library_playlist("p.blank").await,
        Err(Error::Api { status: 200, .. })
    ));
    assert!(matches!(
        c.find_library_playlist("p.down").await,
        Err(Error::Server { status: 503, .. })
    ));
}

#[tokio::test]
async fn a_client_with_other_tokens_sends_them_to_the_same_host() {
    let server = FixtureServer::start().await;
    server.on(
        "POST",
        "/v1/me/library/playlists",
        Reply::json_status(
            201,
            json!({"data": [{"id": "p.made", "type": "library-playlists"}]}),
        ),
    );
    let c = client(&server, TestTokens::new());
    let pinned = c.with_tokens(std::sync::Arc::new(apple_music::StaticTokens::new(
        "pinned-developer",
        Some("pinned-user".to_owned()),
    )));
    pinned
        .create_library_playlist("Road", None, None, &[])
        .await
        .unwrap();
    let seen = server.seen_for("POST", "/v1/me/library/playlists");
    assert_eq!(seen[0].user_token.as_deref(), Some("pinned-user"));
    assert_eq!(
        seen[0].authorization.as_deref(),
        Some("Bearer pinned-developer")
    );
}
