//! Syncs of an Apple Music library against the fixture server of the `apple-music` crate, which
//! stands for the user's Apple Music account: what each sync writes to Apple, what it changes
//! in Rune, what it counts, and what it keeps for the next one.

use std::sync::Arc;
use std::time::Duration;

use apple_music::test_fixtures::{FixtureServer, Reply};
use apple_music::{AppleMusicClient, RetryPolicy};
use serde_json::{Value, json};
use tempfile::TempDir;
use uuid::Uuid;

use super::*;
use crate::apple_music_binding::Tokens;
use crate::apple_music_import;
use crate::service::registry::SystemClock;
use crate::service::rune_mixes::StoredQuery;
use crate::service::rune_playlists::TrackAbout;
use crate::utils::{Broadcaster, RinfRustSignal};

const DEVELOPER_TOKEN: &str = "secret-developer-token";
const USER_TOKEN: &str = "secret-user-token";

struct NoopBroadcaster;

impl Broadcaster for NoopBroadcaster {
    fn broadcast(&self, _signal: &dyn RinfRustSignal) {}
}

/// The user's Apple Music account, as the fixture server answers for it.
struct Apple {
    server: FixtureServer,
}

/// A song as Apple lists it: a library song (`i.`), or a catalog song a playlist holds (`a.`),
/// with its catalog id.
fn song(id: &str, catalog: Option<&str>) -> Value {
    json!({
        "id": id,
        "type": "library-songs",
        "attributes": {
            "name": format!("Song {id}"),
            "artistName": "Artist",
            "albumName": "Album",
            "durationInMillis": 1000,
            "playParams": {
                "id": id,
                "kind": "song",
                "isLibrary": id.starts_with("i."),
                "catalogId": catalog
            }
        }
    })
}

fn playlist(id: &str, name: &str, can_edit: bool) -> Value {
    json!({
        "id": id,
        "type": "library-playlists",
        "attributes": {"name": name, "canEdit": can_edit, "hasCatalog": false}
    })
}

fn folder(id: &str, name: &str) -> Value {
    json!({"id": id, "type": "library-playlist-folders", "attributes": {"name": name}})
}

fn ratings(values: &[(&str, i8)]) -> Reply {
    Reply::json(json!({"data": values
        .iter()
        .map(|(id, value)| json!({"id": id, "type": "ratings", "attributes": {"value": value}}))
        .collect::<Vec<_>>()}))
}

fn data(items: Vec<Value>) -> Reply {
    Reply::json(json!({ "data": items }))
}

impl Apple {
    /// An account with nothing in it, whose other lists answer empty.
    async fn start() -> Self {
        let server = FixtureServer::start().await;
        for path in [
            "/v1/me/library/songs",
            "/v1/me/library/playlists",
            "/v1/me/library/albums",
            "/v1/me/library/recently-added",
            "/v1/me/library/artists",
            "/v1/me/recommendations",
            "/v1/catalog/us/songs",
            "/v1/me/ratings/library-songs",
            "/v1/me/ratings/songs",
        ] {
            server.set("GET", path, data(Vec::new()));
        }
        server
            .set(
                "GET",
                "/v1/me/storefront",
                Reply::fixture("storefront.json"),
            )
            .set(
                "GET",
                "/v1/me/library/playlist-folders",
                data(vec![folder("p.root", "")]),
            )
            .set(
                "GET",
                "/v1/me/library/playlist-folders/p.root/children",
                data(Vec::new()),
            );
        Self { server }
    }

    fn songs(&self, songs: Vec<Value>) {
        self.server.set("GET", "/v1/me/library/songs", data(songs));
    }

    fn playlists(&self, playlists: Vec<Value>) {
        self.server
            .set("GET", "/v1/me/library/playlists", data(playlists));
    }

    fn tracks(&self, id: &str, songs: Vec<Value>) {
        self.server.set(
            "GET",
            &format!("/v1/me/library/playlists/{id}/tracks"),
            data(songs),
        );
    }

    fn children(&self, folder: &str, children: Vec<Value>) {
        self.server.set(
            "GET",
            &format!("/v1/me/library/playlist-folders/{folder}/children"),
            data(children),
        );
    }

    fn ratings(&self, library: &[(&str, i8)], catalog: &[(&str, i8)]) {
        self.server
            .set("GET", "/v1/me/ratings/library-songs", ratings(library))
            .set("GET", "/v1/me/ratings/songs", ratings(catalog));
    }

    /// Takes `METHOD path`, a write, as done.
    fn accept(&self, method: &str, path: &str) {
        self.server.set(method, path, Reply::status(204));
    }

    /// Answers the next playlist made with `id`.
    fn makes_playlist(&self, id: &str) {
        self.server.on(
            "POST",
            "/v1/me/library/playlists",
            Reply::json_status(
                201,
                json!({"data": [{"id": id, "type": "library-playlists",
                    "attributes": {"canEdit": true}}]}),
            ),
        );
    }

    /// The writes asked of Apple since the last time, as `METHOD path` with the body, or null.
    fn writes(&self, since: &mut usize) -> Vec<(String, Value)> {
        let seen = self.server.seen();
        let writes = seen[*since..]
            .iter()
            .filter(|seen| seen.method != "GET")
            .map(|seen| {
                (
                    format!("{} {}", seen.method, seen.path),
                    serde_json::from_str(&seen.body).unwrap_or(Value::Null),
                )
            })
            .collect();
        *since = seen.len();
        writes
    }
}

fn write(at: &str, body: Value) -> (String, Value) {
    (at.to_owned(), body)
}

fn signed_in(apple: &Apple) -> (TempDir, Arc<AppleMusicBinding>) {
    let dir = tempfile::tempdir().unwrap();
    let base_url = apple.server.base_url.clone();
    let binding = AppleMusicBinding::new(
        Uuid::new_v4(),
        move |tokens| {
            AppleMusicClient::builder(tokens)
                .base_url(base_url.clone())
                .storefront("us")
                .retry_policy(RetryPolicy {
                    max_attempts: 2,
                    base_delay: Duration::from_millis(5),
                    max_delay: Duration::from_millis(20),
                    max_retry_after: Duration::from_secs(1),
                })
                .build()
        },
        dir.path(),
        Arc::new(NoopBroadcaster),
        Arc::new(SystemClock),
    );
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, USER_TOKEN).unwrap());
    (dir, binding)
}

fn about(catalog: Option<&str>) -> TrackAbout {
    TrackAbout {
        catalog_id: catalog.map(str::to_owned),
        ..TrackAbout::default()
    }
}

async fn rune_playlist(binding: &AppleMusicBinding, name: &str) -> StoredPlaylist {
    binding
        .rune_playlists
        .list()
        .await
        .unwrap()
        .iter()
        .find(|playlist| playlist.name == name)
        .unwrap_or_else(|| panic!("no Rune playlist {name}"))
        .clone()
}

fn tracks_of(playlist: &StoredPlaylist) -> Vec<&str> {
    playlist
        .entries
        .iter()
        .map(|entry| entry.track.as_str())
        .collect()
}

async fn liked(binding: &AppleMusicBinding, keys: &[&str]) -> bool {
    binding.rune_likes.is_liked(keys).await.unwrap()
}

async fn synced(binding: &Arc<AppleMusicBinding>) -> AppleMusicSyncSummary {
    let (failure, summary) = sync(binding).await;
    assert_eq!(failure, None, "{summary:?}");
    assert_eq!(summary.failed_items, 0, "{summary:?}");
    summary
}

/// The account of the first tests: four library songs; a playlist in the root folder, one in the
/// folder Work and the Favorite Songs; ratings of songs.
async fn account() -> Apple {
    let apple = Apple::start().await;
    apple.songs(vec![
        song("i.1", Some("101")),
        song("i.2", Some("102")),
        song("i.3", None),
        song("i.5", Some("105")),
    ]);
    apple.playlists(vec![
        playlist("p.road", "Road", true),
        playlist("p.focus", "Focus", true),
        json!({"id": "p.fav", "type": "library-playlists",
            "attributes": {"name": "Favorite Songs", "canEdit": false, "hasCatalog": false}}),
    ]);
    apple.tracks(
        "p.road",
        vec![song("i.1", Some("101")), song("i.2", Some("102"))],
    );
    apple.tracks(
        "p.focus",
        vec![song("i.3", None), song("a.104", Some("104"))],
    );
    apple.tracks("p.fav", vec![song("i.5", Some("105"))]);
    apple.children(
        "p.root",
        vec![
            folder("f.work", "Work"),
            playlist("p.road", "Road", true),
            playlist("p.fav", "Favorite Songs", false),
        ],
    );
    apple.children("f.work", vec![playlist("p.focus", "Focus", true)]);
    apple.ratings(&[("i.1", 1), ("i.2", -1), ("i.5", 1)], &[("104", 1)]);
    apple
}

/// Rune's records of the first tests: Road imported before and changed since, a playlist of
/// Rune's own, likes, and a mix of a catalog song.
async fn records(binding: &AppleMusicBinding) {
    let playlists = &binding.rune_playlists;
    playlists
        .import(
            "Road",
            APPLE_MUSIC_PLAYLIST_GROUP,
            "p.road",
            vec![
                ("i.1".into(), about(Some("101"))),
                ("catalog:103".into(), about(None)),
            ],
        )
        .await
        .unwrap();
    let mine = playlists.create("Mine", "Mixes").await.unwrap();
    for (track, catalog) in [("i.3", None), ("catalog:106", None), ("i.gone", None)] {
        playlists
            .add(&mine.id, track, about(catalog), None)
            .await
            .unwrap();
    }
    let likes = &binding.rune_likes;
    likes.set_liked(&["i.3"], true).await.unwrap();
    likes.set_liked(&["catalog:104"], false).await.unwrap();
    likes.set_liked(&["i.2"], false).await.unwrap();
    binding
        .rune_mixes
        .create(
            "Mix",
            "Favorite",
            None,
            vec![StoredQuery {
                operator: "lib::track".into(),
                parameter: "catalog:900".into(),
            }],
        )
        .await
        .unwrap();
}

/// Takes the writes the first sync of `account` and `records` makes.
fn accept_first_sync(apple: &Apple) {
    apple.accept("POST", "/v1/me/library/playlists/p.road/tracks");
    apple.accept("POST", "/v1/me/library/playlists/p.mine/tracks");
    apple.server.set(
        "POST",
        "/v1/me/library/playlist-folders",
        Reply::json_status(
            201,
            json!({"data": [{"id": "f.mixes", "type": "library-playlist-folders"}]}),
        ),
    );
    apple.makes_playlist("p.mine");
    apple.makes_playlist("p.hold");
    apple.accept("PUT", "/v1/me/ratings/library-songs/i.3");
    apple.accept("DELETE", "/v1/me/ratings/songs/104");
}

/// The account as the first sync left it.
fn after_first_sync(apple: &Apple) {
    let mut playlists = vec![
        playlist("p.road", "Road", true),
        playlist("p.focus", "Focus", true),
        json!({"id": "p.fav", "type": "library-playlists",
            "attributes": {"name": "Favorite Songs", "canEdit": false, "hasCatalog": false}}),
        playlist("p.mine", "Mine", true),
    ];
    playlists.push(
        json!({"id": "p.hold", "type": "library-playlists", "attributes": {
        "name": HOLDING_PLAYLIST_NAME, "canEdit": true, "hasCatalog": false,
        "description": {"standard": HOLDING_PLAYLIST_DESCRIPTION}}}),
    );
    apple.playlists(playlists);
    apple.tracks(
        "p.road",
        vec![
            song("i.1", Some("101")),
            song("i.2", Some("102")),
            song("a.103", Some("103")),
        ],
    );
    apple.tracks(
        "p.mine",
        vec![song("i.3", None), song("a.106", Some("106"))],
    );
    apple.tracks("p.hold", vec![song("a.900", Some("900"))]);
    apple.children(
        "p.root",
        vec![
            folder("f.work", "Work"),
            folder("f.mixes", "Mixes"),
            playlist("p.road", "Road", true),
            playlist("p.fav", "Favorite Songs", false),
            playlist("p.hold", HOLDING_PLAYLIST_NAME, true),
        ],
    );
    apple.children("f.mixes", vec![playlist("p.mine", "Mine", true)]);
    apple.ratings(&[("i.1", 1), ("i.2", -1), ("i.3", 1), ("i.5", 1)], &[]);
}

#[tokio::test]
async fn the_first_sync_joins_both_sides_and_keeps_a_base() {
    let apple = account().await;
    let (_dir, binding) = signed_in(&apple);
    records(&binding).await;
    accept_first_sync(&apple);
    let mut since = apple.server.seen().len();

    let summary = synced(&binding).await;

    let writes = apple.writes(&mut since);
    assert_eq!(
        writes,
        [
            write(
                "POST /v1/me/library/playlists/p.road/tracks",
                json!({"data": [{"id": "103", "type": "songs"}]})
            ),
            write(
                "POST /v1/me/library/playlist-folders",
                json!({"attributes": {"name": "Mixes"}})
            ),
            write(
                "POST /v1/me/library/playlists",
                json!({"attributes": {"name": "Mine"}, "relationships": {
                    "parent": {"data": [{"id": "f.mixes", "type": "library-playlist-folders"}]},
                    "tracks": {"data": [
                        {"id": "i.3", "type": "library-songs"},
                        {"id": "106", "type": "songs"}
                    ]}
                }})
            ),
            write("DELETE /v1/me/ratings/songs/104", Value::Null),
            write(
                "PUT /v1/me/ratings/library-songs/i.3",
                json!({"type": "ratings", "attributes": {"value": 1}})
            ),
            write(
                "POST /v1/me/library/playlists",
                json!({
                    "attributes": {
                        "name": HOLDING_PLAYLIST_NAME,
                        "description": HOLDING_PLAYLIST_DESCRIPTION
                    },
                    "relationships": {"tracks": {"data": [{"id": "900", "type": "songs"}]}}
                })
            ),
        ],
        "{writes:#?}"
    );
    // A dislike is left alone.
    assert!(!writes.iter().any(|(at, _)| at.contains("i.2")));

    // Road was joined: what Rune lacked of it came in.
    let road = rune_playlist(&binding, "Road").await;
    assert_eq!(tracks_of(&road), ["i.1", "catalog:103", "i.2"]);
    // The playlists Apple has that Rune lacked came in, in their folders' groups.
    let focus = rune_playlist(&binding, "Focus").await;
    assert_eq!(
        (focus.group.as_str(), tracks_of(&focus)),
        ("Work", vec!["i.3", "catalog:104"])
    );
    assert_eq!(
        rune_playlist(&binding, "Favorite Songs").await.group,
        APPLE_MUSIC_PLAYLIST_GROUP
    );
    // Rune's own playlist was made on Apple and is bound to it.
    let mine = rune_playlist(&binding, "Mine").await;
    assert_eq!(mine.imported_from.as_deref(), Some("p.mine"));
    // The holding playlist is not one of Rune's.
    assert_eq!(binding.rune_playlists.list().await.unwrap().len(), 4);

    assert!(liked(&binding, &["i.1", "catalog:101"]).await);
    assert!(liked(&binding, &["i.5", "catalog:105"]).await);
    assert!(liked(&binding, &["i.3"]).await);
    assert!(!liked(&binding, &["catalog:104"]).await);
    assert!(!liked(&binding, &["i.2", "catalog:102"]).await);

    assert_eq!(
        summary,
        AppleMusicSyncSummary {
            likes_pushed: 1,
            unlikes_pushed: 1,
            likes_pulled: 2,
            playlists_created: 1,
            playlists_pulled: 2,
            tracks_pushed: 3,
            tracks_pulled: 4,
            holding_tracks_pushed: 1,
            unsynced_tracks: 1,
            ..AppleMusicSyncSummary::default()
        }
    );

    let state = state::read(&binding).await.unwrap().unwrap();
    assert_eq!(state.holding_playlist_id.as_deref(), Some("p.hold"));
    assert_eq!(
        state.likes,
        Some(BTreeSet::from([
            "catalog:101".to_owned(),
            "catalog:105".to_owned(),
            "i.3".to_owned(),
        ]))
    );
    let road_base = state
        .playlists
        .iter()
        .find(|base| base.apple_id == "p.road")
        .unwrap();
    assert_eq!(
        road_base.apple_tracks,
        ["catalog:101", "catalog:102", "catalog:103"]
    );
    assert_eq!(
        road_base.rune_tracks,
        ["catalog:101", "catalog:103", "catalog:102"]
    );
    // The song Apple has no id for is kept as Rune's alone, and not tried again.
    let mine_base = state
        .playlists
        .iter()
        .find(|base| base.apple_id == "p.mine")
        .unwrap();
    assert_eq!(mine_base.rune_tracks, ["i.3", "catalog:106", "i.gone"]);
    assert_eq!(mine_base.apple_tracks, ["i.3", "catalog:106"]);
    assert_eq!(
        (mine_base.group.as_str(), mine_base.rune_group.as_str()),
        ("Mixes", "Mixes")
    );
    assert!(binding.rune_playlists.imported().await);
    assert!(binding.rune_likes.imported().await);
}

#[tokio::test]
async fn later_syncs_merge_three_ways_and_count_what_stays_in_rune() {
    let apple = account().await;
    let (_dir, binding) = signed_in(&apple);
    records(&binding).await;
    accept_first_sync(&apple);
    synced(&binding).await;
    after_first_sync(&apple);
    let mut since = apple.server.seen().len();

    // Nothing changed: nothing is written, nothing counted.
    assert_eq!(synced(&binding).await, AppleMusicSyncSummary::default());
    assert_eq!(apple.writes(&mut since), Vec::new());

    // Apple adds i.5 to Road and no longer likes i.5; Rune removes i.1 from Road, renames it,
    // moves Focus to another group and unlikes i.1.
    apple.tracks(
        "p.road",
        vec![
            song("i.1", Some("101")),
            song("i.2", Some("102")),
            song("a.103", Some("103")),
            song("i.5", Some("105")),
        ],
    );
    apple.ratings(&[("i.1", 1), ("i.2", -1), ("i.3", 1)], &[]);
    apple.accept("DELETE", "/v1/me/ratings/library-songs/i.1");
    let road = rune_playlist(&binding, "Road").await;
    binding
        .rune_playlists
        .remove_entry(&road.id, &road.entries[0].occurrence)
        .await
        .unwrap();
    binding
        .rune_playlists
        .update(&road.id, "Road Trip", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    let focus = rune_playlist(&binding, "Focus").await;
    binding
        .rune_playlists
        .update(&focus.id, "Focus", "Study")
        .await
        .unwrap();
    binding
        .rune_likes
        .set_liked(&["i.1", "catalog:101"], false)
        .await
        .unwrap();

    let summary = synced(&binding).await;

    assert_eq!(
        apple.writes(&mut since),
        [write(
            "DELETE /v1/me/ratings/library-songs/i.1",
            Value::Null
        )]
    );
    let road = rune_playlist(&binding, "Road Trip").await;
    assert_eq!(tracks_of(&road), ["catalog:103", "i.2", "i.5"]);
    assert_eq!(rune_playlist(&binding, "Focus").await.group, "Study");
    assert!(!liked(&binding, &["i.5", "catalog:105"]).await);
    assert_eq!(
        summary,
        AppleMusicSyncSummary {
            unlikes_pushed: 1,
            unlikes_pulled: 1,
            tracks_pulled: 1,
            local_only_removals: 1,
            local_only_renames: 1,
            local_only_regroups: 1,
            ..AppleMusicSyncSummary::default()
        }
    );

    // What stays in Rune is neither taken back nor counted again.
    apple.ratings(&[("i.2", -1), ("i.3", 1)], &[]);
    assert_eq!(synced(&binding).await, AppleMusicSyncSummary::default());
    assert_eq!(apple.writes(&mut since), Vec::new());
    assert_eq!(
        tracks_of(&rune_playlist(&binding, "Road Trip").await),
        ["catalog:103", "i.2", "i.5"]
    );
}

#[tokio::test]
async fn playlists_deleted_on_one_side_follow_unless_rune_changed_them() {
    let apple = account().await;
    let (_dir, binding) = signed_in(&apple);
    records(&binding).await;
    accept_first_sync(&apple);
    synced(&binding).await;
    after_first_sync(&apple);

    // Apple deletes Focus, which Rune left as it was, and the Favorite Songs, which Rune
    // changed; Rune deletes Road.
    let fav = rune_playlist(&binding, "Favorite Songs").await;
    binding
        .rune_playlists
        .remove_entry(&fav.id, &fav.entries[0].occurrence)
        .await
        .unwrap();
    let road = rune_playlist(&binding, "Road").await;
    binding.rune_playlists.remove(&road.id).await.unwrap();
    apple.playlists(vec![
        playlist("p.road", "Road", true),
        playlist("p.mine", "Mine", true),
        json!({"id": "p.hold", "type": "library-playlists", "attributes": {
            "name": HOLDING_PLAYLIST_NAME, "canEdit": true,
            "description": {"standard": HOLDING_PLAYLIST_DESCRIPTION}}}),
    ]);
    let mut since = apple.server.seen().len();

    let summary = synced(&binding).await;

    assert_eq!(apple.writes(&mut since), Vec::new());
    let names: Vec<String> = binding
        .rune_playlists
        .list()
        .await
        .unwrap()
        .iter()
        .map(|playlist| playlist.name.clone())
        .collect();
    assert_eq!(names, ["Mine", "Favorite Songs"]);
    assert_eq!(
        summary,
        AppleMusicSyncSummary {
            playlists_removed: 1,
            local_only_deleted_playlists: 1,
            local_only_kept_playlists: 1,
            ..AppleMusicSyncSummary::default()
        }
    );

    // Road is not brought back, the Favorite Songs is not made again on Apple, and neither is
    // counted again.
    assert_eq!(synced(&binding).await, AppleMusicSyncSummary::default());
    assert_eq!(apple.writes(&mut since), Vec::new());
    assert_eq!(binding.rune_playlists.list().await.unwrap().len(), 2);
}

#[tokio::test]
async fn syncs_asked_for_together_run_once() {
    let apple = Apple::start().await;
    let (_dir, binding) = signed_in(&apple);
    binding
        .rune_playlists
        .create("Mine", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    apple.makes_playlist("p.mine");
    apple.server.delay(
        "GET",
        "/v1/me/library/playlists",
        Duration::from_millis(100),
    );
    let mut since = apple.server.seen().len();

    let (first, second) = futures::join!(sync(&binding), sync(&binding));

    assert_eq!(first, second);
    assert_eq!(first.0, None);
    assert_eq!(first.1.playlists_created, 1);
    // Made in the root folder, once.
    assert_eq!(
        apple.writes(&mut since),
        [write(
            "POST /v1/me/library/playlists",
            json!({"attributes": {"name": "Mine"}})
        )]
    );
}

#[tokio::test]
async fn a_rejected_sign_in_fails_typed_and_keeps_no_base() {
    let apple = Apple::start().await;
    apple
        .server
        .set(
            "GET",
            "/v1/me/library/songs",
            Reply::fixture_status(401, "error_unauthorized.json"),
        )
        .set(
            "GET",
            "/v1/me/storefront",
            Reply::fixture_status(401, "error_unauthorized.json"),
        );
    let (_dir, binding) = signed_in(&apple);

    let (failure, summary) = sync(&binding).await;

    assert_eq!(failure, Some(AppleMusicSyncFailure::SignInRequired));
    assert_eq!(summary, AppleMusicSyncSummary::default());
    assert_eq!(state::read(&binding).await.unwrap(), None);

    binding.sign_out();
    let (failure, _) = sync(&binding).await;
    assert_eq!(failure, Some(AppleMusicSyncFailure::SignInRequired));
}

#[tokio::test]
async fn a_sign_in_that_changes_during_a_sync_stops_it_without_a_base() {
    let apple = account().await;
    let (_dir, binding) = signed_in(&apple);
    records(&binding).await;
    accept_first_sync(&apple);
    apple.server.delay(
        "GET",
        "/v1/me/library/playlist-folders",
        Duration::from_millis(600),
    );

    let running = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move { sync(&binding).await }
    });
    tokio::time::sleep(Duration::from_millis(250)).await;
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "another-user-token").unwrap());
    let (failure, _) = running.await.unwrap();

    assert_eq!(failure, Some(AppleMusicSyncFailure::Interrupted));
    assert_eq!(state::read(&binding).await.unwrap(), None);
    // Nothing was written to Apple.
    let writes = apple
        .server
        .seen()
        .into_iter()
        .filter(|seen| seen.method != "GET")
        .count();
    assert_eq!(writes, 0);
}

#[tokio::test]
async fn without_the_folders_no_playlist_is_made_in_a_folder_or_regrouped() {
    let apple = account().await;
    apple.server.set(
        "GET",
        "/v1/me/library/playlist-folders",
        Reply::fixture_status(500, "error_server.json"),
    );
    let (_dir, binding) = signed_in(&apple);
    records(&binding).await;
    accept_first_sync(&apple);
    let mut since = apple.server.seen().len();

    let (failure, summary) = sync(&binding).await;

    assert_eq!(failure, None);
    // The folders, and the playlist of a folder that could not be made.
    assert_eq!(summary.failed_items, 2);
    assert_eq!(summary.playlists_created, 0);
    let writes = apple.writes(&mut since);
    assert!(
        !writes
            .iter()
            .any(|(at, body)| at.contains("playlist-folders")
                || body["attributes"]["name"] == "Mine"),
        "{writes:#?}"
    );
    // A playlist that came in stays in the group of Apple Music's playlists.
    assert_eq!(
        rune_playlist(&binding, "Focus").await.group,
        APPLE_MUSIC_PLAYLIST_GROUP
    );
    assert_eq!(rune_playlist(&binding, "Mine").await.imported_from, None);
}

#[tokio::test]
async fn what_the_import_brought_in_is_the_base_of_the_first_sync() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101")), song("i.2", Some("102"))]);
    apple.playlists(vec![playlist("p.road", "Road", true)]);
    apple.tracks(
        "p.road",
        vec![song("i.1", Some("101")), song("i.2", Some("102"))],
    );
    apple.children("p.root", vec![playlist("p.road", "Road", true)]);
    apple.ratings(&[("i.1", 1)], &[]);
    let (_dir, binding) = signed_in(&apple);

    apple_music_import::import(&binding).await;
    let state = state::read(&binding).await.unwrap().unwrap();
    assert_eq!(
        state.likes,
        Some(BTreeSet::from(["catalog:101".to_owned()]))
    );
    assert_eq!(state.playlists.len(), 1);

    // Removed in Rune after the import: the first sync does not take it back.
    let road = rune_playlist(&binding, "Road").await;
    binding
        .rune_playlists
        .remove_entry(&road.id, &road.entries[1].occurrence)
        .await
        .unwrap();
    let mut since = apple.server.seen().len();
    let summary = synced(&binding).await;

    assert_eq!(apple.writes(&mut since), Vec::new());
    assert_eq!(tracks_of(&rune_playlist(&binding, "Road").await), ["i.1"]);
    assert_eq!(
        summary,
        AppleMusicSyncSummary {
            local_only_removals: 1,
            ..AppleMusicSyncSummary::default()
        }
    );
}

#[tokio::test]
async fn the_import_skips_the_holding_playlist() {
    let apple = Apple::start().await;
    apple.playlists(vec![
        playlist("p.road", "Road", true),
        json!({"id": "p.hold", "type": "library-playlists", "attributes": {
            "name": HOLDING_PLAYLIST_NAME, "canEdit": true,
            "description": {"standard": HOLDING_PLAYLIST_DESCRIPTION}}}),
    ]);
    apple.tracks("p.road", Vec::new());
    apple.tracks("p.hold", vec![song("a.900", Some("900"))]);
    let (_dir, binding) = signed_in(&apple);

    apple_music_import::import(&binding).await;

    let names: Vec<String> = binding
        .rune_playlists
        .list()
        .await
        .unwrap()
        .iter()
        .map(|playlist| playlist.name.clone())
        .collect();
    assert_eq!(names, ["Road"]);
}

#[test]
fn the_holding_playlist_is_told_by_its_id_or_its_name_and_description() {
    let named = |name: &str, description: Option<&str>| -> LibraryPlaylist {
        serde_json::from_value(
            json!({"id": "p.x", "type": "library-playlists", "attributes": {
            "name": name, "description": description.map(|text| json!({"standard": text}))}}),
        )
        .unwrap()
    };
    assert!(is_holding_playlist(
        &named(HOLDING_PLAYLIST_NAME, Some(HOLDING_PLAYLIST_DESCRIPTION)),
        None
    ));
    assert!(!is_holding_playlist(
        &named(HOLDING_PLAYLIST_NAME, None),
        None
    ));
    assert!(!is_holding_playlist(
        &named("Mine", Some(HOLDING_PLAYLIST_DESCRIPTION)),
        None
    ));
    assert!(is_holding_playlist(&named("Renamed", None), Some("p.x")));
}
