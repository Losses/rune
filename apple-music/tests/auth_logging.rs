//! Auth and API failures log status, sanitized path, attempts and Apple error codes
//! without leaking tokens, query strings, resource IDs, or raw response bodies.

mod common;

use std::sync::{Arc, Mutex, Once};

use apple_music::{AppleMusicClient, Error, StaticTokens};
use common::{FixtureServer, Reply, TestTokens, client};
use futures_util::TryStreamExt;
use log::{Level, LevelFilter, Log, Metadata, Record};

static INIT: Once = Once::new();
static WARNINGS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static LOG_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Capture;

impl Log for Capture {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= Level::Warn
    }

    fn log(&self, record: &Record) {
        if self.enabled(record.metadata()) {
            WARNINGS.lock().unwrap().push(record.args().to_string());
        }
    }

    fn flush(&self) {}
}

fn init_capture() {
    INIT.call_once(|| {
        log::set_logger(&Capture).unwrap();
        log::set_max_level(LevelFilter::Warn);
    });
}

async fn capture_warnings<F, Fut, T>(f: F) -> (T, Vec<String>)
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = T>,
{
    let _guard = LOG_TEST_LOCK.lock().await;
    init_capture();
    WARNINGS.lock().unwrap().clear();
    let result = f().await;
    let warnings = WARNINGS.lock().unwrap().clone();
    (result, warnings)
}

fn failure_warnings(warnings: &[String]) -> Vec<&str> {
    warnings
        .iter()
        .map(String::as_str)
        .filter(|line| line.starts_with("Apple Music request failed:"))
        .collect()
}

#[tokio::test]
async fn unauthorized_and_forbidden_log_distinct_status_codes_and_sanitized_paths() {
    let server = FixtureServer::start().await;
    server
        .on(
            "GET",
            "/v1/me/library/playlists/p.secretPlaylist99/tracks",
            Reply::json_status(
                401,
                serde_json::json!({
                    "errors": [{
                        "id": "err-401",
                        "title": "Unauthorized",
                        "detail": "private-body-detail-401",
                        "status": "401",
                        "code": "40100"
                    }]
                }),
            ),
        )
        .on(
            "GET",
            "/v1/me/ratings/library-songs",
            Reply::json_status(
                403,
                serde_json::json!({
                    "errors": [{
                        "id": "err-403",
                        "title": "Forbidden",
                        "detail": "private-body-detail-403",
                        "status": "403",
                        "code": "FORBIDDEN"
                    }]
                }),
            ),
        );

    let c = client(&server, TestTokens::new());

    let (err_401, warnings_401) = capture_warnings(|| async {
        c.library_playlist_tracks("p.secretPlaylist99")
            .try_collect::<Vec<_>>()
            .await
            .unwrap_err()
    })
    .await;
    assert!(matches!(err_401, Error::Unauthorized), "{err_401:?}");
    let failures_401 = failure_warnings(&warnings_401);
    assert_eq!(failures_401.len(), 1, "{warnings_401:?}");
    let line_401 = failures_401[0];
    assert!(
        line_401.contains("GET /v1/me/library/playlists/{id}/tracks returned HTTP 401"),
        "{line_401}"
    );
    assert!(line_401.contains("3 attempt(s)"), "{line_401}");
    assert!(line_401.contains("(codes: 40100)"), "{line_401}");
    for secret in [
        "p.secretPlaylist99",
        "?",
        "limit=",
        "private-body-detail-401",
        "dev-0",
        "dev-1",
        "user-0",
        "user-1",
    ] {
        assert!(!line_401.contains(secret), "leaked {secret:?}: {line_401}");
    }

    let (err_403, warnings_403) = capture_warnings(|| async {
        c.library_song_ratings(&["i.secretSong1".to_owned(), "i.secretSong2".to_owned()])
            .await
            .unwrap_err()
    })
    .await;
    assert!(matches!(err_403, Error::Forbidden), "{err_403:?}");
    let failures_403 = failure_warnings(&warnings_403);
    assert_eq!(failures_403.len(), 1, "{warnings_403:?}");
    let line_403 = failures_403[0];
    assert!(
        line_403.contains("GET /v1/me/ratings/library-songs returned HTTP 403"),
        "{line_403}"
    );
    assert!(line_403.contains("2 attempt(s)"), "{line_403}");
    assert!(line_403.contains("(codes: FORBIDDEN)"), "{line_403}");
    for secret in [
        "i.secretSong1",
        "i.secretSong2",
        "?",
        "ids=",
        "private-body-detail-403",
        "dev-0",
        "dev-1",
        "user-0",
        "user-1",
    ] {
        assert!(!line_403.contains(secret), "leaked {secret:?}: {line_403}");
    }
}

#[tokio::test]
async fn static_tokens_unauthorized_logs_on_unchanged_token_exit() {
    let server = FixtureServer::start().await;
    server.on(
        "GET",
        "/v1/me/library/playlists/p.private123/tracks",
        Reply::fixture_status(401, "error_unauthorized.json"),
    );

    let tokens = Arc::new(StaticTokens::new(
        "super-secret-dev-token",
        Some("super-secret-user-token".to_owned()),
    ));
    let c = AppleMusicClient::builder(tokens)
        .base_url(server.base_url.clone())
        .storefront("us")
        .retry_policy(common::fast_retry())
        .build();

    let (err, warnings) = capture_warnings(|| async {
        c.library_playlist_tracks("p.private123")
            .try_collect::<Vec<_>>()
            .await
            .unwrap_err()
    })
    .await;

    assert!(matches!(err, Error::Unauthorized), "{err:?}");
    let failures = failure_warnings(&warnings);
    assert_eq!(failures.len(), 1, "{warnings:?}");
    let line = failures[0];
    assert!(
        line.contains("GET /v1/me/library/playlists/{id}/tracks returned HTTP 401"),
        "{line}"
    );
    assert!(line.contains("2 attempt(s)"), "{line}");
    assert!(line.contains("(codes: UNAUTHORIZED)"), "{line}");
    for secret in [
        "p.private123",
        "super-secret-dev-token",
        "super-secret-user-token",
        "?",
    ] {
        assert!(!line.contains(secret), "leaked {secret:?}: {line}");
    }
}

#[tokio::test]
async fn api_error_and_unparseable_unauthorized_log_without_leaking_body_or_query() {
    let server = FixtureServer::start().await;
    server
        .on(
            "GET",
            "/v1/me/library/search",
            Reply::json_status(
                400,
                serde_json::json!({
                    "errors": [{
                        "code": "INVALID_PARAMETER",
                        "detail": "raw-api-detail"
                    }]
                }),
            ),
        )
        .on("GET", "/v1/me/storefront", Reply::status(401));

    let c = client(&server, TestTokens::new());

    let (err_api, warnings_api) = capture_warnings(|| async {
        c.search_library(
            "my secret search",
            &[apple_music::models::LibrarySearchType::Songs],
            5,
            0,
        )
        .await
        .unwrap_err()
    })
    .await;
    assert!(
        matches!(err_api, Error::Api { status: 400, .. }),
        "{err_api:?}"
    );
    let failures_api = failure_warnings(&warnings_api);
    assert_eq!(failures_api.len(), 1, "{warnings_api:?}");
    let line_api = failures_api[0];
    assert!(
        line_api.contains("GET /v1/me/library/search returned HTTP 400"),
        "{line_api}"
    );
    assert!(
        line_api.contains("(codes: INVALID_PARAMETER)"),
        "{line_api}"
    );
    for secret in ["secret", "?", "raw-api-detail", "dev-0", "user-0"] {
        assert!(!line_api.contains(secret), "leaked {secret:?}: {line_api}");
    }

    let (err_empty, warnings_empty) =
        capture_warnings(|| async { c.user_storefront().await.unwrap_err() }).await;
    assert!(matches!(err_empty, Error::Unauthorized), "{err_empty:?}");
    let failures_empty = failure_warnings(&warnings_empty);
    assert_eq!(failures_empty.len(), 1, "{warnings_empty:?}");
    let line_empty = failures_empty[0];
    assert!(
        line_empty.contains("GET /v1/me/storefront returned HTTP 401"),
        "{line_empty}"
    );
    assert!(!line_empty.contains("(codes:"), "{line_empty}");
}

#[tokio::test]
async fn failed_writes_and_folder_reads_log_sanitized_paths_only() {
    let server = FixtureServer::start().await;
    let refused = || {
        Reply::json_status(
            400,
            serde_json::json!({"errors": [{"code": "BAD_REQUEST", "detail": "raw-write-detail"}]}),
        )
    };
    server
        .on("PUT", "/v1/me/ratings/songs/1440818839", refused())
        .on(
            "DELETE",
            "/v1/me/ratings/library-songs/i.secretLiked",
            refused(),
        )
        .on("POST", "/v1/me/library/playlists", refused())
        .on(
            "POST",
            "/v1/me/library/playlists/p.secretMine/tracks",
            refused(),
        )
        .on("POST", "/v1/me/library/playlist-folders", refused())
        .on(
            "GET",
            "/v1/me/library/playlist-folders/p.secretFolder/children",
            refused(),
        );
    let c = client(&server, TestTokens::new());

    let (_, warnings) = capture_warnings(|| async {
        assert!(c.set_catalog_song_rating("1440818839", 1).await.is_err());
        assert!(c.delete_library_song_rating("i.secretLiked").await.is_err());
        assert!(
            c.create_library_playlist(
                "My Secret Playlist",
                Some("secret description"),
                Some("p.secretParent"),
                &[apple_music::models::TrackRef::library("i.secretTrack")],
            )
            .await
            .is_err()
        );
        assert!(
            c.add_library_playlist_tracks(
                "p.secretMine",
                &[apple_music::models::TrackRef::catalog("1440818839")],
            )
            .await
            .is_err()
        );
        assert!(
            c.create_library_playlist_folder("Secret Folder", Some("p.secretParent"))
                .await
                .is_err()
        );
        assert!(
            c.library_playlist_folder_children("p.secretFolder")
                .await
                .is_err()
        );
    })
    .await;

    let failures = failure_warnings(&warnings);
    let expected = [
        "PUT /v1/me/ratings/songs/{id} returned HTTP 400",
        "DELETE /v1/me/ratings/library-songs/{id} returned HTTP 400",
        "POST /v1/me/library/playlists returned HTTP 400",
        "POST /v1/me/library/playlists/{id}/tracks returned HTTP 400",
        "POST /v1/me/library/playlist-folders returned HTTP 400",
        "GET /v1/me/library/playlist-folders/{id}/children returned HTTP 400",
    ];
    assert_eq!(failures.len(), expected.len(), "{warnings:?}");
    for (line, expected) in failures.iter().zip(expected) {
        assert!(line.contains(expected), "{line}");
        for secret in [
            "1440818839",
            "secret",
            "Secret",
            "raw-write-detail",
            "?",
            "dev-0",
            "user-0",
        ] {
            assert!(!line.contains(secret), "leaked {secret:?}: {line}");
        }
    }
}
