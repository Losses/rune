use support::fixtures;

use anyhow::Error;
use anyhow::Result;
use database::entities::{
    audio_artists as media_file_artists, genres, media_file_genres, media_file_playlists,
    media_files, playlists, portable_albums as albums, portable_artists as artists,
    track_album_sources as media_file_albums,
};
use database::sync as database_sync;
use database::sync::model::*;
use database::test_fixtures::causal_library as support;
use migration::catalog_identity::{self, ParentKind};
use sea_orm::{EntityTrait, PaginatorTrait};
use std::env;
use std::{
    collections::BTreeMap,
    env::consts::{ARCH, OS},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};
use sync::Coordinator;
use sync::SessionAdvance;
use tokio::time as tokio_time;
use uuid::Uuid;

// This diagnostic stores only bounded categories, never SQL text or values.
const METRIC_TABLES: &[&str] = &[
    "sync_context_intervals",
    "sync_context_ranges",
    "sync_candidates",
    "sync_manifests",
    "sync_manifest_edges",
    "sync_chunks",
    "sync_leases",
    "sync_meta",
    "sync_baseline_segments",
    "sync_journal",
    "sync_writers",
    "sync_checkpoint",
    "media_files",
    "music_metadata_audio_artists",
    "media_file_genres",
    "music_metadata_track_album_sources",
    "media_file_playlists",
    "music_metadata_albums",
    "music_metadata_artists",
    "genres",
    "playlists",
    "music_metadata_source_tags",
];

#[derive(Default)]
struct QueryTotal {
    count: usize,
    elapsed: Duration,
    failed: usize,
}

type QueryGroups = BTreeMap<(u8, &'static str, &'static str, &'static str), QueryTotal>;

fn instrument(
    db: &sea_orm::DatabaseConnection,
    side: &'static str,
    phase: Arc<AtomicU8>,
    totals: Arc<Mutex<QueryGroups>>,
) -> sea_orm::DatabaseConnection {
    let mut measured = db.clone();
    measured.set_metric_callback(move |info| {
        let current = phase.load(Ordering::Relaxed);
        if current == 0 {
            return;
        }
        let sql = info.statement.sql.to_ascii_lowercase();
        let operation = match sql.split_whitespace().next() {
            Some("select") => "select",
            Some("insert") => "insert",
            Some("update") => "update",
            Some("delete") => "delete",
            _ => "other",
        };
        let table = METRIC_TABLES
            .iter()
            .copied()
            .find(|table| sql.contains(table))
            .unwrap_or("other");
        let mut totals = totals.lock().unwrap();
        let entry = totals.entry((current, side, operation, table)).or_default();
        entry.count += 1;
        entry.elapsed += info.elapsed;
        entry.failed += usize::from(info.failed);
    });
    measured
}

#[tokio::test]
#[ignore = "manual catalog scale measurement"]
async fn catalog_scale() -> Result<()> {
    let count = env::var("SYNC_SCALE_TRACKS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1000usize);
    let lib = Uuid::new_v4();
    let source_actor = Uuid::new_v4();
    let target_actor = Uuid::new_v4();
    let source_sql = support::SqlLibrary::new(lib, source_actor).await?;
    let target_sql = support::SqlLibrary::new(lib, target_actor).await?;
    let phase = Arc::new(AtomicU8::new(0));
    let totals = Arc::new(Mutex::new(QueryGroups::new()));
    let source_db = instrument(&source_sql.db, "source", phase.clone(), totals.clone());
    let target_db = instrument(&target_sql.db, "target", phase.clone(), totals.clone());
    let source_library = fixtures::open_library(source_db, source_actor, Some(lib)).await?;
    let dest = fixtures::open_library(target_db, target_actor, Some(lib)).await?;
    let source: support::Peer = Arc::new(source_library.endpoint());
    let db = target_sql.db.clone();
    phase.store(1, Ordering::Relaxed);
    let preparation = Instant::now();
    let albums: Vec<_> = (0..20)
        .map(|i| catalog_identity::parent(ParentKind::Album, &format!("Album {i}")))
        .collect();
    let artists: Vec<_> = (0..40)
        .map(|i| catalog_identity::parent(ParentKind::Artist, &format!("Artist {i}")))
        .collect();
    let genres: Vec<_> = (0..8)
        .map(|i| catalog_identity::parent(ParentKind::Genre, &format!("Genre {i}")))
        .collect();
    let playlists: Vec<_> = (0..10).map(|_| Uuid::new_v4()).collect();
    for (i, id) in albums.iter().enumerate() {
        source
            .write_local(
                ObjectKey {
                    collection: Collection::Albums,
                    id: *id,
                },
                Some(Payload::Album(Album {
                    name: format!("Album {i}"),
                    group: "A".into(),
                })),
            )
            .await?;
    }
    for (i, id) in artists.iter().enumerate() {
        source
            .write_local(
                ObjectKey {
                    collection: Collection::Artists,
                    id: *id,
                },
                Some(Payload::Artist(Artist {
                    name: format!("Artist {i}"),
                    group: "A".into(),
                })),
            )
            .await?;
    }
    for (i, id) in genres.iter().enumerate() {
        source
            .write_local(
                ObjectKey {
                    collection: Collection::Genres,
                    id: *id,
                },
                Some(Payload::Genre(Genre {
                    name: format!("Genre {i}"),
                    group: "G".into(),
                })),
            )
            .await?;
    }
    for (i, id) in playlists.iter().enumerate() {
        source
            .write_local(
                ObjectKey {
                    collection: Collection::Playlists,
                    id: *id,
                },
                Some(Payload::Playlist(Playlist {
                    name: format!("Playlist {i}"),
                    group: "P".into(),
                })),
            )
            .await?;
    }
    for i in 0..count {
        let track = Uuid::new_v4();

        source
            .write_local(
                ObjectKey {
                    collection: Collection::Tracks,
                    id: track,
                },
                Some(Payload::Track(Track {
                    extension: "ogg".into(),
                    content_hash: Some(format!("{i:064x}")),
                    content_size: Some(1234),
                    duration: "180".to_owned().try_into().map_err(Error::msg)?,
                    sample_rate: 44100,
                    cover_art_id: None,
                    metadata: vec![MetadataTag {
                        id: Uuid::new_v4(),
                        position: 0,
                        key: "track_title".into(),
                        value: format!("Track {i}"),
                    }],
                })),
            )
            .await?;
        source
            .write_local(
                ObjectKey::track_album(track),
                Some(Payload::TrackAlbum(TrackAlbum {
                    track_id: track,
                    album_id: albums[i % albums.len()],
                    track_number: Some((i % 20 + 1) as i32),
                })),
            )
            .await?;
        let artist_id = artists[i % artists.len()];
        let genre_id = genres[i % genres.len()];
        source
            .write_local(
                ObjectKey {
                    collection: Collection::FileArtists,
                    id: catalog_identity::membership(track, ParentKind::Artist, artist_id),
                },
                Some(Payload::FileArtist(FileArtist {
                    file_id: track,
                    artist_id,
                })),
            )
            .await?;
        source
            .write_local(
                ObjectKey {
                    collection: Collection::FileGenres,
                    id: catalog_identity::membership(track, ParentKind::Genre, genre_id),
                },
                Some(Payload::FileGenre(FileGenre {
                    file_id: track,
                    genre_id,
                })),
            )
            .await?;
        if i % 10 == 0 {
            source
                .write_local(
                    ObjectKey {
                        collection: Collection::PlaylistEntries,
                        id: Uuid::new_v4(),
                    },
                    Some(Payload::PlaylistEntry(PlaylistEntry {
                        playlist_id: playlists[i % playlists.len()],
                        track_id: track,
                        position: i as i32,
                    })),
                )
                .await?;
        }
    }
    let scope = Scope {
        collections: [
            Collection::Tracks,
            Collection::Albums,
            Collection::Artists,
            Collection::Genres,
            Collection::FileArtists,
            Collection::FileGenres,
            Collection::TrackAlbums,
            Collection::Playlists,
            Collection::PlaylistEntries,
            Collection::Likes,
            Collection::Mixes,
            Collection::PlaybackStatistics,
        ]
        .into_iter()
        .collect(),
    };
    let target: support::Peer = Arc::new(dest.endpoint());
    let source_records = source.head().await?.sequence;
    eprintln!(
        "environment={} {} profile={} storage=sqlite::memory: source_preparation_ms={} tracks={count} source_records={source_records}",
        OS,
        ARCH,
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
        preparation.elapsed().as_millis()
    );
    phase.store(2, Ordering::Relaxed);
    let start = Instant::now();
    let steps = exchange(&source, &target, scope.clone(), &source_sql.db, &db).await?;
    phase.store(0, Ordering::Relaxed);
    assert_eq!(media_files::Entity::find().count(&db).await?, count as u64);
    assert_eq!(albums::Entity::find().count(&db).await?, 20);
    assert_eq!(artists::Entity::find().count(&db).await?, 40);
    assert_eq!(genres::Entity::find().count(&db).await?, 8);
    assert_eq!(
        media_file_artists::Entity::find().count(&db).await?,
        count as u64
    );
    assert_eq!(
        media_file_genres::Entity::find().count(&db).await?,
        count as u64
    );
    assert_eq!(
        media_file_albums::Entity::find().count(&db).await?,
        count as u64
    );
    assert_eq!(playlists::Entity::find().count(&db).await?, 10);
    assert_eq!(
        media_file_playlists::Entity::find().count(&db).await?,
        count.div_ceil(10) as u64
    );
    println!(
        "tracks={count} albums=20 artists=40 genres=8 playlists=10 entries={} source_records={} initial_coordinator_steps={} initial_ms={}",
        count.div_ceil(10),
        source_records,
        steps,
        start.elapsed().as_millis()
    );
    for i in 1..=3 {
        phase.store(3, Ordering::Relaxed);
        let start = Instant::now();
        let head = dest.head().await?;
        let steps = exchange(&source, &target, scope.clone(), &source_sql.db, &db).await?;
        assert_eq!(dest.head().await?, head);
        phase.store(0, Ordering::Relaxed);
        println!(
            "idle_round={i} head={} coordinator_steps={} elapsed_ms={}",
            head.sequence,
            steps,
            start.elapsed().as_millis()
        );
    }
    for ((phase, side, operation, table), value) in totals.lock().unwrap().iter() {
        let phase = match phase {
            1 => "preparation",
            2 => "initial",
            3 => "idle",
            _ => unreachable!(),
        };
        eprintln!(
            "query phase={phase} side={side} operation={operation} table={table} count={} elapsed_us={} failed={}",
            value.count,
            value.elapsed.as_micros(),
            value.failed
        );
    }
    Ok(())
}

async fn exchange(
    source: &support::Peer,
    target: &support::Peer,
    scope: Scope,
    source_db: &sea_orm::DatabaseConnection,
    target_db: &sea_orm::DatabaseConnection,
) -> Result<usize> {
    tokio_time::timeout(Duration::from_secs(60), async {
        let remote = sync::StorePeer(source.clone());
        let mut coordinator = Coordinator::new(scope, database_sync::session_limits())?;
        let mut steps = 0;
        let started = Instant::now();
        loop {
            steps += 1;
            if steps % 1000 == 0 {
                eprintln!(
                    "transfer_steps={steps} elapsed_ms={}",
                    started.elapsed().as_millis()
                );
                trace_builds("source", source_db).await?;
                trace_builds("target", target_db).await?;
            }
            match coordinator
                .advance(&**target, &**target, &**target, &remote, &**source)
                .await?
            {
                SessionAdvance::Complete(_) => return Ok(steps),
                SessionAdvance::BudgetExhausted => coordinator.start_pass(),
                SessionAdvance::Incomplete => (),
                SessionAdvance::Cancelled => anyhow::bail!("catalog session cancelled"),
            }
        }
    })
    .await?
}

async fn trace_builds(label: &str, db: &sea_orm::DatabaseConnection) -> Result<()> {
    use sea_orm::{
        ConnectionTrait, ExprTrait,
        sea_query::{Alias, Expr, Query},
    };
    let rows = db
        .query_all(
            &Query::select()
                .column(Alias::new("build_state"))
                .from(Alias::new("sync_leases"))
                .and_where(Expr::col(Alias::new("status")).eq(0))
                .limit(16)
                .to_owned(),
        )
        .await?;
    for row in rows {
        let Some(bytes) = row.try_get_by_index::<Option<Vec<u8>>>(0)? else {
            continue;
        };
        let state: serde_json::Value = serde_json::from_slice(&bytes)?;
        eprintln!(
            "{label}_build kind={} phase={} position={} collection={} partition={} context_union={} root_promoted={} summaries={} done={}",
            state["kind"],
            state["phase"],
            state["cursor"]["position"],
            state["collection_index"],
            state["partition_index"],
            state["union"]["phase"],
            state["root_promoted"],
            state["summary_count"],
            state["descriptor_complete"]
        );
    }
    Ok(())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

async fn local_snapshot_expiry(db: &sea_orm::DatabaseConnection, namespace: Uuid) -> Result<i64> {
    use sea_orm::{
        ConnectionTrait, ExprTrait,
        sea_query::{Alias, Expr, Query},
    };
    let row = db
        .query_one(
            &Query::select()
                .column(Alias::new("expires_at_ms"))
                .from(Alias::new("sync_leases"))
                .and_where(Expr::col(Alias::new("namespace")).eq(namespace.as_bytes().to_vec()))
                .and_where(Expr::col(Alias::new("status")).eq(1))
                .and_where(Expr::col(Alias::new("parent_lease")).is_null())
                .and_where(Expr::col(Alias::new("descriptor")).is_not_null())
                .limit(1)
                .to_owned(),
        )
        .await?
        .ok_or_else(|| anyhow::anyhow!("missing local snapshot lease"))?;
    Ok(row.try_get_by_index(0)?)
}

/// Simulate an aging pin: slide the ready local snapshot lease (and its stored
/// descriptor, atomically) to ~60s remaining so the next sink activity must
/// renew it. Returns the backdate timestamp, or None if no ready lease exists.
async fn backdate_local_snapshot(
    db: &sea_orm::DatabaseConnection,
    namespace: Uuid,
) -> Result<Option<i64>> {
    use sea_orm::{
        ConnectionTrait, ExprTrait,
        sea_query::{Alias, Expr, Query},
    };
    let row = db
        .query_one(
            &Query::select()
                .column(Alias::new("id"))
                .column(Alias::new("descriptor"))
                .from(Alias::new("sync_leases"))
                .and_where(Expr::col(Alias::new("namespace")).eq(namespace.as_bytes().to_vec()))
                .and_where(Expr::col(Alias::new("status")).eq(1))
                .and_where(Expr::col(Alias::new("parent_lease")).is_null())
                .and_where(Expr::col(Alias::new("descriptor")).is_not_null())
                .limit(1)
                .to_owned(),
        )
        .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let id: Vec<u8> = row.try_get_by_index(0)?;
    let descriptor: Vec<u8> = row.try_get_by_index(1)?;
    let now = now_ms();
    let new_expiry = now + 60_000;
    let mut json: serde_json::Value = serde_json::from_slice(&descriptor)?;
    json["expires_unix_ms"] = serde_json::json!(new_expiry);
    let rewritten = serde_json::to_vec(&json)?;
    db.execute(
        &Query::update()
            .table(Alias::new("sync_leases"))
            .value(Alias::new("expires_at_ms"), new_expiry)
            .value(Alias::new("descriptor"), rewritten)
            .and_where(Expr::col(Alias::new("namespace")).eq(namespace.as_bytes().to_vec()))
            .and_where(Expr::col(Alias::new("id")).eq(id))
            .to_owned(),
    )
    .await?;
    Ok(Some(now))
}

/// Automated large-library regression against the real ORM sink and RuneModel.
/// Generates >30,000 candidates committed as >5,000 small leaves; before the
/// coalescing fix this deterministically failed with SyncError::StageQuota.
/// Also proves the local snapshot pin renews during progress and bounded
/// passes yield instead of timing out. Heavy in debug; prefer `--release`.
#[tokio::test]
#[ignore = "large ORM scale regression; run with --release -- --ignored"]
async fn large_library_orm_sync_coalesces_and_renews() -> Result<()> {
    let tracks = env::var("SYNC_SCALE_REGRESSION_TRACKS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(8000usize);
    let lib = Uuid::new_v4();
    let source_actor = Uuid::new_v4();
    let target_actor = Uuid::new_v4();
    let source_sql = support::SqlLibrary::new(lib, source_actor).await?;
    let target_sql = support::SqlLibrary::new(lib, target_actor).await?;
    let source_library =
        fixtures::open_library(source_sql.db.clone(), source_actor, Some(lib)).await?;
    let dest = fixtures::open_library(target_sql.db.clone(), target_actor, Some(lib)).await?;
    let source: support::Peer = Arc::new(source_library.endpoint());
    let target: support::Peer = Arc::new(dest.endpoint());
    let db = target_sql.db.clone();
    let albums: Vec<_> = (0..20)
        .map(|i| catalog_identity::parent(ParentKind::Album, &format!("Album {i}")))
        .collect();
    let artists: Vec<_> = (0..40)
        .map(|i| catalog_identity::parent(ParentKind::Artist, &format!("Artist {i}")))
        .collect();
    let genres: Vec<_> = (0..8)
        .map(|i| catalog_identity::parent(ParentKind::Genre, &format!("Genre {i}")))
        .collect();
    let playlists: Vec<_> = (0..10).map(|_| Uuid::new_v4()).collect();
    for (i, id) in albums.iter().enumerate() {
        source
            .write_local(
                ObjectKey {
                    collection: Collection::Albums,
                    id: *id,
                },
                Some(Payload::Album(Album {
                    name: format!("Album {i}"),
                    group: "A".into(),
                })),
            )
            .await?;
    }
    for (i, id) in artists.iter().enumerate() {
        source
            .write_local(
                ObjectKey {
                    collection: Collection::Artists,
                    id: *id,
                },
                Some(Payload::Artist(Artist {
                    name: format!("Artist {i}"),
                    group: "A".into(),
                })),
            )
            .await?;
    }
    for (i, id) in genres.iter().enumerate() {
        source
            .write_local(
                ObjectKey {
                    collection: Collection::Genres,
                    id: *id,
                },
                Some(Payload::Genre(Genre {
                    name: format!("Genre {i}"),
                    group: "G".into(),
                })),
            )
            .await?;
    }
    for (i, id) in playlists.iter().enumerate() {
        source
            .write_local(
                ObjectKey {
                    collection: Collection::Playlists,
                    id: *id,
                },
                Some(Payload::Playlist(Playlist {
                    name: format!("Playlist {i}"),
                    group: "P".into(),
                })),
            )
            .await?;
    }
    for i in 0..tracks {
        let track = Uuid::new_v4();
        source
            .write_local(
                ObjectKey {
                    collection: Collection::Tracks,
                    id: track,
                },
                Some(Payload::Track(Track {
                    extension: "ogg".into(),
                    content_hash: Some(format!("{i:064x}")),
                    content_size: Some(1234),
                    duration: "180".to_owned().try_into().map_err(Error::msg)?,
                    sample_rate: 44100,
                    cover_art_id: None,
                    metadata: vec![MetadataTag {
                        id: Uuid::new_v4(),
                        position: 0,
                        key: "track_title".into(),
                        value: format!("Track {i}"),
                    }],
                })),
            )
            .await?;
        source
            .write_local(
                ObjectKey::track_album(track),
                Some(Payload::TrackAlbum(TrackAlbum {
                    track_id: track,
                    album_id: albums[i % albums.len()],
                    track_number: Some((i % 20 + 1) as i32),
                })),
            )
            .await?;
        let artist_id = artists[i % artists.len()];
        let genre_id = genres[i % genres.len()];
        source
            .write_local(
                ObjectKey {
                    collection: Collection::FileArtists,
                    id: catalog_identity::membership(track, ParentKind::Artist, artist_id),
                },
                Some(Payload::FileArtist(FileArtist {
                    file_id: track,
                    artist_id,
                })),
            )
            .await?;
        source
            .write_local(
                ObjectKey {
                    collection: Collection::FileGenres,
                    id: catalog_identity::membership(track, ParentKind::Genre, genre_id),
                },
                Some(Payload::FileGenre(FileGenre {
                    file_id: track,
                    genre_id,
                })),
            )
            .await?;
        if i % 10 == 0 {
            source
                .write_local(
                    ObjectKey {
                        collection: Collection::PlaylistEntries,
                        id: Uuid::new_v4(),
                    },
                    Some(Payload::PlaylistEntry(PlaylistEntry {
                        playlist_id: playlists[i % playlists.len()],
                        track_id: track,
                        position: i as i32,
                    })),
                )
                .await?;
        }
    }
    let source_records = source.head().await?.sequence;
    assert!(source_records > 30_000, "need >30,000 candidates");
    let mut limits = database_sync::session_limits();
    limits.pages.max_scanned = 6;
    limits.pages.max_bytes = 65536;
    limits.apply.max_projection_items = 6;
    limits.work.max_requests = 16;
    limits.work.max_rows_scanned = 256;
    let remote = sync::StorePeer(source.clone());
    let mut coordinator = Coordinator::new(support::scope(), limits)?;
    let mut yields = 0usize;
    let mut steps = 0usize;
    let mut backdated_at: Option<i64> = None;
    let mut renewal_verified = false;
    let started = Instant::now();
    loop {
        steps += 1;
        anyhow::ensure!(steps < 2_000_000, "ORM scale session did not complete");
        match coordinator
            .advance(&*target, &*target, &*target, &remote, &*source)
            .await?
        {
            SessionAdvance::Complete(_) => break,
            SessionAdvance::BudgetExhausted => {
                yields += 1;
                coordinator.start_pass();
            }
            SessionAdvance::Incomplete => (),
            SessionAdvance::Cancelled => anyhow::bail!("ORM scale session cancelled"),
        }
        // Only age the pin once a leaf has committed: the snapshot build phase
        // can run for many steps, and rewriting the stored descriptor before
        // `begin_reconciliation` would break its immutable-descriptor equality.
        if backdated_at.is_none()
            && steps > 100
            && steps.is_multiple_of(256)
            && media_files::Entity::find().count(&db).await? > 0
        {
            backdated_at = backdate_local_snapshot(&db, lib).await?;
        }
        if let Some(at) = backdated_at
            && !renewal_verified
        {
            renewal_verified = local_snapshot_expiry(&db, lib).await? >= at + 500_000;
        }
    }
    assert!(yields > 0, "expected bounded passes to yield");
    assert!(
        renewal_verified,
        "ORM local pin was not renewed during progress"
    );
    assert_eq!(media_files::Entity::find().count(&db).await?, tracks as u64);
    assert_eq!(
        media_file_artists::Entity::find().count(&db).await?,
        tracks as u64
    );
    assert_eq!(
        media_file_genres::Entity::find().count(&db).await?,
        tracks as u64
    );
    assert_eq!(
        media_file_albums::Entity::find().count(&db).await?,
        tracks as u64
    );
    println!(
        "orm_scale tracks={tracks} source_records={source_records} steps={steps} yields={yields} elapsed_ms={}",
        started.elapsed().as_millis()
    );
    Ok(())
}
