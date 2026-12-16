//! Syncs of an Apple Music library against the fixture server of the `apple-music` crate, which
//! stands for the user's Apple Music account: what each sync writes to Apple, what it changes
//! in Rune, what it counts, and what it keeps for the next one.

use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use apple_music::test_fixtures::{FixtureServer, Reply};
use apple_music::{AppleMusicClient, RetryPolicy};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::oneshot;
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

/// Keeps the progress signals of syncs: the record each is of, and how far.
#[derive(Default)]
struct ProgressRecorder {
    seen: Mutex<Vec<(String, f64)>>,
}

impl Broadcaster for ProgressRecorder {
    fn broadcast(&self, signal: &dyn RinfRustSignal) {
        if let Some(progress) = signal
            .as_any()
            .downcast_ref::<AppleMusicSyncProgressUpdated>()
        {
            self.seen
                .lock()
                .unwrap()
                .push((progress.library_id.clone(), progress.progress));
        }
    }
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
    signed_in_with(apple, Arc::new(NoopBroadcaster))
}

/// Like `signed_in`, with the signals the binding sends going to `broadcaster`.
fn signed_in_with(
    apple: &Apple,
    broadcaster: Arc<dyn Broadcaster>,
) -> (TempDir, Arc<AppleMusicBinding>) {
    let _ = env_logger::builder().is_test(true).try_init();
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
        broadcaster,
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

/// What a sync of the account of `records` tells when it has nothing else to tell: the song of
/// Mine Apple Music has no id for, which stays in Rune alone, is told each time.
fn told_each_time() -> AppleMusicSyncSummary {
    AppleMusicSyncSummary {
        unsynced_tracks: 1,
        ..AppleMusicSyncSummary::default()
    }
}

/// A sync that ends, telling the Rune playlists `waiting`, asked of Apple without an answer
/// found yet, as waiting, and `mismatched` as waiting while Apple lists a playlist of their name
/// that holds other songs than those asked.
async fn synced_but(
    binding: &Arc<AppleMusicBinding>,
    waiting: &[&str],
    mismatched: &[&str],
) -> AppleMusicSyncSummary {
    let (failure, summary) = sync(binding).await;
    assert_eq!(failure, None, "{summary:?}");
    assert_eq!(summary.waiting_playlists, waiting, "{summary:?}");
    assert_eq!(summary.mismatched_playlists, mismatched, "{summary:?}");
    summary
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
    settings::set_sync_mixes(binding, true).await.unwrap();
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

/// `playlists` with the playlist of Rune's mixes the first sync made, which Apple lists as long
/// as it is there.
fn with_holding(mut playlists: Vec<Value>) -> Vec<Value> {
    playlists.push(
        json!({"id": "p.hold", "type": "library-playlists", "attributes": {
        "name": HOLDING_PLAYLIST_NAME, "canEdit": true, "hasCatalog": false,
        "description": {"standard": HOLDING_PLAYLIST_DESCRIPTION}}}),
    );
    playlists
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
    // The song appended counts as Apple's once a read shows it.
    assert_eq!(road_base.apple_tracks, ["catalog:101", "catalog:102"]);
    assert_eq!(road_base.appended, ["catalog:103"]);
    assert_eq!(
        road_base.rune_tracks,
        ["catalog:101", "catalog:103", "catalog:102"]
    );
    // The song Apple has no id for stays in Rune alone, left out of the base, so a later sync
    // appends it once Apple has an id for it (R33 review).
    let mine_base = state
        .playlists
        .iter()
        .find(|base| base.apple_id == "p.mine")
        .unwrap();
    assert_eq!(mine_base.rune_tracks, ["i.3", "catalog:106"]);
    assert!(mine_base.apple_tracks.is_empty());
    assert_eq!(mine_base.appended, ["i.3", "catalog:106"]);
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
    assert_eq!(synced(&binding).await, told_each_time());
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
            unsynced_tracks: 1,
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
    assert_eq!(synced(&binding).await, told_each_time());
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
    // Apple answers on its own that it does not have them.
    for id in ["p.focus", "p.fav"] {
        apple.server.set(
            "GET",
            &format!("/v1/me/library/playlists/{id}"),
            Reply::fixture_status(404, "error_not_found.json"),
        );
    }
    let mut since = apple.server.seen().len();

    // Two went missing at once: none is deleted yet.
    let summary = synced(&binding).await;
    assert_eq!(
        summary,
        AppleMusicSyncSummary {
            unsynced_tracks: 1,
            local_only_deleted_playlists: 1,
            ..AppleMusicSyncSummary::default()
        }
    );
    assert_eq!(binding.rune_playlists.list().await.unwrap().len(), 3);
    let pending = state::read(&binding)
        .await
        .unwrap()
        .unwrap()
        .pending_deletes;
    assert_eq!(
        pending,
        BTreeSet::from(["p.fav".to_owned(), "p.focus".to_owned()])
    );

    // Still missing, and still answered 404: now they go.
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
            unsynced_tracks: 1,
            playlists_removed: 1,
            local_only_kept_playlists: 1,
            ..AppleMusicSyncSummary::default()
        }
    );

    // Road is not brought back, the Favorite Songs is not made again on Apple, and neither is
    // counted again.
    assert_eq!(synced(&binding).await, told_each_time());
    assert_eq!(apple.writes(&mut since), Vec::new());
    assert_eq!(binding.rune_playlists.list().await.unwrap().len(), 2);
    assert!(
        state::read(&binding)
            .await
            .unwrap()
            .unwrap()
            .pending_deletes
            .is_empty()
    );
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
    let folders = apple.server.hold("GET", "/v1/me/library/playlist-folders");

    let running = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move { sync(&binding).await }
    });
    // While the sync waits for the folders, as it reads the playlists.
    asked(&apple, "GET", "/v1/me/library/playlist-folders").await;
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "another-user-token").unwrap());
    folders.one();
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

/// An account that never made a playlist folder has no root folder: Apple answers 404, or an
/// empty list, and the sync goes on with every playlist in the group of Apple Music's.
async fn a_sync_where_the_root_folder_answers(reply: Reply) {
    let apple = account().await;
    apple
        .server
        .set("GET", "/v1/me/library/playlist-folders", reply);
    let (_dir, binding) = signed_in(&apple);
    records(&binding).await;
    accept_first_sync(&apple);
    let mut since = apple.server.seen().len();

    let (failure, summary) = sync(&binding).await;

    assert_eq!(failure, None);
    assert_eq!(
        summary.failed_items, 0,
        "{:#?}",
        summary.failed_item_details
    );
    assert!(summary.failed_item_details.is_empty());
    // The folder for the mixes and the playlist in it are still made.
    let writes = apple.writes(&mut since);
    assert!(
        writes
            .iter()
            .any(|(at, _)| at == "POST /v1/me/library/playlist-folders"),
        "{writes:#?}"
    );
    assert!(
        writes
            .iter()
            .any(|(_, body)| body["attributes"]["name"] == "Mine"),
        "{writes:#?}"
    );
    assert_eq!(
        rune_playlist(&binding, "Focus").await.group,
        APPLE_MUSIC_PLAYLIST_GROUP
    );
    assert_eq!(
        rune_playlist(&binding, "Mine")
            .await
            .imported_from
            .as_deref(),
        Some("p.mine")
    );
}

#[tokio::test]
async fn an_account_without_folders_syncs_when_the_root_folder_is_a_404() {
    a_sync_where_the_root_folder_answers(Reply::status(404)).await;
}

#[tokio::test]
async fn an_account_without_folders_syncs_when_the_root_folder_is_an_empty_list() {
    a_sync_where_the_root_folder_answers(data(Vec::new())).await;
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

/// R31 review: the base an import notes holds the occurrences the entries are made with, so the
/// first sync tells each entry by it. The user put a new copy of the first song before it, and
/// Apple removed its copy: the copy imported goes, and the new one stays.
#[tokio::test]
async fn the_first_sync_after_an_import_tells_the_entries_by_their_occurrences() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101")), song("i.2", Some("102"))]);
    apple.playlists(vec![playlist("p.road", "Road", true)]);
    apple.tracks(
        "p.road",
        vec![song("i.1", Some("101")), song("i.2", Some("102"))],
    );
    apple.children("p.root", vec![playlist("p.road", "Road", true)]);
    apple.ratings(&[], &[]);
    let (_dir, binding) = signed_in(&apple);
    apple_music_import::import(&binding).await;
    let road = rune_playlist(&binding, "Road").await;
    let state = state::read(&binding).await.unwrap().unwrap();
    let imported: Vec<String> = road
        .entries
        .iter()
        .map(|entry| entry.occurrence.clone())
        .collect();
    assert_eq!(state.playlists[0].rune_occurrences, imported);
    let new = binding
        .rune_playlists
        .add(&road.id, "i.1", about(Some("101")), Some(0))
        .await
        .unwrap();
    apple.tracks("p.road", vec![song("i.2", Some("102"))]);
    apple.accept("POST", "/v1/me/library/playlists/p.road/tracks");
    synced(&binding).await;
    let road = rune_playlist(&binding, "Road").await;
    let occurrences: Vec<&str> = road
        .entries
        .iter()
        .map(|entry| entry.occurrence.as_str())
        .collect();
    assert_eq!(occurrences, [new.as_str(), imported[1].as_str()]);
}

/// R35 review: a state kept before the occurrences of the entries were noted tells no entry from
/// another of its song. Its first sync joins the sides as a first sync does: Rune removes no
/// entry, though Apple removed its song, and Apple gets what it lacks, but for the song a sync
/// appended that Apple does not show yet, which is not appended again.
#[tokio::test]
async fn a_state_kept_before_occurrences_were_noted_is_joined_and_removes_nothing() {
    let apple = Apple::start().await;
    apple.songs(vec![
        song("i.1", Some("101")),
        song("i.2", Some("102")),
        song("i.3", Some("103")),
    ]);
    apple.playlists(vec![playlist("p.road", "Road", true)]);
    apple.tracks(
        "p.road",
        vec![song("i.1", Some("101")), song("i.2", Some("102"))],
    );
    apple.children("p.root", vec![playlist("p.road", "Road", true)]);
    apple.ratings(&[], &[]);
    let (_dir, binding) = signed_in(&apple);
    apple_music_import::import(&binding).await;
    synced(&binding).await;
    let road = rune_playlist(&binding, "Road").await;
    binding
        .rune_playlists
        .add(&road.id, "i.3", about(Some("103")), None)
        .await
        .unwrap();
    apple.accept("POST", "/v1/me/library/playlists/p.road/tracks");
    assert_eq!(synced(&binding).await.tracks_pushed, 1);
    // A state kept before the occurrences were noted.
    let mut state = state::read(&binding).await.unwrap().unwrap();
    for base in &mut state.playlists {
        assert_eq!(base.appended, ["catalog:103"]);
        base.rune_occurrences.clear();
        base.appended_occurrences.clear();
    }
    state::write(&binding, &state).await.unwrap();
    apple.tracks("p.road", vec![song("i.2", Some("102"))]);
    let mut since = apple.server.seen().len();
    synced(&binding).await;
    assert_eq!(
        tracks_of(&rune_playlist(&binding, "Road").await),
        ["i.1", "i.2", "i.3"]
    );
    assert_eq!(
        apple.writes(&mut since),
        [write(
            "POST /v1/me/library/playlists/p.road/tracks",
            json!({"data": [{"id": "i.1", "type": "library-songs"}]})
        )]
    );
    let state = state::read(&binding).await.unwrap().unwrap();
    assert!(state.playlists[0].knows_occurrences());
    // Apple shows them all later: nothing changes on either side.
    apple.tracks(
        "p.road",
        vec![
            song("i.2", Some("102")),
            song("i.3", Some("103")),
            song("i.1", Some("101")),
        ],
    );
    for _ in 0..2 {
        synced(&binding).await;
        assert_eq!(
            tracks_of(&rune_playlist(&binding, "Road").await),
            ["i.1", "i.2", "i.3"]
        );
    }
    assert_eq!(apple.writes(&mut since), Vec::new());
}

/// R32 review: an import that noted the base of a playlist and stopped before it made the Rune
/// playlist notes it anew the next time, with the id and the occurrences it makes it with.
#[tokio::test]
async fn an_import_run_again_after_it_stopped_notes_the_playlist_it_makes() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101")), song("i.2", Some("102"))]);
    apple.playlists(vec![playlist("p.road", "Road", true)]);
    apple.tracks(
        "p.road",
        vec![song("i.1", Some("101")), song("i.2", Some("102"))],
    );
    apple.children("p.root", vec![playlist("p.road", "Road", true)]);
    apple.ratings(&[], &[]);
    let (_dir, binding) = signed_in(&apple);
    let road: LibraryPlaylist = serde_json::from_value(playlist("p.road", "Road", true)).unwrap();
    // Noted, and stopped before the Rune playlist was made.
    journal_import(
        &binding,
        &ImportSignIn::of(&binding),
        std::slice::from_ref(&road),
        None,
        &road,
        "r.lost",
        "Road",
        &[
            ("i.1".to_owned(), about(Some("101"))),
            ("i.2".to_owned(), about(Some("102"))),
        ],
        &["e.1".to_owned(), "e.2".to_owned()],
    )
    .await
    .unwrap();
    apple_music_import::import(&binding).await;
    let made = rune_playlist(&binding, "Road").await;
    let state = state::read(&binding).await.unwrap().unwrap();
    assert_eq!(state.playlists.len(), 1);
    assert_eq!(state.playlists[0].rune_id, made.id);
    let occurrences: Vec<String> = made
        .entries
        .iter()
        .map(|entry| entry.occurrence.clone())
        .collect();
    assert_eq!(state.playlists[0].rune_occurrences, occurrences);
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
            "name": name, "canEdit": true,
            "description": description.map(|text| json!({"standard": text}))}}),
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
    // One the user cannot append to is not one Rune made.
    let mut locked = named(HOLDING_PLAYLIST_NAME, Some(HOLDING_PLAYLIST_DESCRIPTION));
    locked.attributes.as_mut().unwrap().can_edit = Some(false);
    assert!(!is_holding_playlist(&locked, None));
    assert!(is_holding_playlist(&locked, Some("p.x")));
}

/// Runs the first sync of `account` and `records`, and leaves the account as it left it, with
/// a second sync that finds nothing to do.
async fn after_two_syncs() -> (Apple, TempDir, Arc<AppleMusicBinding>) {
    let apple = account().await;
    let (dir, binding) = signed_in(&apple);
    records(&binding).await;
    accept_first_sync(&apple);
    synced(&binding).await;
    after_first_sync(&apple);
    // But the song Apple Music has no id for, which stays in Rune and is told each time.
    assert_eq!(synced(&binding).await, told_each_time());
    (apple, dir, binding)
}

#[tokio::test]
async fn a_sign_in_rejected_mid_playlists_keeps_every_base() {
    let (apple, _dir, binding) = after_two_syncs().await;
    let before = state::read(&binding).await.unwrap().unwrap();

    // Rune removes i.2 from Road (drift: Apple keeps it) and adds i.5 (to be appended).
    let road = rune_playlist(&binding, "Road").await;
    let i2 = road
        .entries
        .iter()
        .find(|entry| entry.track == "i.2")
        .unwrap()
        .occurrence
        .clone();
    binding
        .rune_playlists
        .remove_entry(&road.id, &i2)
        .await
        .unwrap();
    binding
        .rune_playlists
        .add(&road.id, "i.5", about(Some("105")), None)
        .await
        .unwrap();
    // Apple rejects the append with a 401 and the probe too: SignedOut mid-sync.
    apple.server.set(
        "POST",
        "/v1/me/library/playlists/p.road/tracks",
        Reply::fixture_status(401, "error_unauthorized.json"),
    );
    apple.server.set(
        "GET",
        "/v1/me/storefront",
        Reply::fixture_status(401, "error_unauthorized.json"),
    );
    let (failure, _) = sync(&binding).await;
    assert_eq!(failure, Some(AppleMusicSyncFailure::SignInRequired));
    // Every base is as it was.
    assert_eq!(state::read(&binding).await.unwrap(), Some(before.clone()));
    let after = state::read(&binding).await.unwrap();

    // The account works again; the next sync must not bring i.2 back.
    apple.server.set(
        "GET",
        "/v1/me/storefront",
        Reply::fixture("storefront.json"),
    );
    apple.accept("POST", "/v1/me/library/playlists/p.road/tracks");
    let _ = sync(&binding).await;
    let road = rune_playlist(&binding, "Road").await;
    assert_eq!(
        after.map(|state| state.playlists.len()),
        Some(before.playlists.len())
    );
    assert!(!tracks_of(&road).contains(&"i.2"), "{:?}", tracks_of(&road));
}

#[tokio::test]
async fn a_failure_before_the_playlists_are_read_keeps_no_state() {
    for status in [500, 401] {
        let apple = account().await;
        let reply = if status == 401 {
            apple.server.set(
                "GET",
                "/v1/me/storefront",
                Reply::fixture_status(401, "error_unauthorized.json"),
            );
            Reply::fixture_status(401, "error_unauthorized.json")
        } else {
            Reply::fixture_status(500, "error_server.json")
        };
        let (_dir, binding) = signed_in(&apple);
        records(&binding).await;
        // The song list reads the playlists too: only the sync's own read fails.
        let _ = binding.refresh_for_sync().await;
        apple.server.set("GET", "/v1/me/library/playlists", reply);

        let (failure, _) = sync(&binding).await;

        assert!(failure.is_some(), "{status}");
        assert_eq!(state::read(&binding).await.unwrap(), None, "{status}");
    }
}

#[tokio::test]
async fn a_base_a_failed_local_write_did_not_reach_stays_as_it_was() {
    let (apple, _dir, binding) = after_two_syncs().await;
    let before = state::read(&binding).await.unwrap().unwrap();
    // Apple adds a song to Road, which Rune cannot take: its records are closed.
    apple.tracks(
        "p.road",
        vec![
            song("i.1", Some("101")),
            song("i.2", Some("102")),
            song("a.103", Some("103")),
            song("i.5", Some("105")),
        ],
    );
    binding.rune_playlists.close().await;

    let (failure, _) = sync(&binding).await;

    assert_eq!(
        failure,
        Some(AppleMusicSyncFailure::LocalRecordsUnavailable)
    );
    assert_eq!(state::read(&binding).await.unwrap(), Some(before));
}

#[tokio::test]
async fn a_rune_like_never_overwrites_an_apple_dislike() {
    let (apple, _dir, binding) = after_two_syncs().await;
    let mut since = apple.server.seen().len();
    // i.2 is disliked on Apple; the user likes it in Rune.
    binding
        .rune_likes
        .set_liked(&["i.2", "catalog:102"], true)
        .await
        .unwrap();
    apple.accept("PUT", "/v1/me/ratings/library-songs/i.2");
    let summary = synced(&binding).await;
    let writes = apple.writes(&mut since);
    assert!(
        !writes
            .iter()
            .any(|(at, _)| at.contains("ratings/library-songs/i.2")),
        "{writes:?}"
    );
    // The like stays in Rune, told of once.
    assert!(liked(&binding, &["i.2", "catalog:102"]).await);
    assert_eq!(summary.local_only_likes, 1);
    assert_eq!(synced(&binding).await, told_each_time());
    assert!(liked(&binding, &["i.2", "catalog:102"]).await);
    assert_eq!(apple.writes(&mut since), Vec::new());
}

#[tokio::test]
async fn a_playlist_read_empty_is_emptied_in_rune_only_when_read_empty_twice() {
    for reply in [
        // Apple answers 404 for Road's tracks, as for an empty playlist.
        Reply::fixture_status(404, "error_not_found.json"),
        // Or lists none.
        data(Vec::new()),
    ] {
        let (apple, _dir, binding) = after_two_syncs().await;
        let before: Vec<String> = tracks_of(&rune_playlist(&binding, "Road").await)
            .iter()
            .map(|track| track.to_string())
            .collect();
        apple
            .server
            .set("GET", "/v1/me/library/playlists/p.road/tracks", reply);
        // Road itself is there.
        apple.server.set(
            "GET",
            "/v1/me/library/playlists/p.road",
            data(vec![playlist("p.road", "Road", true)]),
        );

        // Read empty once: nothing changes, and nothing failed.
        assert_eq!(synced(&binding).await, told_each_time());
        let after: Vec<String> = tracks_of(&rune_playlist(&binding, "Road").await)
            .iter()
            .map(|track| track.to_string())
            .collect();
        assert_eq!(after, before);
        assert!(
            state::read(&binding)
                .await
                .unwrap()
                .unwrap()
                .pending_empty
                .contains("p.road")
        );

        // Read empty again: the user emptied it on Apple, and Rune follows.
        let summary = synced(&binding).await;
        assert_eq!(summary.tracks_removed, 3);
        assert!(rune_playlist(&binding, "Road").await.entries.is_empty());
        assert_eq!(synced(&binding).await, told_each_time());
    }
}

#[tokio::test]
async fn a_listed_playlist_apple_answers_404_for_is_not_deleted() {
    let (apple, _dir, binding) = after_two_syncs().await;
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.focus/tracks",
        Reply::fixture_status(404, "error_not_found.json"),
    );
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.focus",
        Reply::fixture_status(404, "error_not_found.json"),
    );
    let before = state::read(&binding).await.unwrap().unwrap();
    for _ in 0..2 {
        let (failure, summary) = sync(&binding).await;
        assert_eq!(failure, None);
        assert_eq!(summary.playlists_removed, 0);
        assert_eq!(summary.failed_items, 1);
        assert_eq!(
            tracks_of(&rune_playlist(&binding, "Focus").await),
            ["i.3", "catalog:104"]
        );
    }
    let sorted = |mut bases: Vec<PlaylistBase>| {
        bases.sort_by(|a, b| a.apple_id.cmp(&b.apple_id));
        bases
    };
    let after = state::read(&binding).await.unwrap().unwrap();
    assert_eq!(sorted(after.playlists), sorted(before.playlists));
}

#[tokio::test]
async fn a_playlist_apple_does_not_list_is_deleted_only_once_apple_answers_404() {
    let (apple, _dir, binding) = after_two_syncs().await;
    apple.playlists(vec![
        playlist("p.road", "Road", true),
        json!({"id": "p.fav", "type": "library-playlists",
            "attributes": {"name": "Favorite Songs", "canEdit": false, "hasCatalog": false}}),
        playlist("p.mine", "Mine", true),
        json!({"id": "p.hold", "type": "library-playlists", "attributes": {
            "name": HOLDING_PLAYLIST_NAME, "canEdit": true, "hasCatalog": false,
            "description": {"standard": HOLDING_PLAYLIST_DESCRIPTION}}}),
    ]);
    let pending = async || {
        state::read(&binding)
            .await
            .unwrap()
            .unwrap()
            .pending_deletes
            .contains("p.focus")
    };
    // Focus is not listed, but Apple cannot tell, or answers it empty, or there when asked for,
    // which it waits no more for.
    for reply in [
        Reply::fixture_status(500, "error_server.json"),
        data(Vec::new()),
        data(vec![playlist("p.focus", "Focus", true)]),
    ] {
        apple
            .server
            .set("GET", "/v1/me/library/playlists/p.focus", reply);
        if !pending().await {
            // Missing once, it waits, and Apple is not asked about it yet.
            assert_eq!(synced(&binding).await, told_each_time());
            assert!(pending().await);
        }
        let (failure, summary) = sync(&binding).await;
        assert_eq!(failure, None);
        assert_eq!(summary.failed_items, 1);
        assert_eq!(summary.playlists_removed, 0);
        rune_playlist(&binding, "Focus").await;
    }
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.focus",
        Reply::fixture_status(404, "error_not_found.json"),
    );
    // Gone, as Apple answers: deleted once it was missing at two syncs, though it is the only
    // one missing.
    assert!(!pending().await);
    let asked = apple
        .server
        .seen_for("GET", "/v1/me/library/playlists/p.focus")
        .len();
    let summary = synced(&binding).await;
    assert_eq!(summary.playlists_removed, 0);
    assert_eq!(
        apple
            .server
            .seen_for("GET", "/v1/me/library/playlists/p.focus")
            .len(),
        asked
    );
    rune_playlist(&binding, "Focus").await;
    let summary = synced(&binding).await;
    assert_eq!(summary.playlists_removed, 1);
    assert_eq!(binding.rune_playlists.list().await.unwrap().len(), 3);
}

/// R35 review: a base that does not note the occurrences of its entries cannot tell whether
/// Rune holds the entries it held, as the user may have put a new copy of a song in place of the
/// old one: once Apple deletes the playlist, Rune keeps its own.
#[tokio::test]
async fn a_playlist_whose_base_does_not_tell_its_entries_apart_stays_as_apple_deletes_it() {
    let (apple, _dir, binding) = after_two_syncs().await;
    let mut state = state::read(&binding).await.unwrap().unwrap();
    for base in &mut state.playlists {
        if base.apple_id == "p.road" {
            base.rune_occurrences.clear();
        }
    }
    state::write(&binding, &state).await.unwrap();
    let road = rune_playlist(&binding, "Road").await;
    let songs: Vec<String> = tracks_of(&road).into_iter().map(str::to_owned).collect();
    assert_eq!(songs[0], "i.1");
    binding
        .rune_playlists
        .remove_entry(&road.id, &road.entries[0].occurrence)
        .await
        .unwrap();
    let new = binding
        .rune_playlists
        .add(&road.id, "i.1", about(Some("101")), Some(0))
        .await
        .unwrap();
    apple.playlists(vec![
        json!({"id": "p.fav", "type": "library-playlists",
            "attributes": {"name": "Favorite Songs", "canEdit": false, "hasCatalog": false}}),
        playlist("p.focus", "Focus", true),
        playlist("p.mine", "Mine", true),
        json!({"id": "p.hold", "type": "library-playlists", "attributes": {
            "name": HOLDING_PLAYLIST_NAME, "canEdit": true, "hasCatalog": false,
            "description": {"standard": HOLDING_PLAYLIST_DESCRIPTION}}}),
    ]);
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.road",
        Reply::fixture_status(404, "error_not_found.json"),
    );
    for _ in 0..3 {
        let (failure, _) = sync(&binding).await;
        assert_eq!(failure, None);
    }
    let road = rune_playlist(&binding, "Road").await;
    assert_eq!(tracks_of(&road), songs);
    assert_eq!(road.entries[0].occurrence, new);
}

#[tokio::test]
async fn playlists_missing_at_once_are_deleted_only_when_missing_again() {
    for listed in [
        // Apple lists none at all.
        Vec::new(),
        // Or misses two at once.
        vec![
            playlist("p.road", "Road", true),
            json!({"id": "p.fav", "type": "library-playlists",
                "attributes": {"name": "Favorite Songs", "canEdit": false, "hasCatalog": false}}),
        ],
    ] {
        let (apple, _dir, binding) = after_two_syncs().await;
        let missing: Vec<&str> = ["p.road", "p.focus", "p.fav", "p.mine"]
            .into_iter()
            .filter(|id| {
                !listed
                    .iter()
                    .any(|playlist| playlist["id"].as_str() == Some(*id))
            })
            .collect();
        for id in &missing {
            apple.server.set(
                "GET",
                &format!("/v1/me/library/playlists/{id}"),
                Reply::fixture_status(404, "error_not_found.json"),
            );
        }
        apple.playlists(with_holding(listed.clone()));

        // The run goes on, and deletes none yet.
        let summary = synced(&binding).await;
        assert_eq!(summary.playlists_removed, 0);
        assert_eq!(binding.rune_playlists.list().await.unwrap().len(), 4);
        let pending = state::read(&binding)
            .await
            .unwrap()
            .unwrap()
            .pending_deletes;
        assert_eq!(pending.len(), missing.len());

        // Missing again, and 404 again: the unchanged ones go. Not Mine, which holds a song
        // Apple Music has no id for, in Rune alone.
        let summary = synced(&binding).await;
        assert!(missing.contains(&"p.mine"));
        assert_eq!(summary.playlists_removed, missing.len() as u32 - 1);
        assert_eq!(
            binding.rune_playlists.list().await.unwrap().len(),
            4 - (missing.len() - 1)
        );
    }

    // One that comes back meanwhile stays, and waits no more.
    let (apple, _dir, binding) = after_two_syncs().await;
    for id in ["p.focus", "p.mine"] {
        apple.server.set(
            "GET",
            &format!("/v1/me/library/playlists/{id}"),
            Reply::fixture_status(404, "error_not_found.json"),
        );
    }
    let listed = vec![
        playlist("p.road", "Road", true),
        json!({"id": "p.fav", "type": "library-playlists",
            "attributes": {"name": "Favorite Songs", "canEdit": false, "hasCatalog": false}}),
    ];
    apple.playlists(with_holding(listed));
    synced(&binding).await;
    after_first_sync(&apple);
    assert_eq!(synced(&binding).await.playlists_removed, 0);
    assert_eq!(binding.rune_playlists.list().await.unwrap().len(), 4);
    assert!(
        state::read(&binding)
            .await
            .unwrap()
            .unwrap()
            .pending_deletes
            .is_empty()
    );
}

#[tokio::test]
async fn an_imported_playlist_missing_once_is_bound_once_it_is_listed_again() {
    let apple = account().await;
    let (_dir, binding) = signed_in(&apple);
    records(&binding).await;
    accept_first_sync(&apple);
    // At the first sync Apple's list misses Road, imported before and not bound yet, and Apple
    // cannot tell about it alone.
    apple.playlists(vec![
        playlist("p.focus", "Focus", true),
        json!({"id": "p.fav", "type": "library-playlists",
            "attributes": {"name": "Favorite Songs", "canEdit": false, "hasCatalog": false}}),
    ]);
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.road",
        Reply::fixture_status(500, "error_server.json"),
    );
    let (_, summary) = sync(&binding).await;
    assert_eq!(summary.local_only_kept_playlists, 0);
    let state = state::read(&binding).await.unwrap().unwrap();
    assert!(!state.deleted_apple_playlists.contains("p.road"));
    after_first_sync(&apple);
    let _ = sync(&binding).await;
    let state = state::read(&binding).await.unwrap().unwrap();
    assert!(state.playlists.iter().any(|base| base.apple_id == "p.road"));
}

#[tokio::test]
async fn the_holding_playlist_stays_out_of_the_library_song_list() {
    let (_apple, _dir, binding) = after_two_syncs().await;
    for mix in binding.rune_mixes.list().await.unwrap().iter() {
        let _ = binding.rune_mixes.remove(&mix.id).await;
    }
    let songs = binding.refresh_for_sync().await.unwrap();
    let listed: Vec<String> = songs.entries().map(|(t, _)| t.to_owned()).collect();
    assert!(!listed.iter().any(|t| t.contains("900")), "{listed:?}");
}

#[tokio::test]
async fn a_like_whose_key_changed_is_not_taken_for_an_unlike() {
    let apple = Apple::start().await;
    // A song that stays, as most of a library does, which tells it is the same account.
    let kept = || song("i.1", Some("101"));
    apple.songs(vec![kept(), song("i.7", Some("107"))]);
    apple.ratings(&[("i.7", 1)], &[]);
    let (_dir, binding) = signed_in(&apple);
    binding.rune_likes.set_liked(&["i.7"], true).await.unwrap();
    synced(&binding).await;
    let mut since = apple.server.seen().len();
    // Apple names the song by another library id, or the library no longer holds it, or holds
    // it twice; Rune's like is kept under the old id, which names nothing now.
    for (songs, library, catalog) in [
        (
            vec![kept(), song("i.8", Some("107"))],
            vec![("i.8", 1)],
            vec![],
        ),
        (vec![kept()], vec![], vec![("107", 1)]),
        (
            vec![kept(), song("i.8", Some("107")), song("i.9", Some("107"))],
            vec![("i.8", 1), ("i.9", 1)],
            vec![],
        ),
    ] {
        apple.songs(songs);
        apple.ratings(&library, &catalog);
        let summary = synced(&binding).await;
        assert_eq!(apple.writes(&mut since), Vec::new());
        assert_eq!(summary, AppleMusicSyncSummary::default());
        assert!(liked(&binding, &["i.7"]).await);
    }
}

#[tokio::test]
async fn an_unlike_from_apple_reaches_every_key_rune_keeps_the_song_under() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.5", Some("105"))]);
    apple.ratings(&[("i.5", 1)], &[]);
    let (_dir, binding) = signed_in(&apple);
    // An old library id of the song, which a playlist entry ties to its catalog id.
    let mine = binding
        .rune_playlists
        .create("Mine", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    binding
        .rune_playlists
        .add(&mine.id, "i.old5", about(Some("105")), None)
        .await
        .unwrap();
    apple.makes_playlist("p.mine");
    binding
        .rune_likes
        .set_liked(&["i.old5"], true)
        .await
        .unwrap();
    binding.rune_likes.set_liked(&["i.5"], true).await.unwrap();
    synced(&binding).await;
    apple.playlists(vec![playlist("p.mine", "Mine", true)]);
    apple.tracks("p.mine", vec![song("a.105", Some("105"))]);
    apple.children("p.root", vec![playlist("p.mine", "Mine", true)]);

    apple.ratings(&[], &[]);
    let summary = synced(&binding).await;

    assert_eq!(summary.unlikes_pulled, 1);
    for key in ["i.5", "i.old5", "catalog:105"] {
        assert!(!liked(&binding, &[key]).await, "{key}");
    }
}

#[tokio::test]
async fn another_account_signed_in_since_joins_both_sides_and_removes_nothing() {
    let (apple, _dir, binding) = after_two_syncs().await;
    let playlists_before = binding.rune_playlists.list().await.unwrap().len();
    // Another Apple ID: other songs, other playlists, no likes.
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-of-b").unwrap());
    apple.songs(vec![song("i.other", Some("999"))]);
    apple.playlists(vec![playlist("p.theirs", "Theirs", true)]);
    apple.tracks("p.theirs", vec![song("i.other", Some("999"))]);
    apple.children("p.root", vec![playlist("p.theirs", "Theirs", true)]);
    // The other account likes 104, which Rune unliked under the account before.
    apple.ratings(&[], &[("104", 1)]);
    // Rune's likes are joined into it, as at a first sync.
    apple.accept("PUT", "/v1/me/ratings/songs/101");
    apple.accept("PUT", "/v1/me/ratings/songs/105");
    let mut since = apple.server.seen().len();

    let summary = synced(&binding).await;

    assert!(summary.account_changed);
    // The playlists of the account before are Rune's own, without a word or a question.
    let state = state::read(&binding).await.unwrap().unwrap();
    assert!(state.pending_deletes.is_empty());
    assert!(state.deleted_apple_playlists.contains("p.road"));
    assert_eq!(
        apple
            .server
            .seen()
            .iter()
            .filter(|seen| seen.method == "GET" && seen.path == "/v1/me/library/playlists/p.road")
            .count(),
        0
    );
    assert_eq!(summary.playlists_removed, 0);
    assert_eq!(summary.local_only_kept_playlists, 0);
    assert_eq!(summary.unlikes_pushed, 0);
    assert_eq!(summary.unlikes_pulled, 0);
    assert_eq!(summary.playlists_pulled, 1);
    assert_eq!(
        binding.rune_playlists.list().await.unwrap().len(),
        playlists_before + 1
    );
    assert!(liked(&binding, &["i.1", "catalog:101"]).await);
    // Nothing of the other account was deleted or unliked.
    assert!(
        apple
            .writes(&mut since)
            .iter()
            .all(|(at, _)| !at.starts_with("DELETE")),
    );
}

#[tokio::test]
async fn an_import_run_again_adds_to_the_base_until_a_sync_was_made() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.playlists(vec![
        playlist("p.road", "Road", true),
        playlist("p.jazz", "Jazz", true),
    ]);
    apple.tracks("p.road", vec![song("i.1", Some("101"))]);
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.jazz/tracks",
        Reply::fixture_status(500, "error_server.json"),
    );
    let (_dir, binding) = signed_in(&apple);

    apple_music_import::import(&binding).await;
    let first = state::read(&binding).await.unwrap().unwrap();
    assert_eq!(first.playlists.len(), 1);
    assert!(first.account.is_some());

    apple.tracks("p.jazz", vec![song("i.1", Some("101"))]);
    apple_music_import::import(&binding).await;
    let second = state::read(&binding).await.unwrap().unwrap();
    let mut bound: Vec<&str> = second
        .playlists
        .iter()
        .map(|base| base.apple_id.as_str())
        .collect();
    bound.sort_unstable();
    assert_eq!(bound, ["p.jazz", "p.road"]);
    assert!(!second.synced);
    synced(&binding).await;
    assert!(state::read(&binding).await.unwrap().unwrap().synced);
}

#[tokio::test]
async fn a_playlist_made_in_any_spelling_of_its_group_syncs_again_as_it_was() {
    let apple = Apple::start().await;
    let (_dir, binding) = signed_in(&apple);
    for (name, group) in [("A", ""), ("B", "  Mixes  "), ("C", "apple music")] {
        binding.rune_playlists.create(name, group).await.unwrap();
    }
    for id in ["p.a", "p.b", "p.c"] {
        apple.makes_playlist(id);
    }
    apple.server.set(
        "POST",
        "/v1/me/library/playlist-folders",
        Reply::json_status(
            201,
            json!({"data": [{"id": "f.mixes", "type": "library-playlist-folders"}]}),
        ),
    );
    let summary = synced(&binding).await;
    assert_eq!(summary.playlists_created, 3);

    apple.playlists(vec![
        playlist("p.a", "A", true),
        playlist("p.b", "B", true),
        playlist("p.c", "C", true),
    ]);
    for id in ["p.a", "p.b", "p.c"] {
        apple.tracks(id, Vec::new());
    }
    apple.children(
        "p.root",
        vec![
            folder("f.mixes", "Mixes"),
            playlist("p.a", "A", true),
            playlist("p.c", "C", true),
        ],
    );
    apple.children("f.mixes", vec![playlist("p.b", "B", true)]);
    let mut since = apple.server.seen().len();
    assert_eq!(synced(&binding).await, AppleMusicSyncSummary::default());
    assert_eq!(apple.writes(&mut since), Vec::new());
}

#[tokio::test]
async fn a_playlist_made_without_an_answer_is_bound_to_what_apple_made() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    let (_dir, binding) = signed_in(&apple);
    let mine = binding
        .rune_playlists
        .create("Mine", "Mixes")
        .await
        .unwrap();
    binding
        .rune_playlists
        .add(&mine.id, "i.1", about(Some("101")), None)
        .await
        .unwrap();
    apple.server.set(
        "POST",
        "/v1/me/library/playlist-folders",
        Reply::json_status(
            201,
            json!({"data": [{"id": "f.mixes", "type": "library-playlist-folders"}]}),
        ),
    );
    // Apple makes it, and the answer is lost.
    apple.server.set(
        "POST",
        "/v1/me/library/playlists",
        Reply::fixture_status(500, "error_server.json"),
    );
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(summary.failed_items, 1);
    assert_eq!(
        state::read(&binding)
            .await
            .unwrap()
            .unwrap()
            .pending_creates
            .len(),
        1
    );
    apple.playlists(vec![playlist("p.mine", "Mine", true)]);
    apple.tracks("p.mine", vec![song("i.1", Some("101"))]);
    apple.children("p.root", vec![folder("f.mixes", "Mixes")]);
    apple.children("f.mixes", vec![playlist("p.mine", "Mine", true)]);
    let mut since = apple.server.seen().len();

    let summary = synced(&binding).await;

    assert_eq!(apple.writes(&mut since), Vec::new());
    assert_eq!(summary.playlists_created, 0);
    assert_eq!(summary.playlists_pulled, 0);
    let playlists = binding.rune_playlists.list().await.unwrap();
    assert_eq!(playlists.len(), 1);
    assert_eq!(playlists[0].imported_from.as_deref(), Some("p.mine"));
    assert!(
        binding
            .rune_playlists
            .noted_imports()
            .await
            .contains("p.mine")
    );
    assert!(
        state::read(&binding)
            .await
            .unwrap()
            .unwrap()
            .pending_creates
            .is_empty()
    );
}

#[tokio::test]
async fn playlists_of_one_name_made_on_each_side_are_never_taken_for_one() {
    let (apple, _dir, binding) = after_two_syncs().await;
    let mut since = apple.server.seen().len();
    // In Rune the user makes "Gym" with i.3; on the iPhone, independently, "Gym" with i.1.
    let gym = binding
        .rune_playlists
        .create("Gym", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    binding
        .rune_playlists
        .add(&gym.id, "i.3", about(None), None)
        .await
        .unwrap();
    let mut listed = vec![
        playlist("p.road", "Road", true),
        playlist("p.focus", "Focus", true),
        json!({"id": "p.fav", "type": "library-playlists",
            "attributes": {"name": "Favorite Songs", "canEdit": false, "hasCatalog": false}}),
        playlist("p.mine", "Mine", true),
        playlist("p.gym", "Gym", true),
    ];
    listed.push(
        json!({"id": "p.hold", "type": "library-playlists", "attributes": {
        "name": HOLDING_PLAYLIST_NAME, "canEdit": true, "hasCatalog": false,
        "description": {"standard": HOLDING_PLAYLIST_DESCRIPTION}}}),
    );
    apple.playlists(listed);
    apple.tracks("p.gym", vec![song("i.1", Some("101"))]);
    apple.children(
        "p.root",
        vec![
            folder("f.work", "Work"),
            folder("f.mixes", "Mixes"),
            playlist("p.road", "Road", true),
            playlist("p.fav", "Favorite Songs", false),
            playlist("p.hold", HOLDING_PLAYLIST_NAME, true),
            playlist("p.gym", "Gym", true),
        ],
    );
    apple.server.set(
        "POST",
        "/v1/me/library/playlists",
        Reply::json_status(
            201,
            json!({"data": [{"id": "p.gym2", "type": "library-playlists",
                "attributes": {"canEdit": true}}]}),
        ),
    );

    let summary = synced(&binding).await;

    assert_eq!(summary.playlists_created, 1);
    assert_eq!(summary.playlists_pulled, 1);
    let writes = apple.writes(&mut since);
    assert!(
        !writes
            .iter()
            .any(|(at, _)| at == "POST /v1/me/library/playlists/p.gym/tracks"),
        "{writes:?}"
    );
    let mut gyms: Vec<(Option<String>, Vec<String>)> = binding
        .rune_playlists
        .list()
        .await
        .unwrap()
        .iter()
        .filter(|playlist| playlist.name == "Gym")
        .map(|playlist| {
            (
                playlist.imported_from.clone(),
                tracks_of(playlist)
                    .iter()
                    .map(|track| track.to_string())
                    .collect(),
            )
        })
        .collect();
    gyms.sort();
    assert_eq!(
        gyms,
        [
            (Some("p.gym".to_owned()), vec!["i.1".to_owned()]),
            (Some("p.gym2".to_owned()), vec!["i.3".to_owned()]),
        ]
    );
}

/// An account with nothing but the catalog album 500 a mix names, and a liked catalog song.
async fn mixes_and_likes(sync_mixes: bool) -> (Apple, TempDir, Arc<AppleMusicBinding>) {
    let apple = Apple::start().await;
    apple.server.set(
        "GET",
        "/v1/catalog/us/albums/500/tracks",
        data(vec![
            json!({"id": "501", "type": "songs", "attributes": {"name": "One"}}),
            json!({"id": "502", "type": "songs", "attributes": {"name": "Two"}}),
        ]),
    );
    apple.ratings(&[], &[("800", 1)]);
    let (dir, binding) = signed_in(&apple);
    binding
        .rune_likes
        .set_liked(&["catalog:800"], true)
        .await
        .unwrap();
    binding
        .rune_mixes
        .create(
            "Album",
            "Favorite",
            None,
            vec![StoredQuery {
                operator: "lib::album".into(),
                parameter: "catalog:500".into(),
            }],
        )
        .await
        .unwrap();
    settings::set_sync_mixes(&binding, sync_mixes)
        .await
        .unwrap();
    (apple, dir, binding)
}

#[tokio::test]
async fn the_songs_of_mixes_are_held_on_apple_only_when_the_user_lets_them() {
    let (apple, _dir, binding) = mixes_and_likes(true).await;
    apple.makes_playlist("p.hold");
    let mut since = apple.server.seen().len();
    let summary = synced(&binding).await;
    // The album's songs, read before the sync looks; never the liked song.
    assert_eq!(
        apple.writes(&mut since),
        [write(
            "POST /v1/me/library/playlists",
            json!({
                "attributes": {
                    "name": HOLDING_PLAYLIST_NAME,
                    "description": HOLDING_PLAYLIST_DESCRIPTION
                },
                "relationships": {"tracks": {"data": [
                    {"id": "501", "type": "songs"},
                    {"id": "502", "type": "songs"}
                ]}}
            })
        )]
    );
    assert_eq!(summary.holding_tracks_pushed, 2);

    let (apple, _dir, binding) = mixes_and_likes(false).await;
    let mut since = apple.server.seen().len();
    assert_eq!(synced(&binding).await.holding_tracks_pushed, 0);
    assert_eq!(apple.writes(&mut since), Vec::new());
    assert_eq!(
        state::read(&binding)
            .await
            .unwrap()
            .unwrap()
            .holding_playlist_id,
        None
    );
}

#[tokio::test]
async fn liked_catalog_songs_alone_make_no_holding_playlist() {
    let apple = Apple::start().await;
    apple.ratings(&[], &[]);
    apple.accept("PUT", "/v1/me/ratings/songs/800");
    let (_dir, binding) = signed_in(&apple);
    settings::set_sync_mixes(&binding, true).await.unwrap();
    binding
        .rune_likes
        .set_liked(&["catalog:800"], true)
        .await
        .unwrap();
    let mut since = apple.server.seen().len();
    let summary = synced(&binding).await;
    assert_eq!(summary.likes_pushed, 1);
    assert_eq!(
        apple.writes(&mut since),
        [write(
            "PUT /v1/me/ratings/songs/800",
            json!({"type": "ratings", "attributes": {"value": 1}})
        )]
    );
}

#[tokio::test]
async fn whether_mixes_sync_is_kept_with_the_records_and_off_at_first() {
    let apple = Apple::start().await;
    let (dir, binding) = signed_in(&apple);
    assert!(!settings::sync_mixes(&binding).await);
    settings::set_sync_mixes(&binding, true).await.unwrap();
    assert!(settings::sync_mixes(&binding).await);
    assert!(settings::sync_mixes_of(dir.path(), binding.library_id).await);
    settings::set_sync_mixes(&binding, false).await.unwrap();
    assert!(!settings::sync_mixes_of(dir.path(), binding.library_id).await);
    binding.close_device_records().await;
    assert!(settings::set_sync_mixes(&binding, true).await.is_err());
}

#[tokio::test]
async fn a_sync_that_ends_however_it_ends_answers_no_later_one() {
    let apple = Apple::start().await;
    let (_dir, binding) = signed_in(&apple);
    let stale = async {
        SyncEnd {
            failure: Some(AppleMusicSyncFailure::UnexpectedResponse),
            detail: None,
            summary: AppleMusicSyncSummary::default(),
        }
    }
    .boxed()
    .shared();
    *binding.sync.running.lock().unwrap() = Some((u64::MAX, stale));
    // Another sync's end leaves it.
    drop(Finished {
        binding: Arc::clone(&binding),
        number: 1,
    });
    assert!(binding.sync.running.lock().unwrap().is_some());
    // Its own end, as when its task panicked, clears it.
    drop(Finished {
        binding: Arc::clone(&binding),
        number: u64::MAX,
    });
    assert!(binding.sync.running.lock().unwrap().is_none());
    assert_eq!(sync(&binding).await.0, None);
}

#[tokio::test]
async fn each_like_done_is_noted_though_the_sync_stops_after_it() {
    let (apple, _dir, binding) = after_two_syncs().await;
    // Rune unlikes i.1 and i.3, both liked on Apple and in the base: 101 comes first.
    binding
        .rune_likes
        .set_many(vec![
            (vec!["i.1".to_owned(), "catalog:101".to_owned()], false),
            (vec!["i.3".to_owned()], false),
        ])
        .await
        .unwrap();
    apple.accept("DELETE", "/v1/me/ratings/library-songs/i.1");
    apple.server.set(
        "DELETE",
        "/v1/me/ratings/library-songs/i.3",
        Reply::fixture_status(401, "error_unauthorized.json"),
    );
    apple.server.set(
        "GET",
        "/v1/me/storefront",
        Reply::fixture_status(401, "error_unauthorized.json"),
    );

    let (failure, _) = sync(&binding).await;

    assert_eq!(failure, Some(AppleMusicSyncFailure::SignInRequired));
    let likes = state::read(&binding).await.unwrap().unwrap().likes.unwrap();
    assert!(!likes.contains("catalog:101"));
    assert!(likes.contains("i.3"));
    assert!(likes.contains("catalog:105"));
}

#[tokio::test]
async fn without_a_base_the_likes_are_noted_only_once_all_are_done() {
    let apple = account().await;
    let (_dir, binding) = signed_in(&apple);
    records(&binding).await;
    accept_first_sync(&apple);
    // The unlike of 104 is done; the like of i.3 after it is refused with the sign-in.
    apple.server.set(
        "PUT",
        "/v1/me/ratings/library-songs/i.3",
        Reply::fixture_status(401, "error_unauthorized.json"),
    );
    apple.server.set(
        "GET",
        "/v1/me/storefront",
        Reply::fixture_status(401, "error_unauthorized.json"),
    );

    let (failure, _) = sync(&binding).await;

    assert_eq!(failure, Some(AppleMusicSyncFailure::SignInRequired));
    let state = state::read(&binding).await.unwrap().unwrap();
    assert_eq!(state.likes, None);
    assert!(!state.playlists.is_empty());
}

/// Adds `count` catalog songs to Road in Rune, from 2000 on.
async fn add_catalog_songs(binding: &AppleMusicBinding, count: usize) {
    let road = rune_playlist(binding, "Road").await;
    for n in 0..count {
        binding
            .rune_playlists
            .add(
                &road.id,
                &format!("catalog:{}", 2000 + n),
                about(None),
                None,
            )
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn each_batch_appended_is_noted_though_the_sync_stops_after_it() {
    let (apple, _dir, binding) = after_two_syncs().await;
    add_catalog_songs(&binding, 150).await;
    apple.accept("POST", "/v1/me/library/playlists/p.road/tracks");
    apple.server.on(
        "POST",
        "/v1/me/library/playlists/p.road/tracks",
        Reply::fixture_status(401, "error_unauthorized.json"),
    );
    apple.server.set(
        "GET",
        "/v1/me/storefront",
        Reply::fixture_status(401, "error_unauthorized.json"),
    );

    let (failure, summary) = sync(&binding).await;

    assert_eq!(failure, Some(AppleMusicSyncFailure::SignInRequired));
    assert_eq!(summary.tracks_pushed, 100);
    let road = state::read(&binding)
        .await
        .unwrap()
        .unwrap()
        .playlists
        .into_iter()
        .find(|base| base.apple_id == "p.road")
        .unwrap();
    assert_eq!(road.appended.len(), 100);
    assert_eq!(road.appended[0], "catalog:2000");
    // The 50 not appended count as added in Rune, so the next sync appends them.
    assert!(road.rune_tracks.contains(&"catalog:2099".to_owned()));
    assert!(!road.rune_tracks.contains(&"catalog:2100".to_owned()));
}

#[tokio::test]
async fn a_rename_is_told_again_when_the_sync_that_saw_it_stopped() {
    let (apple, _dir, binding) = after_two_syncs().await;
    let road = rune_playlist(&binding, "Road").await;
    binding
        .rune_playlists
        .update(&road.id, "Road Trip", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    binding
        .rune_playlists
        .add(&road.id, "i.5", about(Some("105")), None)
        .await
        .unwrap();
    apple.server.set(
        "POST",
        "/v1/me/library/playlists/p.road/tracks",
        Reply::fixture_status(401, "error_unauthorized.json"),
    );
    apple.server.set(
        "GET",
        "/v1/me/storefront",
        Reply::fixture_status(401, "error_unauthorized.json"),
    );
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, Some(AppleMusicSyncFailure::SignInRequired));
    assert_eq!(summary.local_only_renames, 1);

    apple.server.set(
        "GET",
        "/v1/me/storefront",
        Reply::fixture("storefront.json"),
    );
    apple.accept("POST", "/v1/me/library/playlists/p.road/tracks");
    let summary = synced(&binding).await;
    assert_eq!(summary.local_only_renames, 1);
    assert_eq!(summary.tracks_pushed, 1);
}

#[tokio::test]
async fn a_song_appended_that_apple_does_not_show_stays_in_rune_and_is_told_each_time() {
    let (apple, _dir, binding) = after_two_syncs().await;
    let road = rune_playlist(&binding, "Road").await;
    binding
        .rune_playlists
        .add(&road.id, "i.5", about(Some("105")), None)
        .await
        .unwrap();
    apple.accept("POST", "/v1/me/library/playlists/p.road/tracks");
    let mut since = apple.server.seen().len();
    assert_eq!(synced(&binding).await.tracks_pushed, 1);
    apple.writes(&mut since);

    // Apple never shows it.
    let summary = synced(&binding).await;
    assert_eq!(summary.unconfirmed_tracks, 1);
    // Only the song of Mine Apple has no id for, told each time.
    assert_eq!(summary.unsynced_tracks, 1);
    assert_eq!(summary.tracks_pushed, 0);
    assert_eq!(summary.tracks_removed, 0);
    assert!(tracks_of(&rune_playlist(&binding, "Road").await).contains(&"i.5"));
    // Still unconfirmed, and still not sent again.
    assert_eq!(
        synced(&binding).await,
        AppleMusicSyncSummary {
            unsynced_tracks: 1,
            unconfirmed_tracks: 1,
            ..AppleMusicSyncSummary::default()
        }
    );
    assert_eq!(apple.writes(&mut since), Vec::new());
}

#[tokio::test]
async fn with_mixes_off_nothing_of_a_mix_is_written_and_the_holding_songs_are_not_read() {
    let (apple, _dir, binding) = mixes_and_likes(false).await;
    // A holding playlist made while mixes synced.
    apple.playlists(vec![
        json!({"id": "p.hold", "type": "library-playlists", "attributes": {
        "name": HOLDING_PLAYLIST_NAME, "canEdit": true,
        "description": {"standard": HOLDING_PLAYLIST_DESCRIPTION}}}),
    ]);
    let mut since = apple.server.seen().len();
    synced(&binding).await;
    assert_eq!(apple.writes(&mut since), Vec::new());
    assert!(
        apple
            .server
            .seen_for("GET", "/v1/me/library/playlists/p.hold/tracks")
            .is_empty()
    );
    // It stays Rune's, and out of Rune's playlists.
    assert!(binding.rune_playlists.list().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_liked_song_a_mix_plays_goes_to_the_holding_playlist_with_the_mix() {
    let (apple, _dir, binding) = mixes_and_likes(true).await;
    // The user also likes 501, which the album mix plays.
    binding
        .rune_likes
        .set_liked(&["catalog:501"], true)
        .await
        .unwrap();
    apple.ratings(&[], &[("800", 1), ("501", 1)]);
    apple.makes_playlist("p.hold");
    let mut since = apple.server.seen().len();
    synced(&binding).await;
    let writes = apple.writes(&mut since);
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert_eq!(
        writes[0].1["relationships"]["tracks"]["data"],
        json!([{"id": "501", "type": "songs"}, {"id": "502", "type": "songs"}])
    );
}

#[test]
fn the_holding_playlist_made_before_is_told_by_its_description_then() {
    let earlier: LibraryPlaylist = serde_json::from_value(json!({"id": "p.x",
        "type": "library-playlists", "attributes": {"name": HOLDING_PLAYLIST_NAME,
        "canEdit": true, "description": {"standard": EARLIER_HOLDING_PLAYLIST_DESCRIPTION}}}))
    .unwrap();
    assert!(is_holding_playlist(&earlier, None));
}

#[tokio::test]
async fn the_sync_settings_go_with_records_taken_over() {
    use crate::service::device_records::device_records_folder;
    use crate::service::folder::take_over_device_records;
    use crate::service::rune_playlists::SYNC_SETTINGS_FILE;

    let dir = tempfile::tempdir().unwrap();
    let (removed, library) = (Uuid::new_v4(), Uuid::new_v4());
    let left = device_records_folder(dir.path(), removed);
    std::fs::create_dir_all(&left).unwrap();
    std::fs::write(left.join(SYNC_SETTINGS_FILE), br#"{"sync_mixes": true}"#).unwrap();
    assert!(!settings::sync_mixes_of(dir.path(), library).await);
    take_over_device_records(dir.path(), library, removed).unwrap();
    assert!(settings::sync_mixes_of(dir.path(), library).await);
}

#[tokio::test]
async fn the_ui_is_told_the_records_changed_when_a_binding_asks() {
    let apple = Apple::start().await;
    let (_dir, binding) = signed_in(&apple);
    use std::sync::atomic::{AtomicUsize, Ordering};

    let told = Arc::new(AtomicUsize::new(0));
    binding.tell_records_changed();
    let counter = Arc::clone(&told);
    binding.set_records_changed(Arc::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    }));
    binding.tell_records_changed();
    assert_eq!(told.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn an_empty_library_read_once_neither_wipes_the_base_nor_brings_anything_back() {
    let (apple, _dir, binding) = after_two_syncs().await;
    let before = state::read(&binding).await.unwrap().unwrap();
    // Rune removes i.2 from Road (drift: Apple keeps it).
    let road = rune_playlist(&binding, "Road").await;
    let i2 = road
        .entries
        .iter()
        .find(|entry| entry.track == "i.2")
        .unwrap()
        .occurrence
        .clone();
    binding
        .rune_playlists
        .remove_entry(&road.id, &i2)
        .await
        .unwrap();
    assert_eq!(synced(&binding).await.local_only_removals, 1);
    let mut since = apple.server.seen().len();
    // Apple answers an empty library once, as while it makes it consistent again.
    apple.songs(Vec::new());
    apple.playlists(Vec::new());
    apple.children("p.root", Vec::new());

    let (failure, summary) = sync(&binding).await;

    assert_eq!(failure, None);
    assert!(!summary.account_changed);
    assert_eq!(apple.writes(&mut since), Vec::new());
    let mid = state::read(&binding).await.unwrap().unwrap();
    assert_eq!(mid.playlists.len(), before.playlists.len());
    assert_eq!(mid.account, before.account);
    assert_eq!(mid.likes, before.likes);
    assert!(liked(&binding, &["i.1", "catalog:101"]).await);

    // The library is back as it was.
    after_first_sync(&apple);
    apple.songs(vec![
        song("i.1", Some("101")),
        song("i.2", Some("102")),
        song("i.3", None),
        song("i.5", Some("105")),
    ]);
    let summary = synced(&binding).await;
    assert!(!summary.account_changed);
    assert_eq!(apple.writes(&mut since), Vec::new());
    let road = rune_playlist(&binding, "Road").await;
    assert!(!tracks_of(&road).contains(&"i.2"), "{:?}", tracks_of(&road));
}

/// The playlist of Rune's mixes on the account `another_account` stands for.
fn holding_b() -> Value {
    json!({"id": "p.holdb", "type": "library-playlists", "attributes": {
        "name": HOLDING_PLAYLIST_NAME, "canEdit": true, "hasCatalog": false,
        "description": {"standard": HOLDING_PLAYLIST_DESCRIPTION}}})
}

/// Signs `binding` in to another account, with a token of its own, whose library holds i.other
/// and its playlist, and which likes 104, which Rune unliked under the account before.
fn another_account(apple: &Apple, binding: &AppleMusicBinding) {
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-of-b").unwrap());
    apple.songs(vec![song("i.other", Some("999"))]);
    apple.playlists(vec![playlist("p.theirs", "Theirs", true), holding_b()]);
    apple.tracks("p.theirs", vec![song("i.other", Some("999"))]);
    apple.tracks("p.holdb", vec![song("a.900", Some("900"))]);
    apple.children("p.root", vec![playlist("p.theirs", "Theirs", true)]);
    apple.ratings(&[], &[("104", 1)]);
    apple.accept("PUT", "/v1/me/ratings/songs/101");
    apple.accept("PUT", "/v1/me/ratings/songs/105");
}

#[tokio::test]
async fn nothing_is_unliked_on_another_account_until_its_likes_were_noted_whole() {
    let (apple, _dir, binding) = after_two_syncs().await;
    another_account(&apple, &binding);
    // The ratings cannot be read in the sync that finds the account.
    apple.server.set(
        "GET",
        "/v1/me/ratings/songs",
        Reply::fixture_status(500, "error_server.json"),
    );
    let mut since = apple.server.seen().len();
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert!(summary.account_changed);
    assert!(state::read(&binding).await.unwrap().unwrap().account_reset);

    apple.ratings(&[], &[("104", 1)]);
    let summary = synced(&binding).await;
    assert!(!summary.account_changed);
    // No kept playlists are told again, and the account before is not asked about.
    assert_eq!(summary.local_only_kept_playlists, 0);
    let writes = apple.writes(&mut since);
    assert!(
        writes.iter().all(|(at, _)| !at.starts_with("DELETE")),
        "{writes:?}"
    );
    assert!(
        apple
            .server
            .seen()
            .iter()
            .all(|seen| !(seen.method == "GET" && seen.path == "/v1/me/library/playlists/p.road"))
    );
    let state = state::read(&binding).await.unwrap().unwrap();
    assert!(!state.account_reset);
    assert!(state.likes.is_some());
}

#[tokio::test]
async fn pending_deletions_not_reached_keep_waiting() {
    let (apple, _dir, binding) = after_two_syncs().await;
    apple.playlists(with_holding(vec![
        playlist("p.road", "Road", true),
        json!({"id": "p.fav", "type": "library-playlists",
            "attributes": {"name": "Favorite Songs", "canEdit": false, "hasCatalog": false}}),
    ]));
    synced(&binding).await;
    assert_eq!(
        state::read(&binding)
            .await
            .unwrap()
            .unwrap()
            .pending_deletes
            .len(),
        2
    );
    // The next sync stops at the first of them, the sign-in rejected.
    for id in ["p.focus", "p.mine"] {
        apple.server.set(
            "GET",
            &format!("/v1/me/library/playlists/{id}"),
            Reply::fixture_status(401, "error_unauthorized.json"),
        );
    }
    apple.server.set(
        "GET",
        "/v1/me/storefront",
        Reply::fixture_status(401, "error_unauthorized.json"),
    );
    let (failure, _) = sync(&binding).await;
    assert_eq!(failure, Some(AppleMusicSyncFailure::SignInRequired));
    assert_eq!(
        state::read(&binding)
            .await
            .unwrap()
            .unwrap()
            .pending_deletes
            .len(),
        2
    );
}

/// An account where a sync asked Apple to make "Mine" with i.1 and never heard back, as Apple
/// answered 500.
async fn lost_create() -> (Apple, TempDir, Arc<AppleMusicBinding>) {
    let apple = Apple::start().await;
    apple.songs(vec![
        song("i.1", Some("101")),
        song("i.5", Some("105")),
        song("i.6", Some("106")),
    ]);
    let (dir, binding) = signed_in(&apple);
    let mine = binding
        .rune_playlists
        .create("Mine", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    for (track, catalog) in [("i.1", "101"), ("i.6", "106")] {
        binding
            .rune_playlists
            .add(&mine.id, track, about(Some(catalog)), None)
            .await
            .unwrap();
    }
    apple.server.set(
        "POST",
        "/v1/me/library/playlists",
        Reply::fixture_status(500, "error_server.json"),
    );
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(summary.failed_items, 1);
    (apple, dir, binding)
}

/// R42 review: a playlist of the name a lost request asked for, in its folder, that holds a song
/// the request did not ask, before, between or after those it asked, is another playlist, which
/// the user may have made: it is not bound, so its removals never take Rune's songs, and the
/// request waits.
#[tokio::test]
async fn a_lost_create_is_not_bound_to_a_playlist_of_songs_it_did_not_ask() {
    for held in [
        vec![("i.1", "101"), ("i.5", "105"), ("i.6", "106")],
        vec![("i.1", "101"), ("i.6", "106"), ("i.5", "105")],
        vec![("i.5", "105"), ("i.1", "101"), ("i.6", "106")],
    ] {
        let (apple, _dir, binding) = lost_create().await;
        apple.playlists(vec![playlist("p.mine", "Mine", true)]);
        apple.tracks(
            "p.mine",
            held.iter()
                .map(|(id, catalog)| song(id, Some(catalog)))
                .collect(),
        );
        apple.children("p.root", vec![playlist("p.mine", "Mine", true)]);
        let mut since = apple.server.seen().len();
        synced_but(&binding, &[], &["Mine"]).await;
        let mine: Vec<StoredPlaylist> = binding
            .rune_playlists
            .list()
            .await
            .unwrap()
            .iter()
            .filter(|playlist| playlist.imported_from.is_none())
            .cloned()
            .collect();
        assert_eq!(mine.len(), 1, "{held:?}");
        assert_eq!(tracks_of(&mine[0]), ["i.1", "i.6"], "{held:?}");
        assert_eq!(apple.writes(&mut since), Vec::new(), "{held:?}");
    }
}

/// R31 review: the base of a playlist bound to what a lost create made holds the occurrences
/// of the entries asked, so its syncs tell each entry by it. The user put a new copy of the
/// first song before it, and once Apple shows what was asked, the user removes that song on
/// Apple before Apple shows the new copy: the copy asked goes, and the new one stays where the
/// user put it.
#[tokio::test]
async fn a_lost_create_bound_later_tells_its_entries_by_their_occurrences() {
    let (apple, _dir, binding) = lost_create().await;
    let mine = rune_playlist(&binding, "Mine").await;
    let new = binding
        .rune_playlists
        .add(&mine.id, "i.1", about(Some("101")), Some(0))
        .await
        .unwrap();
    apple.playlists(vec![playlist("p.mine", "Mine", true)]);
    apple.tracks(
        "p.mine",
        vec![song("i.1", Some("101")), song("i.6", Some("106"))],
    );
    apple.children("p.root", vec![playlist("p.mine", "Mine", true)]);
    apple.accept("POST", "/v1/me/library/playlists/p.mine/tracks");
    synced(&binding).await;
    // The new copy, appended, is not shown yet as the user removes the copy asked on Apple.
    apple.tracks("p.mine", vec![song("i.6", Some("106"))]);
    synced(&binding).await;
    let mine = rune_playlist(&binding, "Mine").await;
    let occurrences: Vec<&str> = mine
        .entries
        .iter()
        .map(|entry| entry.occurrence.as_str())
        .collect();
    assert_eq!(
        occurrences,
        [new.as_str(), mine.entries[1].occurrence.as_str()]
    );
    assert_eq!(tracks_of(&mine), ["i.1", "i.6"]);
}

/// R32 review: a sync that bound a lost create and stopped before it kept the base leaves the
/// Rune playlist linked and the request noted. The next sync takes the base from the request:
/// the song the user removed since is not brought back.
#[tokio::test]
async fn a_lost_create_linked_before_its_base_was_kept_is_merged_from_the_request() {
    let (apple, _dir, binding) = lost_create().await;
    let mine = rune_playlist(&binding, "Mine").await;
    binding
        .rune_playlists
        .remove_entry(&mine.id, &mine.entries[0].occurrence)
        .await
        .unwrap();
    apple.playlists(vec![playlist("p.mine", "Mine", true)]);
    apple.tracks(
        "p.mine",
        vec![song("i.1", Some("101")), song("i.6", Some("106"))],
    );
    apple.children("p.root", vec![playlist("p.mine", "Mine", true)]);
    // The link was written, and the sync stopped before it kept the base.
    assert!(
        binding
            .rune_playlists
            .link(&mine.id, "p.mine", None, None, |_| true)
            .await
            .unwrap()
    );
    synced(&binding).await;
    assert_eq!(tracks_of(&rune_playlist(&binding, "Mine").await), ["i.6"]);
    let state = state::read(&binding).await.unwrap().unwrap();
    assert!(state.pending_creates.is_empty());
    assert_eq!(state.playlists.len(), 1);
    assert_eq!(state.playlists[0].apple_id, "p.mine");
}

/// R33 review: bound as the crash above left it, while Apple shows only the first of the songs
/// asked: the other may not be shown yet, and stays in Rune.
#[tokio::test]
async fn a_lost_create_linked_before_its_base_was_kept_waits_for_apple_to_show_what_was_asked() {
    let (apple, _dir, binding) = lost_create().await;
    let mine = rune_playlist(&binding, "Mine").await;
    apple.playlists(vec![playlist("p.mine", "Mine", true)]);
    apple.tracks("p.mine", vec![song("i.1", Some("101"))]);
    apple.children("p.root", vec![playlist("p.mine", "Mine", true)]);
    assert!(
        binding
            .rune_playlists
            .link(&mine.id, "p.mine", None, None, |_| true)
            .await
            .unwrap()
    );
    let summary = synced(&binding).await;
    assert_eq!(summary.unconfirmed_tracks, 1);
    assert_eq!(
        tracks_of(&rune_playlist(&binding, "Mine").await),
        ["i.1", "i.6"]
    );
}

/// R33 review: bound as the crash above left it, while Apple reads the playlist empty at first:
/// the merge is put off, and the request kept, so the song the user removed since is not brought
/// back once Apple shows the songs.
#[tokio::test]
async fn a_lost_create_linked_before_its_base_was_kept_and_read_empty_keeps_the_request() {
    let (apple, _dir, binding) = lost_create().await;
    let mine = rune_playlist(&binding, "Mine").await;
    binding
        .rune_playlists
        .remove_entry(&mine.id, &mine.entries[0].occurrence)
        .await
        .unwrap();
    apple.playlists(vec![playlist("p.mine", "Mine", true)]);
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.mine/tracks",
        Reply::fixture_status(404, "error_not_found.json"),
    );
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.mine",
        data(vec![playlist("p.mine", "Mine", true)]),
    );
    apple.children("p.root", vec![playlist("p.mine", "Mine", true)]);
    assert!(
        binding
            .rune_playlists
            .link(&mine.id, "p.mine", None, None, |_| true)
            .await
            .unwrap()
    );
    synced(&binding).await;
    let state = state::read(&binding).await.unwrap().unwrap();
    assert_eq!(state.pending_creates.len(), 1);
    apple.tracks(
        "p.mine",
        vec![song("i.1", Some("101")), song("i.6", Some("106"))],
    );
    synced(&binding).await;
    assert_eq!(tracks_of(&rune_playlist(&binding, "Mine").await), ["i.6"]);
    let state = state::read(&binding).await.unwrap().unwrap();
    assert!(state.pending_creates.is_empty());
}

/// R33 review: a song Apple has no id for as a sync makes its playlist on Apple is left out of
/// the base, so a later sync appends it once Apple has an id for it.
#[tokio::test]
async fn a_song_a_new_playlist_could_not_take_to_apple_goes_once_apple_knows_it() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    let (_dir, binding) = signed_in(&apple);
    let new = binding
        .rune_playlists
        .create("New", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    for (track, catalog) in [("i.9", None), ("i.1", Some("101"))] {
        binding
            .rune_playlists
            .add(&new.id, track, about(catalog), None)
            .await
            .unwrap();
    }
    apple.makes_playlist("p.new");
    let summary = synced(&binding).await;
    assert_eq!(summary.unsynced_tracks, 1);
    apple.songs(vec![song("i.1", Some("101")), song("i.9", Some("109"))]);
    apple.playlists(vec![playlist("p.new", "New", true)]);
    apple.tracks("p.new", vec![song("i.1", Some("101"))]);
    apple.children("p.root", vec![playlist("p.new", "New", true)]);
    apple.accept("POST", "/v1/me/library/playlists/p.new/tracks");
    let mut since = apple.server.seen().len();
    let summary = synced(&binding).await;
    assert_eq!(summary.tracks_pushed, 1);
    assert_eq!(summary.unsynced_tracks, 0);
    let writes: Vec<String> = apple
        .writes(&mut since)
        .into_iter()
        .map(|(at, _)| at)
        .collect();
    assert_eq!(writes, ["POST /v1/me/library/playlists/p.new/tracks"]);
}

/// R32 review, R35 review: a request noted before the occurrences of its entries were is bound
/// all the same. Its base tells no entry from another of its song, so the sides are joined:
/// nothing is removed, and the copy the user added since is appended.
#[tokio::test]
async fn a_lost_create_noted_without_occurrences_is_bound_and_removes_nothing() {
    let (apple, _dir, binding) = lost_create().await;
    let mut state = state::read(&binding).await.unwrap().unwrap();
    for create in &mut state.pending_creates {
        create.occurrences.clear();
    }
    state::write(&binding, &state).await.unwrap();
    let mine = rune_playlist(&binding, "Mine").await;
    binding
        .rune_playlists
        .add(&mine.id, "i.1", about(Some("101")), Some(0))
        .await
        .unwrap();
    apple.playlists(vec![playlist("p.mine", "Mine", true)]);
    apple.tracks(
        "p.mine",
        vec![song("i.1", Some("101")), song("i.6", Some("106"))],
    );
    apple.children("p.root", vec![playlist("p.mine", "Mine", true)]);
    apple.accept("POST", "/v1/me/library/playlists/p.mine/tracks");
    let mut since = apple.server.seen().len();
    synced(&binding).await;
    let mine = rune_playlist(&binding, "Mine").await;
    assert_eq!(mine.imported_from.as_deref(), Some("p.mine"));
    assert_eq!(tracks_of(&mine), ["i.1", "i.1", "i.6"]);
    assert_eq!(
        apple.writes(&mut since),
        [write(
            "POST /v1/me/library/playlists/p.mine/tracks",
            json!({"data": [{"id": "i.1", "type": "library-songs"}]})
        )]
    );
    let state = state::read(&binding).await.unwrap().unwrap();
    assert!(state.pending_creates.is_empty());
    assert!(state.playlists[0].knows_occurrences());
    // Apple shows the copy asked and the one appended: nothing changes on either side.
    apple.tracks(
        "p.mine",
        vec![
            song("i.1", Some("101")),
            song("i.6", Some("106")),
            song("i.1", Some("101")),
        ],
    );
    for _ in 0..2 {
        synced(&binding).await;
        assert_eq!(
            tracks_of(&rune_playlist(&binding, "Mine").await),
            ["i.1", "i.1", "i.6"]
        );
    }
    assert_eq!(apple.writes(&mut since), Vec::new());
}

#[tokio::test]
async fn a_lost_create_is_not_bound_to_what_cannot_be_its_answer() {
    // The user made a "Mine" of other songs on the iPhone: it comes in as a playlist of its own;
    // Rune's "Mine" waits for Apple's answer, and is not made again. One the user made empty
    // may be Apple's answer still being made, and does not come in while the request waits
    // (R44 review).
    for (held, pulled_then) in [(Vec::new(), 0), (vec![song("i.5", Some("105"))], 1)] {
        let (apple, _dir, binding) = lost_create().await;
        apple.playlists(vec![playlist("p.theirs", "Mine", true)]);
        apple.tracks("p.theirs", held);
        apple.children("p.root", vec![playlist("p.theirs", "Mine", true)]);
        let mut since = apple.server.seen().len();
        let mut pulled = 0;
        for round in 0..3 {
            let (failure, summary) = sync(&binding).await;
            assert_eq!(failure, None);
            // Told apart from a playlist not listed as long as Apple lists it of its name, and
            // the request waits for it: read empty, it cannot be told not to be the answer (R45
            // review).
            let mismatched = pulled_then == 0 || round == 0;
            let told = if mismatched {
                &summary.mismatched_playlists
            } else {
                &summary.waiting_playlists
            };
            assert_eq!(told, &["Mine"], "{summary:?}");
            pulled += summary.playlists_pulled;
        }
        assert_eq!(pulled, pulled_then);
        assert_eq!(apple.writes(&mut since), Vec::new());
        let mut bound: Vec<Option<String>> = binding
            .rune_playlists
            .list()
            .await
            .unwrap()
            .iter()
            .map(|playlist| playlist.imported_from.clone())
            .collect();
        bound.sort();
        if pulled_then == 1 {
            assert_eq!(bound, [None, Some("p.theirs".to_owned())]);
        } else {
            assert_eq!(bound, [None]);
        }
    }
}

#[tokio::test]
async fn a_lost_create_waits_while_what_may_be_its_answer_cannot_be_read() {
    let (apple, _dir, binding) = lost_create().await;
    apple.playlists(vec![playlist("p.mine", "Mine", true)]);
    // The song list reads it; the sync's own read of it fails.
    apple.tracks("p.mine", vec![song("i.1", Some("101"))]);
    apple.server.on(
        "GET",
        "/v1/me/library/playlists/p.mine/tracks",
        Reply::fixture_status(500, "error_server.json"),
    );
    apple.children("p.root", vec![playlist("p.mine", "Mine", true)]);
    apple.makes_playlist("p.mine2");
    let mut since = apple.server.seen().len();
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(summary.playlists_created, 0);
    assert!(
        apple
            .writes(&mut since)
            .iter()
            .all(|(at, _)| at != "POST /v1/me/library/playlists")
    );
    // Two that both answer: neither is taken, nor another made.
    apple.playlists(vec![
        playlist("p.mine", "Mine", true),
        playlist("p.mine3", "Mine", true),
    ]);
    for id in ["p.mine", "p.mine3"] {
        apple.tracks(id, vec![song("i.1", Some("101"))]);
    }
    apple.children(
        "p.root",
        vec![
            playlist("p.mine", "Mine", true),
            playlist("p.mine3", "Mine", true),
        ],
    );
    let (_, summary) = sync(&binding).await;
    assert_eq!(summary.playlists_created, 0);
    assert!(
        binding
            .rune_playlists
            .list()
            .await
            .unwrap()
            .iter()
            .any(|playlist| playlist.name == "Mine" && playlist.imported_from.is_none())
    );
}

#[tokio::test]
async fn a_create_apple_refused_is_not_waited_for() {
    for (status, kept) in [
        (400, false),
        (429, false),
        (403, false),
        (500, true),
        (503, true),
    ] {
        let apple = Apple::start().await;
        let (_dir, binding) = signed_in(&apple);
        binding
            .rune_playlists
            .create("Mine", APPLE_MUSIC_PLAYLIST_GROUP)
            .await
            .unwrap();
        apple.server.set(
            "POST",
            "/v1/me/library/playlists",
            Reply::json_status(status, json!({"errors": []})).header("Retry-After", "600"),
        );
        let _ = sync(&binding).await;
        let pending = state::read(&binding)
            .await
            .unwrap()
            .map(|state| state.pending_creates.len())
            .unwrap_or_default();
        assert_eq!(pending == 1, kept, "{status}");
    }
}

#[tokio::test]
async fn an_import_leaves_a_playlist_a_sync_asked_for_to_the_sync() {
    let (apple, _dir, binding) = lost_create().await;
    apple.playlists(vec![playlist("p.mine", "Mine", true)]);
    apple.tracks("p.mine", vec![song("i.1", Some("101"))]);
    apple_music_import::import(&binding).await;
    let playlists = binding.rune_playlists.list().await.unwrap();
    assert_eq!(playlists.len(), 1);
    assert_eq!(playlists[0].imported_from, None);
}

#[tokio::test]
async fn a_quick_second_sync_after_a_create_waits_for_apple_to_show_its_songs() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101")), song("i.5", Some("105"))]);
    let (_dir, binding) = signed_in(&apple);
    let mine = binding
        .rune_playlists
        .create("Mine", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    for (track, catalog) in [("i.1", "101"), ("i.5", "105")] {
        binding
            .rune_playlists
            .add(&mine.id, track, about(Some(catalog)), None)
            .await
            .unwrap();
    }
    apple.makes_playlist("p.mine");
    synced(&binding).await;
    // Apple lists the new playlist but cannot show its songs yet.
    apple.playlists(vec![playlist("p.mine", "Mine", true)]);
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.mine/tracks",
        Reply::fixture_status(404, "error_not_found.json"),
    );
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.mine",
        data(vec![playlist("p.mine", "Mine", true)]),
    );
    apple.children("p.root", vec![playlist("p.mine", "Mine", true)]);
    assert_eq!(synced(&binding).await, AppleMusicSyncSummary::default());
    // Meanwhile the user removes i.5 in Rune; then Apple shows both.
    let mine = rune_playlist(&binding, "Mine").await;
    binding
        .rune_playlists
        .remove_entry(&mine.id, &mine.entries[1].occurrence)
        .await
        .unwrap();
    apple.tracks(
        "p.mine",
        vec![song("i.1", Some("101")), song("i.5", Some("105"))],
    );
    let summary = synced(&binding).await;
    assert_eq!(summary.unconfirmed_tracks, 0);
    assert_eq!(summary.unsynced_tracks, 0);
    assert_eq!(summary.local_only_removals, 1);
    assert_eq!(tracks_of(&rune_playlist(&binding, "Mine").await), ["i.1"]);
}

#[tokio::test]
async fn a_song_a_new_playlist_takes_to_apple_is_not_held_for_a_mix_too() {
    let apple = Apple::start().await;
    let (_dir, binding) = signed_in(&apple);
    settings::set_sync_mixes(&binding, true).await.unwrap();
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
    let mine = binding
        .rune_playlists
        .create("Mine", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    binding
        .rune_playlists
        .add(&mine.id, "catalog:900", about(None), None)
        .await
        .unwrap();
    apple.makes_playlist("p.mine");
    let mut since = apple.server.seen().len();
    let summary = synced(&binding).await;
    assert_eq!(summary.holding_tracks_pushed, 0);
    assert_eq!(apple.writes(&mut since).len(), 1);
}

#[tokio::test]
async fn a_song_appended_that_apple_does_not_show_and_rune_removed_counts_as_a_removal() {
    let (apple, _dir, binding) = after_two_syncs().await;
    let road = rune_playlist(&binding, "Road").await;
    binding
        .rune_playlists
        .add(&road.id, "i.5", about(Some("105")), None)
        .await
        .unwrap();
    apple.accept("POST", "/v1/me/library/playlists/p.road/tracks");
    synced(&binding).await;
    let road = rune_playlist(&binding, "Road").await;
    let i5 = road
        .entries
        .iter()
        .find(|entry| entry.track == "i.5")
        .unwrap()
        .occurrence
        .clone();
    binding
        .rune_playlists
        .remove_entry(&road.id, &i5)
        .await
        .unwrap();
    let summary = synced(&binding).await;
    assert_eq!(summary.unconfirmed_tracks, 0);
    assert_eq!(summary.local_only_removals, 1);
}

#[tokio::test]
async fn a_lost_create_read_empty_at_once_is_neither_made_twice_nor_brought_in() {
    let (apple, _dir, binding) = lost_create().await;
    // Apple made it, lists it, but cannot show its songs yet.
    apple.playlists(vec![playlist("p.mine", "Mine", true)]);
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.mine/tracks",
        Reply::fixture_status(404, "error_not_found.json"),
    );
    apple.children("p.root", vec![playlist("p.mine", "Mine", true)]);
    apple.server.set(
        "POST",
        "/v1/me/library/playlists",
        Reply::json_status(
            201,
            json!({"data": [{"id": "p.mine2", "type": "library-playlists",
                "attributes": {"canEdit": true}}]}),
        ),
    );
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(summary.playlists_created, 0);
    assert_eq!(summary.playlists_pulled, 0);
    assert_eq!(binding.rune_playlists.list().await.unwrap().len(), 1);

    // Once Apple shows them, it is bound.
    apple.tracks(
        "p.mine",
        vec![song("i.1", Some("101")), song("i.6", Some("106"))],
    );
    let summary = synced(&binding).await;
    assert_eq!(summary.playlists_created, 0);
    let playlists = binding.rune_playlists.list().await.unwrap();
    assert_eq!(playlists.len(), 1);
    assert_eq!(playlists[0].imported_from.as_deref(), Some("p.mine"));
}

#[tokio::test]
async fn of_several_answers_to_a_lost_create_the_one_holding_just_its_songs_is_it() {
    let (apple, _dir, binding) = lost_create().await;
    // Apple made p.mine; the user also has a "Mine" of their own holding more.
    apple.playlists(vec![
        playlist("p.mine", "Mine", true),
        playlist("p.own", "Mine", true),
    ]);
    apple.tracks(
        "p.mine",
        vec![song("i.1", Some("101")), song("i.6", Some("106"))],
    );
    apple.tracks(
        "p.own",
        vec![
            song("i.1", Some("101")),
            song("i.6", Some("106")),
            song("i.5", Some("105")),
        ],
    );
    apple.children(
        "p.root",
        vec![
            playlist("p.mine", "Mine", true),
            playlist("p.own", "Mine", true),
        ],
    );
    let summary = synced(&binding).await;
    assert_eq!(summary.playlists_created, 0);
    // The user's own holds a song not asked: it is no answer, and comes in as a playlist of its
    // own at once (R42 review).
    assert_eq!(summary.playlists_pulled, 1);
    let mut bound: Vec<Option<String>> = binding
        .rune_playlists
        .list()
        .await
        .unwrap()
        .iter()
        .map(|playlist| playlist.imported_from.clone())
        .collect();
    bound.sort();
    assert_eq!(bound, [Some("p.mine".to_owned()), Some("p.own".to_owned())]);
    let summary = synced(&binding).await;
    assert_eq!(summary.playlists_pulled, 0);
    assert_eq!(binding.rune_playlists.list().await.unwrap().len(), 2);
}

#[tokio::test]
async fn answers_to_a_lost_create_that_cannot_be_told_apart_wait() {
    let (apple, _dir, binding) = lost_create().await;
    apple.playlists(vec![
        playlist("p.one", "Mine", true),
        playlist("p.two", "Mine", true),
    ]);
    for id in ["p.one", "p.two"] {
        apple.tracks(id, vec![song("i.1", Some("101"))]);
    }
    apple.children(
        "p.root",
        vec![
            playlist("p.one", "Mine", true),
            playlist("p.two", "Mine", true),
        ],
    );
    for _ in 0..2 {
        let summary = synced_but(&binding, &[], &["Mine"]).await;
        assert_eq!(summary.playlists_created, 0);
        assert_eq!(summary.playlists_pulled, 0);
        let playlists = binding.rune_playlists.list().await.unwrap();
        assert_eq!(playlists.len(), 1);
        assert_eq!(playlists[0].imported_from, None);
    }
}

#[tokio::test]
async fn of_a_lost_create_an_answer_read_is_taken_though_another_cannot_be_read() {
    let (apple, _dir, binding) = lost_create().await;
    // One cannot be read yet; the other holds just the songs asked.
    apple.playlists(vec![
        playlist("p.mine", "Mine", true),
        playlist("p.other", "Mine", true),
    ]);
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.mine/tracks",
        Reply::fixture_status(404, "error_not_found.json"),
    );
    apple.tracks(
        "p.other",
        vec![song("i.1", Some("101")), song("i.6", Some("106"))],
    );
    apple.children(
        "p.root",
        vec![
            playlist("p.mine", "Mine", true),
            playlist("p.other", "Mine", true),
        ],
    );
    // The one read that holds just the songs asked is taken; the one that cannot be read is not
    // brought in meanwhile (R44 review).
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(summary.playlists_created, 0);
    assert_eq!(summary.playlists_pulled, 0);
    let playlists = binding.rune_playlists.list().await.unwrap();
    assert_eq!(playlists.len(), 1);
    assert_eq!(playlists[0].imported_from.as_deref(), Some("p.other"));
}

#[tokio::test]
async fn of_answers_to_a_lost_create_holding_just_its_songs_the_first_by_id_is_taken() {
    let (apple, _dir, binding) = lost_create().await;
    apple.playlists(vec![
        playlist("p.two", "Mine", true),
        playlist("p.one", "Mine", true),
    ]);
    for id in ["p.one", "p.two"] {
        apple.tracks(id, vec![song("i.1", Some("101")), song("i.6", Some("106"))]);
    }
    apple.children(
        "p.root",
        vec![
            playlist("p.two", "Mine", true),
            playlist("p.one", "Mine", true),
        ],
    );
    let summary = synced(&binding).await;
    assert_eq!(summary.playlists_created, 0);
    assert_eq!(summary.playlists_pulled, 0);
    let playlists = binding.rune_playlists.list().await.unwrap();
    assert_eq!(playlists.len(), 1);
    assert_eq!(playlists[0].imported_from.as_deref(), Some("p.one"));
    assert!(
        state::read(&binding)
            .await
            .unwrap()
            .unwrap()
            .pending_creates
            .is_empty()
    );
    // The next sync brings the other in as the user's own.
    let summary = synced(&binding).await;
    assert_eq!(summary.playlists_pulled, 1);
    assert_eq!(binding.rune_playlists.list().await.unwrap().len(), 2);
}

#[tokio::test]
async fn a_reset_ends_once_a_sync_went_through_the_likes_though_a_like_failed_to_go() {
    let (apple, _dir, binding) = after_two_syncs().await;
    another_account(&apple, &binding);
    // Apple refuses the like of 105 each time.
    apple.server.set(
        "PUT",
        "/v1/me/ratings/songs/105",
        Reply::fixture_status(500, "error_server.json"),
    );
    let mut since = apple.server.seen().len();
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert!(summary.account_changed);
    assert!(summary.failed_items > 0);
    let writes = apple.writes(&mut since);
    assert!(
        writes
            .iter()
            .any(|(at, _)| at == "PUT /v1/me/ratings/songs/105"),
        "{writes:?}"
    );
    assert!(!state::read(&binding).await.unwrap().unwrap().account_reset);

    // A like Rune removes under this account is removed on Apple; the unlike of 104 made
    // under the account before is not.
    apple.ratings(&[], &[("101", 1), ("104", 1)]);
    apple.accept("DELETE", "/v1/me/ratings/songs/101");
    binding
        .rune_likes
        .set_liked(&["i.1", "catalog:101"], false)
        .await
        .unwrap();
    let (failure, _) = sync(&binding).await;
    assert_eq!(failure, None);
    let writes = apple.writes(&mut since);
    let deletes: Vec<&str> = writes
        .iter()
        .map(|(at, _)| at.as_str())
        .filter(|at| at.starts_with("DELETE"))
        .collect();
    assert_eq!(deletes, ["DELETE /v1/me/ratings/songs/101"], "{writes:?}");
}

#[tokio::test]
async fn a_library_that_reads_empty_deletes_nothing_however_often() {
    let (apple, _dir, binding) = after_two_syncs().await;
    let before = state::read(&binding).await.unwrap().unwrap();
    // Signed in to an account with nothing in it, as far as Apple tells.
    apple.songs(Vec::new());
    apple.playlists(Vec::new());
    apple.children("p.root", Vec::new());
    for id in ["p.road", "p.focus", "p.fav", "p.mine"] {
        apple.server.set(
            "GET",
            &format!("/v1/me/library/playlists/{id}"),
            Reply::fixture_status(404, "error_not_found.json"),
        );
    }
    for _ in 0..2 {
        let (failure, summary) = sync(&binding).await;
        assert_eq!(failure, None);
        assert_eq!(summary.playlists_removed, 0);
        assert_eq!(binding.rune_playlists.list().await.unwrap().len(), 4);
        let state = state::read(&binding).await.unwrap().unwrap();
        assert_eq!(
            state.deleted_apple_playlists,
            before.deleted_apple_playlists
        );
    }
}

#[tokio::test]
async fn a_reset_ends_once_the_likes_were_synced_whole_with_a_base_or_without() {
    let (apple, _dir, binding) = after_two_syncs().await;
    let mut state = state::read(&binding).await.unwrap().unwrap();
    assert!(state.likes.is_some());
    state.account_reset = true;
    state::write(&binding, &state).await.unwrap();
    // A like Rune removed is not removed on Apple while the reset lasts.
    binding
        .rune_likes
        .set_liked(&["i.1", "catalog:101"], false)
        .await
        .unwrap();
    let mut since = apple.server.seen().len();
    synced(&binding).await;
    assert!(apple.writes(&mut since).is_empty());
    assert!(!state::read(&binding).await.unwrap().unwrap().account_reset);

    // Nor does an import note likes while it lasts.
    let reset = SyncState {
        account_reset: true,
        ..SyncState::default()
    };
    state::write(&binding, &reset).await.unwrap();
    note_import(
        &binding,
        &ImportSignIn::of(&binding),
        None,
        Some(&["i.1".to_owned()]),
        None,
    )
    .await;
    assert_eq!(state::read(&binding).await.unwrap().unwrap().likes, None);
}

#[tokio::test]
async fn a_create_waiting_for_its_answer_outlives_a_reset_on_the_account_it_was_asked_of() {
    // Asked of the account signed in now, whose answer is p.gym; or of the account before,
    // which this one cannot hold the answer of: its own "Gym" is another playlist.
    for asked_of_this_one in [true, false] {
        let (apple, _dir, binding) = after_two_syncs().await;
        let before = state::read(&binding).await.unwrap().unwrap().account;
        another_account(&apple, &binding);
        let gym = binding
            .rune_playlists
            .create("Gym", APPLE_MUSIC_PLAYLIST_GROUP)
            .await
            .unwrap();
        binding
            .rune_playlists
            .add(&gym.id, "i.other", about(Some("999")), None)
            .await
            .unwrap();
        let mut state = state::read(&binding).await.unwrap().unwrap();
        state.pending_creates.push(PendingCreate {
            rune_id: gym.id.clone(),
            name: "Gym".into(),
            group: APPLE_MUSIC_PLAYLIST_GROUP.into(),
            tracks: vec!["catalog:999".into()],
            occurrences: Vec::new(),
            before: Vec::new(),
            token_hash: None,
            account: if asked_of_this_one {
                Some(state::AccountMark::of(["i.other"], ["p.theirs"]))
            } else {
                before.clone()
            },
        });
        state::write(&binding, &state).await.unwrap();
        apple.playlists(vec![
            playlist("p.theirs", "Theirs", true),
            playlist("p.gym", "Gym", true),
        ]);
        apple.tracks("p.gym", vec![song("i.other", Some("999"))]);
        apple.children(
            "p.root",
            vec![
                playlist("p.theirs", "Theirs", true),
                playlist("p.gym", "Gym", true),
            ],
        );
        apple.server.set(
            "POST",
            "/v1/me/library/playlists",
            Reply::json_status(
                201,
                json!({"data": [{"id": "p.gym2", "type": "library-playlists",
                    "attributes": {"canEdit": true}}]}),
            ),
        );
        let summary = synced(&binding).await;
        assert!(summary.account_changed);
        let mut gyms: Vec<Option<String>> = binding
            .rune_playlists
            .list()
            .await
            .unwrap()
            .iter()
            .filter(|playlist| playlist.name == "Gym")
            .map(|playlist| playlist.imported_from.clone())
            .collect();
        gyms.sort();
        if asked_of_this_one {
            assert_eq!(summary.playlists_created, 0);
            assert_eq!(gyms, [Some("p.gym".to_owned())]);
        } else {
            assert_eq!(summary.playlists_created, 1);
            assert_eq!(gyms, [Some("p.gym".to_owned()), Some("p.gym2".to_owned())]);
            let made = binding
                .rune_playlists
                .list()
                .await
                .unwrap()
                .iter()
                .find(|playlist| playlist.id == gym.id)
                .unwrap()
                .imported_from
                .clone();
            assert_eq!(made.as_deref(), Some("p.gym2"));
        }
    }
}

#[tokio::test]
async fn a_pending_deletion_whose_rune_playlist_is_gone_waits_no_more() {
    let (_apple, _dir, binding) = after_two_syncs().await;
    let mut state = state::read(&binding).await.unwrap().unwrap();
    state.pending_deletes.insert("p.gone".into());
    state::write(&binding, &state).await.unwrap();
    synced(&binding).await;
    assert!(
        !state::read(&binding)
            .await
            .unwrap()
            .unwrap()
            .pending_deletes
            .contains("p.gone")
    );
}

/// Waits until Apple was asked `METHOD path`.
async fn asked(apple: &Apple, method: &str, path: &str) {
    asked_again(apple, method, path, 0).await;
}

/// Waits until Apple was asked `METHOD path` more than `before` times.
async fn asked_again(apple: &Apple, method: &str, path: &str, before: usize) {
    for _ in 0..500 {
        if apple.server.seen_for(method, path).len() > before {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("Apple was never asked {method} {path}");
}

#[tokio::test]
async fn a_like_kept_on_both_sides_stays_in_rune_once_apple_dislikes_it() {
    let (apple, _dir, binding) = after_two_syncs().await;
    // i.1 was liked on both sides; the user dislikes it on the iPhone.
    apple.ratings(&[("i.1", -1), ("i.2", -1), ("i.3", 1), ("i.5", 1)], &[]);
    let mut since = apple.server.seen().len();
    let summary = synced(&binding).await;
    assert_eq!(
        summary,
        AppleMusicSyncSummary {
            unsynced_tracks: 1,
            local_only_likes: 1,
            ..AppleMusicSyncSummary::default()
        }
    );
    assert!(liked(&binding, &["i.1", "catalog:101"]).await);
    assert_eq!(apple.writes(&mut since), Vec::new());
    // Told of once, and left alone after.
    assert_eq!(synced(&binding).await, told_each_time());
    assert!(liked(&binding, &["i.1", "catalog:101"]).await);
}

#[tokio::test]
async fn the_likes_wait_while_the_library_songs_alone_read_empty() {
    let (apple, _dir, binding) = after_two_syncs().await;
    let before = state::read(&binding).await.unwrap().unwrap();
    // The playlists are listed, and are there, but the songs read empty, and the playlists
    // too, for a while: no library song is known, so only catalog ratings could be read.
    apple.songs(Vec::new());
    for id in ["p.road", "p.focus", "p.fav", "p.mine"] {
        apple.tracks(id, Vec::new());
        apple.server.set(
            "GET",
            &format!("/v1/me/library/playlists/{id}"),
            data(vec![playlist(id, "", true)]),
        );
    }
    let mut since = apple.server.seen().len();
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(summary.failed_items, 1, "{summary:?}");
    assert_eq!(summary.unlikes_pulled, 0);
    assert!(liked(&binding, &["i.1", "catalog:101"]).await);
    assert!(liked(&binding, &["i.5", "catalog:105"]).await);
    assert_eq!(apple.writes(&mut since), Vec::new());
    let after = state::read(&binding).await.unwrap().unwrap();
    assert_eq!(after.likes, before.likes);
    assert_eq!(after.account, before.account);
}

#[tokio::test]
async fn a_playlist_read_empty_twice_is_emptied_only_while_apple_answers_it_is_there() {
    let (apple, _dir, binding) = after_two_syncs().await;
    apple.tracks("p.road", Vec::new());
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.road",
        data(vec![playlist("p.road", "Road", true)]),
    );
    assert_eq!(synced(&binding).await, told_each_time());
    // Read empty again, while Apple lists it and answers 404 for it: nothing is emptied.
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.road",
        Reply::fixture_status(404, "error_not_found.json"),
    );
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(summary.failed_items, 1);
    assert_eq!(summary.tracks_removed, 0);
    assert_eq!(rune_playlist(&binding, "Road").await.entries.len(), 3);
    // Answered as there again: emptied.
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.road",
        data(vec![playlist("p.road", "Road", true)]),
    );
    assert_eq!(synced(&binding).await.tracks_removed, 3);
}

#[tokio::test]
async fn a_lost_create_waits_until_apple_lists_its_answer() {
    let (apple, _dir, binding) = lost_create().await;
    // Apple does not list what it made for a while: nothing is asked of Apple again.
    apple.server.set(
        "POST",
        "/v1/me/library/playlists",
        Reply::json_status(
            201,
            json!({"data": [{"id": "p.mine2", "type": "library-playlists",
                "attributes": {"canEdit": true}}]}),
        ),
    );
    let mut since = apple.server.seen().len();
    for _ in 0..3 {
        let (failure, summary) = sync(&binding).await;
        assert_eq!(failure, None);
        assert_eq!(summary.waiting_playlists, ["Mine"]);
        assert_eq!(summary.playlists_created, 0);
    }
    assert_eq!(apple.writes(&mut since), Vec::new());
    // Then it lists it: Rune's playlist is bound to it.
    apple.playlists(vec![playlist("p.mine", "Mine", true)]);
    apple.tracks(
        "p.mine",
        vec![song("i.1", Some("101")), song("i.6", Some("106"))],
    );
    apple.children("p.root", vec![playlist("p.mine", "Mine", true)]);
    let summary = synced(&binding).await;
    assert_eq!(summary.playlists_created, 0);
    assert_eq!(apple.writes(&mut since), Vec::new());
    assert_eq!(
        rune_playlist(&binding, "Mine")
            .await
            .imported_from
            .as_deref(),
        Some("p.mine")
    );
}

#[tokio::test]
async fn a_lost_create_is_not_bound_to_a_playlist_there_was_before_it_was_asked() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101")), song("i.6", Some("106"))]);
    // The user's own "Mine" holding i.1, which cannot be read at the first sync.
    apple.playlists(vec![playlist("p.theirs", "Mine", true)]);
    apple.children("p.root", vec![playlist("p.theirs", "Mine", true)]);
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.theirs/tracks",
        Reply::fixture_status(500, "error_server.json"),
    );
    let (_dir, binding) = signed_in(&apple);
    let mine = binding
        .rune_playlists
        .create("Mine", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    for (track, catalog) in [("i.1", "101"), ("i.6", "106")] {
        binding
            .rune_playlists
            .add(&mine.id, track, about(Some(catalog)), None)
            .await
            .unwrap();
    }
    apple.server.set(
        "POST",
        "/v1/me/library/playlists",
        Reply::fixture_status(500, "error_server.json"),
    );
    let (failure, _) = sync(&binding).await;
    assert_eq!(failure, None);
    // Apple made nothing; the user's own one reads now.
    apple.tracks("p.theirs", vec![song("i.1", Some("101"))]);
    let (failure, _) = sync(&binding).await;
    assert_eq!(failure, None);
    let bound = |playlists: &[StoredPlaylist]| -> Option<String> {
        playlists
            .iter()
            .find(|playlist| playlist.id == mine.id)
            .unwrap()
            .imported_from
            .clone()
    };
    let playlists = binding.rune_playlists.list().await.unwrap();
    assert_eq!(bound(&playlists), None);
    // The user's own one comes in as a playlist of its own.
    assert!(
        playlists
            .iter()
            .any(|playlist| playlist.imported_from.as_deref() == Some("p.theirs"))
    );
}

#[tokio::test]
async fn a_playlist_made_while_the_sign_in_changes_is_not_bound() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    let (_dir, binding) = signed_in(&apple);
    let mine = binding
        .rune_playlists
        .create("Mine", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    binding
        .rune_playlists
        .add(&mine.id, "i.1", about(Some("101")), None)
        .await
        .unwrap();
    apple.makes_playlist("p.mine");
    apple.server.delay(
        "POST",
        "/v1/me/library/playlists",
        Duration::from_millis(600),
    );
    let running = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move { sync(&binding).await }
    });
    // Apple makes it, under the account signed in when it was asked.
    asked(&apple, "POST", "/v1/me/library/playlists").await;
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "another-user-token").unwrap());
    let (failure, _) = running.await.unwrap();
    assert_eq!(failure, Some(AppleMusicSyncFailure::Interrupted));
    assert_eq!(rune_playlist(&binding, "Mine").await.imported_from, None);
    let state = state::read(&binding).await.unwrap().unwrap();
    assert_eq!(state.pending_creates.len(), 1);
}

#[tokio::test]
async fn a_like_changed_in_rune_while_the_ratings_are_read_is_kept() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.ratings(&[("i.1", 1)], &[]);
    let (_dir, binding) = signed_in(&apple);
    apple.server.delay(
        "GET",
        "/v1/me/ratings/library-songs",
        Duration::from_millis(600),
    );
    let running = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move { sync(&binding).await }
    });
    // While the ratings are read, the user unlikes the song in Rune.
    asked(&apple, "GET", "/v1/me/ratings/library-songs").await;
    binding.rune_likes.set_liked(&["i.1"], false).await.unwrap();
    let (failure, summary) = running.await.unwrap();
    assert_eq!(failure, None);
    assert_eq!(summary.likes_pulled, 0);
    assert_eq!(summary.failed_items, 1);
    assert!(!liked(&binding, &["i.1", "catalog:101"]).await);

    // The next sync joins the sides again, where Rune wins.
    apple
        .server
        .delay("GET", "/v1/me/ratings/library-songs", Duration::ZERO);
    apple.accept("DELETE", "/v1/me/ratings/library-songs/i.1");
    let mut since = apple.server.seen().len();
    synced(&binding).await;
    assert_eq!(
        apple.writes(&mut since),
        [write(
            "DELETE /v1/me/ratings/library-songs/i.1",
            Value::Null
        )]
    );
    assert!(!liked(&binding, &["i.1", "catalog:101"]).await);
}

#[tokio::test]
async fn the_base_an_import_keeps_is_what_it_brought_in() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101")), song("i.2", Some("102"))]);
    apple.playlists(vec![playlist("p.road", "Road", true)]);
    apple.tracks("p.road", vec![song("i.1", Some("101"))]);
    apple.children("p.root", vec![playlist("p.road", "Road", true)]);
    let (_dir, binding) = signed_in(&apple);
    // The likes are read slowly; the user adds a song to Road meanwhile.
    apple.server.delay(
        "GET",
        "/v1/me/ratings/library-songs",
        Duration::from_millis(600),
    );
    let importing = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move { apple_music_import::import(&binding).await }
    });
    asked(&apple, "GET", "/v1/me/ratings/library-songs").await;
    let road = rune_playlist(&binding, "Road").await;
    binding
        .rune_playlists
        .add(&road.id, "i.2", about(Some("102")), None)
        .await
        .unwrap();
    importing.await.unwrap();

    apple
        .server
        .delay("GET", "/v1/me/ratings/library-songs", Duration::ZERO);
    apple.accept("POST", "/v1/me/library/playlists/p.road/tracks");
    let mut since = apple.server.seen().len();
    let summary = synced(&binding).await;
    assert_eq!(
        tracks_of(&rune_playlist(&binding, "Road").await),
        ["i.1", "i.2"]
    );
    assert_eq!(summary.tracks_removed, 0);
    assert_eq!(summary.tracks_pushed, 1);
    let writes: Vec<String> = apple
        .writes(&mut since)
        .into_iter()
        .map(|(at, _)| at)
        .collect();
    assert_eq!(writes, ["POST /v1/me/library/playlists/p.road/tracks"]);
}

#[tokio::test]
async fn a_reset_lasts_while_a_like_changed_meanwhile_left_the_likes_unnoted() {
    let (apple, _dir, binding) = after_two_syncs().await;
    another_account(&apple, &binding);
    // The new account likes its i.other too, which Rune never heard of.
    apple.ratings(&[("i.other", 1)], &[("104", 1)]);
    let path = "/v1/me/ratings/library-songs";
    let before = apple.server.seen_for("GET", path).len();
    apple.server.delay("GET", path, Duration::from_millis(600));
    let running = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move { sync(&binding).await }
    });
    // While the ratings are read, the user unlikes i.other in Rune.
    asked_again(&apple, "GET", path, before).await;
    binding
        .rune_likes
        .set_liked(&["i.other"], false)
        .await
        .unwrap();
    let (failure, summary) = running.await.unwrap();
    assert_eq!(failure, None);
    assert!(summary.account_changed);
    let state = state::read(&binding).await.unwrap().unwrap();
    assert_eq!(state.likes, None);
    assert!(state.account_reset);

    // The next sync unlikes nothing on the new account: neither 104, unliked in Rune under the
    // account before, nor i.other.
    apple.server.delay("GET", path, Duration::ZERO);
    let mut since = apple.server.seen().len();
    let (failure, _) = sync(&binding).await;
    assert_eq!(failure, None);
    let writes = apple.writes(&mut since);
    assert!(
        !writes.iter().any(|(at, _)| at.starts_with("DELETE")),
        "{writes:?}"
    );
}

#[tokio::test]
async fn nothing_is_written_to_apple_while_the_library_songs_alone_read_empty() {
    let (apple, _dir, binding) = after_two_syncs().await;
    let before = state::read(&binding).await.unwrap().unwrap();
    // Rune adds i.5 to Road, and makes a playlist of its own.
    let road = rune_playlist(&binding, "Road").await;
    binding
        .rune_playlists
        .add(&road.id, "i.5", about(Some("105")), None)
        .await
        .unwrap();
    let new = binding
        .rune_playlists
        .create("New", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    binding
        .rune_playlists
        .add(&new.id, "i.1", about(Some("101")), None)
        .await
        .unwrap();
    // The library's own list reads empty; the playlists read as they are.
    apple.songs(Vec::new());
    let mut since = apple.server.seen().len();
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(summary.failed_items, 1, "{summary:?}");
    assert_eq!(apple.writes(&mut since), Vec::new());
    let after = state::read(&binding).await.unwrap().unwrap();
    assert_eq!(after.likes, before.likes);
    assert_eq!(after.account, before.account);

    // Read again: what Rune added goes to Apple.
    apple.songs(vec![
        song("i.1", Some("101")),
        song("i.2", Some("102")),
        song("i.3", None),
        song("i.5", Some("105")),
    ]);
    apple.accept("POST", "/v1/me/library/playlists/p.road/tracks");
    apple.server.set(
        "POST",
        "/v1/me/library/playlists",
        Reply::json_status(
            201,
            json!({"data": [{"id": "p.new", "type": "library-playlists",
                "attributes": {"canEdit": true}}]}),
        ),
    );
    let summary = synced(&binding).await;
    assert_eq!(summary.playlists_created, 1);
    let writes: Vec<String> = apple
        .writes(&mut since)
        .into_iter()
        .map(|(at, _)| at)
        .collect();
    assert!(
        writes.contains(&"POST /v1/me/library/playlists/p.road/tracks".to_owned()),
        "{writes:?}"
    );
}

#[tokio::test]
async fn a_library_whose_songs_read_empty_twice_is_believed_empty() {
    let (apple, _dir, binding) = after_two_syncs().await;
    apple.songs(Vec::new());
    let (_, summary) = sync(&binding).await;
    assert_eq!(summary.failed_items, 1);
    assert!(
        state::read(&binding)
            .await
            .unwrap()
            .unwrap()
            .library_read_empty
    );
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(summary.failed_items, 0, "{summary:?}");
    let state = state::read(&binding).await.unwrap().unwrap();
    assert!(!state.library_songs);
    assert!(!state.library_read_empty);
}

#[tokio::test]
async fn songs_read_empty_beside_a_first_playlist_are_not_taken_for_another_account() {
    // A library of songs alone, whose mark names no playlist.
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.ratings(&[("i.1", 1)], &[]);
    let (_dir, binding) = signed_in(&apple);
    synced(&binding).await;
    let before = state::read(&binding).await.unwrap().unwrap();
    assert!(before.likes.is_some());
    // The user makes a first playlist on the iPhone; the songs read empty for a while.
    apple.songs(Vec::new());
    apple.playlists(vec![playlist("p.new", "New", true)]);
    apple.tracks("p.new", Vec::new());
    apple.children("p.root", vec![playlist("p.new", "New", true)]);
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert!(!summary.account_changed);
    assert_eq!(summary.failed_items, 1, "{summary:?}");
    let after = state::read(&binding).await.unwrap().unwrap();
    assert_eq!(after.likes, before.likes);
    assert_eq!(after.account, before.account);
}

#[tokio::test]
async fn a_lost_create_is_kept_while_the_songs_read_empty() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    let (_dir, binding) = signed_in(&apple);
    synced(&binding).await;
    let mine = binding
        .rune_playlists
        .create("Mine", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    binding
        .rune_playlists
        .add(&mine.id, "i.1", about(Some("101")), None)
        .await
        .unwrap();
    // Apple makes it, and the answer is lost; the request is marked with songs alone.
    apple.server.set(
        "POST",
        "/v1/me/library/playlists",
        Reply::fixture_status(500, "error_server.json"),
    );
    let (failure, _) = sync(&binding).await;
    assert_eq!(failure, None);
    // Then the songs read empty, and Apple lists what it made without its songs yet.
    apple.songs(Vec::new());
    apple.playlists(vec![playlist("p.mine", "Mine", true)]);
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.mine/tracks",
        Reply::fixture_status(404, "error_not_found.json"),
    );
    apple.children("p.root", vec![playlist("p.mine", "Mine", true)]);
    apple.server.set(
        "POST",
        "/v1/me/library/playlists",
        Reply::json_status(
            201,
            json!({"data": [{"id": "p.mine2", "type": "library-playlists",
                "attributes": {"canEdit": true}}]}),
        ),
    );
    let mut since = apple.server.seen().len();
    let (failure, _) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(apple.writes(&mut since), Vec::new());
    assert_eq!(
        state::read(&binding)
            .await
            .unwrap()
            .unwrap()
            .pending_creates
            .len(),
        1
    );
    // Nor is what Apple made brought in as a playlist of its own.
    assert_eq!(binding.rune_playlists.list().await.unwrap().len(), 1);
}

#[tokio::test]
async fn an_import_stopped_while_the_likes_come_in_keeps_the_base_of_its_playlists() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.playlists(vec![playlist("p.road", "Road", true)]);
    apple.tracks("p.road", vec![song("i.1", Some("101"))]);
    let (_dir, binding) = signed_in(&apple);
    apple.server.delay(
        "GET",
        "/v1/me/ratings/library-songs",
        Duration::from_millis(600),
    );
    let importing = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move { apple_music_import::import(&binding).await }
    });
    asked(&apple, "GET", "/v1/me/ratings/library-songs").await;
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "another-user-token").unwrap());
    importing.await.unwrap();
    let bound: Option<Vec<String>> = state::read(&binding).await.unwrap().map(|state| {
        state
            .playlists
            .iter()
            .map(|base| base.apple_id.clone())
            .collect()
    });
    assert_eq!(bound, Some(vec!["p.road".to_owned()]));
}

#[tokio::test]
async fn the_holding_playlist_read_empty_is_appended_to_only_when_read_empty_again() {
    let (apple, _dir, binding) = after_two_syncs().await;
    apple.tracks("p.hold", Vec::new());
    apple.accept("POST", "/v1/me/library/playlists/p.hold/tracks");
    let mut since = apple.server.seen().len();
    assert_eq!(synced(&binding).await, told_each_time());
    assert_eq!(apple.writes(&mut since), Vec::new());
    // Read empty again: the user emptied it, and the songs of the mixes go to it again.
    let summary = synced(&binding).await;
    assert_eq!(summary.holding_tracks_pushed, 1);
    let writes: Vec<String> = apple
        .writes(&mut since)
        .into_iter()
        .map(|(at, _)| at)
        .collect();
    assert_eq!(writes, ["POST /v1/me/library/playlists/p.hold/tracks"]);
}

/// A library of the song i.1 alone, and of no playlist, whose first sync made Rune's "Mine" on
/// Apple as p.mine: the mark of that sync names no playlist.
async fn songs_alone_with_a_playlist_made() -> (Apple, TempDir, Arc<AppleMusicBinding>) {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    let (dir, binding) = signed_in(&apple);
    let mine = binding
        .rune_playlists
        .create("Mine", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    binding
        .rune_playlists
        .add(&mine.id, "i.1", about(Some("101")), None)
        .await
        .unwrap();
    apple.server.set(
        "POST",
        "/v1/me/library/playlists",
        Reply::json_status(
            201,
            json!({"data": [{"id": "p.mine", "type": "library-playlists",
                "attributes": {"canEdit": true}}]}),
        ),
    );
    synced(&binding).await;
    let state = state::read(&binding).await.unwrap().unwrap();
    assert!(state.account.unwrap().playlists.is_empty());
    assert_eq!(
        rune_playlist(&binding, "Mine")
            .await
            .imported_from
            .as_deref(),
        Some("p.mine")
    );
    (apple, dir, binding)
}

#[tokio::test]
async fn another_account_of_playlists_alone_is_told_by_the_playlists_a_sync_made() {
    let (apple, _dir, binding) = songs_alone_with_a_playlist_made().await;
    // Signed in to another account: no library song, a playlist of catalog songs alone.
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-of-b").unwrap());
    apple.songs(Vec::new());
    apple.playlists(vec![playlist("p.b", "Theirs", false)]);
    apple.tracks("p.b", vec![song("a.700", Some("700"))]);
    apple.children("p.root", vec![playlist("p.b", "Theirs", false)]);
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.mine",
        Reply::fixture_status(404, "error_not_found.json"),
    );
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert!(summary.account_changed, "{summary:?}");
    // However often it syncs, Rune's playlist stays.
    let _ = sync(&binding).await;
    let _ = sync(&binding).await;
    rune_playlist(&binding, "Mine").await;
}

#[tokio::test]
async fn songs_read_empty_beside_a_bound_playlist_listed_are_not_taken_for_another_account() {
    let (apple, _dir, binding) = songs_alone_with_a_playlist_made().await;
    // The songs read empty; p.mine is listed, holding a library song the mark does not name.
    apple.songs(Vec::new());
    apple.playlists(vec![playlist("p.mine", "Mine", true)]);
    apple.tracks(
        "p.mine",
        vec![song("i.1", Some("101")), song("i.9", Some("109"))],
    );
    apple.children("p.root", vec![playlist("p.mine", "Mine", true)]);
    let mut state = state::read(&binding).await.unwrap().unwrap();
    // The mark names a song the playlist does not hold.
    state.account = Some(state::AccountMark::of(["i.0"], []));
    state::write(&binding, &state).await.unwrap();
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert!(!summary.account_changed, "{summary:?}");
    assert!(!state::read(&binding).await.unwrap().unwrap().account_reset);
}

#[tokio::test]
async fn nothing_is_written_to_apple_while_the_whole_library_reads_empty() {
    let (apple, _dir, binding) = after_two_syncs().await;
    // A new playlist of a library song, in a folder; and one asked of Apple before, waited for.
    let new = binding.rune_playlists.create("New", "Work").await.unwrap();
    binding
        .rune_playlists
        .add(&new.id, "i.3", about(None), None)
        .await
        .unwrap();
    let lost = binding
        .rune_playlists
        .create("Lost", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    let mut state = state::read(&binding).await.unwrap().unwrap();
    state.pending_creates.push(PendingCreate {
        rune_id: lost.id.clone(),
        name: "Lost".into(),
        group: APPLE_MUSIC_PLAYLIST_GROUP.into(),
        tracks: Vec::new(),
        occurrences: Vec::new(),
        before: Vec::new(),
        token_hash: None,
        account: state.account.clone(),
    });
    state::write(&binding, &state).await.unwrap();
    apple.songs(Vec::new());
    apple.playlists(Vec::new());
    apple.children("p.root", Vec::new());
    let mut since = apple.server.seen().len();
    let (failure, _) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(apple.writes(&mut since), Vec::new());
    let state = state::read(&binding).await.unwrap().unwrap();
    assert_eq!(state.pending_creates.len(), 1);
}

#[tokio::test]
async fn the_first_sync_after_an_import_waits_while_the_songs_read_empty() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.ratings(&[("i.1", 1)], &[]);
    let (_dir, binding) = signed_in(&apple);
    apple_music_import::import(&binding).await;
    let state = state::read(&binding).await.unwrap().unwrap();
    assert!(state.library_songs);
    assert!(liked(&binding, &["i.1", "catalog:101"]).await);
    apple.songs(Vec::new());
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(summary.failed_items, 1, "{summary:?}");
    assert!(liked(&binding, &["i.1", "catalog:101"]).await);
}

#[tokio::test]
async fn signing_in_again_to_the_account_before_is_told_as_another() {
    let (apple, _dir, binding) = after_two_syncs().await;
    // B, which keeps A's imported playlists as deleted in Rune.
    another_account(&apple, &binding);
    apple.ratings(&[("i.other", 1)], &[("104", 1)]);
    let summary = synced(&binding).await;
    assert!(summary.account_changed);
    synced(&binding).await;
    let state = state::read(&binding).await.unwrap().unwrap();
    assert!(state.deleted_apple_playlists.contains("p.road"));
    assert!(liked(&binding, &["i.other", "catalog:999"]).await);
    // Back to A, which lists no playlist of B's.
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, USER_TOKEN).unwrap());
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
    apple.children(
        "p.root",
        vec![
            folder("f.work", "Work"),
            playlist("p.road", "Road", true),
            playlist("p.fav", "Favorite Songs", false),
        ],
    );
    apple.ratings(&[("i.1", 1), ("i.2", -1), ("i.5", 1)], &[("104", 1)]);
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.theirs",
        Reply::fixture_status(404, "error_not_found.json"),
    );
    let mut since = apple.server.seen().len();
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert!(summary.account_changed, "{summary:?}");
    let _ = sync(&binding).await;
    let writes = apple.writes(&mut since);
    assert!(
        !writes.iter().any(|(at, _)| at.starts_with("DELETE")),
        "{writes:?}"
    );
    // B's playlist and like stay in Rune.
    rune_playlist(&binding, "Theirs").await;
    assert!(liked(&binding, &["i.other", "catalog:999"]).await);
}

#[tokio::test]
async fn a_lost_create_of_another_account_is_not_bound_by_the_holding_playlist_of_this_one() {
    let apple = Apple::start().await;
    let (_dir, binding) = signed_in(&apple);
    let mine = binding
        .rune_playlists
        .create("Mine", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    binding
        .rune_playlists
        .add(&mine.id, "catalog:700", about(None), None)
        .await
        .unwrap();
    // Asked of A, which held i.a1 and p.a1, without an answer, before any base was noted.
    let state = SyncState {
        pending_creates: vec![PendingCreate {
            rune_id: mine.id.clone(),
            name: "Mine".into(),
            group: APPLE_MUSIC_PLAYLIST_GROUP.into(),
            tracks: vec!["catalog:700".into()],
            occurrences: Vec::new(),
            before: Vec::new(),
            token_hash: None,
            account: Some(state::AccountMark::of(["i.a1"], ["p.a1"])),
        }],
        ..SyncState::default()
    };
    state::write(&binding, &state).await.unwrap();
    // B holds no library song, its own "Mine" of the same song, and a playlist of mixes.
    let holding = json!({"id": "p.holdb", "type": "library-playlists", "attributes": {
        "name": HOLDING_PLAYLIST_NAME, "canEdit": true, "hasCatalog": false,
        "description": {"standard": HOLDING_PLAYLIST_DESCRIPTION}}});
    apple.playlists(vec![playlist("p.b1", "Mine", true), holding]);
    apple.tracks("p.b1", vec![song("a.700", Some("700"))]);
    apple.children("p.root", vec![playlist("p.b1", "Mine", true)]);
    apple.server.set(
        "POST",
        "/v1/me/library/playlists",
        Reply::json_status(
            201,
            json!({"data": [{"id": "p.mine2", "type": "library-playlists",
                "attributes": {"canEdit": true}}]}),
        ),
    );
    let (failure, _) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(
        binding
            .rune_playlists
            .list()
            .await
            .unwrap()
            .iter()
            .find(|playlist| playlist.id == mine.id)
            .unwrap()
            .imported_from
            .as_deref(),
        Some("p.mine2")
    );
}

/// Keeps `state` as the sync state, as written.
async fn put_state(binding: &AppleMusicBinding, state: Value) {
    binding
        .rune_playlists
        .write_sync_state(serde_json::to_vec(&state).unwrap())
        .await
        .unwrap();
}

/// The sync state as kept, as written.
async fn kept_state(binding: &AppleMusicBinding) -> Value {
    serde_json::from_slice(&binding.rune_playlists.sync_state().await.unwrap().unwrap()).unwrap()
}

#[tokio::test]
async fn a_sync_state_that_cannot_be_used_stops_the_import_and_the_sync() {
    for kept in [b"{ not json".to_vec(), br#"{"format": 99}"#.to_vec()] {
        let apple = Apple::start().await;
        apple.songs(vec![song("i.1", Some("101"))]);
        apple.playlists(vec![playlist("p.road", "Road", true)]);
        apple.tracks("p.road", vec![song("i.1", Some("101"))]);
        let (_dir, binding) = signed_in(&apple);
        binding
            .rune_playlists
            .write_sync_state(kept.clone())
            .await
            .unwrap();
        apple_music_import::import(&binding).await;
        assert!(binding.rune_playlists.list().await.unwrap().is_empty());
        assert!(!binding.rune_playlists.imported().await);

        let mut since = apple.server.seen().len();
        let (failure, _) = sync(&binding).await;
        assert_eq!(
            failure,
            Some(AppleMusicSyncFailure::LocalRecordsUnavailable)
        );
        assert_eq!(apple.writes(&mut since), Vec::new());
        assert!(binding.rune_playlists.list().await.unwrap().is_empty());
        assert_eq!(
            binding.rune_playlists.sync_state().await.unwrap(),
            Some(kept)
        );
    }
}

#[tokio::test]
async fn each_playlist_an_import_makes_is_noted_before_it_is_made() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.playlists(vec![playlist("p.road", "Road", true)]);
    apple.tracks("p.road", vec![song("i.1", Some("101"))]);
    let (_dir, binding) = signed_in(&apple);
    apple_music_import::import(&binding).await;
    let road = rune_playlist(&binding, "Road").await;
    let state = kept_state(&binding).await;
    let base = &state["playlists"][0];
    assert_eq!(base["rune_id"], json!(road.id));
    // Noted as made once it was (see `confirm_import`).
    assert_eq!(base["pending_import"], Value::Null);
}

#[tokio::test]
async fn a_playlist_an_import_noted_but_did_not_make_comes_in_and_is_not_taken_for_deleted() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.playlists(vec![playlist("p.road", "Road", true)]);
    apple.tracks("p.road", vec![song("i.1", Some("101"))]);
    apple.children("p.root", vec![playlist("p.road", "Road", true)]);
    let (_dir, binding) = signed_in(&apple);
    put_state(
        &binding,
        json!({"format": 1, "playlists": [{
            "apple_id": "p.road", "rune_id": "r.never", "name": "Road",
            "group": APPLE_MUSIC_PLAYLIST_GROUP, "rune_name": "Road",
            "rune_group": APPLE_MUSIC_PLAYLIST_GROUP, "can_edit": true,
            "apple_tracks": ["catalog:101"], "rune_tracks": ["catalog:101"],
            "pending_import": true}]}),
    )
    .await;
    let summary = synced(&binding).await;
    assert_eq!(summary.local_only_deleted_playlists, 0);
    assert_eq!(
        rune_playlist(&binding, "Road")
            .await
            .imported_from
            .as_deref(),
        Some("p.road")
    );
}

#[tokio::test]
async fn an_import_leaves_alone_only_what_may_answer_a_lost_create() {
    let apple = Apple::start().await;
    // "Mine" asked of Apple without an answer; p.old, of the same name, was there before.
    apple.playlists(vec![
        playlist("p.old", "Mine", true),
        playlist("p.new", "Mine", true),
        playlist("p.other", "Other", true),
    ]);
    for id in ["p.old", "p.new", "p.other"] {
        apple.tracks(id, Vec::new());
    }
    let (_dir, binding) = signed_in(&apple);
    put_state(
        &binding,
        json!({"format": 1, "pending_creates": [{
            "rune_id": "r.mine", "name": "Mine", "group": APPLE_MUSIC_PLAYLIST_GROUP,
            "tracks": [], "before": ["p.old"]}]}),
    )
    .await;
    apple_music_import::import(&binding).await;
    let mut imported: Vec<String> = binding
        .rune_playlists
        .list()
        .await
        .unwrap()
        .iter()
        .filter_map(|playlist| playlist.imported_from.clone())
        .collect();
    imported.sort();
    assert_eq!(imported, ["p.old", "p.other"]);
}

#[tokio::test]
async fn a_lost_create_waits_while_the_folders_cannot_be_read() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.children("p.root", vec![folder("f.work", "Work")]);
    apple.children("f.work", Vec::new());
    let (_dir, binding) = signed_in(&apple);
    let mine = binding.rune_playlists.create("Mine", "Work").await.unwrap();
    binding
        .rune_playlists
        .add(&mine.id, "i.1", about(Some("101")), None)
        .await
        .unwrap();
    apple.server.set(
        "POST",
        "/v1/me/library/playlists",
        Reply::fixture_status(500, "error_server.json"),
    );
    let _ = sync(&binding).await;
    // Apple lists what it made, in Work, but the folders cannot be read.
    apple.playlists(vec![playlist("p.mine", "Mine", true)]);
    apple.tracks("p.mine", vec![song("i.1", Some("101"))]);
    apple.server.set(
        "GET",
        "/v1/me/library/playlist-folders",
        Reply::fixture_status(500, "error_server.json"),
    );
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(summary.playlists_pulled, 0);
    assert_eq!(binding.rune_playlists.list().await.unwrap().len(), 1);
    // Once they can, it is bound.
    apple.server.set(
        "GET",
        "/v1/me/library/playlist-folders",
        data(vec![folder("p.root", "")]),
    );
    apple.children("f.work", vec![playlist("p.mine", "Mine", true)]);
    let summary = synced(&binding).await;
    assert_eq!(summary.playlists_pulled, 0);
    assert_eq!(
        rune_playlist(&binding, "Mine")
            .await
            .imported_from
            .as_deref(),
        Some("p.mine")
    );
}

/// Apple made the playlist asked with i.1 and i.6, and shows one of them alone: whether it does
/// not show the other yet, or the user made a playlist of their own of the name, cannot be told,
/// so it is not bound, nor brought in, and the request waits (R43 review). Once Apple shows the
/// songs asked, it is bound, and nothing changes.
#[tokio::test]
async fn a_lost_create_bound_at_last_merges_from_what_was_asked() {
    for shown in [("i.6", "106"), ("i.1", "101")] {
        let (apple, _dir, binding) = lost_create().await;
        apple.playlists(vec![playlist("p.mine", "Mine", true)]);
        apple.tracks("p.mine", vec![song(shown.0, Some(shown.1))]);
        apple.children("p.root", vec![playlist("p.mine", "Mine", true)]);
        let mut since = apple.server.seen().len();
        for _ in 0..2 {
            let summary = synced_but(&binding, &[], &["Mine"]).await;
            assert_eq!(summary.playlists_pulled, 0, "{shown:?}");
            let playlists = binding.rune_playlists.list().await.unwrap();
            assert_eq!(playlists.len(), 1, "{shown:?}");
            assert_eq!(playlists[0].imported_from, None, "{shown:?}");
            assert_eq!(tracks_of(&playlists[0]), ["i.1", "i.6"], "{shown:?}");
        }
        apple.tracks(
            "p.mine",
            vec![song("i.1", Some("101")), song("i.6", Some("106"))],
        );
        for _ in 0..2 {
            let summary = synced(&binding).await;
            assert_eq!(summary.unconfirmed_tracks, 0, "{shown:?}");
            let mine = rune_playlist(&binding, "Mine").await;
            assert_eq!(mine.imported_from.as_deref(), Some("p.mine"), "{shown:?}");
            assert_eq!(tracks_of(&mine), ["i.1", "i.6"], "{shown:?}");
        }
        assert_eq!(apple.writes(&mut since), Vec::new(), "{shown:?}");
    }
}

/// R43 review: a request asked `a b a`, and Apple shows `b a` of it a while. It waits, and no
/// entry is taken for one Apple shows: once Apple shows all, each entry stays, in its place.
#[tokio::test]
async fn a_lost_create_of_two_copies_of_a_song_waits_for_both() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101")), song("i.6", Some("106"))]);
    let (_dir, binding) = signed_in(&apple);
    let mine = binding
        .rune_playlists
        .create("Mine", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    for (track, catalog) in [("i.1", "101"), ("i.6", "106"), ("i.1", "101")] {
        binding
            .rune_playlists
            .add(&mine.id, track, about(Some(catalog)), None)
            .await
            .unwrap();
    }
    apple.server.set(
        "POST",
        "/v1/me/library/playlists",
        Reply::fixture_status(500, "error_server.json"),
    );
    let (failure, _) = sync(&binding).await;
    assert_eq!(failure, None);
    let entries: Vec<String> = rune_playlist(&binding, "Mine")
        .await
        .entries
        .iter()
        .map(|entry| entry.occurrence.clone())
        .collect();
    let in_rune = |playlist: &StoredPlaylist| {
        playlist
            .entries
            .iter()
            .map(|entry| entry.occurrence.clone())
            .collect::<Vec<_>>()
    };
    apple.playlists(vec![playlist("p.mine", "Mine", true)]);
    apple.children("p.root", vec![playlist("p.mine", "Mine", true)]);
    apple.tracks(
        "p.mine",
        vec![song("i.6", Some("106")), song("i.1", Some("101"))],
    );
    let mut since = apple.server.seen().len();
    synced_but(&binding, &[], &["Mine"]).await;
    let mine = rune_playlist(&binding, "Mine").await;
    assert_eq!(mine.imported_from, None);
    assert_eq!(in_rune(&mine), entries);
    // The user removes the copy of i.1 Apple shows: still not all that was asked.
    apple.tracks("p.mine", vec![song("i.6", Some("106"))]);
    synced_but(&binding, &[], &["Mine"]).await;
    assert_eq!(in_rune(&rune_playlist(&binding, "Mine").await), entries);
    // Apple shows all that was asked: it is bound, and each entry stays in its place.
    apple.tracks(
        "p.mine",
        vec![
            song("i.1", Some("101")),
            song("i.6", Some("106")),
            song("i.1", Some("101")),
        ],
    );
    for _ in 0..2 {
        synced(&binding).await;
        let mine = rune_playlist(&binding, "Mine").await;
        assert_eq!(mine.imported_from.as_deref(), Some("p.mine"));
        assert_eq!(in_rune(&mine), entries);
        assert_eq!(tracks_of(&mine), ["i.1", "i.6", "i.1"]);
    }
    let state = state::read(&binding).await.unwrap().unwrap();
    assert!(state.playlists[0].appended.is_empty());
    assert_eq!(state.playlists[0].rune_occurrences, entries);
    assert_eq!(apple.writes(&mut since), Vec::new());
}

#[tokio::test]
async fn a_lost_create_of_a_library_that_could_tell_no_account_is_not_bound() {
    // An account with nothing in it: the request's mark holds no id.
    let apple = Apple::start().await;
    let (_dir, binding) = signed_in(&apple);
    let mine = binding
        .rune_playlists
        .create("Mine", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    binding
        .rune_playlists
        .add(&mine.id, "catalog:700", about(None), None)
        .await
        .unwrap();
    apple.server.set(
        "POST",
        "/v1/me/library/playlists",
        Reply::fixture_status(500, "error_server.json"),
    );
    let _ = sync(&binding).await;
    // Another account, holding its own "Mine" of the same song.
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-of-b").unwrap());
    apple.playlists(vec![playlist("p.b1", "Mine", true)]);
    apple.tracks("p.b1", vec![song("a.700", Some("700"))]);
    apple.children("p.root", vec![playlist("p.b1", "Mine", true)]);
    let _ = sync(&binding).await;
    assert_eq!(
        binding
            .rune_playlists
            .list()
            .await
            .unwrap()
            .iter()
            .find(|playlist| playlist.id == mine.id)
            .unwrap()
            .imported_from,
        None
    );
}

#[tokio::test]
async fn every_write_is_sent_with_the_tokens_of_the_sign_in_it_is_of_alone() {
    let apple = Apple::start().await;
    let (_dir, binding) = signed_in(&apple);
    apple.makes_playlist("p.made");
    let asked = binding.tokens_now().unwrap();
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "another-user-token").unwrap());
    let writer = binding.writer(&asked);
    let song = TrackRef::library("i.1");
    let refused = |result: Result<(), (AppleError, bool)>| {
        assert!(matches!(result, Err((AppleError::SignedOut, false))));
    };
    refused(writer.like(&song).await);
    refused(writer.remove_rating(&song).await);
    refused(writer.create_folder("Work", None).await.map(drop));
    refused(
        writer
            .create_playlist("Mine", None, None, &[])
            .await
            .map(drop),
    );
    refused(writer.append("p.made", std::slice::from_ref(&song)).await);
    assert_eq!(apple.writes(&mut 0), Vec::new());
    // With the tokens held, it is sent with them.
    let now = binding.tokens_now().unwrap();
    binding
        .writer(&now)
        .create_playlist("Mine", None, None, &[])
        .await
        .unwrap();
    let seen = apple.server.seen_for("POST", "/v1/me/library/playlists");
    assert_eq!(seen[0].user_token.as_deref(), Some("another-user-token"));
}

#[tokio::test]
async fn a_write_retried_after_another_signed_in_is_not_sent_again() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    let (_dir, binding) = signed_in(&apple);
    binding.rune_likes.set_liked(&["i.1"], true).await.unwrap();
    // Apple answers the like 503 at first, once B signed in.
    let path = "/v1/me/ratings/library-songs/i.1";
    apple.server.on("PUT", path, Reply::status(503));
    apple.server.on("PUT", path, Reply::status(204));
    let answer = apple.server.hold("PUT", path);
    let running = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move { sync(&binding).await }
    });
    asked(&apple, "PUT", path).await;
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-of-b").unwrap());
    answer.one();
    answer.one();
    let (failure, _) = running.await.unwrap();
    assert_eq!(failure, Some(AppleMusicSyncFailure::Interrupted));
    let sent: Vec<Option<String>> = apple
        .server
        .seen_for("PUT", path)
        .into_iter()
        .map(|seen| seen.user_token)
        .collect();
    assert_eq!(sent, [Some(USER_TOKEN.to_owned())]);
}

#[tokio::test]
async fn a_sync_the_developer_token_is_renewed_under_is_told_as_interrupted() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    let (_dir, binding) = signed_in(&apple);
    binding.rune_likes.set_liked(&["i.1"], true).await.unwrap();
    // Apple answers the like 503 at first, once the developer token was renewed, the account
    // the same.
    let path = "/v1/me/ratings/library-songs/i.1";
    apple.server.on("PUT", path, Reply::status(503));
    apple.server.on("PUT", path, Reply::status(204));
    let answer = apple.server.hold("PUT", path);
    let running = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move { sync(&binding).await }
    });
    asked(&apple, "PUT", path).await;
    binding.sign_in(Tokens::new("another-developer-token", USER_TOKEN).unwrap());
    answer.one();
    answer.one();
    let (failure, _) = running.await.unwrap();
    assert_eq!(failure, Some(AppleMusicSyncFailure::Interrupted));
    assert_eq!(apple.server.seen_for("PUT", path).len(), 1);
}

#[tokio::test]
async fn a_base_kept_under_a_song_s_library_track_is_named_by_its_catalog_track_once_known() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.a", Some("100")), song("i.b", None)]);
    apple.playlists(vec![playlist("p.road", "Road", true)]);
    apple.tracks("p.road", vec![song("i.a", Some("100")), song("i.b", None)]);
    apple.children("p.root", vec![playlist("p.road", "Road", true)]);
    let (_dir, binding) = signed_in(&apple);
    // Imported, and noted, before i.a's catalog id was known; the user removed i.a since.
    binding
        .rune_playlists
        .import(
            "Road",
            APPLE_MUSIC_PLAYLIST_GROUP,
            "p.road",
            vec![("i.b".into(), about(None))],
        )
        .await
        .unwrap();
    let road = rune_playlist(&binding, "Road").await;
    put_state(
        &binding,
        json!({"format": 1, "synced": true, "likes": [],
            "account": {"songs": ["i.a", "i.b"], "playlists": ["p.road"]},
            "playlists": [{
                "apple_id": "p.road", "rune_id": road.id, "name": "Road",
                "group": APPLE_MUSIC_PLAYLIST_GROUP, "rune_name": "Road",
                "rune_group": APPLE_MUSIC_PLAYLIST_GROUP, "can_edit": true,
                "apple_tracks": ["i.a", "i.b"], "rune_tracks": ["i.a", "i.b"],
                "rune_occurrences": ["e.a", road.entries[0].occurrence]}]}),
    )
    .await;
    let summary = synced(&binding).await;
    assert_eq!(summary.tracks_pulled, 0);
    assert_eq!(summary.local_only_removals, 1);
    assert_eq!(tracks_of(&rune_playlist(&binding, "Road").await), ["i.b"]);
}

#[tokio::test]
async fn songs_whose_append_may_have_been_made_are_not_sent_again() {
    let (apple, _dir, binding) = after_two_syncs().await;
    let road = rune_playlist(&binding, "Road").await;
    binding
        .rune_playlists
        .add(&road.id, "i.5", about(Some("105")), None)
        .await
        .unwrap();
    // Apple answers 500: it may have appended i.5, and does not show it yet.
    apple.server.set(
        "POST",
        "/v1/me/library/playlists/p.road/tracks",
        Reply::fixture_status(500, "error_server.json"),
    );
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(summary.failed_items, 1);
    let posts = || {
        apple
            .server
            .seen_for("POST", "/v1/me/library/playlists/p.road/tracks")
            .len()
    };
    let sent = posts();
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(posts(), sent);
    assert_eq!(summary.unconfirmed_tracks, 1);
    assert!(tracks_of(&rune_playlist(&binding, "Road").await).contains(&"i.5"));
}

#[tokio::test]
async fn a_like_apple_made_that_rune_unliked_while_the_ratings_were_read_is_unliked_on_apple() {
    let (apple, _dir, binding) = after_two_syncs().await;
    // Apple likes 106 now, which neither side liked at the last sync.
    apple.ratings(
        &[("i.1", 1), ("i.2", -1), ("i.3", 1), ("i.5", 1)],
        &[("106", 1)],
    );
    let path = "/v1/me/ratings/library-songs";
    let before = apple.server.seen_for("GET", path).len();
    apple.server.delay("GET", path, Duration::from_millis(600));
    let running = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move { sync(&binding).await }
    });
    // While the ratings are read, the user unlikes it in Rune.
    asked_again(&apple, "GET", path, before).await;
    binding
        .rune_likes
        .set_liked(&["catalog:106"], false)
        .await
        .unwrap();
    let (failure, _) = running.await.unwrap();
    assert_eq!(failure, None);
    assert!(!liked(&binding, &["catalog:106"]).await);

    // The next sync takes the user's unlike to Apple, and keeps it in Rune.
    apple.server.delay("GET", path, Duration::ZERO);
    apple.accept("DELETE", "/v1/me/ratings/songs/106");
    let mut since = apple.server.seen().len();
    let _ = sync(&binding).await;
    let writes = apple.writes(&mut since);
    assert!(
        writes
            .iter()
            .any(|(at, _)| at == "DELETE /v1/me/ratings/songs/106"),
        "{writes:?}"
    );
    assert!(!liked(&binding, &["catalog:106"]).await);
}

#[tokio::test]
async fn songs_the_mark_once_held_all_gone_but_one_tell_the_same_account() {
    // Seventeen songs, no playlist.
    let songs: Vec<String> = (10..27).map(|at| format!("i.{at}")).collect();
    let apple = Apple::start().await;
    apple.songs(songs.iter().map(|id| song(id, None)).collect());
    let (_dir, binding) = signed_in(&apple);
    synced(&binding).await;
    // The user removes all but the last, and signs in again, which gets another token: the ids
    // alone tell the account.
    apple.songs(vec![song(&songs[16], None)]);
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-again").unwrap());
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert!(!summary.account_changed);
    assert_eq!(summary.failed_items, 0, "{summary:?}");
}

#[tokio::test]
async fn ids_that_cannot_tell_the_account_delete_nothing_unless_the_sign_in_does() {
    // Signed in to B with a token of its own, the ids cannot tell; signed in again with A's
    // token, the account is A's, whatever the ids.
    for token in ["user-token-of-b", USER_TOKEN] {
        // A: a playlist of catalog songs alone, bound; no library song.
        let apple = Apple::start().await;
        apple.playlists(vec![playlist("p.old", "Old", true)]);
        apple.tracks("p.old", vec![song("a.700", Some("700"))]);
        apple.children("p.root", vec![playlist("p.old", "Old", true)]);
        let (_dir, binding) = signed_in(&apple);
        synced(&binding).await;
        rune_playlist(&binding, "Old").await;
        // Library songs alone; p.old is not there.
        binding.sign_in(Tokens::new(DEVELOPER_TOKEN, token).unwrap());
        apple.songs(vec![song("i.b1", Some("801"))]);
        apple.playlists(Vec::new());
        apple.children("p.root", Vec::new());
        apple.server.set(
            "GET",
            "/v1/me/library/playlists/p.old",
            Reply::fixture_status(404, "error_not_found.json"),
        );
        let mut removed = 0;
        for _ in 0..3 {
            let (failure, summary) = sync(&binding).await;
            assert_eq!(failure, None);
            assert_eq!(summary.failed_items, u32::from(token != USER_TOKEN));
            removed += summary.playlists_removed;
        }
        assert_eq!(removed, u32::from(token == USER_TOKEN), "{token}");
    }
}

#[tokio::test]
async fn the_playlist_of_mixes_apple_did_not_list_once_is_not_made_twice() {
    let (apple, _dir, binding) = after_two_syncs().await;
    // Apple does not list p.hold this time, though it has it; and Road holds no song of a mix.
    apple.playlists(vec![
        playlist("p.road", "Road", true),
        playlist("p.focus", "Focus", true),
        json!({"id": "p.fav", "type": "library-playlists",
            "attributes": {"name": "Favorite Songs", "canEdit": false, "hasCatalog": false}}),
        playlist("p.mine", "Mine", true),
    ]);
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.hold",
        data(vec![playlist("p.hold", HOLDING_PLAYLIST_NAME, true)]),
    );
    let mut since = apple.server.seen().len();
    let _ = sync(&binding).await;
    assert_eq!(apple.writes(&mut since), Vec::new());
    assert_eq!(
        state::read(&binding)
            .await
            .unwrap()
            .unwrap()
            .holding_playlist_id
            .as_deref(),
        Some("p.hold")
    );
}

#[tokio::test]
async fn a_song_of_a_mix_on_a_playlist_deleted_in_rune_is_not_held_again() {
    let (apple, _dir, binding) = after_two_syncs().await;
    // The user deletes Road in Rune, which Apple keeps, holding a.103.
    let road = rune_playlist(&binding, "Road").await;
    binding.rune_playlists.remove(&road.id).await.unwrap();
    synced(&binding).await;
    // A mix of 103.
    binding
        .rune_mixes
        .create(
            "Road Mix",
            "Favorite",
            None,
            vec![StoredQuery {
                operator: "lib::track".into(),
                parameter: "catalog:103".into(),
            }],
        )
        .await
        .unwrap();
    apple.accept("POST", "/v1/me/library/playlists/p.hold/tracks");
    let mut since = apple.server.seen().len();
    let summary = synced(&binding).await;
    assert_eq!(summary.holding_tracks_pushed, 0);
    assert_eq!(apple.writes(&mut since), Vec::new());
}

#[tokio::test]
async fn a_lost_create_of_an_empty_library_is_bound_on_the_same_sign_in() {
    let apple = Apple::start().await;
    let (_dir, binding) = signed_in(&apple);
    let mine = binding
        .rune_playlists
        .create("Mine", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    binding
        .rune_playlists
        .add(&mine.id, "catalog:700", about(None), None)
        .await
        .unwrap();
    apple.server.set(
        "POST",
        "/v1/me/library/playlists",
        Reply::fixture_status(500, "error_server.json"),
    );
    let _ = sync(&binding).await;
    // Apple lists what it made, under the same sign-in.
    apple.playlists(vec![playlist("p.mine", "Mine", true)]);
    apple.tracks("p.mine", vec![song("a.700", Some("700"))]);
    apple.children("p.root", vec![playlist("p.mine", "Mine", true)]);
    let summary = synced(&binding).await;
    assert!(summary.waiting_playlists.is_empty());
    assert_eq!(
        rune_playlist(&binding, "Mine")
            .await
            .imported_from
            .as_deref(),
        Some("p.mine")
    );
}

#[tokio::test]
async fn a_lost_create_is_told_of_by_name_and_forgotten_with_its_rune_playlist() {
    let (apple, _dir, binding) = lost_create().await;
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(summary.waiting_playlists, ["Mine"]);
    assert_eq!(summary.failed_items, 0);
    // The user deletes it in Rune: nothing waits any more.
    let mine = rune_playlist(&binding, "Mine").await;
    binding.rune_playlists.remove(&mine.id).await.unwrap();
    let summary = synced(&binding).await;
    assert!(summary.waiting_playlists.is_empty());
    assert!(
        state::read(&binding)
            .await
            .unwrap()
            .unwrap()
            .pending_creates
            .is_empty()
    );
    let _ = apple;
}

#[tokio::test]
async fn nothing_a_sync_that_cannot_tell_the_account_sees_tells_it_later() {
    let apple = Apple::start().await;
    // Account A: a liked song, no playlist.
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.ratings(&[("i.1", 1)], &[("101", 1)]);
    let (_dir, binding) = signed_in(&apple);
    synced(&binding).await;
    synced(&binding).await;
    assert!(liked(&binding, &["i.1", "catalog:101"]).await);
    let kept = binding.rune_playlists.sync_state().await.unwrap();
    // Account B, signed in with a token of its own: no song of its own, an empty playlist.
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-of-b").unwrap());
    apple.songs(Vec::new());
    apple.playlists(vec![playlist("p.b", "B", true)]);
    apple.tracks("p.b", Vec::new());
    apple.children("p.root", vec![playlist("p.b", "B", true)]);
    apple.ratings(&[], &[]);
    for _ in 0..4 {
        let (failure, summary) = sync(&binding).await;
        assert_eq!(failure, None);
        assert_eq!(summary.failed_items, 1, "{summary:?}");
    }
    assert!(binding.rune_playlists.list().await.unwrap().is_empty());
    assert_eq!(binding.rune_playlists.sync_state().await.unwrap(), kept);
    assert!(liked(&binding, &["i.1", "catalog:101"]).await);
}

#[tokio::test]
async fn an_import_notes_no_base_over_one_of_a_playlist_rune_holds() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.playlists(vec![playlist("p.road", "Road", true)]);
    apple.tracks("p.road", vec![song("i.1", Some("101"))]);
    let (_dir, binding) = signed_in(&apple);
    apple_music_import::import(&binding).await;
    let before = kept_state(&binding).await;
    let road: LibraryPlaylist = serde_json::from_value(playlist("p.road", "Road", true)).unwrap();
    journal_import(
        &binding,
        &ImportSignIn::of(&binding),
        std::slice::from_ref(&road),
        None,
        &road,
        "r.again",
        "Road",
        &[("i.1".to_owned(), about(Some("101")))],
        &["e.1".to_owned()],
    )
    .await
    .unwrap();
    assert_eq!(kept_state(&binding).await, before);
}

#[tokio::test]
async fn a_sync_stopped_by_a_sign_in_before_a_playlist_is_asked_for_leaves_no_note_of_it() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    let (_dir, binding) = signed_in(&apple);
    let mine = binding
        .rune_playlists
        .create("Mine", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    binding
        .rune_playlists
        .add(&mine.id, "i.1", about(Some("101")), None)
        .await
        .unwrap();
    apple.makes_playlist("p.mine");
    apple.server.delay(
        "GET",
        "/v1/me/library/playlist-folders",
        Duration::from_millis(600),
    );
    let running = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move { sync(&binding).await }
    });
    asked(&apple, "GET", "/v1/me/library/playlist-folders").await;
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "another-user-token").unwrap());
    let (failure, _) = running.await.unwrap();
    assert_eq!(failure, Some(AppleMusicSyncFailure::Interrupted));
    assert!(
        apple
            .server
            .seen_for("POST", "/v1/me/library/playlists")
            .is_empty()
    );
    let pending = state::read(&binding)
        .await
        .unwrap()
        .map(|state| state.pending_creates.len())
        .unwrap_or_default();
    assert_eq!(pending, 0);
}

#[tokio::test]
async fn an_import_cut_short_by_another_sign_in_leaves_no_base_the_next_account_deletes_by() {
    // A's first import: Road comes in; Jazz is read slowly, and B signs in meanwhile.
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.playlists(vec![
        playlist("p.road", "Road", true),
        playlist("p.jazz", "Jazz", true),
    ]);
    apple.tracks("p.road", vec![song("i.1", Some("101"))]);
    apple.tracks("p.jazz", vec![song("i.1", Some("101"))]);
    apple.server.delay(
        "GET",
        "/v1/me/library/playlists/p.jazz/tracks",
        Duration::from_millis(600),
    );
    let (_dir, binding) = signed_in(&apple);
    let importing = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move { apple_music_import::import(&binding).await }
    });
    // Read once for the song list the import reads first, then for Jazz itself.
    asked_again(&apple, "GET", "/v1/me/library/playlists/p.jazz/tracks", 1).await;
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-of-b").unwrap());
    importing.await.unwrap();
    rune_playlist(&binding, "Road").await;
    // B's import, then its syncs: Road is not on B, and Apple answers 404 for it.
    apple.server.delay(
        "GET",
        "/v1/me/library/playlists/p.jazz/tracks",
        Duration::ZERO,
    );
    apple.songs(vec![song("i.b1", Some("801"))]);
    apple.playlists(vec![playlist("p.b1", "Theirs", true)]);
    apple.tracks("p.b1", vec![song("i.b1", Some("801"))]);
    apple.children("p.root", vec![playlist("p.b1", "Theirs", true)]);
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.road",
        Reply::fixture_status(404, "error_not_found.json"),
    );
    apple_music_import::import(&binding).await;
    for _ in 0..3 {
        let (failure, summary) = sync(&binding).await;
        assert_eq!(failure, None);
        assert_eq!(summary.playlists_removed, 0, "{summary:?}");
    }
    rune_playlist(&binding, "Road").await;
}

#[tokio::test]
async fn a_playlist_made_on_an_empty_library_tells_the_account_it_was_made_on() {
    let apple = Apple::start().await;
    let (_dir, binding) = signed_in(&apple);
    let mine = binding
        .rune_playlists
        .create("Mine", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    binding
        .rune_playlists
        .add(&mine.id, "catalog:700", about(None), None)
        .await
        .unwrap();
    apple.makes_playlist("p.mine");
    synced(&binding).await;
    assert_eq!(
        rune_playlist(&binding, "Mine")
            .await
            .imported_from
            .as_deref(),
        Some("p.mine")
    );
    // B, signed in with a token of its own: songs and a playlist of its own.
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-of-b").unwrap());
    apple.songs(vec![song("i.b1", Some("801"))]);
    apple.playlists(vec![playlist("p.b1", "Theirs", true)]);
    apple.tracks("p.b1", vec![song("i.b1", Some("801"))]);
    apple.children("p.root", vec![playlist("p.b1", "Theirs", true)]);
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.mine",
        Reply::fixture_status(404, "error_not_found.json"),
    );
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert!(summary.account_changed, "{summary:?}");
    for _ in 0..2 {
        let (failure, summary) = sync(&binding).await;
        assert_eq!(failure, None);
        assert_eq!(summary.playlists_removed, 0);
    }
    rune_playlist(&binding, "Mine").await;
}

#[test]
fn the_hash_of_a_token_is_never_shown_by_what_holds_it() {
    let state: SyncState = serde_json::from_value(json!({
        "format": 1,
        "token_hash": "0123456789abcdef-secret-hash",
        "pending_creates": [{"rune_id": "r", "name": "N", "group": "G", "tracks": [],
            "token_hash": "0123456789abcdef-secret-hash"}]
    }))
    .unwrap();
    let shown = format!("{state:?} {:?}", state.pending_creates[0]);
    assert!(!shown.contains("secret-hash"), "{shown}");
    // It is kept as it was read.
    assert_eq!(
        serde_json::to_value(&state).unwrap()["token_hash"],
        json!("0123456789abcdef-secret-hash")
    );
}

#[tokio::test]
async fn an_import_notes_nothing_once_another_signed_in() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    let (_dir, binding) = signed_in(&apple);
    let sign_in = ImportSignIn::of(&binding);
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-of-b").unwrap());
    assert!(
        !note_import(
            &binding,
            &sign_in,
            None,
            Some(&["i.1".to_owned()]),
            Some(&[])
        )
        .await
    );
    assert_eq!(state::read(&binding).await.unwrap(), None);
    let road: LibraryPlaylist = serde_json::from_value(playlist("p.road", "Road", true)).unwrap();
    assert!(
        journal_import(
            &binding,
            &sign_in,
            &[],
            None,
            &road,
            "r.road",
            "Road",
            &[],
            &[]
        )
        .await
        .is_err()
    );
    assert_eq!(state::read(&binding).await.unwrap(), None);
}

/// The hash a state keeps of the Music User Token `user`.
fn hash_of(user: &str) -> String {
    Tokens::new(DEVELOPER_TOKEN, user).unwrap().user_hash()
}

/// Signs `binding` in to B, with a token of its own, whose library holds i.b1, the copy of
/// catalog 101, which B likes, and the playlist p.b1.
fn account_b(apple: &Apple, binding: &AppleMusicBinding) {
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-of-b").unwrap());
    apple.songs(vec![song("i.b1", Some("101"))]);
    apple.playlists(vec![playlist("p.b1", "Theirs", true)]);
    apple.tracks("p.b1", vec![song("i.b1", Some("101"))]);
    apple.children("p.root", vec![playlist("p.b1", "Theirs", true)]);
    apple.ratings(&[("i.b1", 1)], &[("101", 1)]);
    apple.accept("PUT", "/v1/me/ratings/library-songs/i.b1");
    apple.accept("PUT", "/v1/me/ratings/songs/101");
}

/// Syncs `binding` three times, and fails on a deletion or on an unlike sent to Apple.
async fn three_syncs_delete_nothing(apple: &Apple, binding: &Arc<AppleMusicBinding>) {
    let mut since = apple.server.seen().len();
    for _ in 0..3 {
        let (failure, summary) = sync(binding).await;
        assert_eq!(failure, None);
        assert_eq!(summary.playlists_removed, 0, "{summary:?}");
    }
    let writes = apple.writes(&mut since);
    assert!(
        !writes.iter().any(|(at, _)| at.starts_with("DELETE")),
        "{writes:?}"
    );
}

#[tokio::test]
async fn the_bases_of_a_sync_of_another_sign_in_that_did_not_end_are_not_the_next_account_s() {
    // A synced Road, and its sync did not end; the playlists were not all imported.
    let apple = Apple::start().await;
    let (_dir, binding) = signed_in(&apple);
    binding
        .rune_playlists
        .import(
            "Road",
            APPLE_MUSIC_PLAYLIST_GROUP,
            "p.road",
            vec![("i.1".into(), about(Some("101")))],
        )
        .await
        .unwrap();
    let road = rune_playlist(&binding, "Road").await;
    put_state(
        &binding,
        json!({"format": 1, "token_hash": hash_of(USER_TOKEN),
            "account": {"songs": ["i.1"], "playlists": ["p.road"], "complete": true},
            "playlists": [{
                "apple_id": "p.road", "rune_id": road.id, "name": "Road",
                "group": APPLE_MUSIC_PLAYLIST_GROUP, "rune_name": "Road",
                "rune_group": APPLE_MUSIC_PLAYLIST_GROUP, "can_edit": true,
                "apple_tracks": ["catalog:101"], "rune_tracks": ["catalog:101"]}]}),
    )
    .await;
    // B imports, then syncs: Road is not on B.
    account_b(&apple, &binding);
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.road",
        Reply::fixture_status(404, "error_not_found.json"),
    );
    apple_music_import::import(&binding).await;
    three_syncs_delete_nothing(&apple, &binding).await;
    rune_playlist(&binding, "Road").await;
}

#[tokio::test]
async fn likes_noted_without_a_mark_are_not_taken_for_another_account_s() {
    // An import noted A's likes, and neither a mark nor a sign-in; Rune unliked 101 since.
    let apple = Apple::start().await;
    let (_dir, binding) = signed_in(&apple);
    put_state(&binding, json!({"format": 1, "likes": ["catalog:101"]})).await;
    binding
        .rune_likes
        .set_liked(&["catalog:101"], false)
        .await
        .unwrap();
    account_b(&apple, &binding);
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert!(summary.account_changed, "{summary:?}");
    three_syncs_delete_nothing(&apple, &binding).await;
}

#[tokio::test]
async fn a_mark_without_a_base_tells_another_account() {
    // A's sync noted its mark and sign-in, and no likes, as reading them failed.
    let apple = Apple::start().await;
    let (_dir, binding) = signed_in(&apple);
    put_state(
        &binding,
        json!({"format": 1, "synced": true, "token_hash": hash_of(USER_TOKEN),
            "account": {"songs": ["i.a1"], "playlists": [], "complete": true}}),
    )
    .await;
    binding
        .rune_likes
        .set_liked(&["catalog:101"], false)
        .await
        .unwrap();
    account_b(&apple, &binding);
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert!(summary.account_changed, "{summary:?}");
    three_syncs_delete_nothing(&apple, &binding).await;
}

#[tokio::test]
async fn an_empty_library_s_likes_are_not_taken_for_another_empty_library_s() {
    // A held nothing but a like of 700, which Rune unliked since; B holds nothing either, and
    // likes 700.
    for b_holds_songs in [false, true] {
        let apple = Apple::start().await;
        let (_dir, binding) = signed_in(&apple);
        put_state(
            &binding,
            json!({"format": 1, "synced": true, "token_hash": hash_of(USER_TOKEN),
                "account": {"songs": [], "playlists": [], "complete": true},
                "likes": ["catalog:700"]}),
        )
        .await;
        binding
            .rune_likes
            .set_liked(&["catalog:700"], false)
            .await
            .unwrap();
        binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-of-b").unwrap());
        if b_holds_songs {
            apple.songs(vec![song("i.b1", Some("801"))]);
        }
        apple.ratings(&[], &[("700", 1)]);
        let mut since = apple.server.seen().len();
        for _ in 0..2 {
            let (failure, _) = sync(&binding).await;
            assert_eq!(failure, None);
        }
        let writes = apple.writes(&mut since);
        assert!(
            !writes.iter().any(|(at, _)| at.starts_with("DELETE")),
            "{b_holds_songs}: {writes:?}"
        );
    }
}

#[tokio::test]
async fn bases_an_import_noted_without_a_sign_in_are_not_another_import_s() {
    // An import of A noted Road before a sign-in was noted.
    let apple = Apple::start().await;
    let (_dir, binding) = signed_in(&apple);
    binding
        .rune_playlists
        .import(
            "Road",
            APPLE_MUSIC_PLAYLIST_GROUP,
            "p.road",
            vec![("i.1".into(), about(Some("101")))],
        )
        .await
        .unwrap();
    let road = rune_playlist(&binding, "Road").await;
    put_state(
        &binding,
        json!({"format": 1, "playlists": [{
            "apple_id": "p.road", "rune_id": road.id, "name": "Road",
            "group": APPLE_MUSIC_PLAYLIST_GROUP, "rune_name": "Road",
            "rune_group": APPLE_MUSIC_PLAYLIST_GROUP, "can_edit": true,
            "apple_tracks": ["catalog:101"], "rune_tracks": ["catalog:101"],
            "pending_import": true}]}),
    )
    .await;
    account_b(&apple, &binding);
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.road",
        Reply::fixture_status(404, "error_not_found.json"),
    );
    apple_music_import::import(&binding).await;
    three_syncs_delete_nothing(&apple, &binding).await;
    rune_playlist(&binding, "Road").await;
}

#[tokio::test]
async fn bases_an_import_noted_without_a_mark_tell_another_account_rather_than_wait() {
    // An import of A noted Road and its sign-in, and no mark.
    let apple = Apple::start().await;
    let (_dir, binding) = signed_in(&apple);
    binding
        .rune_playlists
        .import(
            "Road",
            APPLE_MUSIC_PLAYLIST_GROUP,
            "p.road",
            vec![("i.1".into(), about(Some("101")))],
        )
        .await
        .unwrap();
    binding.rune_playlists.mark_imported().await.unwrap();
    binding.rune_likes.mark_imported().await.unwrap();
    let road = rune_playlist(&binding, "Road").await;
    put_state(
        &binding,
        json!({"format": 1, "token_hash": hash_of(USER_TOKEN), "playlists": [{
            "apple_id": "p.road", "rune_id": road.id, "name": "Road",
            "group": APPLE_MUSIC_PLAYLIST_GROUP, "rune_name": "Road",
            "rune_group": APPLE_MUSIC_PLAYLIST_GROUP, "can_edit": true,
            "apple_tracks": ["catalog:101"], "rune_tracks": ["catalog:101"],
            "pending_import": true}]}),
    )
    .await;
    account_b(&apple, &binding);
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert!(summary.account_changed, "{summary:?}");
    assert_eq!(summary.failed_items, 0, "{summary:?}");
    rune_playlist(&binding, "Road").await;
}

#[tokio::test]
async fn an_import_under_another_sign_in_unlikes_nothing_rune_unliked_before() {
    // A's import was cut short, after it noted Road; Rune unliked 101 meanwhile.
    let apple = Apple::start().await;
    let (_dir, binding) = signed_in(&apple);
    binding
        .rune_playlists
        .import(
            "Road",
            APPLE_MUSIC_PLAYLIST_GROUP,
            "p.road",
            vec![("i.1".into(), about(Some("101")))],
        )
        .await
        .unwrap();
    let road = rune_playlist(&binding, "Road").await;
    put_state(
        &binding,
        json!({"format": 1, "token_hash": hash_of(USER_TOKEN), "playlists": [{
            "apple_id": "p.road", "rune_id": road.id, "name": "Road",
            "group": APPLE_MUSIC_PLAYLIST_GROUP, "rune_name": "Road",
            "rune_group": APPLE_MUSIC_PLAYLIST_GROUP, "can_edit": true,
            "apple_tracks": ["catalog:101"], "rune_tracks": ["catalog:101"],
            "pending_import": true}]}),
    )
    .await;
    binding
        .rune_likes
        .set_liked(&["catalog:101"], false)
        .await
        .unwrap();
    // B, which likes 101, imports, then syncs.
    account_b(&apple, &binding);
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.road",
        Reply::fixture_status(404, "error_not_found.json"),
    );
    apple_music_import::import(&binding).await;
    three_syncs_delete_nothing(&apple, &binding).await;
}

#[tokio::test]
async fn a_sign_in_noted_on_an_empty_library_tells_another_account_signed_in_since() {
    // A held nothing, and its sync noted its sign-in, but no likes; Rune unliked 700.
    let apple = Apple::start().await;
    let (_dir, binding) = signed_in(&apple);
    put_state(
        &binding,
        json!({"format": 1, "synced": true, "token_hash": hash_of(USER_TOKEN),
            "account": {"songs": [], "playlists": [], "complete": true}}),
    )
    .await;
    binding
        .rune_likes
        .set_liked(&["catalog:700"], false)
        .await
        .unwrap();
    // B, which holds nothing either, likes 700.
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-of-b").unwrap());
    apple.ratings(&[], &[("700", 1)]);
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert!(summary.account_changed, "{summary:?}");
    three_syncs_delete_nothing(&apple, &binding).await;
}

#[tokio::test]
async fn songs_appended_before_the_sign_in_changed_are_not_sent_again() {
    let (apple, _dir, binding) = after_two_syncs().await;
    let road = rune_playlist(&binding, "Road").await;
    binding
        .rune_playlists
        .add(&road.id, "i.5", about(Some("105")), None)
        .await
        .unwrap();
    // Apple takes i.5, slowly; the developer token is renewed meanwhile, the account the same.
    let path = "/v1/me/library/playlists/p.road/tracks";
    apple.accept("POST", path);
    let before = apple.server.seen_for("POST", path).len();
    let answer = apple.server.hold("POST", path);
    let running = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move { sync(&binding).await }
    });
    asked_again(&apple, "POST", path, before).await;
    binding.sign_in(Tokens::new("another-developer-token", USER_TOKEN).unwrap());
    answer.one();
    let (failure, _) = running.await.unwrap();
    // The sync is told as interrupted, not as done: it keeps nothing as it ends, the sign-in
    // having changed since it began, but what Apple took was kept as Apple took it.
    assert_eq!(failure, Some(AppleMusicSyncFailure::Interrupted));
    let road_base = |state: SyncState| {
        state
            .playlists
            .into_iter()
            .find(|base| base.apple_id == "p.road")
            .unwrap()
    };
    let kept = road_base(state::read(&binding).await.unwrap().unwrap());
    assert_eq!(kept.appended, ["catalog:105"]);
    // Apple does not show i.5 yet: the sync goes through Road, and does not send it again.
    answer.one();
    answer.one();
    let summary = synced(&binding).await;
    assert_eq!(summary.unconfirmed_tracks, 1, "{summary:?}");
    assert_eq!(apple.server.seen_for("POST", path).len(), before + 1);
}

#[tokio::test]
async fn songs_of_mixes_appended_without_an_answer_are_not_sent_again() {
    let (apple, _dir, binding) = after_two_syncs().await;
    binding
        .rune_mixes
        .create(
            "Another Mix",
            "Favorite",
            None,
            vec![StoredQuery {
                operator: "lib::track".into(),
                parameter: "catalog:950".into(),
            }],
        )
        .await
        .unwrap();
    // Apple answers 500 to the append: it may have taken 950, and shows only 900.
    let path = "/v1/me/library/playlists/p.hold/tracks";
    apple.server.set(
        "POST",
        path,
        Reply::fixture_status(500, "error_server.json"),
    );
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(summary.failed_items, 1, "{summary:?}");
    assert!(
        state::read(&binding)
            .await
            .unwrap()
            .unwrap()
            .holding_sent
            .contains("catalog:950")
    );
    assert_eq!(apple.server.seen_for("POST", path).len(), 1);
    synced(&binding).await;
    assert_eq!(apple.server.seen_for("POST", path).len(), 1);
}

#[tokio::test]
async fn the_playlist_of_mixes_asked_for_without_an_answer_is_not_asked_for_again() {
    let apple = Apple::start().await;
    let (_dir, binding) = signed_in(&apple);
    settings::set_sync_mixes(&binding, true).await.unwrap();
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
    apple.server.set(
        "POST",
        "/v1/me/library/playlists",
        Reply::fixture_status(500, "error_server.json"),
    );
    let _ = sync(&binding).await;
    // A mix plays a song more since, which no playlist holds: it waits for the playlist asked.
    binding
        .rune_mixes
        .create(
            "Another Mix",
            "Favorite",
            None,
            vec![StoredQuery {
                operator: "lib::track".into(),
                parameter: "catalog:950".into(),
            }],
        )
        .await
        .unwrap();
    let _ = sync(&binding).await;
    assert_eq!(
        apple
            .server
            .seen_for("POST", "/v1/me/library/playlists")
            .len(),
        1
    );
    // Apple lists what it made: songs of mixes go to it from now on.
    let holding = json!({"id": "p.hold", "type": "library-playlists", "attributes": {
        "name": HOLDING_PLAYLIST_NAME, "canEdit": true, "hasCatalog": false,
        "description": {"standard": HOLDING_PLAYLIST_DESCRIPTION}}});
    apple.playlists(vec![holding]);
    apple.tracks("p.hold", vec![song("a.900", Some("900"))]);
    apple.accept("POST", "/v1/me/library/playlists/p.hold/tracks");
    let mut since = apple.server.seen().len();
    synced(&binding).await;
    assert_eq!(
        apple.writes(&mut since),
        [write(
            "POST /v1/me/library/playlists/p.hold/tracks",
            json!({"data": [{"id": "950", "type": "songs"}]})
        )]
    );
    assert_eq!(
        state::read(&binding).await.unwrap().unwrap().holding_asked,
        None
    );
}

#[tokio::test]
async fn likes_an_import_could_not_keep_in_rune_keep_the_base_they_came_with() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.ratings(&[("i.1", 1)], &[]);
    let (_dir, binding) = signed_in(&apple);
    binding.rune_likes.close().await;
    apple_music_import::import(&binding).await;
    assert!(!binding.rune_likes.imported().await);
    assert_eq!(
        state::read(&binding).await.unwrap().unwrap().likes,
        Some(BTreeSet::from(["catalog:101".to_owned()]))
    );
}

#[tokio::test]
async fn an_import_resumed_under_a_new_token_of_the_same_account_keeps_its_bases() {
    // Road came in, and Jazz could not be read; the user removed i.2 from Road since.
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101")), song("i.2", Some("102"))]);
    apple.playlists(vec![
        playlist("p.road", "Road", true),
        playlist("p.jazz", "Jazz", true),
    ]);
    apple.tracks(
        "p.road",
        vec![song("i.1", Some("101")), song("i.2", Some("102"))],
    );
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.jazz/tracks",
        Reply::fixture_status(500, "error_server.json"),
    );
    apple.children(
        "p.root",
        vec![
            playlist("p.road", "Road", true),
            playlist("p.jazz", "Jazz", true),
        ],
    );
    let (_dir, binding) = signed_in(&apple);
    apple_music_import::import(&binding).await;
    let road = rune_playlist(&binding, "Road").await;
    binding
        .rune_playlists
        .remove_entry(&road.id, &road.entries[1].occurrence)
        .await
        .unwrap();
    // Signed in again to the same account, with a new token; Jazz reads now.
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-again").unwrap());
    apple.tracks("p.jazz", vec![song("i.1", Some("101"))]);
    apple_music_import::import(&binding).await;
    rune_playlist(&binding, "Jazz").await;
    let summary = synced(&binding).await;
    assert_eq!(summary.tracks_pulled, 0, "{summary:?}");
    assert_eq!(tracks_of(&rune_playlist(&binding, "Road").await), ["i.1"]);
}

#[tokio::test]
async fn a_playlist_imported_and_deleted_before_the_first_sync_is_deleted_in_rune() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.playlists(vec![playlist("p.road", "Road", true)]);
    apple.tracks("p.road", vec![song("i.1", Some("101"))]);
    apple.children("p.root", vec![playlist("p.road", "Road", true)]);
    let (_dir, binding) = signed_in(&apple);
    apple_music_import::import(&binding).await;
    let road = rune_playlist(&binding, "Road").await;
    binding.rune_playlists.remove(&road.id).await.unwrap();
    let summary = synced(&binding).await;
    assert_eq!(summary.local_only_deleted_playlists, 1, "{summary:?}");
    assert!(binding.rune_playlists.list().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_playlist_read_empty_then_missing_is_read_empty_twice_anew() {
    let (apple, _dir, binding) = after_two_syncs().await;
    apple.tracks("p.road", Vec::new());
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.road",
        data(vec![playlist("p.road", "Road", true)]),
    );
    synced(&binding).await;
    // Apple does not list Road once, then lists it, read empty again.
    apple.playlists(with_holding(vec![
        playlist("p.focus", "Focus", true),
        json!({"id": "p.fav", "type": "library-playlists",
            "attributes": {"name": "Favorite Songs", "canEdit": false, "hasCatalog": false}}),
        playlist("p.mine", "Mine", true),
    ]));
    synced(&binding).await;
    after_first_sync(&apple);
    apple.tracks("p.road", Vec::new());
    let summary = synced(&binding).await;
    assert_eq!(summary.tracks_removed, 0, "{summary:?}");
    assert_eq!(rune_playlist(&binding, "Road").await.entries.len(), 3);
}

#[tokio::test]
async fn a_song_apple_shows_only_after_two_syncs_is_neither_sent_again_nor_brought_in_twice() {
    let (apple, _dir, binding) = after_two_syncs().await;
    let road = rune_playlist(&binding, "Road").await;
    binding
        .rune_playlists
        .add(&road.id, "i.5", about(Some("105")), None)
        .await
        .unwrap();
    let path = "/v1/me/library/playlists/p.road/tracks";
    apple.accept("POST", path);
    let before = apple.server.seen_for("POST", path).len();
    synced(&binding).await;
    // Two reads that do not show i.5 yet, each telling it unconfirmed, then one that does.
    let unconfirmed = AppleMusicSyncSummary {
        unsynced_tracks: 1,
        unconfirmed_tracks: 1,
        ..AppleMusicSyncSummary::default()
    };
    assert_eq!(synced(&binding).await, unconfirmed);
    assert_eq!(synced(&binding).await, unconfirmed);
    apple.tracks(
        "p.road",
        vec![
            song("i.1", Some("101")),
            song("i.2", Some("102")),
            song("a.103", Some("103")),
            song("i.5", Some("105")),
        ],
    );
    assert_eq!(synced(&binding).await, told_each_time());
    assert_eq!(apple.server.seen_for("POST", path).len(), before + 1);
    let tracks = tracks_of(&rune_playlist(&binding, "Road").await)
        .iter()
        .filter(|track| **track == "i.5")
        .count();
    assert_eq!(tracks, 1);
}

#[tokio::test]
async fn a_song_apple_shows_late_that_rune_removed_meanwhile_stays_removed() {
    let (apple, _dir, binding) = after_two_syncs().await;
    let road = rune_playlist(&binding, "Road").await;
    binding
        .rune_playlists
        .add(&road.id, "i.5", about(Some("105")), None)
        .await
        .unwrap();
    apple.accept("POST", "/v1/me/library/playlists/p.road/tracks");
    synced(&binding).await;
    assert_eq!(synced(&binding).await.unconfirmed_tracks, 1);
    // The user removes i.5 in Rune, which Apple does not show yet; told once.
    let road = rune_playlist(&binding, "Road").await;
    let i5 = road
        .entries
        .iter()
        .find(|entry| entry.track == "i.5")
        .unwrap()
        .occurrence
        .clone();
    binding
        .rune_playlists
        .remove_entry(&road.id, &i5)
        .await
        .unwrap();
    assert_eq!(synced(&binding).await.local_only_removals, 1);
    assert_eq!(synced(&binding).await, told_each_time());
    // Apple shows it at last: it does not come back into Rune.
    apple.tracks(
        "p.road",
        vec![
            song("i.1", Some("101")),
            song("i.2", Some("102")),
            song("a.103", Some("103")),
            song("i.5", Some("105")),
        ],
    );
    assert_eq!(synced(&binding).await, told_each_time());
    assert!(
        !tracks_of(&rune_playlist(&binding, "Road").await).contains(&"i.5"),
        "i.5 came back"
    );
}

#[tokio::test]
async fn the_likes_wait_while_the_sync_state_cannot_be_used() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.ratings(&[("i.1", 1)], &[]);
    let (_dir, binding) = signed_in(&apple);
    let kept = br#"{"format": 99}"#.to_vec();
    binding
        .rune_playlists
        .write_sync_state(kept.clone())
        .await
        .unwrap();
    apple_music_import::import(&binding).await;
    // They come in at a later sign-in, with the base they come with (CodeRabbit 4798969787);
    // the state is left as it was.
    assert!(!liked(&binding, &["i.1", "catalog:101"]).await);
    assert!(!binding.rune_likes.imported().await);
    assert_eq!(
        binding.rune_playlists.sync_state().await.unwrap(),
        Some(kept)
    );
}

#[tokio::test]
async fn an_import_tells_the_account_by_the_songs_it_read_under_its_own_sign_in() {
    // A's import brought Road in, and could not read Jazz; A's songs are kept.
    let apple = Apple::start().await;
    apple.songs(vec![song("i.a1", Some("101"))]);
    apple.playlists(vec![
        playlist("p.road", "Road", true),
        playlist("p.jazz", "Jazz", true),
    ]);
    apple.tracks("p.road", vec![song("i.a1", Some("101"))]);
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.jazz/tracks",
        Reply::fixture_status(500, "error_server.json"),
    );
    let (_dir, binding) = signed_in(&apple);
    apple_music_import::import(&binding).await;
    rune_playlist(&binding, "Road").await;
    // B signs in; B's songs cannot be read yet, so the songs kept are A's still.
    apple.server.set(
        "GET",
        "/v1/me/library/songs",
        Reply::fixture_status(500, "error_server.json"),
    );
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-of-b").unwrap());
    apple.playlists(vec![playlist("p.b1", "Theirs", true)]);
    apple.tracks("p.b1", vec![song("i.b1", Some("101"))]);
    apple.children("p.root", vec![playlist("p.b1", "Theirs", true)]);
    // B's playlists alone cannot tell the account while the state knows A's songs: Theirs
    // comes in once B's songs read (owner R4 #4).
    apple_music_import::import(&binding).await;
    assert!(
        !binding
            .rune_playlists
            .list()
            .await
            .unwrap()
            .iter()
            .any(|playlist| playlist.name == "Theirs")
    );
    // B's songs read now; Apple does not know Road.
    apple.songs(vec![song("i.b1", Some("101"))]);
    apple_music_import::import(&binding).await;
    rune_playlist(&binding, "Theirs").await;
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.road",
        Reply::fixture_status(404, "error_not_found.json"),
    );
    three_syncs_delete_nothing(&apple, &binding).await;
    rune_playlist(&binding, "Road").await;
}

#[tokio::test]
async fn likes_noted_by_an_import_but_not_kept_in_rune_come_in_at_the_sync() {
    // An import noted i.1, which Apple likes, and stopped before Rune kept it.
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.ratings(&[("i.1", 1)], &[("101", 1)]);
    let (_dir, binding) = signed_in(&apple);
    put_state(
        &binding,
        json!({"format": 1, "token_hash": hash_of(USER_TOKEN), "likes": ["catalog:101"]}),
    )
    .await;
    // The likes cannot be read at the first sync, which is not the end of their import.
    apple.server.set(
        "GET",
        "/v1/me/ratings/library-songs",
        Reply::fixture_status(500, "error_server.json"),
    );
    sync(&binding).await;
    assert!(!binding.rune_likes.imported().await);
    apple.ratings(&[("i.1", 1)], &[("101", 1)]);
    let summary = synced(&binding).await;
    assert_eq!(summary.likes_pulled, 1, "{summary:?}");
    assert!(binding.rune_likes.imported().await);
    let likes = binding.rune_likes.list().await.unwrap();
    assert!(likes.iter().any(|like| like.liked), "{likes:?}");
    assert_eq!(synced(&binding).await, AppleMusicSyncSummary::default());
}

#[tokio::test]
async fn likes_noted_by_an_import_that_apple_unliked_since_do_not_come_in() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.ratings(&[], &[]);
    let (_dir, binding) = signed_in(&apple);
    put_state(
        &binding,
        json!({"format": 1, "token_hash": hash_of(USER_TOKEN), "likes": ["catalog:101"]}),
    )
    .await;
    let mut since = apple.server.seen().len();
    synced(&binding).await;
    assert!(
        binding
            .rune_likes
            .list()
            .await
            .unwrap()
            .iter()
            .all(|like| !like.liked)
    );
    assert_eq!(apple.writes(&mut since), Vec::new());
    assert_eq!(
        state::read(&binding).await.unwrap().unwrap().likes,
        Some(BTreeSet::new())
    );
}

#[tokio::test]
async fn the_holding_playlist_missing_from_the_list_is_read_empty_twice_anew() {
    let (apple, _dir, binding) = after_two_syncs().await;
    apple.tracks("p.hold", Vec::new());
    apple.accept("POST", "/v1/me/library/playlists/p.hold/tracks");
    let mut since = apple.server.seen().len();
    // Read empty once.
    assert_eq!(synced(&binding).await, told_each_time());
    // Apple leaves it out of the list once, though it is there.
    let listed = || {
        vec![
            playlist("p.road", "Road", true),
            playlist("p.focus", "Focus", true),
            json!({"id": "p.fav", "type": "library-playlists",
                "attributes": {"name": "Favorite Songs", "canEdit": false, "hasCatalog": false}}),
            playlist("p.mine", "Mine", true),
        ]
    };
    apple.playlists(listed());
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.hold",
        data(with_holding(Vec::new())),
    );
    let pending_empty = async || {
        state::read(&binding)
            .await
            .unwrap()
            .unwrap()
            .pending_empty
            .contains("p.hold")
    };
    assert!(pending_empty().await);
    let _ = sync(&binding).await;
    assert!(!pending_empty().await);
    // Listed again, and read empty once more: once since it was missing, so nothing goes to it.
    apple.playlists(with_holding(listed()));
    synced(&binding).await;
    assert!(pending_empty().await);
    assert_eq!(apple.writes(&mut since), Vec::new());
}

/// From the R17 review: a read of the songs begun under the sign-in before, still under way when
/// another account signs in, must not tell the sync that the new account is the old one.
#[tokio::test]
async fn songs_read_begun_under_the_sign_in_before_do_not_tell_the_account() {
    let (apple, _dir, binding) = after_two_syncs().await;
    let songs_path = "/v1/me/library/songs";
    let before = apple.server.seen_for("GET", songs_path).len();
    let release = apple.server.hold("GET", songs_path);
    // A read of A's songs is under way, as a refresh of the lists in the background would be.
    let reading = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move { binding.read_current_songs().await.map(|songs| songs.len()) }
    });
    asked_again(&apple, "GET", songs_path, before).await;
    // Apple answers as B from now on; B signs in.
    apple.songs(vec![song("i.other", Some("999"))]);
    apple.playlists(vec![playlist("p.theirs", "Theirs", true)]);
    apple.tracks("p.theirs", vec![song("i.other", Some("999"))]);
    apple.children("p.root", vec![playlist("p.theirs", "Theirs", true)]);
    apple.ratings(&[], &[]);
    for id in ["p.road", "p.focus", "p.fav", "p.mine"] {
        apple.server.set(
            "GET",
            &format!("/v1/me/library/playlists/{id}"),
            Reply::fixture_status(404, "error_not_found.json"),
        );
    }
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-of-b").unwrap());
    let syncing = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move { sync(&binding).await }
    });
    // B's read of the songs is asked while A's is held still.
    asked_again(&apple, "GET", songs_path, before + 1).await;
    // A's read answers first, with A's songs; then every read of B's.
    for _ in 0..50 {
        release.one();
    }
    let (failure, summary) = syncing.await.unwrap();
    assert_eq!(failure, None);
    assert!(summary.account_changed, "{summary:?}");
    assert_eq!(summary.unlikes_pulled, 0, "{summary:?}");
    let _ = reading.await;
    for _ in 0..3 {
        let (failure, summary) = sync(&binding).await;
        assert_eq!(failure, None);
        assert_eq!(summary.playlists_removed, 0, "{summary:?}");
        assert_eq!(summary.unlikes_pulled, 0, "{summary:?}");
    }
    rune_playlist(&binding, "Road").await;
}

/// The ids of the account kept beside the records (see `apple_music_account::note`): its songs
/// and its playlists.
async fn account_ids(binding: &AppleMusicBinding) -> (Vec<String>, Vec<String>) {
    let bytes = binding.rune_playlists.account().await.unwrap_or_default();
    let ids: Value = serde_json::from_slice(&bytes).unwrap_or_default();
    let list = |kind: &str| -> Vec<String> {
        ids[kind]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|id| id.as_str().map(str::to_owned))
            .collect()
    };
    (list("songs"), list("playlists"))
}

/// A's library, Road and Jazz, imported but for Jazz, which could not be read.
async fn account_a_imported() -> (Apple, TempDir, Arc<AppleMusicBinding>) {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.a1", Some("101")), song("i.a2", Some("102"))]);
    apple.playlists(vec![
        playlist("p.road", "Road", true),
        playlist("p.jazz", "Jazz", true),
    ]);
    apple.tracks("p.road", vec![song("i.a1", Some("101"))]);
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.jazz/tracks",
        Reply::fixture_status(500, "error_server.json"),
    );
    apple.children(
        "p.root",
        vec![
            playlist("p.road", "Road", true),
            playlist("p.jazz", "Jazz", true),
        ],
    );
    apple.ratings(&[], &[]);
    let (dir, binding) = signed_in(&apple);
    apple_music_import::import(&binding).await;
    assert_eq!(
        account_ids(&binding).await,
        (
            vec!["i.a1".to_owned(), "i.a2".to_owned()],
            vec!["p.jazz".to_owned(), "p.road".to_owned()]
        )
    );
    (apple, dir, binding)
}

#[tokio::test]
async fn the_ids_of_the_account_grow_with_a_new_token_of_the_same_account() {
    let (apple, _dir, binding) = account_a_imported().await;
    // The user removed i.a1 and added i.a3, and signs in again with a new token.
    apple.songs(vec![song("i.a2", Some("102")), song("i.a3", Some("103"))]);
    apple.tracks("p.jazz", Vec::new());
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-again").unwrap());
    let (failure, _) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(
        account_ids(&binding).await.0,
        ["i.a1", "i.a2", "i.a3"].map(str::to_owned)
    );
}

#[tokio::test]
async fn the_ids_of_the_account_follow_the_account_signed_in_there_and_back() {
    let (apple, _dir, binding) = account_a_imported().await;
    account_b(&apple, &binding);
    let (failure, _) = sync(&binding).await;
    assert_eq!(failure, None);
    // Only B's: the records are used by B now.
    assert_eq!(
        account_ids(&binding).await,
        (vec!["i.b1".to_owned()], vec!["p.b1".to_owned()])
    );
    // A signs in again.
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, USER_TOKEN).unwrap());
    apple.songs(vec![song("i.a1", Some("101")), song("i.a2", Some("102"))]);
    apple.playlists(vec![
        playlist("p.road", "Road", true),
        playlist("p.jazz", "Jazz", true),
    ]);
    apple.tracks("p.jazz", Vec::new());
    apple.children(
        "p.root",
        vec![
            playlist("p.road", "Road", true),
            playlist("p.jazz", "Jazz", true),
        ],
    );
    apple.ratings(&[], &[]);
    let (failure, _) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(
        account_ids(&binding).await,
        (
            vec!["i.a1".to_owned(), "i.a2".to_owned()],
            vec!["p.jazz".to_owned(), "p.road".to_owned()]
        )
    );
}

#[tokio::test]
async fn the_ids_of_another_account_whose_songs_cannot_be_read_hold_none_of_the_last_one() {
    let (apple, _dir, binding) = account_a_imported().await;
    // B signs in; B's songs cannot be read, so the songs kept are A's still.
    apple.server.set(
        "GET",
        "/v1/me/library/songs",
        Reply::fixture_status(500, "error_server.json"),
    );
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-of-b").unwrap());
    apple.playlists(vec![playlist("p.b1", "Theirs", true)]);
    apple.tracks("p.b1", vec![song("i.b1", Some("101"))]);
    apple.children("p.root", vec![playlist("p.b1", "Theirs", true)]);
    apple_music_import::import(&binding).await;
    // B's playlists alone tell the account.
    assert_eq!(
        account_ids(&binding).await,
        (Vec::new(), vec!["p.b1".to_owned()])
    );
}

#[tokio::test]
async fn an_empty_library_signed_in_keeps_the_ids_of_the_account_before() {
    let (apple, _dir, binding) = account_a_imported().await;
    let before = account_ids(&binding).await;
    // B holds nothing: no id of B can tell its account.
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-of-b").unwrap());
    apple.songs(Vec::new());
    apple.playlists(Vec::new());
    apple.children("p.root", Vec::new());
    apple_music_import::import(&binding).await;
    let _ = sync(&binding).await;
    assert_eq!(account_ids(&binding).await, before);
}

// R21: what a sync writes to Apple is noted before it is sent (invariant A), what ends a step is
// noted only once each thing noted of it was done (invariant B), and what is read under one
// sign-in is never taken for another's (invariant C).

/// An account of one library song, i.1, the copy of catalog 101, which the user likes, and one
/// playlist, Road, that holds it; synced once, which brings both into Rune. Its recommendations
/// cannot be read, so no read of them is kept, nor read again behind a sign-in.
async fn one_song_synced() -> (Apple, TempDir, Arc<AppleMusicBinding>) {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.playlists(vec![playlist("p.road", "Road", true)]);
    apple.tracks("p.road", vec![song("i.1", Some("101"))]);
    apple.children("p.root", vec![playlist("p.road", "Road", true)]);
    apple.ratings(&[("i.1", 1)], &[("101", 1)]);
    apple.server.set(
        "GET",
        "/v1/me/recommendations",
        Reply::fixture_status(500, "error_server.json"),
    );
    let (dir, binding) = signed_in(&apple);
    let summary = synced(&binding).await;
    assert_eq!(summary.likes_pulled, 1, "{summary:?}");
    assert_eq!(summary.playlists_pulled, 1, "{summary:?}");
    (apple, dir, binding)
}

/// Owner R4 #1, CodeRabbit 4798947509: the count of the library's own songs a read begun under
/// the sign-in before gives, ending after the sync's own read, is not the sync's.
#[tokio::test]
async fn a_song_count_read_under_the_sign_in_before_does_not_pass_for_the_sync_s() {
    let (apple, _dir, binding) = one_song_synced().await;
    let road_tracks = "/v1/me/library/playlists/p.road/tracks";
    let before = apple.server.seen_for("GET", road_tracks).len();
    let road = apple.server.hold("GET", road_tracks);
    // A read of the songs under the sign-in now is under way: it counted i.1, and waits for Road.
    let reading = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move { binding.read_current_songs().await.map(|songs| songs.len()) }
    });
    asked_again(&apple, "GET", road_tracks, before).await;
    // The library's own songs read empty from now on, as Apple answers for a while; Road is
    // listed still, not among the playlists the song list joins.
    apple.songs(Vec::new());
    apple.playlists(vec![json!({"id": "p.road", "type": "library-playlists",
        "attributes": {"name": "Road", "canEdit": false, "hasCatalog": true}})]);
    apple.ratings(&[], &[]);
    let recommendations = "/v1/me/recommendations";
    apple.server.set("GET", recommendations, data(Vec::new()));
    let asked_before = apple.server.seen_for("GET", recommendations).len();
    let paused = apple.server.hold("GET", recommendations);
    // The same account signs in again, with a new token, and syncs: it reads the songs, then
    // waits for the recommendations.
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-again").unwrap());
    let syncing = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move { sync(&binding).await }
    });
    asked_again(&apple, "GET", recommendations, asked_before).await;
    // The read begun before ends now, after the sync's own.
    road.one();
    let _ = reading.await;
    for _ in 0..10 {
        road.one();
        paused.one();
    }
    let (failure, summary) = syncing.await.unwrap();
    assert_eq!(failure, None);
    // The library's songs read empty: the likes wait, and none is taken back from Rune.
    assert_eq!(summary.unlikes_pulled, 0, "{summary:?}");
    assert_eq!(summary.failed_items, 1, "{summary:?}");
    assert!(liked(&binding, &["i.1"]).await);
}

/// The songs Rune adds to Road, which Apple does not hold.
async fn add_to_road(binding: &AppleMusicBinding, tracks: &[&str]) {
    let road = rune_playlist(binding, "Road").await;
    for track in tracks {
        binding
            .rune_playlists
            .add(&road.id, track, about(None), None)
            .await
            .unwrap();
    }
}

/// What the sync state on disk notes of the Apple playlist `id`.
async fn base_of(binding: &AppleMusicBinding, id: &str) -> PlaylistBase {
    state::read(binding)
        .await
        .unwrap()
        .unwrap()
        .playlists
        .into_iter()
        .find(|base| base.apple_id == id)
        .unwrap_or_else(|| panic!("no base of {id}"))
}

/// Owner R4 #2, CodeRabbit 4798947541: songs are noted as appended on disk before they are sent,
/// so a sync that stops before Apple answers, as when Rune quits, never sends them again.
#[tokio::test]
async fn songs_are_noted_as_appended_before_they_are_sent() {
    let (apple, _dir, binding) = one_song_synced().await;
    add_to_road(&binding, &["catalog:102"]).await;
    let path = "/v1/me/library/playlists/p.road/tracks";
    apple.accept("POST", path);
    let answer = apple.server.hold("POST", path);
    let syncing = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move { sync(&binding).await }
    });
    asked(&apple, "POST", path).await;
    // Rune stops here, before Apple answers: what is on disk tells the songs were sent.
    assert_eq!(base_of(&binding, "p.road").await.appended, ["catalog:102"]);
    answer.one();
    let (failure, summary) = syncing.await.unwrap();
    assert_eq!(failure, None);
    assert_eq!(summary.tracks_pushed, 1, "{summary:?}");
}

/// R36 review: Apple lets the user append no longer, and Rune adds a copy of `b`, which stays in
/// Rune alone; then Apple lets the user append again, and adds a copy of `b` of its own. The sync
/// takes Apple's copy into Rune and appends Rune's. Rune stops before Apple answers the append:
/// what is on disk then holds the copy Rune took from Apple as Apple's, so the next sync takes
/// neither copy for the other, and appends nothing again.
#[tokio::test]
async fn a_copy_taken_from_apple_as_rune_appends_one_of_its_song_is_not_appended_back() {
    let (apple, _dir, binding) = one_song_synced().await;
    apple.songs(vec![song("i.1", Some("101")), song("i.2", Some("102"))]);
    let listed = |can_edit: bool| {
        apple.playlists(vec![playlist("p.road", "Road", can_edit)]);
        apple.children("p.root", vec![playlist("p.road", "Road", can_edit)]);
    };
    listed(false);
    add_to_road(&binding, &["catalog:102"]).await;
    let summary = synced(&binding).await;
    assert_eq!(summary.read_only_playlist_edits, 1, "{summary:?}");
    listed(true);
    apple.tracks(
        "p.road",
        vec![song("i.1", Some("101")), song("i.2", Some("102"))],
    );
    let path = "/v1/me/library/playlists/p.road/tracks";
    apple.accept("POST", path);
    let answer = apple.server.hold("POST", path);
    let syncing = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move { sync(&binding).await }
    });
    asked(&apple, "POST", path).await;
    // Rune quits here, once Apple took the append and before it answers.
    let on_disk = state::read(&binding).await.unwrap().unwrap();
    answer.one();
    let _ = syncing.await;
    state::write(&binding, &on_disk).await.unwrap();
    assert_eq!(
        tracks_of(&rune_playlist(&binding, "Road").await),
        ["i.1", "catalog:102", "i.2"]
    );
    let mut since = apple.server.seen().len();
    let mut failed = 0;
    for _ in 0..2 {
        let (failure, summary) = sync(&binding).await;
        assert_eq!(failure, None);
        failed += summary.failed_items;
    }
    assert_eq!(apple.writes(&mut since), Vec::new());
    assert_eq!(failed, 0);
    assert_eq!(
        tracks_of(&rune_playlist(&binding, "Road").await),
        ["i.1", "catalog:102", "i.2"]
    );
}

/// Road holds `i.1` on both sides; Rune adds `i.3`, which a sync appends to Apple, and Apple
/// adds `i.2`, which the sync takes into Rune.
async fn both_sides_added() -> (Apple, TempDir, Arc<AppleMusicBinding>) {
    let (apple, dir, binding) = one_song_synced().await;
    apple.songs(vec![
        song("i.1", Some("101")),
        song("i.2", Some("102")),
        song("i.3", Some("103")),
    ]);
    add_to_road(&binding, &["catalog:103"]).await;
    apple.tracks(
        "p.road",
        vec![song("i.1", Some("101")), song("i.2", Some("102"))],
    );
    (apple, dir, binding)
}

/// Whether the sync state `bytes` notes `i.3` as appended.
fn notes_i3_appended(bytes: &[u8]) -> bool {
    serde_json::from_slice::<state::SyncState>(bytes).is_ok_and(|state| {
        state
            .playlists
            .iter()
            .any(|base| base.appended.iter().any(|key| key == "catalog:103"))
    })
}

/// Fails every write of the sync state from the one after the first that `from` tells, as Rune
/// quitting there leaves the disk.
fn quit_after(binding: &AppleMusicBinding, from: fn(&[u8]) -> bool) {
    let mut quit = false;
    binding
        .rune_playlists
        .fail_sync_state_writes(Some(Box::new(move |bytes| {
            let fails = quit;
            quit |= from(bytes);
            fails
        })));
}

/// The syncs after the user removed `i.2` on Apple, Apple showing `i.3` or not: Rune removes
/// `i.2` too, and keeps `i.3`; `i.3` is appended `appends` times, and `i.2` never.
async fn i2_removed_on_apple(
    apple: &Apple,
    binding: &Arc<AppleMusicBinding>,
    shown: bool,
    appends: usize,
) {
    binding.rune_playlists.fail_sync_state_writes(None);
    let mut tracks = vec![song("i.1", Some("101"))];
    if shown {
        tracks.push(song("i.3", Some("103")));
    }
    apple.tracks("p.road", tracks);
    let path = "/v1/me/library/playlists/p.road/tracks";
    apple.accept("POST", path);
    let mut since = apple.server.seen().len();
    for _ in 0..3 {
        let (failure, summary) = sync(binding).await;
        assert_eq!(failure, None);
        assert_eq!(summary.failed_items, 0, "{summary:?}");
    }
    let appended = write(
        &format!("POST {path}"),
        json!({"data": [{"id": "103", "type": "songs"}]}),
    );
    assert_eq!(apple.writes(&mut since), vec![appended; appends]);
    assert_eq!(
        tracks_of(&rune_playlist(binding, "Road").await),
        ["i.1", "catalog:103"]
    );
}

/// R37 review: Rune quits after it wrote the merge into the Rune playlist and before it noted
/// the base: the next sync takes what it noted of the merge, so `i.2`, which Rune took from
/// Apple, is Apple's, and goes as Apple removes it, rather than being sent back.
#[tokio::test]
async fn a_sync_that_quits_after_it_wrote_rune_knows_what_it_took_from_apple() {
    let (apple, _dir, binding) = both_sides_added().await;
    quit_after(&binding, |bytes| {
        serde_json::from_slice::<state::SyncState>(bytes)
            .is_ok_and(|state| !state.merging.is_empty())
    });
    let (failure, _) = sync(&binding).await;
    assert_eq!(
        failure,
        Some(AppleMusicSyncFailure::LocalRecordsUnavailable)
    );
    assert_eq!(
        tracks_of(&rune_playlist(&binding, "Road").await),
        ["i.1", "catalog:103", "i.2"]
    );
    i2_removed_on_apple(&apple, &binding, false, 1).await;
}

/// R37 review: the note of an append cannot be written: nothing is sent, and the end of the sync
/// notes the songs as not sent, so the next sync sends them.
#[tokio::test]
async fn songs_whose_append_could_not_be_noted_are_not_noted_as_sent() {
    let (apple, _dir, binding) = both_sides_added().await;
    let mut failed = false;
    binding
        .rune_playlists
        .fail_sync_state_writes(Some(Box::new(move |bytes| {
            let fails = !failed && notes_i3_appended(bytes);
            failed |= fails;
            fails
        })));
    let path = "/v1/me/library/playlists/p.road/tracks";
    apple.accept("POST", path);
    let mut since = apple.server.seen().len();
    let (failure, _) = sync(&binding).await;
    assert_eq!(
        failure,
        Some(AppleMusicSyncFailure::LocalRecordsUnavailable)
    );
    assert_eq!(apple.writes(&mut since), Vec::new());
    assert!(!notes_i3_appended(
        &binding.rune_playlists.sync_state().await.unwrap().unwrap()
    ));
    i2_removed_on_apple(&apple, &binding, false, 1).await;
}

/// R37 review: Rune quits once it noted the append, before Apple took it: the songs count as
/// sent, and are not sent again, while `i.2` goes as Apple removes it.
#[tokio::test]
async fn a_sync_that_quits_before_it_sends_an_append_noted_sends_it_never() {
    let (apple, _dir, binding) = both_sides_added().await;
    quit_after(&binding, notes_i3_appended);
    // Apple never takes it: as Rune quitting before it sends it leaves Apple.
    apple.server.set(
        "POST",
        "/v1/me/library/playlists/p.road/tracks",
        Reply::fixture_status(403, "error_forbidden.json"),
    );
    let (failure, _) = sync(&binding).await;
    assert_eq!(
        failure,
        Some(AppleMusicSyncFailure::LocalRecordsUnavailable)
    );
    i2_removed_on_apple(&apple, &binding, false, 0).await;
}

/// R37 review: Rune quits once Apple took the append, before it answers or the sync ends: the
/// songs are not sent again, and `i.2` goes as Apple removes it.
#[tokio::test]
async fn a_sync_that_quits_after_it_sends_an_append_sends_it_once() {
    let (apple, _dir, binding) = both_sides_added().await;
    quit_after(&binding, notes_i3_appended);
    apple.accept("POST", "/v1/me/library/playlists/p.road/tracks");
    let (failure, _) = sync(&binding).await;
    assert_eq!(
        failure,
        Some(AppleMusicSyncFailure::LocalRecordsUnavailable)
    );
    i2_removed_on_apple(&apple, &binding, true, 0).await;
}

/// R37 review: Apple refuses the append, and Rune quits right after it noted so: the base it
/// left on disk holds `i.2` as Apple's, so `i.2` goes as Apple removes it, and `i.3` is sent
/// again.
#[tokio::test]
async fn a_sync_that_quits_after_apple_refused_an_append_knows_what_it_took_from_apple() {
    let (apple, _dir, binding) = both_sides_added().await;
    // The note of the append, then its taking back, are written: no later write is.
    let mut seen = 0;
    binding
        .rune_playlists
        .fail_sync_state_writes(Some(Box::new(move |bytes| {
            let fails = seen == 2;
            if seen == 1 || notes_i3_appended(bytes) {
                seen = (seen + 1).min(2);
            }
            fails
        })));
    apple.server.set(
        "POST",
        "/v1/me/library/playlists/p.road/tracks",
        Reply::fixture_status(403, "error_forbidden.json"),
    );
    let (failure, summary) = sync(&binding).await;
    assert_eq!(
        failure,
        Some(AppleMusicSyncFailure::LocalRecordsUnavailable)
    );
    assert_eq!(summary.failed_items, 1, "{summary:?}");
    assert!(!notes_i3_appended(
        &binding.rune_playlists.sync_state().await.unwrap().unwrap()
    ));
    i2_removed_on_apple(&apple, &binding, false, 1).await;
}

/// R37 review: Apple took the append, and the end of the sync cannot be noted: the note of the
/// append stands, so the songs are not sent again, and `i.2` goes as Apple removes it.
#[tokio::test]
async fn songs_appended_by_a_sync_whose_end_could_not_be_noted_are_not_sent_again() {
    let (apple, _dir, binding) = both_sides_added().await;
    let path = "/v1/me/library/playlists/p.road/tracks";
    apple.accept("POST", path);
    let answer = apple.server.hold("POST", path);
    let syncing = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move { sync(&binding).await }
    });
    asked(&apple, "POST", path).await;
    binding
        .rune_playlists
        .fail_sync_state_writes(Some(Box::new(|_| true)));
    answer.one();
    let (failure, summary) = syncing.await.unwrap();
    assert_eq!(
        failure,
        Some(AppleMusicSyncFailure::LocalRecordsUnavailable)
    );
    assert_eq!(summary.tracks_pushed, 1, "{summary:?}");
    i2_removed_on_apple(&apple, &binding, true, 0).await;
}

/// Keeps, without failing it, the first write of the sync state that `when` tells, which the
/// test puts back on disk as Rune quitting there leaves it (see `put_back`).
fn keep_state_at(
    binding: &AppleMusicBinding,
    when: fn(&[u8]) -> bool,
) -> Arc<std::sync::Mutex<Option<Vec<u8>>>> {
    let kept = Arc::new(std::sync::Mutex::new(None));
    let keeping = Arc::clone(&kept);
    binding
        .rune_playlists
        .fail_sync_state_writes(Some(Box::new(move |bytes| {
            let mut kept = keeping.lock().unwrap();
            if kept.is_none() && when(bytes) {
                *kept = Some(bytes.to_vec());
            }
            false
        })));
    kept
}

/// Puts back the sync state `kept` and the Rune playlist `playlist`, as Rune quitting where the
/// state was kept leaves them.
async fn put_back(
    binding: &AppleMusicBinding,
    kept: &std::sync::Mutex<Option<Vec<u8>>>,
    playlist: StoredPlaylist,
) {
    binding.rune_playlists.fail_sync_state_writes(None);
    let bytes = kept.lock().unwrap().take().expect("the state was kept");
    binding
        .rune_playlists
        .write_sync_state(bytes)
        .await
        .unwrap();
    let now = binding.rune_playlists.playlist(&playlist.id).await.unwrap();
    assert!(
        binding
            .rune_playlists
            .replace_if_unchanged(now, Some(playlist), None)
            .await
            .unwrap()
    );
}

/// Whether the sync state `bytes` notes a merge under way.
fn notes_merging(bytes: &[u8]) -> bool {
    serde_json::from_slice::<state::SyncState>(bytes).is_ok_and(|state| !state.merging.is_empty())
}

/// R38 review: Rune quits after it wrote the merge into the Rune playlist and before it noted
/// the base, and the user adds `i.4` to the playlist before the next sync. The merge stands all
/// the same: `i.2` is Apple's, and goes as Apple removes it, while `i.3` and `i.4` are sent.
#[tokio::test]
async fn a_merge_written_before_rune_quit_stands_though_the_user_changed_the_playlist() {
    let (apple, _dir, binding) = both_sides_added().await;
    apple.songs(vec![
        song("i.1", Some("101")),
        song("i.2", Some("102")),
        song("i.3", Some("103")),
        song("i.4", Some("104")),
    ]);
    quit_after(&binding, notes_merging);
    let (failure, _) = sync(&binding).await;
    assert_eq!(
        failure,
        Some(AppleMusicSyncFailure::LocalRecordsUnavailable)
    );
    binding.rune_playlists.fail_sync_state_writes(None);
    add_to_road(&binding, &["catalog:104"]).await;
    apple.tracks("p.road", vec![song("i.1", Some("101"))]);
    let path = "/v1/me/library/playlists/p.road/tracks";
    apple.accept("POST", path);
    let mut since = apple.server.seen().len();
    for _ in 0..3 {
        let (failure, summary) = sync(&binding).await;
        assert_eq!(failure, None);
        assert_eq!(summary.failed_items, 0, "{summary:?}");
    }
    assert_eq!(
        apple.writes(&mut since),
        [write(
            &format!("POST {path}"),
            json!({"data": [{"id": "103", "type": "songs"}, {"id": "104", "type": "songs"}]}),
        )]
    );
    assert_eq!(
        tracks_of(&rune_playlist(&binding, "Road").await),
        ["i.1", "catalog:103", "catalog:104"]
    );
}

/// R38 review (Opus): as above, but the user moves `i.2`, which the sync took from Apple, to the
/// front of Road before the next sync.
#[tokio::test]
async fn a_merge_written_before_rune_quit_stands_though_the_user_moved_an_entry() {
    let (apple, _dir, binding) = both_sides_added().await;
    quit_after(&binding, notes_merging);
    let (failure, _) = sync(&binding).await;
    assert_eq!(
        failure,
        Some(AppleMusicSyncFailure::LocalRecordsUnavailable)
    );
    binding.rune_playlists.fail_sync_state_writes(None);
    let road = rune_playlist(&binding, "Road").await;
    let last = road.entries.last().unwrap().occurrence.clone();
    binding
        .rune_playlists
        .move_entry(&road.id, &last, 0)
        .await
        .unwrap();
    i2_removed_on_apple(&apple, &binding, false, 1).await;
}

/// R38 review: Rune quits after it wrote a merge into the Rune playlist and before it noted the
/// base; the next sync, as Apple added `i.5`, quits too, after it noted its own merge and before
/// it wrote it. The first merge still stands: `i.2` goes as Apple removes it, and is not sent.
#[tokio::test]
async fn a_merge_written_before_rune_quit_stands_through_another_stop() {
    let (apple, _dir, binding) = both_sides_added().await;
    apple.songs(vec![
        song("i.1", Some("101")),
        song("i.2", Some("102")),
        song("i.3", Some("103")),
        song("i.5", Some("105")),
    ]);
    quit_after(&binding, notes_merging);
    let (failure, _) = sync(&binding).await;
    assert_eq!(
        failure,
        Some(AppleMusicSyncFailure::LocalRecordsUnavailable)
    );
    let written = rune_playlist(&binding, "Road").await;
    apple.tracks(
        "p.road",
        vec![
            song("i.1", Some("101")),
            song("i.2", Some("102")),
            song("i.5", Some("105")),
        ],
    );
    let path = "/v1/me/library/playlists/p.road/tracks";
    // Apple takes nothing, as the sync quits before it sends anything.
    apple.server.set(
        "POST",
        path,
        Reply::fixture_status(403, "error_forbidden.json"),
    );
    let kept = keep_state_at(&binding, |bytes| {
        serde_json::from_slice::<state::SyncState>(bytes).is_ok_and(|state| {
            state.merging.iter().any(|merging| {
                merging
                    .base
                    .rune_tracks
                    .iter()
                    .any(|key| key == "catalog:105")
            })
        })
    });
    let _ = sync(&binding).await;
    put_back(&binding, &kept, written).await;
    apple.tracks(
        "p.road",
        vec![song("i.1", Some("101")), song("i.5", Some("105"))],
    );
    apple.accept("POST", path);
    let mut since = apple.server.seen().len();
    for _ in 0..3 {
        let (failure, summary) = sync(&binding).await;
        assert_eq!(failure, None);
        assert_eq!(summary.failed_items, 0, "{summary:?}");
    }
    assert_eq!(
        apple.writes(&mut since),
        [write(
            &format!("POST {path}"),
            json!({"data": [{"id": "103", "type": "songs"}]}),
        )]
    );
    assert_eq!(
        tracks_of(&rune_playlist(&binding, "Road").await),
        ["i.1", "catalog:103", "i.5"]
    );
}

/// R38 review: Apple renames Road; the sync notes its merge and quits before it writes Rune.
/// The merge was not written, so the next sync takes Apple's name, rather than keep Rune's as one
/// Rune gave it.
#[tokio::test]
async fn a_rename_a_sync_quit_before_it_wrote_is_taken_at_the_next() {
    let (apple, _dir, binding) = one_song_synced().await;
    apple.playlists(vec![playlist("p.road", "Highway", true)]);
    apple.children("p.root", vec![playlist("p.road", "Highway", true)]);
    let road = rune_playlist(&binding, "Road").await;
    let kept = keep_state_at(&binding, notes_merging);
    let (failure, _) = sync(&binding).await;
    assert_eq!(failure, None);
    put_back(&binding, &kept, road).await;
    let summary = synced(&binding).await;
    assert_eq!(summary.local_only_renames, 0, "{summary:?}");
    rune_playlist(&binding, "Highway").await;
}

/// R38 review: another signs in as the sync is about to write what Apple removed into the Rune
/// playlist: nothing is written, and the sync is told as interrupted.
#[tokio::test]
async fn a_merge_is_not_written_into_rune_once_another_signs_in() {
    let (apple, _dir, binding) = one_song_synced().await;
    apple.songs(vec![song("i.1", Some("101")), song("i.2", Some("102"))]);
    apple.tracks(
        "p.road",
        vec![song("i.1", Some("101")), song("i.2", Some("102"))],
    );
    synced(&binding).await;
    assert_eq!(
        tracks_of(&rune_playlist(&binding, "Road").await),
        ["i.1", "i.2"]
    );
    apple.tracks("p.road", vec![song("i.1", Some("101"))]);
    let signing_in = Arc::downgrade(&binding);
    let mut signed_in = false;
    binding
        .rune_playlists
        .before_sync_write(Some(Box::new(move || {
            if !signed_in && let Some(binding) = signing_in.upgrade() {
                binding.sign_in(Tokens::new("another-developer-token", USER_TOKEN).unwrap());
                signed_in = true;
            }
        })));
    let (failure, _) = sync(&binding).await;
    assert_eq!(failure, Some(AppleMusicSyncFailure::Interrupted));
    assert_eq!(
        tracks_of(&rune_playlist(&binding, "Road").await),
        ["i.1", "i.2"]
    );
}

/// R39 review: a sync brings in a playlist Apple made since, and Rune quits after it made the
/// Rune playlist, before it noted the base; the user then removes `i.2` from it on Apple. The
/// next sync knows what both sides held as the playlist came in: `i.2` goes from Rune too, and
/// is not sent back.
#[tokio::test]
async fn a_playlist_brought_in_before_rune_quit_merges_from_what_came_in() {
    let (apple, _dir, binding) = one_song_synced().await;
    apple.songs(vec![song("i.1", Some("101")), song("i.2", Some("102"))]);
    let listed = vec![
        playlist("p.road", "Road", true),
        playlist("p.new", "New", true),
    ];
    apple.playlists(listed.clone());
    apple.children("p.root", listed);
    apple.tracks(
        "p.new",
        vec![song("i.1", Some("101")), song("i.2", Some("102"))],
    );
    quit_after(&binding, notes_merging);
    let (failure, _) = sync(&binding).await;
    assert_eq!(
        failure,
        Some(AppleMusicSyncFailure::LocalRecordsUnavailable)
    );
    assert_eq!(
        tracks_of(&rune_playlist(&binding, "New").await),
        ["i.1", "i.2"]
    );
    binding.rune_playlists.fail_sync_state_writes(None);
    apple.tracks("p.new", vec![song("i.1", Some("101"))]);
    apple.accept("POST", "/v1/me/library/playlists/p.new/tracks");
    let mut since = apple.server.seen().len();
    for _ in 0..3 {
        let (failure, summary) = sync(&binding).await;
        assert_eq!(failure, None);
        assert_eq!(summary.failed_items, 0, "{summary:?}");
    }
    assert_eq!(apple.writes(&mut since), Vec::new());
    assert_eq!(tracks_of(&rune_playlist(&binding, "New").await), ["i.1"]);
}

/// R39 review: another signs in as the sync is about to write into Rune that Apple unliked a
/// song: nothing is written, and the sync is told as interrupted.
#[tokio::test]
async fn a_like_is_not_written_into_rune_once_another_signs_in() {
    let (apple, _dir, binding) = one_song_synced().await;
    assert!(binding.rune_likes.is_liked(&["i.1"]).await.unwrap());
    apple.ratings(&[], &[]);
    let signing_in = Arc::downgrade(&binding);
    let mut signed_in = false;
    binding.rune_likes.before_set(Some(Box::new(move || {
        if !signed_in && let Some(binding) = signing_in.upgrade() {
            binding.sign_in(Tokens::new("another-developer-token", USER_TOKEN).unwrap());
            signed_in = true;
        }
    })));
    let (failure, _) = sync(&binding).await;
    assert_eq!(failure, Some(AppleMusicSyncFailure::Interrupted));
    assert!(binding.rune_likes.is_liked(&["i.1"]).await.unwrap());
}

/// R39 review: syncs that each note a merge and stop before they write it keep no more than one
/// note of it: those never written go.
#[tokio::test]
async fn merges_never_written_are_not_kept_one_after_another() {
    let (apple, _dir, binding) = one_song_synced().await;
    apple.playlists(vec![playlist("p.road", "Highway", true)]);
    apple.children("p.root", vec![playlist("p.road", "Highway", true)]);
    for round in 0..3 {
        // Another signs in, as the same account, before each writes the Rune playlist.
        let signing_in = Arc::downgrade(&binding);
        let mut signed_in = false;
        binding
            .rune_playlists
            .before_sync_write(Some(Box::new(move || {
                if !signed_in && let Some(binding) = signing_in.upgrade() {
                    let developer = format!("developer-token-{round}");
                    binding.sign_in(Tokens::new(&developer, USER_TOKEN).unwrap());
                    signed_in = true;
                }
            })));
        let (failure, _) = sync(&binding).await;
        assert_eq!(failure, Some(AppleMusicSyncFailure::Interrupted));
        rune_playlist(&binding, "Road").await;
    }
    let state = state::read(&binding).await.unwrap().unwrap();
    assert_eq!(state.merging.len(), 1);
    binding.rune_playlists.before_sync_write(None);
    synced(&binding).await;
    rune_playlist(&binding, "Highway").await;
    assert!(
        state::read(&binding)
            .await
            .unwrap()
            .unwrap()
            .merging
            .is_empty()
    );
}

/// Fails once the first write of the sync state that `when` tells, by the state it writes.
fn fail_once_when(binding: &AppleMusicBinding, when: fn(&state::SyncState) -> bool) {
    let mut failed = false;
    binding
        .rune_playlists
        .fail_sync_state_writes(Some(Box::new(move |bytes| {
            let fails = !failed
                && serde_json::from_slice::<state::SyncState>(bytes)
                    .is_ok_and(|state| when(&state));
            failed |= fails;
            fails
        })));
}

/// Road holds `i.1` on both sides, and Apple adds `i.2` to it, which the next sync takes into
/// Rune before it asks Apple anything: that sync changed Rune, and keeps what it did however it
/// ends.
async fn road_grown_on_apple() -> (Apple, TempDir, Arc<AppleMusicBinding>) {
    let (apple, dir, binding) = one_song_synced().await;
    apple.songs(vec![song("i.1", Some("101")), song("i.2", Some("102"))]);
    apple.tracks(
        "p.road",
        vec![song("i.1", Some("101")), song("i.2", Some("102"))],
    );
    (apple, dir, binding)
}

/// The sync state on disk.
async fn on_disk(binding: &AppleMusicBinding) -> state::SyncState {
    state::read(binding).await.unwrap().unwrap()
}

/// R40 review: the note of a request to make a playlist cannot be written: the request is not
/// sent, and the end of the sync, which keeps what it took into Rune, keeps no note of it, so the
/// next sync asks for the playlist.
#[tokio::test]
async fn a_playlist_whose_request_could_not_be_noted_is_asked_for_at_the_next_sync() {
    let (apple, _dir, binding) = road_grown_on_apple().await;
    let mine = binding
        .rune_playlists
        .create("Mine", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    binding
        .rune_playlists
        .add(&mine.id, "catalog:101", about(None), None)
        .await
        .unwrap();
    apple.makes_playlist("p.mine");
    fail_once_when(&binding, |state| !state.pending_creates.is_empty());
    let mut since = apple.server.seen().len();
    let (failure, _) = sync(&binding).await;
    assert_eq!(
        failure,
        Some(AppleMusicSyncFailure::LocalRecordsUnavailable)
    );
    assert_eq!(apple.writes(&mut since), Vec::new());
    assert!(on_disk(&binding).await.pending_creates.is_empty());
    assert_eq!(
        tracks_of(&rune_playlist(&binding, "Road").await),
        ["i.1", "i.2"]
    );
    let summary = synced(&binding).await;
    assert_eq!(summary.playlists_created, 1, "{summary:?}");
}

/// R40 review: as above, of a request to make a folder.
#[tokio::test]
async fn a_folder_whose_request_could_not_be_noted_is_asked_for_at_the_next_sync() {
    let (apple, _dir, binding) = road_grown_on_apple().await;
    let deep = binding.rune_playlists.create("Deep", "Work").await.unwrap();
    binding
        .rune_playlists
        .add(&deep.id, "catalog:101", about(None), None)
        .await
        .unwrap();
    let folders = "/v1/me/library/playlist-folders";
    apple.server.set(
        "POST",
        folders,
        Reply::json_status(
            201,
            json!({"data": [{"id": "f.work", "type": "library-playlist-folders"}]}),
        ),
    );
    apple.makes_playlist("p.deep");
    fail_once_when(&binding, |state| !state.folders_asked.is_empty());
    let (failure, _) = sync(&binding).await;
    assert_eq!(
        failure,
        Some(AppleMusicSyncFailure::LocalRecordsUnavailable)
    );
    assert!(apple.server.seen_for("POST", folders).is_empty());
    assert!(on_disk(&binding).await.folders_asked.is_empty());
    let summary = synced(&binding).await;
    assert_eq!(apple.server.seen_for("POST", folders).len(), 1);
    assert_eq!(summary.playlists_created, 1, "{summary:?}");
}

/// R40 review: as above, of the likes sent to Apple: none is noted as sent.
#[tokio::test]
async fn likes_whose_writes_could_not_be_noted_are_not_noted_as_sent() {
    let (apple, _dir, binding) = road_grown_on_apple().await;
    binding.rune_likes.set_liked(&["i.2"], true).await.unwrap();
    let path = "/v1/me/ratings/library-songs/i.2";
    apple.accept("PUT", path);
    fail_once_when(&binding, |state| !state.likes_pending.is_empty());
    let (failure, _) = sync(&binding).await;
    assert_eq!(
        failure,
        Some(AppleMusicSyncFailure::LocalRecordsUnavailable)
    );
    assert!(apple.server.seen_for("PUT", path).is_empty());
    assert!(on_disk(&binding).await.likes_pending.is_empty());
    let summary = synced(&binding).await;
    assert_eq!(summary.likes_pushed, 1, "{summary:?}");
    assert!(on_disk(&binding).await.likes_pending.is_empty());
}

/// R40 review: as above, of the request to make the playlist that holds the songs of mixes.
#[tokio::test]
async fn the_holding_playlist_whose_request_could_not_be_noted_is_asked_for_at_the_next_sync() {
    let (apple, _dir, binding) = mixes_and_likes(true).await;
    // Apple holds a playlist of its own, which the sync takes into Rune before anything else.
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.playlists(vec![playlist("p.road", "Road", true)]);
    apple.children("p.root", vec![playlist("p.road", "Road", true)]);
    apple.tracks("p.road", vec![song("i.1", Some("101"))]);
    apple.makes_playlist("p.hold");
    fail_once_when(&binding, |state| state.holding_asked.is_some());
    let create = "/v1/me/library/playlists";
    let (failure, _) = sync(&binding).await;
    assert_eq!(
        failure,
        Some(AppleMusicSyncFailure::LocalRecordsUnavailable)
    );
    assert!(apple.server.seen_for("POST", create).is_empty());
    let state = on_disk(&binding).await;
    assert!(state.holding_asked.is_none() && state.holding_sent.is_empty());
    rune_playlist(&binding, "Road").await;
    let summary = synced(&binding).await;
    assert_eq!(summary.holding_tracks_pushed, 2, "{summary:?}");
    assert_eq!(apple.server.seen_for("POST", create).len(), 1);
}

/// R40 review: syncs that each note a playlist to bring in and stop before they make it keep no
/// more than one note of it.
#[tokio::test]
async fn playlists_never_brought_in_are_not_noted_one_after_another() {
    let (apple, _dir, binding) = one_song_synced().await;
    let listed = vec![
        playlist("p.road", "Road", true),
        playlist("p.new", "New", true),
    ];
    apple.playlists(listed.clone());
    apple.children("p.root", listed);
    apple.tracks("p.new", vec![song("i.1", Some("101"))]);
    for round in 0..3 {
        // Another signs in, as the same account, before each makes the Rune playlist.
        let signing_in = Arc::downgrade(&binding);
        let mut signed_in = false;
        binding
            .rune_playlists
            .before_sync_write(Some(Box::new(move || {
                if !signed_in && let Some(binding) = signing_in.upgrade() {
                    let developer = format!("developer-token-{round}");
                    binding.sign_in(Tokens::new(&developer, USER_TOKEN).unwrap());
                    signed_in = true;
                }
            })));
        let (failure, _) = sync(&binding).await;
        assert_eq!(failure, Some(AppleMusicSyncFailure::Interrupted));
    }
    assert_eq!(on_disk(&binding).await.merging.len(), 1);
    binding.rune_playlists.before_sync_write(None);
    synced(&binding).await;
    assert_eq!(tracks_of(&rune_playlist(&binding, "New").await), ["i.1"]);
    assert!(on_disk(&binding).await.merging.is_empty());
}

/// Fails once the first write of the sync state after the first that `after` tells, by the
/// state it writes: the write that takes back what that one noted.
fn fail_once_after(binding: &AppleMusicBinding, after: fn(&state::SyncState) -> bool) {
    let mut stage = 0;
    binding
        .rune_playlists
        .fail_sync_state_writes(Some(Box::new(move |bytes| match stage {
            0 => {
                if serde_json::from_slice::<state::SyncState>(bytes)
                    .is_ok_and(|state| after(&state))
                {
                    stage = 1;
                }
                false
            }
            1 => {
                stage = 2;
                true
            }
            _ => false,
        })));
}

/// R41 review: Apple refuses a request to make a playlist, and the write that takes back its
/// note fails, in a sync that changed nothing else: the note is taken back all the same, so the
/// next sync asks for the playlist.
#[tokio::test]
async fn a_refused_request_whose_note_could_not_be_taken_back_is_asked_again() {
    let (apple, _dir, binding) = one_song_synced().await;
    let mine = binding
        .rune_playlists
        .create("Mine", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    binding
        .rune_playlists
        .add(&mine.id, "catalog:101", about(None), None)
        .await
        .unwrap();
    let create = "/v1/me/library/playlists";
    apple.server.set(
        "POST",
        create,
        Reply::fixture_status(403, "error_forbidden.json"),
    );
    fail_once_after(&binding, |state| !state.pending_creates.is_empty());
    let (failure, _) = sync(&binding).await;
    assert_eq!(
        failure,
        Some(AppleMusicSyncFailure::LocalRecordsUnavailable)
    );
    assert!(on_disk(&binding).await.pending_creates.is_empty());
    apple.makes_playlist("p.mine");
    let summary = synced(&binding).await;
    assert_eq!(summary.playlists_created, 1, "{summary:?}");
}

/// R41 review: as above, but the take-back fails as it reads the state, in a sync that changed
/// Rune too: what the sync keeps takes it back all the same.
#[tokio::test]
async fn a_refused_request_whose_note_could_not_be_read_back_is_asked_again() {
    let (apple, _dir, binding) = road_grown_on_apple().await;
    let mine = binding
        .rune_playlists
        .create("Mine", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    binding
        .rune_playlists
        .add(&mine.id, "catalog:101", about(None), None)
        .await
        .unwrap();
    apple.server.set(
        "POST",
        "/v1/me/library/playlists",
        Reply::fixture_status(403, "error_forbidden.json"),
    );
    use std::sync::atomic::{AtomicBool, Ordering};

    // The first read after the request was noted fails.
    let noted = Arc::new(AtomicBool::new(false));
    binding
        .rune_playlists
        .fail_sync_state_writes(Some(Box::new({
            let noted = Arc::clone(&noted);
            move |bytes| {
                if serde_json::from_slice::<state::SyncState>(bytes)
                    .is_ok_and(|state| !state.pending_creates.is_empty())
                {
                    noted.store(true, Ordering::SeqCst);
                }
                false
            }
        })));
    binding
        .rune_playlists
        .fail_sync_state_reads(Some(Box::new(move || noted.swap(false, Ordering::SeqCst))));
    let (failure, _) = sync(&binding).await;
    assert_eq!(
        failure,
        Some(AppleMusicSyncFailure::LocalRecordsUnavailable)
    );
    binding.rune_playlists.fail_sync_state_reads(None);
    binding.rune_playlists.fail_sync_state_writes(None);
    assert!(on_disk(&binding).await.pending_creates.is_empty());
    apple.makes_playlist("p.mine");
    let summary = synced(&binding).await;
    assert_eq!(summary.playlists_created, 1, "{summary:?}");
}

/// R41 review: Apple refuses an append, and the write that takes back its note fails, in a sync
/// that changed nothing else: the songs are not noted as sent, and go at the next sync.
#[tokio::test]
async fn songs_whose_refused_append_could_not_be_taken_back_go_at_the_next_sync() {
    let (apple, _dir, binding) = one_song_synced().await;
    add_to_road(&binding, &["catalog:102"]).await;
    let path = "/v1/me/library/playlists/p.road/tracks";
    apple.server.set(
        "POST",
        path,
        Reply::fixture_status(403, "error_forbidden.json"),
    );
    fail_once_after(&binding, |state| {
        state.playlists.iter().any(|base| !base.appended.is_empty())
    });
    let (failure, _) = sync(&binding).await;
    assert_eq!(
        failure,
        Some(AppleMusicSyncFailure::LocalRecordsUnavailable)
    );
    assert!(
        on_disk(&binding)
            .await
            .playlists
            .iter()
            .all(|base| base.appended.is_empty())
    );
    apple.accept("POST", path);
    assert_eq!(synced(&binding).await.tracks_pushed, 1);
}

/// R41 review, kept as it is: a request to make a playlist whose answer was not heard, and two
/// playlists Apple lists since that hold just what was asked, of its name, in its folder, made
/// after it was asked, as when the user made one of them by hand. Which is the answer no list of
/// Apple's tells, nor when each was made: the first by id is taken, so that the request waits
/// for none, and the other comes in as a playlist of its own at the next sync.
#[tokio::test]
async fn of_two_playlists_that_may_answer_a_lost_request_the_first_is_taken() {
    let (apple, _dir, binding) = lost_create().await;
    let mine = |id: &str| playlist(id, "Mine", true);
    apple.playlists(vec![mine("p.mine.a"), mine("p.mine.b")]);
    apple.children("p.root", vec![mine("p.mine.a"), mine("p.mine.b")]);
    for id in ["p.mine.a", "p.mine.b"] {
        apple.tracks(id, vec![song("i.1", Some("101")), song("i.6", Some("106"))]);
    }
    let mut since = apple.server.seen().len();
    synced(&binding).await;
    assert_eq!(
        rune_playlist(&binding, "Mine")
            .await
            .imported_from
            .as_deref(),
        Some("p.mine.a")
    );
    synced(&binding).await;
    assert_eq!(apple.writes(&mut since), Vec::new());
    let mut bound: Vec<Option<String>> = binding
        .rune_playlists
        .list()
        .await
        .unwrap()
        .iter()
        .filter(|playlist| playlist.name == "Mine")
        .map(|playlist| playlist.imported_from.clone())
        .collect();
    bound.sort();
    assert_eq!(
        bound,
        [Some("p.mine.a".to_owned()), Some("p.mine.b".to_owned())]
    );
}

/// R42 review: a sync that stops, as Apple refuses an append and the take-back of its note
/// fails, takes the note back as it ends, and keeps nothing else it noted: the rename the user
/// made in Rune is told again at the next sync, which appends the song.
#[tokio::test]
async fn a_failed_take_back_keeps_no_more_than_the_take_back() {
    let (apple, _dir, binding) = after_two_syncs().await;
    let road = rune_playlist(&binding, "Road").await;
    binding
        .rune_playlists
        .update(&road.id, "Road Trip", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    binding
        .rune_playlists
        .add(&road.id, "i.5", about(Some("105")), None)
        .await
        .unwrap();
    let path = "/v1/me/library/playlists/p.road/tracks";
    apple.server.set(
        "POST",
        path,
        Reply::fixture_status(403, "error_forbidden.json"),
    );
    fail_once_after(&binding, |state| {
        state.playlists.iter().any(|base| !base.appended.is_empty())
    });
    let (failure, summary) = sync(&binding).await;
    assert_eq!(
        failure,
        Some(AppleMusicSyncFailure::LocalRecordsUnavailable)
    );
    assert_eq!(summary.local_only_renames, 1);
    assert!(
        on_disk(&binding)
            .await
            .playlists
            .iter()
            .all(|base| base.appended.is_empty())
    );
    apple.accept("POST", path);
    let summary = synced(&binding).await;
    assert_eq!(summary.local_only_renames, 1, "{summary:?}");
    assert_eq!(summary.tracks_pushed, 1, "{summary:?}");
}

/// R43 review: a sync that changed Rune stops as Apple refuses a request to make a playlist and
/// the take-back of its note fails; another signs in as its end is kept, which is then not: the
/// take-back is made alone all the same.
#[tokio::test]
async fn a_failed_take_back_is_made_though_the_end_of_the_sync_is_not_kept() {
    let (apple, _dir, binding) = road_grown_on_apple().await;
    let mine = binding
        .rune_playlists
        .create("Mine", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    binding
        .rune_playlists
        .add(&mine.id, "catalog:101", about(None), None)
        .await
        .unwrap();
    apple.server.set(
        "POST",
        "/v1/me/library/playlists",
        Reply::fixture_status(403, "error_forbidden.json"),
    );
    // The note of the request is written; its take-back fails; as the end of the sync is about
    // to be kept, another signs in.
    let signing_in = Arc::downgrade(&binding);
    let mut stage = 0;
    binding
        .rune_playlists
        .fail_sync_state_writes(Some(Box::new(move |bytes| match stage {
            0 => {
                if serde_json::from_slice::<state::SyncState>(bytes)
                    .is_ok_and(|state| !state.pending_creates.is_empty())
                {
                    stage = 1;
                }
                false
            }
            1 => {
                stage = 2;
                true
            }
            2 => {
                stage = 3;
                if let Some(binding) = signing_in.upgrade() {
                    binding.sign_in(Tokens::new("another-developer-token", USER_TOKEN).unwrap());
                }
                false
            }
            _ => false,
        })));
    let (failure, _) = sync(&binding).await;
    assert_eq!(failure, Some(AppleMusicSyncFailure::Interrupted));
    assert!(on_disk(&binding).await.pending_creates.is_empty());
}

/// R44 review: a lost request is bound to what Apple made, which shows the songs asked, and Rune
/// quits before it notes the base. The user removes i.1 on Apple meanwhile: the next sync knows
/// Apple showed i.1, and removes it from Rune too, rather than wait for Apple to show it again.
#[tokio::test]
async fn a_lost_create_bound_before_rune_quit_knows_apple_showed_what_was_asked() {
    let (apple, _dir, binding) = lost_create().await;
    apple.playlists(vec![playlist("p.mine", "Mine", true)]);
    apple.children("p.root", vec![playlist("p.mine", "Mine", true)]);
    apple.tracks(
        "p.mine",
        vec![song("i.1", Some("101")), song("i.6", Some("106"))],
    );
    quit_after(&binding, notes_merging);
    let (failure, _) = sync(&binding).await;
    assert_eq!(
        failure,
        Some(AppleMusicSyncFailure::LocalRecordsUnavailable)
    );
    assert_eq!(
        rune_playlist(&binding, "Mine")
            .await
            .imported_from
            .as_deref(),
        Some("p.mine")
    );
    binding.rune_playlists.fail_sync_state_writes(None);
    apple.tracks("p.mine", vec![song("i.6", Some("106"))]);
    let mut since = apple.server.seen().len();
    for _ in 0..2 {
        let summary = synced(&binding).await;
        assert_eq!(summary.unconfirmed_tracks, 0, "{summary:?}");
        assert_eq!(tracks_of(&rune_playlist(&binding, "Mine").await), ["i.6"]);
    }
    assert_eq!(apple.writes(&mut since), Vec::new());
}

/// R44 review: what Apple made of a lost request reads empty at sync after sync, as one Apple is
/// still making: it never comes in as a playlist of its own, and is bound once it shows the songs
/// asked.
#[tokio::test]
async fn a_lost_create_s_answer_read_empty_again_and_again_is_bound_at_last() {
    let (apple, _dir, binding) = lost_create().await;
    apple.playlists(vec![playlist("p.mine", "Mine", true)]);
    apple.children("p.root", vec![playlist("p.mine", "Mine", true)]);
    apple.tracks("p.mine", Vec::new());
    for _ in 0..3 {
        let summary = synced_but(&binding, &[], &["Mine"]).await;
        assert_eq!(summary.playlists_pulled, 0, "{summary:?}");
        assert_eq!(binding.rune_playlists.list().await.unwrap().len(), 1);
    }
    apple.tracks(
        "p.mine",
        vec![song("i.1", Some("101")), song("i.6", Some("106"))],
    );
    synced(&binding).await;
    let playlists = binding.rune_playlists.list().await.unwrap();
    assert_eq!(playlists.len(), 1);
    assert_eq!(playlists[0].imported_from.as_deref(), Some("p.mine"));
}

/// R44 review (Opus): Apple made "Mine" of a lost request with i.1 alone, and never shows i.6.
/// The request waits, and the user is told Apple holds a playlist of the name with other songs.
/// The user renames "Mine" in Rune to stop waiting: it is made anew under its new name, with
/// i.6, which only Rune held, and what Apple made comes in as a playlist of its own.
#[tokio::test]
async fn a_lost_create_renamed_in_rune_stops_waiting_and_keeps_its_songs() {
    let (apple, _dir, binding) = lost_create().await;
    apple.playlists(vec![playlist("p.mine", "Mine", true)]);
    apple.tracks("p.mine", vec![song("i.1", Some("101"))]);
    apple.children("p.root", vec![playlist("p.mine", "Mine", true)]);
    for _ in 0..2 {
        let summary = synced_but(&binding, &[], &["Mine"]).await;
        assert_eq!(summary.playlists_pulled, 0, "{summary:?}");
    }
    let mine = rune_playlist(&binding, "Mine").await;
    binding
        .rune_playlists
        .update(&mine.id, "Mine Again", APPLE_MUSIC_PLAYLIST_GROUP)
        .await
        .unwrap();
    apple.server.set(
        "POST",
        "/v1/me/library/playlists",
        Reply::json_status(
            201,
            json!({"data": [{"id": "p.again", "type": "library-playlists",
                "attributes": {"name": "Mine Again", "canEdit": true}}]}),
        ),
    );
    let summary = synced(&binding).await;
    assert_eq!(summary.playlists_created, 1, "{summary:?}");
    assert_eq!(summary.playlists_pulled, 1, "{summary:?}");
    assert!(summary.waiting_playlists.is_empty() && summary.mismatched_playlists.is_empty());
    let again = rune_playlist(&binding, "Mine Again").await;
    assert_eq!(again.id, mine.id);
    assert_eq!(tracks_of(&again), ["i.1", "i.6"]);
    assert_eq!(again.imported_from.as_deref(), Some("p.again"));
    let theirs = rune_playlist(&binding, "Mine").await;
    assert_eq!(theirs.imported_from.as_deref(), Some("p.mine"));
    assert_eq!(tracks_of(&theirs), ["i.1"]);
    assert!(
        state::read(&binding)
            .await
            .unwrap()
            .unwrap()
            .pending_creates
            .is_empty()
    );
}

/// R45 review: two Rune playlists of one name were asked of Apple, `i.1 i.6` and `i.1`, and
/// neither answer was heard. Apple lists one of the name, holding `i.1`: it answers the second,
/// though it may be the first's still being made, and the first waits.
#[tokio::test]
async fn a_lost_create_s_answer_is_not_held_out_by_another_of_its_name() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101")), song("i.6", Some("106"))]);
    let (_dir, binding) = signed_in(&apple);
    let mut made = Vec::new();
    for tracks in [vec!["i.1", "i.6"], vec!["i.1"]] {
        let mine = binding
            .rune_playlists
            .create("Mine", APPLE_MUSIC_PLAYLIST_GROUP)
            .await
            .unwrap();
        for track in tracks {
            let catalog = if track == "i.1" { "101" } else { "106" };
            binding
                .rune_playlists
                .add(&mine.id, track, about(Some(catalog)), None)
                .await
                .unwrap();
        }
        made.push(mine.id);
    }
    apple.server.set(
        "POST",
        "/v1/me/library/playlists",
        Reply::fixture_status(500, "error_server.json"),
    );
    let (failure, _) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(on_disk(&binding).await.pending_creates.len(), 2);
    apple.playlists(vec![playlist("p.one", "Mine", true)]);
    apple.children("p.root", vec![playlist("p.one", "Mine", true)]);
    apple.tracks("p.one", vec![song("i.1", Some("101"))]);
    for _ in 0..2 {
        let (failure, summary) = sync(&binding).await;
        assert_eq!(failure, None);
        assert_eq!(summary.playlists_pulled, 0, "{summary:?}");
        let playlists = binding.rune_playlists.list().await.unwrap();
        let bound = |id: &str| {
            playlists
                .iter()
                .find(|playlist| playlist.id == id)
                .unwrap()
                .imported_from
                .clone()
        };
        assert_eq!(bound(&made[0]), None);
        assert_eq!(bound(&made[1]).as_deref(), Some("p.one"));
    }
}

/// R45 review: the user renames a Rune playlist whose request waits just as the sync is about to
/// bind it to the answer Apple shows: it is not bound, and it is made anew under its new name at
/// the next sync, while what Apple made comes in as a playlist of its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_create_renamed_as_it_is_bound_is_not_bound() {
    let (apple, _dir, binding) = lost_create().await;
    apple.playlists(vec![playlist("p.mine", "Mine", true)]);
    apple.children("p.root", vec![playlist("p.mine", "Mine", true)]);
    apple.tracks(
        "p.mine",
        vec![song("i.1", Some("101")), song("i.6", Some("106"))],
    );
    let mine = rune_playlist(&binding, "Mine").await;
    let renaming = Arc::downgrade(&binding);
    let id = mine.id.clone();
    let mut renamed = false;
    binding
        .rune_playlists
        .before_sync_write(Some(Box::new(move || {
            if renamed {
                return;
            }
            renamed = true;
            let (Some(binding), runtime) = (renaming.upgrade(), tokio::runtime::Handle::current())
            else {
                return;
            };
            let id = id.clone();
            std::thread::spawn(move || {
                runtime.block_on(binding.rune_playlists.update(
                    &id,
                    "Mine Again",
                    APPLE_MUSIC_PLAYLIST_GROUP,
                ))
            })
            .join()
            .unwrap()
            .unwrap();
        })));
    let (failure, _) = sync(&binding).await;
    assert_eq!(failure, None);
    binding.rune_playlists.before_sync_write(None);
    let again = rune_playlist(&binding, "Mine Again").await;
    assert_eq!(again.imported_from, None);
    apple.server.set(
        "POST",
        "/v1/me/library/playlists",
        Reply::json_status(
            201,
            json!({"data": [{"id": "p.again", "type": "library-playlists",
                "attributes": {"name": "Mine Again", "canEdit": true}}]}),
        ),
    );
    let summary = synced(&binding).await;
    assert_eq!(summary.playlists_created, 1, "{summary:?}");
    let again = rune_playlist(&binding, "Mine Again").await;
    assert_eq!(again.imported_from.as_deref(), Some("p.again"));
    assert_eq!(tracks_of(&again), ["i.1", "i.6"]);
    assert_eq!(
        rune_playlist(&binding, "Mine")
            .await
            .imported_from
            .as_deref(),
        Some("p.mine")
    );
}

/// Invariant A: songs Apple refused to append are no longer noted as sent, and go at the next
/// sync.
#[tokio::test]
async fn songs_apple_refused_to_append_go_again_at_the_next_sync() {
    let (apple, _dir, binding) = one_song_synced().await;
    add_to_road(&binding, &["catalog:102"]).await;
    let path = "/v1/me/library/playlists/p.road/tracks";
    apple.server.set(
        "POST",
        path,
        Reply::fixture_status(403, "error_forbidden.json"),
    );
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(summary.failed_items, 1, "{summary:?}");
    assert_eq!(
        base_of(&binding, "p.road").await.appended,
        Vec::<String>::new()
    );
    apple.accept("POST", path);
    assert_eq!(synced(&binding).await.tracks_pushed, 1);
}

/// Owner R4 #5, CodeRabbit 4798947572: a folder Apple may have made without saying so is asked
/// for once, neither again in the same sync nor at a later one until Apple lists it, which the
/// playlists of its group are then made in.
#[tokio::test]
async fn a_folder_asked_for_without_an_answer_is_not_asked_for_again() {
    let (apple, _dir, binding) = one_song_synced().await;
    for name in ["Deep", "Calm"] {
        let made = binding.rune_playlists.create(name, "Work").await.unwrap();
        binding
            .rune_playlists
            .add(&made.id, "catalog:101", about(None), None)
            .await
            .unwrap();
    }
    let folders = "/v1/me/library/playlist-folders";
    apple.server.set(
        "POST",
        folders,
        Reply::fixture_status(500, "error_server.json"),
    );
    let asked_folders = || apple.server.seen_for("POST", folders).len();
    let (failure, _) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(asked_folders(), 1);
    // Apple does not list it yet: the user is told the folder is waited for.
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(summary.waiting_folders, ["Work"], "{summary:?}");
    assert_eq!(asked_folders(), 1);
    assert!(
        apple
            .server
            .seen_for("POST", "/v1/me/library/playlists")
            .is_empty()
    );
    // Apple lists it: both playlists are made in it, and no folder is asked for.
    apple.children(
        "p.root",
        vec![folder("f.work", "Work"), playlist("p.road", "Road", true)],
    );
    apple.children("f.work", Vec::new());
    apple.makes_playlist("p.deep");
    apple.makes_playlist("p.calm");
    let summary = synced(&binding).await;
    assert_eq!(summary.playlists_created, 2, "{summary:?}");
    assert!(summary.waiting_folders.is_empty(), "{summary:?}");
    assert_eq!(asked_folders(), 1);
    let made = apple.server.seen_for("POST", "/v1/me/library/playlists");
    assert!(
        made.iter().all(|made| made.body.contains("f.work")),
        "{made:?}"
    );
}

/// Owner R4 #3, CodeRabbit 4798947551: a like an import noted, that Rune did not keep, and that
/// a sync could not ask Apple about, as Apple left its song out of the library for a while, keeps
/// the import of the likes open, so it comes in once Apple shows it.
#[tokio::test]
async fn a_like_an_import_noted_that_apple_does_not_show_keeps_the_import_of_the_likes_open() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.b", None)]);
    apple.ratings(&[], &[]);
    let (_dir, binding) = signed_in(&apple);
    put_state(
        &binding,
        json!({"format": 1, "token_hash": hash_of(USER_TOKEN), "likes": ["i.a"]}),
    )
    .await;
    synced(&binding).await;
    assert!(!binding.rune_likes.imported().await);
    // Apple shows i.a again, liked as it was.
    apple.songs(vec![song("i.a", None), song("i.b", None)]);
    apple.ratings(&[("i.a", 1)], &[]);
    let summary = synced(&binding).await;
    assert_eq!(summary.likes_pulled, 1, "{summary:?}");
    assert!(liked(&binding, &["i.a"]).await);
    assert!(binding.rune_likes.imported().await);
}

/// Invariant A for likes: a like is noted on disk as sent before it is sent, and one Apple may
/// have made without saying so is not taken for the user's at the next sync, which keeps what
/// the user decided in Rune since.
#[tokio::test]
async fn a_like_apple_may_have_made_is_not_taken_for_the_user_s() {
    let (apple, _dir, binding) = one_song_synced().await;
    binding
        .rune_likes
        .set_liked(&["catalog:102"], true)
        .await
        .unwrap();
    let path = "/v1/me/ratings/songs/102";
    apple
        .server
        .set("PUT", path, Reply::fixture_status(500, "error_server.json"));
    let answer = apple.server.hold("PUT", path);
    let syncing = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move { sync(&binding).await }
    });
    asked(&apple, "PUT", path).await;
    assert!(
        kept_state(&binding).await["likes_pending"]
            .as_array()
            .is_some_and(|pending| pending.contains(&json!("catalog:102"))),
        "{}",
        kept_state(&binding).await
    );
    answer.one();
    let (failure, summary) = syncing.await.unwrap();
    assert_eq!(failure, None);
    assert_eq!(summary.failed_items, 1, "{summary:?}");
    // Apple made it; the user unlikes the song in Rune since.
    apple.ratings(&[("i.1", 1)], &[("101", 1), ("102", 1)]);
    binding
        .rune_likes
        .set_liked(&["catalog:102"], false)
        .await
        .unwrap();
    apple.accept("DELETE", path);
    let mut since = apple.server.seen().len();
    synced(&binding).await;
    assert!(!liked(&binding, &["catalog:102"]).await);
    assert_eq!(
        apple.writes(&mut since),
        [write("DELETE /v1/me/ratings/songs/102", Value::Null)]
    );
}

/// CodeRabbit 4798947558 and 4798988707: the songs of mixes sent to a playlist of mixes that
/// Apple no longer has go to a new one, rather than wait for ever.
#[tokio::test]
async fn songs_of_mixes_sent_to_a_playlist_of_mixes_apple_deleted_go_to_a_new_one() {
    let (apple, _dir, binding) = after_two_syncs().await;
    let mut state = state::read(&binding).await.unwrap().unwrap();
    state.holding_sent.insert("catalog:900".to_owned());
    state::write(&binding, &state).await.unwrap();
    // The user deleted the playlist of mixes on Apple.
    apple.playlists(vec![
        playlist("p.road", "Road", true),
        playlist("p.focus", "Focus", true),
        json!({"id": "p.fav", "type": "library-playlists",
            "attributes": {"name": "Favorite Songs", "canEdit": false, "hasCatalog": false}}),
        playlist("p.mine", "Mine", true),
    ]);
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.hold",
        Reply::fixture_status(404, "error_not_found.json"),
    );
    apple.makes_playlist("p.hold2");
    let mut since = apple.server.seen().len();
    let summary = synced(&binding).await;
    assert_eq!(summary.holding_tracks_pushed, 1, "{summary:?}");
    let writes = apple.writes(&mut since);
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert_eq!(writes[0].0, "POST /v1/me/library/playlists");
}

/// CodeRabbit 4799006218: the playlist of mixes asked for without an answer on an empty library
/// is not asked for again once the same account signs in with a new token, which the ids of an
/// empty library cannot tell from another.
#[tokio::test]
async fn the_playlist_of_mixes_asked_on_an_empty_library_is_not_asked_again_under_a_new_token() {
    let apple = Apple::start().await;
    let (_dir, binding) = signed_in(&apple);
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
    settings::set_sync_mixes(&binding, true).await.unwrap();
    let made = "/v1/me/library/playlists";
    apple.server.set(
        "POST",
        made,
        Reply::fixture_status(500, "error_server.json"),
    );
    let (failure, _) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(apple.server.seen_for("POST", made).len(), 1);
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-again").unwrap());
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert!(summary.waiting_mixes_playlist, "{summary:?}");
    assert_eq!(apple.server.seen_for("POST", made).len(), 1);
}

/// The user is told of the playlist of mixes waited for, and stops waiting for it by turning
/// off the sync of mixes: once they turn it on again, it is asked for again.
#[tokio::test]
async fn turning_off_the_sync_of_mixes_stops_waiting_for_the_playlist_of_mixes_asked_for() {
    let apple = Apple::start().await;
    let (_dir, binding) = signed_in(&apple);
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
    settings::set_sync_mixes(&binding, true).await.unwrap();
    let made = "/v1/me/library/playlists";
    apple.server.set(
        "POST",
        made,
        Reply::fixture_status(500, "error_server.json"),
    );
    let _ = sync(&binding).await;
    let (_, summary) = sync(&binding).await;
    assert!(summary.waiting_mixes_playlist, "{summary:?}");
    assert_eq!(apple.server.seen_for("POST", made).len(), 1);
    settings::set_sync_mixes(&binding, false).await.unwrap();
    let summary = synced(&binding).await;
    assert!(!summary.waiting_mixes_playlist, "{summary:?}");
    let state = state::read(&binding).await.unwrap().unwrap();
    assert_eq!(state.holding_asked, None);
    assert!(state.holding_sent.is_empty());
    settings::set_sync_mixes(&binding, true).await.unwrap();
    apple.server.set(
        "POST",
        made,
        Reply::json_status(
            201,
            json!({"data": [{"id": "p.hold", "type": "library-playlists",
                "attributes": {"canEdit": true}}]}),
        ),
    );
    let summary = synced(&binding).await;
    assert_eq!(summary.holding_tracks_pushed, 1, "{summary:?}");
    assert_eq!(apple.server.seen_for("POST", made).len(), 2);
}

/// Owner R4 #4, CodeRabbit 4798947567: an import resumed under a new token, after the user
/// replaced every playlist the state knows, tells the account by the songs it reads under that
/// token, and keeps the bases of the same account.
#[tokio::test]
async fn an_import_resumed_after_the_playlists_were_replaced_tells_the_account_by_its_songs() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.playlists(vec![
        playlist("p.old", "Old", true),
        playlist("p.jazz", "Jazz", true),
    ]);
    apple.tracks("p.old", vec![song("i.1", Some("101"))]);
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.jazz/tracks",
        Reply::fixture_status(500, "error_server.json"),
    );
    apple.ratings(&[("i.1", 1)], &[("101", 1)]);
    let (_dir, binding) = signed_in(&apple);
    apple_music_import::import(&binding).await;
    assert!(binding.rune_likes.imported().await);
    assert!(!binding.rune_playlists.imported().await);
    // The user replaced both playlists by New, and signs in again with a new token.
    apple.playlists(vec![playlist("p.new", "New", true)]);
    apple.tracks("p.new", vec![song("i.1", Some("101"))]);
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-again").unwrap());
    apple_music_import::import(&binding).await;
    rune_playlist(&binding, "New").await;
    let state = state::read(&binding).await.unwrap().unwrap();
    assert!(!state.account_reset, "{state:?}");
    assert_eq!(
        state.likes,
        Some(BTreeSet::from(["catalog:101".to_owned()]))
    );
    assert!(state.playlists.iter().any(|base| base.apple_id == "p.old"));
}

/// Owner R4 #4: while the songs cannot be read, playlists alone that tell another account do not
/// set the state aside: the import waits for a sign-in that reads them.
#[tokio::test]
async fn an_import_whose_songs_cannot_be_read_sets_no_state_aside_by_its_playlists_alone() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.playlists(vec![
        playlist("p.old", "Old", true),
        playlist("p.jazz", "Jazz", true),
    ]);
    apple.tracks("p.old", vec![song("i.1", Some("101"))]);
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.jazz/tracks",
        Reply::fixture_status(500, "error_server.json"),
    );
    apple.ratings(&[("i.1", 1)], &[("101", 1)]);
    let (_dir, binding) = signed_in(&apple);
    apple_music_import::import(&binding).await;
    let before = state::read(&binding).await.unwrap().unwrap();
    apple.playlists(vec![playlist("p.new", "New", true)]);
    apple.tracks("p.new", vec![song("i.1", Some("101"))]);
    apple.server.set(
        "GET",
        "/v1/me/library/songs",
        Reply::fixture_status(500, "error_server.json"),
    );
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-again").unwrap());
    apple_music_import::import(&binding).await;
    assert!(
        !binding
            .rune_playlists
            .list()
            .await
            .unwrap()
            .iter()
            .any(|playlist| playlist.name == "New")
    );
    assert_eq!(state::read(&binding).await.unwrap().unwrap(), before);
}

/// CodeRabbit 4798969787: while the sync state cannot be read, no like comes into Rune without
/// the base it came with, so one Apple unliked by the time the state reads again is not liked
/// on Apple again by the first sync.
#[tokio::test]
async fn likes_wait_while_the_sync_state_cannot_be_read() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.ratings(&[("i.1", 1)], &[("101", 1)]);
    let (_dir, binding) = signed_in(&apple);
    binding
        .rune_playlists
        .write_sync_state(br#"{"format": 99}"#.to_vec())
        .await
        .unwrap();
    apple_music_import::import(&binding).await;
    // The state reads again; Apple unliked i.1 meanwhile.
    binding
        .rune_playlists
        .write_sync_state(br#"{"format": 1}"#.to_vec())
        .await
        .unwrap();
    apple.ratings(&[], &[]);
    apple_music_import::import(&binding).await;
    let mut since = apple.server.seen().len();
    synced(&binding).await;
    assert_eq!(apple.writes(&mut since), Vec::new());
    assert!(!liked(&binding, &["i.1", "catalog:101"]).await);
}

/// CodeRabbit 4798988442: a playlist an import made, whose note of what came in could not be
/// written, and that the user deleted before the first sync, is not brought in again.
#[tokio::test]
async fn a_playlist_imported_without_its_note_and_deleted_before_the_first_sync_stays_deleted() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.playlists(vec![playlist("p.road", "Road", true)]);
    apple.tracks("p.road", vec![song("i.1", Some("101"))]);
    apple.children("p.root", vec![playlist("p.road", "Road", true)]);
    apple.ratings(&[], &[]);
    let (dir, binding) = signed_in(&apple);
    // The note of the playlists brought in cannot be written.
    let made = binding
        .rune_playlists
        .create("Scratch", "Mixes")
        .await
        .unwrap();
    binding.rune_playlists.remove(&made.id).await.unwrap();
    let playlists = find_file(dir.path(), "playlists.json").unwrap();
    std::fs::create_dir_all(playlists.with_extension("imports")).unwrap();
    apple_music_import::import(&binding).await;
    let road = rune_playlist(&binding, "Road").await;
    binding.rune_playlists.remove(&road.id).await.unwrap();
    let summary = synced(&binding).await;
    assert_eq!(summary.playlists_pulled, 0, "{summary:?}");
    assert_eq!(summary.local_only_deleted_playlists, 1, "{summary:?}");
}

/// The file named `name` somewhere under `root`.
fn find_file(root: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
    for entry in std::fs::read_dir(root).ok()? {
        let path = entry.ok()?.path();
        if path.is_dir() {
            if let Some(found) = find_file(&path, name) {
                return Some(found);
            }
        } else if path.file_name().is_some_and(|file| file == name) {
            return Some(path);
        }
    }
    None
}

/// CodeRabbit 4798947529: copies appended that Apple does not show are told as such by the copy:
/// of two copies of a song sent beside one Apple holds, one the user removed in Rune since is a
/// removal, and the other is not confirmed yet.
#[tokio::test]
async fn copies_appended_that_apple_does_not_show_are_told_copy_by_copy() {
    let (apple, _dir, binding) = one_song_synced().await;
    add_to_road(&binding, &["i.1", "i.1"]).await;
    let path = "/v1/me/library/playlists/p.road/tracks";
    apple.accept("POST", path);
    assert_eq!(synced(&binding).await.tracks_pushed, 2);
    // Apple does not show the copies yet; the user removes one of them in Rune.
    let road = rune_playlist(&binding, "Road").await;
    binding
        .rune_playlists
        .remove_entry(&road.id, &road.entries[2].occurrence)
        .await
        .unwrap();
    let summary = synced(&binding).await;
    assert_eq!(summary.unconfirmed_tracks, 1, "{summary:?}");
    assert_eq!(summary.local_only_removals, 1, "{summary:?}");
}

/// Owner R4 #3 at the import: likes noted as the base before, that this import did not read,
/// keep the import of the likes open, as one the last import noted and Apple left out now.
#[tokio::test]
async fn an_import_leaves_the_likes_open_while_a_like_noted_before_is_not_in_rune() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.ratings(&[("i.1", 1)], &[]);
    let (_dir, binding) = signed_in(&apple);
    put_state(
        &binding,
        json!({"format": 1, "token_hash": hash_of(USER_TOKEN),
            "likes": ["catalog:101", "i.away"]}),
    )
    .await;
    apple_music_import::import(&binding).await;
    assert!(liked(&binding, &["i.1", "catalog:101"]).await);
    assert!(!binding.rune_likes.imported().await);
}

/// R21 review P1-1: a like whose first attempt Apple answered 500, and whose retry Apple refused,
/// may have been made: it stays noted as sent.
#[tokio::test]
async fn a_like_refused_after_a_server_error_stays_noted_as_sent() {
    let (apple, _dir, binding) = one_song_synced().await;
    binding
        .rune_likes
        .set_liked(&["catalog:102"], true)
        .await
        .unwrap();
    let path = "/v1/me/ratings/songs/102";
    apple
        .server
        .on("PUT", path, Reply::fixture_status(500, "error_server.json"))
        .on("PUT", path, Reply::json_status(400, json!({"errors": []})));
    let (failure, summary) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(summary.failed_items, 1, "{summary:?}");
    assert_eq!(apple.server.seen_for("PUT", path).len(), 2);
    assert!(
        state::read(&binding)
            .await
            .unwrap()
            .unwrap()
            .likes_pending
            .contains("catalog:102")
    );
}

/// R21 review P1-1: a like whose first attempt Apple answered 503, and whose retry is not sent as
/// another account signed in meanwhile, may have been made: it stays noted as sent.
#[tokio::test]
async fn a_like_not_retried_as_the_sign_in_changed_stays_noted_as_sent() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    let (_dir, binding) = signed_in(&apple);
    binding.rune_likes.set_liked(&["i.1"], true).await.unwrap();
    let path = "/v1/me/ratings/library-songs/i.1";
    apple.server.on("PUT", path, Reply::status(503));
    apple.server.on("PUT", path, Reply::status(204));
    let answer = apple.server.hold("PUT", path);
    let running = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move { sync(&binding).await }
    });
    asked(&apple, "PUT", path).await;
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-of-b").unwrap());
    answer.one();
    answer.one();
    let _ = running.await.unwrap();
    assert_eq!(apple.server.seen_for("PUT", path).len(), 1);
    assert!(
        kept_state(&binding).await["likes_pending"]
            .as_array()
            .is_some_and(|pending| pending.contains(&json!("catalog:101"))),
        "{}",
        kept_state(&binding).await
    );
}

/// R21 review P1-2: a read of the songs begun under the sign-in before, ending after the read of
/// the account signed in now, does not replace the songs the binding knows.
#[tokio::test]
async fn songs_read_under_the_sign_in_before_do_not_replace_the_songs_known_now() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.a1", Some("101"))]);
    apple.playlists(vec![playlist("p.road", "Road", true)]);
    apple.tracks("p.road", vec![song("i.a1", Some("101"))]);
    let (_dir, binding) = signed_in(&apple);
    let road_tracks = "/v1/me/library/playlists/p.road/tracks";
    let road = apple.server.hold("GET", road_tracks);
    let reading = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move { binding.read_current_songs().await.map(|songs| songs.len()) }
    });
    asked(&apple, "GET", road_tracks).await;
    // B signs in, and its songs are read and known.
    apple.songs(vec![song("i.b1", Some("101"))]);
    apple.playlists(vec![playlist("p.b1", "Theirs", true)]);
    apple.tracks("p.b1", vec![song("i.b1", Some("101"))]);
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-of-b").unwrap());
    binding.read_current_songs().await.unwrap();
    // A's read ends now.
    for _ in 0..5 {
        road.one();
    }
    let _ = reading.await;
    let known = binding.known_songs().unwrap();
    assert_eq!(known.library_twin("catalog:101"), Some("i.b1"));
    assert!(known.get("i.a1").is_none());
}

/// R21 review (Opus) P1: an append reservation laid over the state on disk, in the sync that sets
/// the state of another account aside, carries a base of the new account into the old account's
/// state; once that sync stops before it ends, the next sync takes the old state for the new
/// account's and deletes the old account's playlists in Rune.
#[tokio::test]
async fn an_append_noted_while_another_account_is_set_aside_tells_no_account() {
    let (apple, _dir, binding) = after_two_syncs().await;
    // A Rune playlist imported from B's playlist at an earlier time B was signed in, holding a
    // song B's playlist does not: the first sync under B appends it.
    binding
        .rune_playlists
        .import(
            "Theirs",
            APPLE_MUSIC_PLAYLIST_GROUP,
            "p.b1",
            vec![
                ("i.b1".into(), about(Some("801"))),
                ("i.b2".into(), about(Some("802"))),
            ],
        )
        .await
        .unwrap();
    // B signs in.
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-of-b").unwrap());
    apple.songs(vec![song("i.b1", Some("801")), song("i.b2", Some("802"))]);
    apple.playlists(vec![playlist("p.b1", "Theirs", true)]);
    apple.tracks("p.b1", vec![song("i.b1", Some("801"))]);
    apple.children("p.root", vec![playlist("p.b1", "Theirs", true)]);
    apple.ratings(&[], &[]);
    for id in ["p.road", "p.focus", "p.fav", "p.mine"] {
        apple.server.set(
            "GET",
            &format!("/v1/me/library/playlists/{id}"),
            Reply::fixture_status(404, "error_not_found.json"),
        );
    }
    let append = "/v1/me/library/playlists/p.b1/tracks";
    apple.accept("POST", append);
    let release = apple.server.hold("POST", append);
    // The first sync under B sets A's state aside, and stops (Rune quits) while the append waits.
    let syncing = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move { sync(&binding).await }
    });
    asked(&apple, "POST", append).await;
    // What is on disk while the append waits is what Rune finds after it quits there.
    let on_disk = state::read(&binding).await.unwrap().unwrap();
    for _ in 0..20 {
        release.one();
    }
    let _ = syncing.await;
    // Rune quit there: the state on disk is as it was then.
    state::write(&binding, &on_disk).await.unwrap();
    let mut removed = 0;
    for _ in 0..3 {
        let (_, summary) = sync(&binding).await;
        removed += summary.playlists_removed;
        assert_eq!(summary.unlikes_pulled, 0, "{summary:?}");
    }
    let names: Vec<String> = binding
        .rune_playlists
        .list()
        .await
        .unwrap()
        .iter()
        .map(|playlist| playlist.name.clone())
        .collect();
    assert_eq!(
        removed, 0,
        "A's playlists were deleted in Rune under B: {names:?}"
    );
}

/// R22 review P1: a like whose first attempt Apple answered 500, and whose retry Apple answered
/// with the 404 of a developer client not registered, may have been made: it stays noted.
#[tokio::test]
async fn a_like_answered_client_not_found_after_a_server_error_stays_noted_as_sent() {
    let (apple, _dir, binding) = one_song_synced().await;
    binding
        .rune_likes
        .set_liked(&["catalog:102"], true)
        .await
        .unwrap();
    let path = "/v1/me/ratings/songs/102";
    apple
        .server
        .on("PUT", path, Reply::fixture_status(500, "error_server.json"))
        .on(
            "PUT",
            path,
            Reply::fixture_status(404, "error_client_not_found.json"),
        );
    let _ = sync(&binding).await;
    assert_eq!(apple.server.seen_for("PUT", path).len(), 2);
    assert!(
        state::read(&binding)
            .await
            .unwrap()
            .unwrap()
            .likes_pending
            .contains("catalog:102")
    );
}

/// CodeRabbit 4809031458: an import whose note of what came in cannot be written, and whose
/// confirmation of a playlist it made did not reach the state, confirms it at the next import;
/// the playlist the user deletes before the first sync then stays deleted.
#[tokio::test]
async fn an_import_confirms_a_playlist_made_before_whose_confirmation_was_lost() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.playlists(vec![playlist("p.road", "Road", true)]);
    apple.tracks("p.road", vec![song("i.1", Some("101"))]);
    apple.children("p.root", vec![playlist("p.road", "Road", true)]);
    apple.ratings(&[], &[]);
    let (dir, binding) = signed_in(&apple);
    // The note of the playlists brought in cannot be written.
    let made = binding
        .rune_playlists
        .create("Scratch", "Mixes")
        .await
        .unwrap();
    binding.rune_playlists.remove(&made.id).await.unwrap();
    let playlists = find_file(dir.path(), "playlists.json").unwrap();
    std::fs::create_dir_all(playlists.with_extension("imports")).unwrap();
    // An import made Road, and its confirmation did not reach the state.
    binding
        .rune_playlists
        .import(
            "Road",
            APPLE_MUSIC_PLAYLIST_GROUP,
            "p.road",
            vec![("i.1".into(), about(Some("101")))],
        )
        .await
        .unwrap();
    let road = rune_playlist(&binding, "Road").await;
    put_state(
        &binding,
        json!({"format": 1, "token_hash": hash_of(USER_TOKEN), "playlists": [{
            "apple_id": "p.road", "rune_id": road.id, "name": "Road",
            "group": APPLE_MUSIC_PLAYLIST_GROUP, "rune_name": "Road",
            "rune_group": APPLE_MUSIC_PLAYLIST_GROUP, "can_edit": true,
            "apple_tracks": ["catalog:101"], "rune_tracks": ["catalog:101"],
            "pending_import": true}]}),
    )
    .await;
    apple_music_import::import(&binding).await;
    binding.rune_playlists.remove(&road.id).await.unwrap();
    let summary = synced(&binding).await;
    assert_eq!(summary.playlists_pulled, 0, "{summary:?}");
    assert_eq!(summary.local_only_deleted_playlists, 1, "{summary:?}");
}

/// R24 review: a sync whose state, once it ended, cannot be kept as another account signed in
/// while it waited to be written is told as interrupted, not as done.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sync_whose_end_is_not_kept_as_another_signs_in_is_told_as_interrupted() {
    let (apple, _dir, binding) = one_song_synced().await;
    synced(&binding).await;
    // A playlist imported before, removed in Rune: its note is kept until a sync keeps its state.
    binding
        .rune_playlists
        .import("Gone", APPLE_MUSIC_PLAYLIST_GROUP, "p.gone", Vec::new())
        .await
        .unwrap();
    let gone = rune_playlist(&binding, "Gone").await;
    binding.rune_playlists.remove(&gone.id).await.unwrap();
    let ratings = "/v1/me/ratings/songs";
    let before = apple.server.seen_for("GET", ratings).len();
    let answer = apple.server.hold("GET", ratings);
    let syncing = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move { sync(&binding).await }
    });
    asked_again(&apple, "GET", ratings, before).await;
    // Another write holds the store the state is kept beside.
    let (go, wait) = mpsc::channel::<()>();
    let (held, holding) = oneshot::channel::<()>();
    let holder = tokio::spawn({
        let binding = Arc::clone(&binding);
        async move {
            binding
                .rune_playlists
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
    for _ in 0..5 {
        answer.one();
    }
    // The sync ends, and waits to keep its state; another account signs in meanwhile.
    tokio::time::sleep(Duration::from_millis(300)).await;
    binding.sign_in(Tokens::new(DEVELOPER_TOKEN, "user-token-of-b").unwrap());
    go.send(()).unwrap();
    holder.await.unwrap().unwrap();
    let (failure, _) = syncing.await.unwrap();
    assert_eq!(failure, Some(AppleMusicSyncFailure::Interrupted));
    // The state was not kept: the note stays.
    assert!(
        binding
            .rune_playlists
            .removed_imports()
            .await
            .unwrap()
            .contains("p.gone")
    );
}

/// R24 review: an import whose confirmation of the playlists made before fails does not note
/// the playlists as imported.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn an_import_whose_confirmation_fails_does_not_note_the_playlists_imported() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.playlists(vec![playlist("p.road", "Road", true)]);
    apple.tracks("p.road", vec![song("i.1", Some("101"))]);
    apple.ratings(&[], &[]);
    let (dir, binding) = signed_in(&apple);
    binding
        .rune_playlists
        .import(
            "Road",
            APPLE_MUSIC_PLAYLIST_GROUP,
            "p.road",
            vec![("i.1".into(), about(Some("101")))],
        )
        .await
        .unwrap();
    let road = rune_playlist(&binding, "Road").await;
    put_state(
        &binding,
        json!({"format": 1, "token_hash": hash_of(USER_TOKEN), "playlists": [{
            "apple_id": "p.road", "rune_id": road.id, "name": "Road",
            "group": APPLE_MUSIC_PLAYLIST_GROUP, "rune_name": "Road",
            "rune_group": APPLE_MUSIC_PLAYLIST_GROUP, "can_edit": true,
            "apple_tracks": ["catalog:101"], "rune_tracks": ["catalog:101"],
            "pending_import": true}]}),
    )
    .await;
    // The state can be read, and not written.
    let state = find_file(dir.path(), "sync_state.json").unwrap();
    let flag = |flag: &str| {
        assert!(
            std::process::Command::new("chflags")
                .arg(flag)
                .arg(&state)
                .status()
                .unwrap()
                .success()
        );
    };
    flag("uchg");
    apple_music_import::import(&binding).await;
    flag("nouchg");
    assert!(!binding.rune_playlists.imported().await);
}

/// R25 review: a song appended that Apple does not show yet, whose entry the user replaced by a
/// new one of the same song in Rune since, is not appended a second time.
#[tokio::test]
async fn a_new_copy_put_in_place_of_one_appended_and_not_shown_yet_is_not_sent_again() {
    let (apple, _dir, binding) = one_song_synced().await;
    add_to_road(&binding, &["catalog:102"]).await;
    let path = "/v1/me/library/playlists/p.road/tracks";
    apple.accept("POST", path);
    assert_eq!(synced(&binding).await.tracks_pushed, 1);
    // Apple does not show it yet; the user replaces it by a new copy of the same song.
    let road = rune_playlist(&binding, "Road").await;
    let sent = road
        .entries
        .iter()
        .find(|entry| entry.track == "catalog:102")
        .unwrap();
    binding
        .rune_playlists
        .remove_entry(&road.id, &sent.occurrence)
        .await
        .unwrap();
    add_to_road(&binding, &["catalog:102"]).await;
    let before = apple.server.seen_for("POST", path).len();
    let (failure, _) = sync(&binding).await;
    assert_eq!(failure, None);
    assert_eq!(apple.server.seen_for("POST", path).len(), before);
}

/// R26 review: the entry of a song appended that Apple does not show yet is noted by its
/// occurrence, which tells it from the other entries of the song at the next sync.
#[tokio::test]
async fn the_entry_of_a_song_appended_is_noted_by_its_occurrence() {
    let (apple, _dir, binding) = one_song_synced().await;
    add_to_road(&binding, &["catalog:102"]).await;
    apple.accept("POST", "/v1/me/library/playlists/p.road/tracks");
    assert_eq!(synced(&binding).await.tracks_pushed, 1);
    let road = rune_playlist(&binding, "Road").await;
    let sent = road
        .entries
        .iter()
        .find(|entry| entry.track == "catalog:102")
        .unwrap();
    let base = base_of(&binding, "p.road").await;
    assert_eq!(base.appended, ["catalog:102"]);
    assert_eq!(
        base.appended_occurrences,
        std::slice::from_ref(&sent.occurrence)
    );
}

/// Owner R5 #3: an import made Road, and neither its note of what came in nor its confirmation
/// could be written; the user deletes Road before the first sync, or any import, confirms it: it
/// stays deleted, as the deletion is kept with what it deleted.
#[tokio::test]
async fn a_playlist_deleted_before_its_import_was_noted_or_confirmed_stays_deleted() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.playlists(vec![playlist("p.road", "Road", true)]);
    apple.tracks("p.road", vec![song("i.1", Some("101"))]);
    apple.children("p.root", vec![playlist("p.road", "Road", true)]);
    apple.ratings(&[], &[]);
    let (dir, binding) = signed_in(&apple);
    let made = binding
        .rune_playlists
        .create("Scratch", "Mixes")
        .await
        .unwrap();
    binding.rune_playlists.remove(&made.id).await.unwrap();
    let playlists = find_file(dir.path(), "playlists.json").unwrap();
    std::fs::create_dir_all(playlists.with_extension("imports")).unwrap();
    binding
        .rune_playlists
        .import(
            "Road",
            APPLE_MUSIC_PLAYLIST_GROUP,
            "p.road",
            vec![("i.1".into(), about(Some("101")))],
        )
        .await
        .unwrap();
    let road = rune_playlist(&binding, "Road").await;
    put_state(
        &binding,
        json!({"format": 1, "token_hash": hash_of(USER_TOKEN), "playlists": [{
            "apple_id": "p.road", "rune_id": road.id, "name": "Road",
            "group": APPLE_MUSIC_PLAYLIST_GROUP, "rune_name": "Road",
            "rune_group": APPLE_MUSIC_PLAYLIST_GROUP, "can_edit": true,
            "apple_tracks": ["catalog:101"], "rune_tracks": ["catalog:101"],
            "pending_import": true}]}),
    )
    .await;
    binding.rune_playlists.remove(&road.id).await.unwrap();
    let summary = synced(&binding).await;
    assert_eq!(summary.playlists_pulled, 0, "{summary:?}");
    assert_eq!(summary.local_only_deleted_playlists, 1, "{summary:?}");
    assert!(
        state::read(&binding)
            .await
            .unwrap()
            .unwrap()
            .deleted_apple_playlists
            .contains("p.road")
    );
    // The state kept holds it now: the note kept with the playlists is needed no more.
    assert!(
        binding
            .rune_playlists
            .removed_imports()
            .await
            .unwrap()
            .is_empty()
    );
}

/// R27 review: the note kept with the playlists of a playlist an import made and the user
/// deleted outlives a sync at which Apple leaves the playlist out of its list, which drops its
/// base without noting it deleted in Rune: listed again, it is not brought in again.
#[tokio::test]
async fn a_deleted_import_apple_leaves_out_once_is_not_brought_in_when_listed_again() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.playlists(vec![playlist("p.road", "Road", true)]);
    apple.tracks("p.road", vec![song("i.1", Some("101"))]);
    apple.children("p.root", vec![playlist("p.road", "Road", true)]);
    apple.ratings(&[], &[]);
    let (dir, binding) = signed_in(&apple);
    let made = binding
        .rune_playlists
        .create("Scratch", "Mixes")
        .await
        .unwrap();
    binding.rune_playlists.remove(&made.id).await.unwrap();
    let playlists = find_file(dir.path(), "playlists.json").unwrap();
    std::fs::create_dir_all(playlists.with_extension("imports")).unwrap();
    binding
        .rune_playlists
        .import(
            "Road",
            APPLE_MUSIC_PLAYLIST_GROUP,
            "p.road",
            vec![("i.1".into(), about(Some("101")))],
        )
        .await
        .unwrap();
    let road = rune_playlist(&binding, "Road").await;
    put_state(
        &binding,
        json!({"format": 1, "token_hash": hash_of(USER_TOKEN), "playlists": [{
            "apple_id": "p.road", "rune_id": road.id, "name": "Road",
            "group": APPLE_MUSIC_PLAYLIST_GROUP, "rune_name": "Road",
            "rune_group": APPLE_MUSIC_PLAYLIST_GROUP, "can_edit": true,
            "apple_tracks": ["catalog:101"], "rune_tracks": ["catalog:101"],
            "pending_import": true}]}),
    )
    .await;
    binding.rune_playlists.remove(&road.id).await.unwrap();
    // Apple leaves Road out of its list once.
    apple.playlists(Vec::new());
    apple.children("p.root", Vec::new());
    let (failure, _) = sync(&binding).await;
    assert_eq!(failure, None);
    // Listed again.
    apple.playlists(vec![playlist("p.road", "Road", true)]);
    apple.children("p.root", vec![playlist("p.road", "Road", true)]);
    let summary = synced(&binding).await;
    assert_eq!(summary.playlists_pulled, 0, "{summary:?}");
    assert!(
        !binding
            .rune_playlists
            .list()
            .await
            .unwrap()
            .iter()
            .any(|playlist| playlist.name == "Road")
    );
}

/// An account with one library song and the playlists `ids`, whose songs Apple fails to read.
async fn unreadable_playlists(ids: &[String]) -> (Apple, TempDir, Arc<AppleMusicBinding>) {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.playlists(ids.iter().map(|id| playlist(id, id, true)).collect());
    for id in ids {
        apple.server.set(
            "GET",
            &format!("/v1/me/library/playlists/{id}/tracks"),
            Reply::fixture_status(500, "error_server.json"),
        );
    }
    let (dir, binding) = signed_in(&apple);
    (apple, dir, binding)
}

#[tokio::test]
async fn a_failed_item_tells_why() {
    let (_apple, _dir, binding) = unreadable_playlists(&["p.road".to_owned()]).await;

    let (failure, summary) = sync(&binding).await;

    assert_eq!(failure, None, "{summary:?}");
    assert_eq!(summary.failed_items, 1, "{summary:?}");
    assert_eq!(summary.failed_item_details.len(), 1, "{summary:?}");
    let detail = &summary.failed_item_details[0];
    assert!(detail.contains("read the songs of a playlist"), "{detail}");
    assert!(detail.contains("status 500"), "{detail}");
    assert_eq!(summary.failed_item_details_omitted, 0);
}

#[tokio::test]
async fn failed_item_details_are_bounded() {
    let ids: Vec<String> = (0..25).map(|n| format!("p.{n:02}")).collect();
    let (_apple, _dir, binding) = unreadable_playlists(&ids).await;

    let (failure, summary) = sync(&binding).await;

    assert_eq!(failure, None, "{summary:?}");
    assert_eq!(summary.failed_items, 25, "{summary:?}");
    assert_eq!(summary.failed_item_details.len(), MAX_FAILED_ITEM_DETAILS);
    assert_eq!(summary.failed_item_details_omitted, 5);
    assert_eq!(
        summary.failed_item_details.len() + summary.failed_item_details_omitted as usize,
        summary.failed_items as usize
    );
    assert!(
        summary
            .failed_item_details
            .iter()
            .all(|detail| detail.chars().count() <= MAX_FAILED_ITEM_DETAIL_LEN)
    );
}

#[test]
fn an_item_detail_is_cut_to_its_bound() {
    let long = "é".repeat(MAX_FAILED_ITEM_DETAIL_LEN + 50);
    assert_eq!(
        truncated(long, MAX_FAILED_ITEM_DETAIL_LEN).chars().count(),
        MAX_FAILED_ITEM_DETAIL_LEN
    );
    assert_eq!(truncated("short".to_owned(), 10), "short");
}

#[tokio::test]
async fn a_library_read_empty_tells_it_was_skipped() {
    let (apple, _dir, binding) = after_two_syncs().await;
    // Apple answers an empty library, as while it makes it consistent again.
    apple.songs(Vec::new());
    apple.playlists(Vec::new());
    apple.children("p.root", Vec::new());

    let (failure, summary) = sync(&binding).await;

    assert_eq!(failure, None);
    assert_eq!(summary.failed_items, 1, "{summary:?}");
    assert_eq!(summary.failed_item_details.len(), 1, "{summary:?}");
    assert!(
        summary.failed_item_details[0].contains("skipped the whole sync"),
        "{summary:?}"
    );
}

#[tokio::test]
async fn a_stopped_sync_tells_the_apple_detail() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    let (_dir, binding) = signed_in(&apple);
    apple.server.set(
        "GET",
        "/v1/me/library/songs",
        Reply::json_status(429, json!({"errors": []})).header("Retry-After", "600"),
    );

    let end = sync_for(&binding, None).await;

    assert_eq!(end.failure, Some(AppleMusicSyncFailure::Unavailable));
    let detail = end.detail.expect("a detail");
    assert!(detail.contains("too many requests"), "{detail}");
}

#[tokio::test]
async fn a_local_failure_tells_the_io_detail() {
    let apple = Apple::start().await;
    apple.songs(vec![song("i.1", Some("101"))]);
    apple.playlists(vec![playlist("p.road", "Road", true)]);
    apple.tracks("p.road", vec![song("i.1", Some("101"))]);
    let (_dir, binding) = signed_in(&apple);
    binding
        .rune_playlists
        .write_sync_state(b"{ not json".to_vec())
        .await
        .unwrap();

    let end = sync_for(&binding, None).await;

    assert_eq!(
        end.failure,
        Some(AppleMusicSyncFailure::LocalRecordsUnavailable)
    );
    assert!(end.detail.is_some_and(|detail| !detail.is_empty()));
}

#[tokio::test]
async fn a_sync_that_does_not_fail_tells_no_failure_detail() {
    let (_apple, _dir, binding) = one_song_synced().await;
    let end = sync_for(&binding, None).await;
    assert_eq!(end.failure, None);
    assert_eq!(end.detail, None);
}

#[tokio::test]
async fn details_never_hold_tokens() {
    let mut told = Vec::new();
    // An item whose answer names the tokens.
    let (apple, _dir, binding) = unreadable_playlists(&["p.road".to_owned()]).await;
    apple.server.set(
        "GET",
        "/v1/me/library/playlists/p.road/tracks",
        Reply::json_status(
            500,
            json!({"errors": [{
                "code": "50000",
                "title": DEVELOPER_TOKEN,
                "detail": format!("{DEVELOPER_TOKEN} {USER_TOKEN}"),
            }]}),
        ),
    );
    let end = sync_for(&binding, None).await;
    told.extend(end.summary.failed_item_details);
    told.extend(end.detail);
    // A sync Apple stops by refusing the tokens, and one it stops as unavailable.
    for reply in [
        Reply::json_status(
            403,
            json!({"errors": [{"code": "40300", "title": USER_TOKEN, "detail": DEVELOPER_TOKEN}]}),
        ),
        Reply::json_status(
            503,
            json!({"errors": [{"code": "40300", "title": USER_TOKEN, "detail": DEVELOPER_TOKEN}]}),
        ),
    ] {
        let apple = Apple::start().await;
        let (_dir, binding) = signed_in(&apple);
        apple.server.set("GET", "/v1/me/library/songs", reply);
        let end = sync_for(&binding, None).await;
        assert!(end.failure.is_some());
        told.extend(end.summary.failed_item_details);
        told.extend(end.detail);
    }
    assert!(!told.is_empty());
    for detail in &told {
        assert!(!detail.contains(USER_TOKEN), "{detail}");
        assert!(!detail.contains(DEVELOPER_TOKEN), "{detail}");
    }
}

#[tokio::test]
async fn progress_rises_and_is_keyed_by_record() {
    let apple = account().await;
    let recorder = Arc::new(ProgressRecorder::default());
    let (_dir, binding) = signed_in_with(&apple, recorder.clone());
    records(&binding).await;
    accept_first_sync(&apple);

    let end = sync_for(&binding, Some("record-1".to_owned())).await;

    assert_eq!(end.failure, None, "{:?}", end.summary);
    let seen = recorder.seen.lock().unwrap().clone();
    assert!(seen.len() >= 2, "{seen:?}");
    assert!(
        seen.iter().all(|(library, _)| library == "record-1"),
        "{seen:?}"
    );
    assert!(
        seen.iter()
            .all(|(_, progress)| (0.0..1.0).contains(progress)),
        "{seen:?}"
    );
    assert!(
        seen.windows(2).all(|pair| pair[0].1 <= pair[1].1),
        "{seen:?}"
    );
}

#[tokio::test]
async fn a_sync_without_a_record_sends_no_progress() {
    let apple = account().await;
    let recorder = Arc::new(ProgressRecorder::default());
    let (_dir, binding) = signed_in_with(&apple, recorder.clone());
    records(&binding).await;
    accept_first_sync(&apple);

    let _ = sync(&binding).await;

    assert_eq!(recorder.seen.lock().unwrap().clone(), Vec::new());
}

#[tokio::test]
async fn a_joined_sync_sends_no_second_progress() {
    let apple = account().await;
    let recorder = Arc::new(ProgressRecorder::default());
    let (_dir, binding) = signed_in_with(&apple, recorder.clone());
    records(&binding).await;
    accept_first_sync(&apple);

    let (first, second) = tokio::join!(
        sync_for(&binding, Some("record-1".to_owned())),
        sync_for(&binding, Some("record-2".to_owned())),
    );

    assert_eq!(first.summary, second.summary);
    let seen = recorder.seen.lock().unwrap().clone();
    assert!(!seen.is_empty());
    assert!(
        seen.iter().all(|(library, _)| library == "record-1"),
        "{seen:?}"
    );
    assert!(
        seen.windows(2).all(|pair| pair[0].1 <= pair[1].1),
        "{seen:?}"
    );
}

#[test]
fn progress_throttle() {
    let t0 = Instant::now();
    let mut throttle = Throttle::default();
    // The first is sent.
    assert!(throttle.admit(t0, 0.15, 0.20));
    // Within the interval, in the same phase, none is.
    assert!(!throttle.admit(t0 + Duration::from_millis(50), 0.15, 0.25));
    // A value that does not rise is never sent, however late.
    assert!(!throttle.admit(t0 + Duration::from_millis(500), 0.15, 0.20));
    assert!(!throttle.admit(t0 + Duration::from_millis(500), 0.15, 0.10));
    // After the interval, it is.
    assert!(throttle.admit(t0 + Duration::from_millis(150), 0.15, 0.25));
    // A new phase is sent at once.
    assert!(throttle.admit(t0 + Duration::from_millis(151), 0.40, 0.40));
}

#[test]
fn progress_never_reaches_the_end() {
    let recorder = Arc::new(ProgressRecorder::default());
    let progress = Progress::new(Some("record".to_owned()), recorder.clone());
    progress.report(0.9, 1.0, 10, 10);
    let seen = recorder.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert!(seen[0].1 < 1.0);
}

#[tokio::test]
async fn songs_appended_to_a_playlist_do_not_move_the_progress_to_the_mixes() {
    let apple = account().await;
    let recorder = Arc::new(ProgressRecorder::default());
    let (_dir, binding) = signed_in_with(&apple, recorder.clone());
    records(&binding).await;
    accept_first_sync(&apple);
    synced(&binding).await;
    after_first_sync(&apple);
    assert_eq!(synced(&binding).await, told_each_time());
    // Rune adds a song to Road, which the sync appends to Apple's playlist, with likes to sync.
    let road = rune_playlist(&binding, "Road").await;
    binding
        .rune_playlists
        .add(&road.id, "i.5", about(Some("105")), None)
        .await
        .unwrap();
    binding
        .rune_likes
        .set_liked(&["i.5", "catalog:105"], true)
        .await
        .unwrap();
    apple.accept("POST", "/v1/me/library/playlists/p.road/tracks");
    apple.accept("PUT", "/v1/me/ratings/library-songs/i.5");
    apple.accept("PUT", "/v1/me/ratings/songs/105");
    let mut since = apple.server.seen().len();
    recorder.seen.lock().unwrap().clear();

    let end = sync_for(&binding, Some("record-1".to_owned())).await;

    assert_eq!(end.failure, None, "{:?}", end.summary);
    let writes = apple.writes(&mut since);
    assert!(
        writes.iter().any(|(at, _)| at.ends_with("/p.road/tracks")),
        "{writes:?}"
    );
    // Mixes do not sync: the append of Road is told by the playlists alone, which end at 0.75,
    // so nothing is told at 0.90 or more before the playlists have reached 0.75. What lies in
    // [0.75, 0.90) is the likes, which a slow run may tell between two of their steps. Nothing
    // is told between the end of the likes and the state kept.
    let seen = recorder.seen.lock().unwrap().clone();
    let at_playlists_end = seen.iter().position(|(_, progress)| *progress >= 0.75);
    assert!(at_playlists_end.is_some(), "{seen:?}");
    assert!(
        seen[..at_playlists_end.unwrap()]
            .iter()
            .all(|(_, progress)| *progress < 0.75),
        "{seen:?}"
    );
    assert!(
        seen.iter()
            .all(|(_, progress)| *progress < 0.90 || *progress >= 0.97),
        "{seen:?}"
    );
    assert!(
        seen.last().is_some_and(|(_, progress)| *progress >= 0.97),
        "{seen:?}"
    );
}
