use std::collections::HashMap;

use axum::{
    Router,
    extract::{Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
    routing::get,
};
use reqwest::Client;
use std::sync::{Arc, Mutex};
use subsonic::{SubsonicClient, SubsonicCredentials, SubsonicProbe, SubsonicRoles};

mod support;

type StateData = Arc<Mutex<Vec<(String, HashMap<String, String>)>>>;

async fn client() -> (SubsonicClient, StateData, support::TestServer) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let app = Router::new()
        .route("/rest/{*endpoint}", get(handle))
        .with_state(calls.clone());
    let server = support::serve(app).await;
    let client = SubsonicClient::new(
        server.url.clone(),
        SubsonicCredentials::Password {
            user: "alice".into(),
            password: "secret".into(),
        },
        Client::new(),
    );
    (client, calls, server)
}

async fn handle(
    State(calls): State<StateData>,
    Path(endpoint): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let endpoint = endpoint.trim_end_matches(".view").to_owned();
    calls
        .lock()
        .unwrap()
        .push((endpoint.clone(), query.clone()));
    let data = match endpoint.as_str() {
        "getStarred2" => {
            r#"{"starred2":{"song":{"id":"song-1","title":"Title","starred":"2026-01-01T00:00:00Z"}}}"#
        }
        "getLyrics" => {
            r#"{"lyrics":{"artist":"Artist","title":"Title","value":"[00:01.00]hello"}}"#
        }
        "getLyricsBySongId" if query.get("id").is_some_and(|id| id == "empty") => {
            r#"{"lyricsList":{}}"#
        }
        "getLyricsBySongId" if query.get("id").is_some_and(|id| id == "odd-cues") => {
            r#"{"lyricsList":{"structuredLyrics":[{"lang":"en","synced":true,"line":[{"start":1200,"end":2000.0,"value":"hello"},{"start":3000,"end":"late","value":"you"},{"start":4000,"end":-1,"value":"there"}],"cueLine":[{"index":-1,"cue":"?"},{"index":0,"value":"hello","cue":{"start":1200,"value":"hello","byteStart":0,"byteEnd":4}}]},{"lang":"ja","kind":"translation","synced":false,"line":[{"value":"hello"}]}]}}"#
        }
        "getLyricsBySongId" if query.get("enhanced").is_some_and(|value| value == "true") => {
            r#"{"lyricsList":{"structuredLyrics":[{"lang":"en","kind":"main","synced":true,"line":[{"start":1200,"end":2000,"value":"hello you"}],"cueLine":[{"index":0,"start":1200,"end":2000,"value":"hello you","cue":[{"start":1200,"end":1500,"value":"hello","byteStart":0,"byteEnd":4},{"start":1600,"value":"you","byteStart":6,"byteEnd":8}]}]}]}}"#
        }
        "getLyricsBySongId" => {
            r#"{"lyricsList":{"plainLyrics":{"lang":"en","text":"plain extension text"},"structuredLyrics":[{"lang":"en","synced":true,"line":[{"start":1200,"value":"hello"}]}]}}"#
        }
        _ => "{}",
    };
    let mut response = serde_json::json!({"subsonic-response":{"status":"ok","version":"1.16.1"}});
    response["subsonic-response"]
        .as_object_mut()
        .unwrap()
        .extend(
            serde_json::from_str::<serde_json::Value>(data)
                .unwrap()
                .as_object()
                .unwrap()
                .clone(),
        );
    (StatusCode::OK, serde_json::to_string(&response).unwrap())
}

#[tokio::test]
async fn stars_and_lyrics_use_subsonic_parameters_and_models() {
    let (client, calls, _server) = client().await;
    client.star(&["song-1"]).await.unwrap();
    client.unstar(&["song-1"]).await.unwrap();
    let starred = client.starred_songs().await.unwrap();
    assert_eq!(starred[0].id, "song-1");
    let plain = client.lyrics("Artist", "Title").await.unwrap();
    assert_eq!(plain.plain_lyrics.as_deref(), Some("[00:01.00]hello"));
    let synced = client.lyrics_by_song_id("song-1", false).await.unwrap();
    assert_eq!(synced.synced_lyrics[0].lines[0].start, 1200);
    assert_eq!(synced.plain_lyrics.as_deref(), Some("plain extension text"));
    assert!(
        client
            .lyrics_by_song_id("empty", false)
            .await
            .unwrap()
            .synced_lyrics
            .is_empty()
    );
    let calls = calls.lock().unwrap();
    assert_eq!(calls[0].0, "star");
    assert_eq!(calls[0].1["id"], "song-1");
    assert_eq!(calls[1].0, "unstar");
    assert_eq!(calls[2].0, "getStarred2");
    assert_eq!(calls[3].1["artist"], "Artist");
    assert_eq!(calls[4].1["id"], "song-1");
}

#[tokio::test]
async fn version_2_of_song_lyrics_tells_when_words_are_sung() {
    let (client, calls, _server) = client().await;
    let lyrics = client.lyrics_by_song_id("song-1", true).await.unwrap();
    assert!(lyrics.synced_lyrics[0].is_main());
    assert_eq!(lyrics.synced_lyrics[0].lines[0].end, Some(2000));
    let cue_line = &lyrics.synced_lyrics[0].cue_lines[0];
    assert_eq!((cue_line.index, cue_line.value.as_str()), (0, "hello you"));
    assert_eq!(cue_line.end, Some(2000));
    let cues = cue_line.cues.iter();
    assert_eq!(
        cues.map(|cue| (cue.start, cue.end, cue.byte_start, cue.byte_end))
            .collect::<Vec<_>>(),
        [(1200, Some(1500), 0, 4), (1600, None, 6, 8)]
    );

    client.lyrics_by_song_id("song-1", false).await.unwrap();
    let calls = calls.lock().unwrap();
    assert_eq!(calls[0].1["enhanced"], "true");
    assert!(!calls[1].1.contains_key("enhanced"));
}

#[tokio::test]
async fn lyrics_are_read_even_if_their_cues_cannot_be() {
    let (client, _calls, _server) = client().await;
    let lyrics = client.lyrics_by_song_id("odd-cues", true).await.unwrap();
    let lines = lyrics.synced_lyrics[0].lines.iter();
    assert_eq!(
        lines
            .map(|line| (line.value.as_str(), line.end))
            .collect::<Vec<_>>(),
        [("hello", Some(2000)), ("you", None), ("there", None)]
    );
    let readable = &lyrics.synced_lyrics[0].cue_lines;
    assert_eq!((readable.len(), readable[0].cues.len()), (1, 1));
    assert!(!lyrics.synced_lyrics[1].is_main());
}

#[test]
fn words_are_asked_for_only_where_the_server_has_version_2() {
    let probe = |versions: Option<&[u32]>| SubsonicProbe {
        extensions: (versions.iter())
            .map(|versions| ("songLyrics".into(), versions.to_vec()))
            .collect(),
        api_version: "1.16.1".into(),
        open_subsonic: true,
        server_type: None,
        server_version: None,
        roles: SubsonicRoles::default(),
        roles_known: false,
    };
    assert!(!probe(None).has_extension("songLyrics"));
    for (versions, enhanced) in [
        (&[][..], false),
        (&[1], false),
        (&[1, 3], false),
        (&[2], true),
        (&[1, 2], true),
    ] {
        let probe = probe(Some(versions));
        assert!(probe.has_extension("songLyrics"));
        assert_eq!(probe.has_enhanced_lyrics(), enhanced, "{versions:?}");
    }
}
