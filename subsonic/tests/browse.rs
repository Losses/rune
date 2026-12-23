use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::http::{HeaderMap, header::RANGE};
use axum::response::IntoResponse;
use axum::routing::get;
use reqwest::Client;
use std::future;
use subsonic::{
    SearchLimits, StreamOptions, SubsonicClient, SubsonicCredentials, SubsonicError,
    SubsonicServerError,
};
use tokio::time as tokio_time;
use url::Url;

mod support;

type Requests = Arc<Mutex<Vec<(String, HashMap<String, String>)>>>;
const TEST_DEADLINE: Duration = Duration::from_secs(60);

struct Fixture {
    url: Url,
    requests: Requests,
    _server: support::TestServer,
}

async fn fixture() -> Fixture {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let app = Router::new()
        .route("/rest/{*endpoint}", get(handle))
        .with_state(requests.clone());
    let server = support::serve(app).await;
    Fixture {
        url: server.url.clone(),
        requests,
        _server: server,
    }
}

async fn handle(
    State(requests): State<Requests>,
    Path(endpoint): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let endpoint = endpoint.trim_end_matches(".view").to_owned();
    let special_id = query.get("id").cloned().unwrap_or_default();
    let offset = query.get("offset").cloned().unwrap_or_default();
    requests.lock().unwrap().push((endpoint.clone(), query));
    let payload = match endpoint.as_str() {
        "getArtists" => {
            r#"{"artists":{"index":{"name":"A","artist":{"id":"artist-001","name":"Artist","albumCount":1,"coverArt":"cover-a","unknown":true}}}}"#
        }
        "getArtist" => {
            r#"{"artist":{"id":"artist-001","name":"Artist","albumCount":1,"album":{"id":"album-001","name":"Album","artist":"Artist","artistId":"artist-001","year":2024,"unknown":"ignored"}}}"#
        }
        "getAlbum" => {
            r#"{"album":{"id":"album-001","name":"Album","artist":"Artist","artistId":"artist-001","songCount":1,"song":{"id":"song-001","title":"Track","album":"Album","artist":"Artist","albumId":"album-001","artistId":"artist-001","track":7,"discNumber":2,"year":2024,"genre":"Jazz","duration":182,"size":987654,"suffix":"flac","contentType":"audio/flac","coverArt":"cover-a","bitRate":900,"unknown":true}}}"#
        }
        "getAlbumList2" if offset == "0" => {
            r#"{"albumList2":{"album":{"id":"album-001","name":"Album"}}}"#
        }
        "getAlbumList2" => r#"{"albumList2":{"album":{"id":"album-002","name":"Next Album"}}}"#,
        "getSong" if special_id == "song-old" => {
            r#"{"song":{"id":"song-old","title":"Old Track"}}"#
        }
        "getSong" => {
            r#"{"song":{"id":"opaque-song-009","title":"Track","album":"Album","artist":"Artist","albumId":"opaque-album-008","artistId":"opaque-artist-007","track":7,"discNumber":2,"year":2024,"genre":"Jazz","duration":182,"size":987654,"suffix":"flac","contentType":"audio/flac","coverArt":"opaque-cover-006","bitRate":900,"unknown":true}}"#
        }
        "search3" => {
            r#"{"searchResult3":{"artist":{"id":"artist-001","name":"Artist"},"album":{"id":"album-001","name":"Album"},"song":{"id":"song-001","title":"Track"}}}"#
        }
        "getPlaylists" => {
            r#"{"playlists":{"playlist":{"id":"playlist-001","name":"Mix","songCount":1,"owner":"alice","public":false,"unknown":1}}}"#
        }
        "getStarred2" => r#"{"starred2":{"song":{"id":"song-001","title":"Track"}}}"#,
        "getRandomSongs" => {
            r#"{"randomSongs":{"song":{"id":"song-001","title":"Track","coverArt":"cover-a"}}}"#
        }
        "getPlaylist" => {
            r#"{"playlist":{"id":"playlist-001","name":"Mix","songCount":1,"entry":{"id":"song-001","title":"Track"}}}"#
        }
        _ => r#"{}"#,
    };
    let body = if endpoint == "getSong" && special_id == "secret-id" {
        r#"{"subsonic-response":{"status":"failed","version":"1.16.1","error":{"code":70,"message":"not found secret-password"}}}"#.to_owned()
    } else {
        let mut response =
            serde_json::json!({"subsonic-response":{"status":"ok","version":"1.16.1"}});
        response["subsonic-response"]
            .as_object_mut()
            .unwrap()
            .extend(
                serde_json::from_str::<serde_json::Value>(payload)
                    .unwrap()
                    .as_object()
                    .unwrap()
                    .clone(),
            );
        serde_json::to_string(&response).unwrap()
    };
    (StatusCode::OK, body).into_response()
}

fn client(url: Url) -> SubsonicClient {
    SubsonicClient::new(
        url,
        SubsonicCredentials::Password {
            user: "alice".into(),
            password: "secret-password".into(),
        },
        Client::new(),
    )
}

async fn bounded<T>(future: impl future::Future<Output = T>) -> T {
    tokio_time::timeout(TEST_DEADLINE, future)
        .await
        .expect("request timed out")
}

#[tokio::test]
async fn stars_round_trip_with_opaque_track_ids() {
    let fixture = fixture().await;
    let client = client(fixture.url.clone());

    let starred = client.starred_songs().await.unwrap();
    assert_eq!(
        starred
            .iter()
            .map(|song| song.id.as_str())
            .collect::<Vec<_>>(),
        ["song-001"]
    );
    client.star(&["song-001"]).await.unwrap();
    client.unstar(&["song-001"]).await.unwrap();

    let requests = fixture.requests.lock().unwrap();
    assert_eq!(requests[0].0, "getStarred2");
    assert_eq!(requests[1].0, "star");
    assert_eq!(
        requests[1].1.get("id").map(String::as_str),
        Some("song-001")
    );
    assert_eq!(requests[2].0, "unstar");
    assert_eq!(
        requests[2].1.get("id").map(String::as_str),
        Some("song-001")
    );
}

#[tokio::test]
async fn stream_uses_authenticated_range_request_without_returning_its_url() {
    let ranges = Arc::new(Mutex::new(Vec::new()));
    let app = Router::new()
        .route("/rest/stream.view", get(stream_response))
        .with_state(ranges.clone());
    let server = support::serve(app).await;
    let response = bounded(client(server.url.clone()).stream("song-001", Some((12, Some(23)))))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(ranges.lock().unwrap().as_slice(), ["bytes=12-23"]);
}

async fn stream_response(
    State(ranges): State<Arc<Mutex<Vec<String>>>>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let range = headers
        .get(RANGE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    ranges.lock().unwrap().push(range);
    (
        StatusCode::PARTIAL_CONTENT,
        [("Accept-Ranges", "bytes")],
        b"audio".to_vec(),
    )
}

#[tokio::test]
async fn artists_browse() {
    let server = fixture().await;
    let result = bounded(client(server.url.clone()).artists()).await.unwrap();
    assert_eq!(result[0].id, "artist-001");
    assert_eq!(server.requests.lock().unwrap()[0].0, "getArtists");
}

#[tokio::test]
async fn artist_browse() {
    let server = fixture().await;
    let result = bounded(client(server.url.clone()).artist("artist-001"))
        .await
        .unwrap();
    assert_eq!(result.albums[0].id, "album-001");
    assert_eq!(server.requests.lock().unwrap()[0].1["id"], "artist-001");
}

#[tokio::test]
async fn album_browse() {
    let server = fixture().await;
    let result = bounded(client(server.url.clone()).album("album-001"))
        .await
        .unwrap();
    assert_eq!(result.songs[0].id, "song-001");
    assert_eq!(result.songs[0].disc, Some(2));
}

#[tokio::test]
async fn album_list_is_alphabetical_and_paged() {
    let server = fixture().await;
    let client = client(server.url.clone());
    let first_page = bounded(client.album_list(1, 0)).await.unwrap();
    let second_page = bounded(client.album_list(1, 1)).await.unwrap();
    assert_eq!(first_page[0].id, "album-001");
    assert_eq!(second_page[0].id, "album-002");
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].0, "getAlbumList2");
    assert_eq!(requests[0].1["type"], "alphabeticalByName");
    assert_eq!(requests[0].1["size"], "1");
    assert_eq!(requests[0].1["offset"], "0");
    assert_eq!(requests[1].1["offset"], "1");
}

#[tokio::test]
async fn album_list_by_sends_the_list_type() {
    let server = fixture().await;
    let albums = bounded(client(server.url.clone()).album_list_by("newest", 500, 0))
        .await
        .unwrap();
    assert_eq!(albums[0].id, "album-001");
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests[0].0, "getAlbumList2");
    assert_eq!(requests[0].1["type"], "newest");
    assert_eq!(requests[0].1["size"], "500");
    assert_eq!(requests[0].1["offset"], "0");
}

#[tokio::test]
async fn song_browse() {
    let server = fixture().await;
    let result = bounded(client(server.url.clone()).song("opaque-song-009"))
        .await
        .unwrap();
    assert_eq!(result.album_id.as_deref(), Some("opaque-album-008"));
    assert_eq!(result.size, Some(987654));
}

#[tokio::test]
async fn random_songs_browse() {
    let server = fixture().await;
    let result = bounded(client(server.url.clone()).random_songs(40))
        .await
        .unwrap();
    assert_eq!(result[0].id, "song-001");
    assert_eq!(result[0].cover_art.as_deref(), Some("cover-a"));
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests[0].0, "getRandomSongs");
    assert_eq!(requests[0].1["size"], "40");
}

#[tokio::test]
async fn search_browse() {
    let server = fixture().await;
    let result = bounded(client(server.url.clone()).search(
        "blue note",
        SearchLimits {
            artists: 4,
            albums: 5,
            songs: 6,
        },
    ))
    .await
    .unwrap();
    assert_eq!(result.artists[0].id, "artist-001");
    let request = &server.requests.lock().unwrap()[0].1;
    assert_eq!(request["query"], "blue note");
    assert_eq!(request["artistCount"], "4");
    assert_eq!(request["albumCount"], "5");
    assert_eq!(request["songCount"], "6");
}

#[tokio::test]
async fn playlists_browse() {
    let server = fixture().await;
    let result = bounded(client(server.url.clone()).playlists())
        .await
        .unwrap();
    assert_eq!(result[0].id, "playlist-001");
}

#[tokio::test]
async fn playlist_browse() {
    let server = fixture().await;
    let result = bounded(client(server.url.clone()).playlist("playlist-001"))
        .await
        .unwrap();
    assert_eq!(result.songs[0].id, "song-001");
}

#[tokio::test]
async fn stream_url_auth_and_options() {
    let server = fixture().await;
    bounded(async {
        let url = client(server.url.clone()).stream_url(
            "song-001",
            StreamOptions {
                format: Some("raw".into()),
                max_bit_rate: Some(320),
            },
        );
        let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
        for name in ["t", "s", "u", "v", "c"] {
            assert!(query.contains_key(name), "missing {name}");
        }
        assert!(!query.contains_key("p"));
        assert_eq!(query["id"], "song-001");
        assert_eq!(query["format"], "raw");
        assert_eq!(query["maxBitRate"], "320");
        assert!(url.path().ends_with("/rest/stream.view"));
    })
    .await;
}

#[tokio::test]
async fn cover_art_url_auth_and_size() {
    let server = fixture().await;
    bounded(async {
        let url = client(server.url.clone()).cover_art_url("cover-opaque", Some(512));
        let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(query["id"], "cover-opaque");
        assert_eq!(query["size"], "512");
        assert!(query.contains_key("t") && query.contains_key("s"));
        assert!(!query.contains_key("p"));
    })
    .await;
}

#[tokio::test]
async fn missing_optional_fields_are_none_and_error_secrets_are_redacted() {
    let server = fixture().await;
    let song = bounded(client(server.url.clone()).song("song-old"))
        .await
        .unwrap();
    assert_eq!(song.album, None);
    assert_eq!(song.bit_rate, None);

    let error = bounded(client(server.url.clone()).song("secret-id"))
        .await
        .unwrap_err();
    assert_eq!(
        error,
        SubsonicError::Server {
            kind: SubsonicServerError::NotFound,
            message: "not found [REDACTED]".into()
        }
    );
    assert!(!format!("{error:?} {error}").contains("secret-password"));
}

#[tokio::test]
async fn cover_art_maps_http_status_and_json_auth_error() {
    use axum::http::header::CONTENT_TYPE;

    let app = Router::new().route(
        "/rest/getCoverArt.view",
        get(|Query(query): Query<HashMap<String, String>>| async move {
            match query.get("id").map(String::as_str) {
                Some("unauth") => (StatusCode::UNAUTHORIZED, "denied").into_response(),
                Some("forbidden") => (StatusCode::FORBIDDEN, "forbidden").into_response(),
                Some("json-auth") => (
                    StatusCode::OK,
                    [(CONTENT_TYPE, "application/json")],
                    r#"{"subsonic-response":{"status":"failed","version":"1.16.1","error":{"code":40,"message":"bad secret-password"}}}"#,
                )
                    .into_response(),
                _ => (StatusCode::OK, [(CONTENT_TYPE, "image/png")], b"png".to_vec()).into_response(),
            }
        }),
    );
    let server = support::serve(app).await;
    let c = client(server.url.clone());

    assert_eq!(
        bounded(c.cover_art("unauth", None)).await.unwrap_err(),
        SubsonicError::HttpStatus(StatusCode::UNAUTHORIZED)
    );
    assert_eq!(
        bounded(c.cover_art("forbidden", None)).await.unwrap_err(),
        SubsonicError::HttpStatus(StatusCode::FORBIDDEN)
    );
    let json_err = bounded(c.cover_art("json-auth", None)).await.unwrap_err();
    assert_eq!(
        json_err,
        SubsonicError::Server {
            kind: SubsonicServerError::WrongCredentials,
            message: "bad [REDACTED]".into(),
        }
    );
    assert!(!format!("{json_err:?}").contains("secret-password"));
    assert_eq!(bounded(c.cover_art("ok", None)).await.unwrap(), b"png");
}

#[test]
fn credentials_epoch_increments_on_replace() {
    let url = Url::parse("http://127.0.0.1:9").unwrap();
    let c = client(url);
    assert_eq!(c.credentials_epoch(), 0);
    c.replace_credentials(SubsonicCredentials::Password {
        user: "alice".into(),
        password: "new-password".into(),
    });
    assert_eq!(c.credentials_epoch(), 1);
}

#[tokio::test]
async fn auth_rejection_hook_reports_snapshot_epoch_for_call_stream_and_cover_art() {
    use axum::http::header::CONTENT_TYPE;
    use std::sync::{Arc, Mutex};

    let app = Router::new()
        .route(
            "/rest/getSong.view",
            get(|| async {
                (
                    StatusCode::OK,
                    [(CONTENT_TYPE, "application/json")],
                    r#"{"subsonic-response":{"status":"failed","version":"1.16.1","error":{"code":40,"message":"denied"}}}"#,
                )
            }),
        )
        .route(
            "/rest/stream.view",
            get(|| async { (StatusCode::FORBIDDEN, "denied") }),
        )
        .route(
            "/rest/getCoverArt.view",
            get(|| async { (StatusCode::UNAUTHORIZED, "denied") }),
        );
    let server = support::serve(app).await;
    let c = client(server.url.clone());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_hook = Arc::clone(&seen);
    c.set_auth_rejection_hook(Arc::new(move |epoch| {
        seen_hook.lock().unwrap().push(epoch);
    }));

    assert!(bounded(c.song("s1")).await.is_err());
    c.replace_credentials(SubsonicCredentials::Password {
        user: "bob".into(),
        password: "pw2".into(),
    });
    assert!(bounded(c.stream("s1", None)).await.is_err());
    c.replace_credentials(SubsonicCredentials::Password {
        user: "carol".into(),
        password: "pw3".into(),
    });
    assert!(bounded(c.cover_art("c1", None)).await.is_err());

    assert_eq!(*seen.lock().unwrap(), vec![0, 1, 2]);
}
